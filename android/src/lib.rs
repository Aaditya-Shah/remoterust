//! RemoteRust on Android: the same app as on the desktop, in the phone layout.
//! Built into an APK by `.github/workflows/build.yml` (cargo-apk).

use remoterust::eframe;

#[no_mangle]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    // The app keeps its encrypted vault in its own private folder.
    if let Some(dir) = app.internal_data_path() {
        std::env::set_var("RR_DATA_DIR", dir.join("data"));
    }
    // Screenshot runs on an emulator: `adb` puts a file named "demo-view" in the app's own
    // external folder, and the app opens that screen with made-up demo data.
    if let Some(dir) = app.external_data_path() {
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(view) = std::fs::read_to_string(dir.join("demo-view")) {
            let view = view.trim();
            if !view.is_empty() && view.len() < 40 && view.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                std::env::set_var("RR_DEMO", "1");
                std::env::set_var("RR_NO_MUSIC", "1");
                std::env::set_var("RR_VIEW", view);
            }
        }
    }
    // The app keeps clear of the status bar, the navigation bar and the on-screen keyboard.
    let probe = app.clone();
    remoterust::platform::set(remoterust::platform::Hooks {
        visible_rect: Box::new(move || {
            let r = probe.content_rect();
            let w = probe.native_window()?;
            Some(([r.left as f32, r.top as f32, r.right as f32, r.bottom as f32], [w.width() as f32, w.height() as f32]))
        }),
        keyboard: {
            let app = app.clone();
            // An explicit request (not "implicit"), so Android shows it right away.
            Box::new(move |show| if show { app.show_soft_input(false) } else { app.hide_soft_input(false) })
        },
        open_url: {
            let app = app.clone();
            Box::new(move |url: &str| {
                if let Err(e) = open_url(&app, url) {
                    eprintln!("RemoteRust couldn't open {url}: {e}");
                }
            })
        },
    });
    let options = eframe::NativeOptions { android_app: Some(app), ..Default::default() };
    if let Err(e) = remoterust::run(options) {
        eprintln!("RemoteRust stopped: {e}");
    }
}

/// Opens a web address in the phone's browser (an ACTION_VIEW intent).
fn open_url(app: &winit::platform::android::activity::AndroidApp, url: &str) -> Result<(), jni::errors::Error> {
    use jni::objects::{JObject, JValue};
    // SAFETY: both pointers come from the running activity and stay valid while it runs.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr() as *mut jni::sys::JavaVM)? };
    let mut env = vm.attach_current_thread()?;
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr() as jni::sys::jobject) };
    let jurl = env.new_string(url)?;
    let uri = env
        .call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&jurl)])?
        .l()?;
    let action = env.new_string("android.intent.action.VIEW")?;
    let intent = env.new_object("android/content/Intent", "(Ljava/lang/String;Landroid/net/Uri;)V", &[JValue::Object(&action), JValue::Object(&uri)])?;
    env.call_method(&activity, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
    // The activity reference belongs to Android; don't let jni delete it.
    std::mem::forget(activity);
    Ok(())
}
