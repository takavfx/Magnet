/// Set the running application's Dock icon, including when launched with cargo run.
pub fn set() {
    set_scanning(false);
}

#[cfg(target_os = "macos")]
pub fn set_scanning(scanning: bool) {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;
    use std::cell::Cell;

    thread_local! {
        static CURRENT: Cell<Option<bool>> = const { Cell::new(None) };
    }

    if CURRENT.get() == Some(scanning) {
        return;
    }
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let bytes: &[u8] = if scanning {
        include_bytes!("../../../assets/app-icon-scanning.png")
    } else {
        include_bytes!("../../../assets/app-icon.png")
    };
    let data = NSData::with_bytes(bytes);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        return;
    };
    let app = NSApplication::sharedApplication(main_thread);
    // AppKit is called on the main thread with a non-null image.
    unsafe { app.setApplicationIconImage(Some(&image)) };
    CURRENT.set(Some(scanning));
}

#[cfg(not(target_os = "macos"))]
pub fn set_scanning(_: bool) {}
