#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! RemoteRust on Windows, macOS and Linux. The app itself lives in the library (`src/lib.rs`).

fn main() -> remoterust::eframe::Result<()> {
    remoterust::desktop_main()
}
