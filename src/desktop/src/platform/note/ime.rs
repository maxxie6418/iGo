//! Slint disables IME when a text field loses focus. Winit on Windows uses
//! IACE_CHILDREN for that request, also detaching our native RichEdit views.
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::HWND,
    UI::Input::Ime::{IACE_DEFAULT, ImmAssociateContextEx, ImmGetContext, ImmReleaseContext},
};

pub(super) fn ensure_context(child: HWND) {
    // SAFETY: called on the UI thread for a live RichEdit child. Restore only
    // this HWND's default association. Preserve existing contexts, including
    // the input method's current open state and conversion mode.
    unsafe {
        let context = ImmGetContext(child);
        if context.is_null() {
            ImmAssociateContextEx(child, null_mut(), IACE_DEFAULT);
        } else {
            ImmReleaseContext(child, context);
        }
    }
}
