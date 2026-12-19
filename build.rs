// Embeds the app icon and version info into the Windows .exe (needs mingw's windres when cross-compiling).
fn main() {
    println!("cargo:rerun-if-changed=assets/icon/remoterust.ico");
    println!("cargo:rerun-if-changed=assets/windows/remoterust.rc");
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc = std::path::Path::new("assets/windows/remoterust.rc");
    if !rc.exists() {
        return;
    }
    let windres = if target.contains("gnu") {
        if cfg!(windows) { "windres".to_string() } else { "x86_64-w64-mingw32-windres".to_string() }
    } else {
        return;
    };
    let obj = out.join("remoterust_res.o");
    let status = std::process::Command::new(&windres)
        .args(["--input-format=rc", "--output-format=coff", "-I", "assets"])
        .arg("-i")
        .arg(rc)
        .arg("-o")
        .arg(&obj)
        .status();
    match status {
        Ok(s) if s.success() => {
            println!("cargo:rustc-link-arg-bins={}", obj.display());
        }
        _ => println!("cargo:warning=windres not available; building without an embedded icon"),
    }
}
