//! Encrypted vault.
//!
//! The whole database (devices, passwords, keys, known hosts, settings) is serialised to JSON and
//! encrypted with XChaCha20-Poly1305 under a random 256-bit data key. The data key itself is stored
//! wrapped in one or both of these ways:
//!
//! * by a key derived from the master password with Argon2id, and/or
//! * by Windows DPAPI (tied to the signed-in Windows account), so the vault can open without
//!   typing a password on this PC.
//!
//! On other systems the "no password on this computer" option stores the data key unprotected;
//! the UI says so plainly.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context as _, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::model::Db;

const AAD_DATA: &[u8] = b"remoterust-vault-v1/data";
const AAD_KEY: &[u8] = b"remoterust-vault-v1/key";
const FORMAT: &str = "remoterust-vault";

#[derive(Serialize, Deserialize, Clone)]
struct Sealed {
    nonce: String,
    ct: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct KdfParams {
    alg: String,
    m_kib: u32,
    t: u32,
    p: u32,
    salt: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct VaultFile {
    format: String,
    version: u32,
    #[serde(default)]
    kdf: Option<KdfParams>,
    #[serde(default)]
    wrapped_pw: Option<Sealed>,
    /// DPAPI blob (Windows) of the data key.
    #[serde(default)]
    wrapped_os: Option<String>,
    /// Unprotected data key (non-Windows "no password" mode only).
    #[serde(default)]
    plain_key: Option<String>,
    data: Sealed,
}

/// How the vault can be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnlockMethods {
    pub password: bool,
    pub this_pc: bool,
}

/// How the person wants the vault protected.
pub struct Protection {
    pub password: Option<Zeroizing<String>>,
    pub this_pc: bool,
}

pub struct Vault {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    file: VaultFile,
}

impl Vault {
    pub fn exists(path: &Path) -> bool {
        path.exists()
    }

    pub fn methods(path: &Path) -> Result<UnlockMethods> {
        let f = read_file(path)?;
        Ok(UnlockMethods {
            password: f.wrapped_pw.is_some(),
            this_pc: f.wrapped_os.is_some() || f.plain_key.is_some(),
        })
    }

    pub fn create(path: &Path, db: &Db, protection: Protection) -> Result<Vault> {
        if protection.password.is_none() && !protection.this_pc {
            bail!("choose a master password, this-PC unlock, or both");
        }
        let mut key = Zeroizing::new([0u8; 32]);
        rand::thread_rng().fill_bytes(key.as_mut());
        let mut v = Vault {
            path: path.to_path_buf(),
            key,
            file: VaultFile {
                format: FORMAT.into(),
                version: 1,
                kdf: None,
                wrapped_pw: None,
                wrapped_os: None,
                plain_key: None,
                data: Sealed {
                    nonce: String::new(),
                    ct: String::new(),
                },
            },
        };
        v.set_protection(protection)?;
        v.save(db)?;
        Ok(v)
    }

    pub fn open_with_password(path: &Path, password: &str) -> Result<(Vault, Db)> {
        let f = read_file(path)?;
        let (kdf, wrapped) = match (&f.kdf, &f.wrapped_pw) {
            (Some(k), Some(w)) => (k.clone(), w.clone()),
            _ => bail!("this vault has no master password"),
        };
        let wrap_key = derive(password, &kdf)?;
        let raw = open_sealed(&wrap_key, &wrapped, AAD_KEY).map_err(|_| anyhow!("wrong master password"))?;
        let key = to_key(raw)?;
        finish_open(path, f, key)
    }

    pub fn open_on_this_pc(path: &Path) -> Result<(Vault, Db)> {
        let f = read_file(path)?;
        let key = if let Some(blob) = &f.wrapped_os {
            let blob = B64.decode(blob)?;
            to_key(os_unprotect(&blob)?)?
        } else if let Some(plain) = &f.plain_key {
            to_key(B64.decode(plain)?)?
        } else {
            bail!("this vault needs its master password");
        };
        finish_open(path, f, key)
    }

    pub fn methods_now(&self) -> UnlockMethods {
        UnlockMethods {
            password: self.file.wrapped_pw.is_some(),
            this_pc: self.file.wrapped_os.is_some() || self.file.plain_key.is_some(),
        }
    }

    /// Replace how the data key is protected. The encrypted data stays as it is.
    pub fn set_protection(&mut self, protection: Protection) -> Result<()> {
        if protection.password.is_none() && !protection.this_pc {
            bail!("choose a master password, this-PC unlock, or both");
        }
        self.file.kdf = None;
        self.file.wrapped_pw = None;
        self.file.wrapped_os = None;
        self.file.plain_key = None;
        if let Some(pw) = &protection.password {
            let mut salt = [0u8; 16];
            rand::thread_rng().fill_bytes(&mut salt);
            let kdf = KdfParams {
                alg: "argon2id".into(),
                m_kib: 64 * 1024,
                t: 3,
                p: 1,
                salt: B64.encode(salt),
            };
            let wrap_key = derive(pw, &kdf)?;
            self.file.wrapped_pw = Some(seal(&wrap_key, self.key.as_ref(), AAD_KEY)?);
            self.file.kdf = Some(kdf);
        }
        if protection.this_pc {
            match os_protect(self.key.as_ref()) {
                Ok(Some(blob)) => self.file.wrapped_os = Some(B64.encode(blob)),
                Ok(None) => self.file.plain_key = Some(B64.encode(self.key.as_ref())),
                Err(e) => return Err(e.context("could not protect the vault with this PC's account")),
            }
        }
        write_file(&self.path, &self.file)
    }

    pub fn save(&mut self, db: &Db) -> Result<()> {
        let mut json = serde_json::to_vec(db)?;
        let sealed = seal(&self.key, &json, AAD_DATA);
        json.zeroize();
        self.file.data = sealed?;
        write_file(&self.path, &self.file)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether "this PC" unlock is real OS protection (DPAPI) rather than an unprotected key.
    pub fn os_protection_available() -> bool {
        cfg!(windows)
    }
}

fn finish_open(path: &Path, f: VaultFile, key: Zeroizing<[u8; 32]>) -> Result<(Vault, Db)> {
    let mut json = open_sealed(&key, &f.data, AAD_DATA).map_err(|_| anyhow!("the vault is damaged or the key is wrong"))?;
    let db: Db = serde_json::from_slice(&json).context("reading vault contents")?;
    json.zeroize();
    Ok((
        Vault {
            path: path.to_path_buf(),
            key,
            file: f,
        },
        db,
    ))
}

fn to_key(mut raw: Vec<u8>) -> Result<Zeroizing<[u8; 32]>> {
    if raw.len() != 32 {
        raw.zeroize();
        bail!("bad key length");
    }
    let mut k = Zeroizing::new([0u8; 32]);
    k.copy_from_slice(&raw);
    raw.zeroize();
    Ok(k)
}

fn derive(password: &str, kdf: &KdfParams) -> Result<Zeroizing<[u8; 32]>> {
    if kdf.alg != "argon2id" {
        bail!("unknown key derivation {}", kdf.alg);
    }
    let salt = B64.decode(&kdf.salt)?;
    let params = Params::new(kdf.m_kib, kdf.t, kdf.p, Some(32)).map_err(|e| anyhow!("argon2 params: {e}"))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(password.as_bytes(), &salt, out.as_mut())
        .map_err(|e| anyhow!("argon2: {e}"))?;
    Ok(out)
}

fn seal(key: &[u8; 32], plain: &[u8], aad: &[u8]) -> Result<Sealed> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut nonce = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = cipher
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: plain, aad })
        .map_err(|_| anyhow!("encryption failed"))?;
    Ok(Sealed {
        nonce: B64.encode(nonce),
        ct: B64.encode(ct),
    })
}

fn open_sealed(key: &[u8; 32], s: &Sealed, aad: &[u8]) -> Result<Vec<u8>> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let nonce = B64.decode(&s.nonce)?;
    if nonce.len() != 24 {
        bail!("bad nonce");
    }
    let ct = B64.decode(&s.ct)?;
    cipher
        .decrypt(XNonce::from_slice(&nonce), Payload { msg: &ct, aad })
        .map_err(|_| anyhow!("decryption failed"))
}

fn read_file(path: &Path) -> Result<VaultFile> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let f: VaultFile = serde_json::from_str(&text).context("the vault file is not valid")?;
    if f.format != FORMAT {
        bail!("not a RemoteRust vault");
    }
    if f.version != 1 {
        bail!("vault version {} is newer than this app", f.version);
    }
    Ok(f)
}

fn write_file(path: &Path, f: &VaultFile) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let text = serde_json::to_vec_pretty(f)?;
    std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    // Only this account may read the vault (it holds the key when "this PC" unlock is on).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    if path.exists() {
        let _ = std::fs::copy(path, path.with_extension("bak"));
    }
    std::fs::rename(&tmp, path).with_context(|| format!("saving {}", path.display()))?;
    Ok(())
}

// ---- OS protection ------------------------------------------------------------------------------

#[cfg(windows)]
fn os_protect(data: &[u8]) -> Result<Option<Vec<u8>>> {
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CRYPT_INTEGER_BLOB};
    use windows_sys::Win32::Foundation::LocalFree;
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut out,
        );
        if ok == 0 {
            bail!("CryptProtectData failed");
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData as _);
        Ok(Some(v))
    }
}

#[cfg(windows)]
fn os_unprotect(blob: &[u8]) -> Result<Vec<u8>> {
    use windows_sys::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};
    use windows_sys::Win32::Foundation::LocalFree;
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: blob.len() as u32,
            pbData: blob.as_ptr() as *mut u8,
        };
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut out,
        );
        if ok == 0 {
            bail!("this vault was locked to another Windows account");
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData as _);
        Ok(v)
    }
}

#[cfg(not(windows))]
fn os_protect(_data: &[u8]) -> Result<Option<Vec<u8>>> {
    Ok(None)
}

#[cfg(not(windows))]
fn os_unprotect(_blob: &[u8]) -> Result<Vec<u8>> {
    bail!("this vault was made on Windows and needs its master password here")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Device;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rr-vault-test-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("vault.json")
    }

    #[test]
    fn roundtrip_with_password() {
        let p = tmp("pw");
        let mut db = Db::new();
        db.devices.push(Device {
            name: "pi".into(),
            password: "s3cret-pw".into(),
            ..Default::default()
        });
        Vault::create(&p, &db, Protection { password: Some(Zeroizing::new("hunter2!".into())), this_pc: false }).unwrap();
        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(!raw.contains("s3cret-pw"), "secret must not be stored in plain text");
        assert!(!raw.contains("\"pi\""));
        assert!(Vault::open_with_password(&p, "wrong").is_err());
        let (_, back) = Vault::open_with_password(&p, "hunter2!").unwrap();
        assert_eq!(back.devices[0].password, "s3cret-pw");
        assert_eq!(Vault::methods(&p).unwrap(), UnlockMethods { password: true, this_pc: false });
    }

    #[test]
    fn this_pc_and_change_protection() {
        let p = tmp("pc");
        let db = Db::new();
        let mut v = Vault::create(&p, &db, Protection { password: None, this_pc: true }).unwrap();
        let (_, _) = Vault::open_on_this_pc(&p).unwrap();
        v.set_protection(Protection { password: Some(Zeroizing::new("pw-new".into())), this_pc: false }).unwrap();
        assert!(Vault::open_on_this_pc(&p).is_err());
        let (mut v2, mut db2) = Vault::open_with_password(&p, "pw-new").unwrap();
        db2.settings.terminal_font_size = 17.0;
        v2.save(&db2).unwrap();
        let (_, db3) = Vault::open_with_password(&p, "pw-new").unwrap();
        assert_eq!(db3.settings.terminal_font_size, 17.0);
    }

    #[test]
    fn tamper_is_detected() {
        let p = tmp("tamper");
        Vault::create(&p, &Db::new(), Protection { password: Some(Zeroizing::new("x".into())), this_pc: false }).unwrap();
        let mut f: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        let ct = f["data"]["ct"].as_str().unwrap().to_string();
        let mut bytes = B64.decode(ct).unwrap();
        bytes[3] ^= 1;
        f["data"]["ct"] = serde_json::Value::String(B64.encode(bytes));
        std::fs::write(&p, serde_json::to_string(&f).unwrap()).unwrap();
        assert!(Vault::open_with_password(&p, "x").is_err());
    }
}
