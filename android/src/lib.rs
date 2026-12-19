//! RemoteRust on Android: the same app as on the desktop, in the phone layout.
//! Built into an APK by `.github/workflows/build.yml` (cargo-apk).

use remoterust::eframe;

#[no_mangle]
fn android_main(app: eframe::winit::platform::android::activity::AndroidApp) {
    // The app keeps its encrypted vault in its own private folder.
    if let Some(dir) = app.internal_data_path() {
        std::env::set_var("RR_DATA_DIR", dir.join("data"));
    }
    let options = eframe::NativeOptions { android_app: Some(app), ..Default::default() };
    if let Err(e) = remoterust::run(options) {
        eprintln!("RemoteRust stopped: {e}");
    }
}
