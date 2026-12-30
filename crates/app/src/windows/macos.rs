use gpui_kit::Window;
use objc2_app_kit::{NSView, NSWindowButton, NSWindowCollectionBehavior};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub fn hide_zoom_button(window: &Window) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    let Some(native) = view.window() else {
        return;
    };
    let mut behavior = native.collectionBehavior();
    behavior.remove(
        NSWindowCollectionBehavior::FullScreenPrimary | NSWindowCollectionBehavior::FullScreenNone,
    );
    behavior.insert(NSWindowCollectionBehavior::FullScreenAuxiliary);
    native.setCollectionBehavior(behavior);
    if let Some(button) = native.standardWindowButton(NSWindowButton::ZoomButton) {
        button.setHidden(true);
    }
}
