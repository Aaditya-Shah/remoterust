//! While a remote desktop tab has the keyboard, send the key combinations that Windows keeps
//! for itself (the Windows key, Alt+Tab, Ctrl+Esc, Alt+Esc, Alt+Space) to the remote computer,
//! the way Windows' own Remote Desktop does in full screen.
//!
//! On Windows this is a low-level keyboard hook installed on the interface thread. It only
//! swallows keys while a remote desktop view asked for them in the last moment *and* a
//! RemoteRust window is in front, so it never takes keys from other apps. Elsewhere it does
//! nothing: on Linux the window system already passes most of these keys to the app.

use parking_lot::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

/// A key taken from the operating system, ready for the remote side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrabbedKey {
    pub extended: bool,
    pub code: u8,
    pub pressed: bool,
}

static QUEUE: Mutex<Vec<GrabbedKey>> = Mutex::new(Vec::new());
static ACTIVE_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
static EPOCH: OnceLock<Instant> = OnceLock::new();
static REPAINT: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

fn now_ms() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Call every frame while a remote desktop view has focus and grabbing is switched on.
pub fn want() {
    ACTIVE_UNTIL_MS.store(now_ms() + 300, Ordering::Relaxed);
}

/// Stop grabbing right away (focus left the view, or the setting was switched off).
pub fn release() {
    ACTIVE_UNTIL_MS.store(0, Ordering::Relaxed);
}

pub fn active() -> bool {
    now_ms() < ACTIVE_UNTIL_MS.load(Ordering::Relaxed)
}

/// Keys taken since the last call, oldest first.
pub fn take() -> Vec<GrabbedKey> {
    std::mem::take(&mut *QUEUE.lock())
}

fn push(k: GrabbedKey) {
    QUEUE.lock().push(k);
    if let Some(r) = REPAINT.get() {
        r();
    }
}

/// Decide whether a key belongs to the remote desktop. Kept free of Windows types so it can be tested.
/// `vk` is the Windows virtual-key code.
#[derive(Default)]
pub struct Decider {
    win_down: bool,
    swallowed: std::collections::HashSet<u32>,
}

pub const VK_TAB: u32 = 0x09;
pub const VK_ESCAPE: u32 = 0x1B;
pub const VK_SPACE: u32 = 0x20;
pub const VK_LWIN: u32 = 0x5B;
pub const VK_RWIN: u32 = 0x5C;
pub const VK_APPS: u32 = 0x5D;

impl Decider {
    /// Returns true when the key should go to the remote desktop instead of Windows.
    pub fn decide(&mut self, vk: u32, pressed: bool, alt: bool, ctrl: bool, grabbing: bool) -> bool {
        if !pressed {
            // A release goes wherever its press went.
            if vk == VK_LWIN || vk == VK_RWIN {
                self.win_down = false;
            }
            return self.swallowed.remove(&vk);
        }
        if !grabbing {
            return false;
        }
        let take = match vk {
            VK_LWIN | VK_RWIN => {
                self.win_down = true;
                true
            }
            VK_APPS => true,
            VK_TAB | VK_SPACE if alt => true,
            VK_ESCAPE if alt || ctrl => true,
            // While the Windows key is held for the remote side, the rest of the combination goes too.
            _ => self.win_down,
        };
        if take {
            self.swallowed.insert(vk);
        }
        take
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetForegroundWindow, GetWindowThreadProcessId, SetWindowsHookExW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN,
        LLKHF_EXTENDED, LLKHF_INJECTED, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
    };

    static DECIDER: Mutex<Option<Decider>> = Mutex::new(None);

    fn ours_in_front() -> bool {
        unsafe {
            let w = GetForegroundWindow();
            if w.is_null() {
                return false;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(w, &mut pid);
            pid == GetCurrentProcessId()
        }
    }

    unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 && lparam != 0 {
            let kb = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
            if kb.flags & LLKHF_INJECTED == 0 {
                let pressed = wparam as u32 == WM_KEYDOWN || wparam as u32 == WM_SYSKEYDOWN;
                let alt = kb.flags & LLKHF_ALTDOWN != 0;
                let ctrl = unsafe { GetAsyncKeyState(VK_CONTROL as i32) } as u16 & 0x8000 != 0;
                let grabbing = pressed && active() && ours_in_front();
                let take = {
                    let mut d = DECIDER.lock();
                    d.get_or_insert_with(Decider::default).decide(kb.vkCode, pressed, alt, ctrl, grabbing)
                };
                if take {
                    let mut sc = kb.scanCode as u8;
                    let mut extended = kb.flags & LLKHF_EXTENDED != 0;
                    if kb.vkCode == VK_LWIN || kb.vkCode == VK_RWIN || kb.vkCode == VK_APPS {
                        extended = true;
                        sc = match kb.vkCode {
                            VK_LWIN => 0x5B,
                            VK_RWIN => 0x5C,
                            _ => 0x5D,
                        };
                    }
                    push(GrabbedKey { extended, code: sc, pressed });
                    return 1;
                }
            }
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
    }

    pub fn install() -> bool {
        unsafe {
            let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), GetModuleHandleW(std::ptr::null()), 0);
            !h.is_null()
        }
    }
}

/// Install the hook. Call once, from the interface thread (its message loop runs the hook).
pub fn install(repaint: Box<dyn Fn() + Send + Sync>) -> bool {
    let _ = EPOCH.get_or_init(Instant::now);
    let _ = REPAINT.set(repaint);
    #[cfg(windows)]
    {
        let ok = imp::install();
        if !ok {
            tracing::warn!("could not install the keyboard hook; Windows key combinations stay on this PC");
        }
        ok
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_key_and_its_combination_go_remote() {
        let mut d = Decider::default();
        assert!(d.decide(VK_LWIN, true, false, false, true));
        // Win+R: the R goes too, and so does its release.
        assert!(d.decide(0x52, true, false, false, true));
        assert!(d.decide(0x52, false, false, false, true));
        assert!(d.decide(VK_LWIN, false, false, false, true));
        // After Win is up, plain keys stay with the app.
        assert!(!d.decide(0x52, true, false, false, true));
    }

    #[test]
    fn alt_tab_and_ctrl_esc_go_remote_only_while_grabbing() {
        let mut d = Decider::default();
        assert!(d.decide(VK_TAB, true, true, false, true));
        assert!(!d.decide(VK_TAB, true, false, false, true));
        assert!(d.decide(VK_ESCAPE, true, false, true, true));
        assert!(!d.decide(VK_LWIN, true, false, false, false));
        // A release of a key that wasn't taken passes through.
        assert!(!d.decide(VK_LWIN, false, false, false, false));
    }

    #[test]
    fn release_follows_press_even_after_grab_ends() {
        let mut d = Decider::default();
        assert!(d.decide(VK_RWIN, true, false, false, true));
        assert!(d.decide(VK_RWIN, false, false, false, false));
    }

    #[test]
    fn queue_and_activity() {
        release();
        assert!(!active());
        want();
        assert!(active());
        push(GrabbedKey { extended: true, code: 0x5B, pressed: true });
        assert_eq!(take().len(), 1);
        assert!(take().is_empty());
        release();
    }
}
