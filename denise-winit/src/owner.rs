//! Tying a secondary window to the one that opened it, on the platforms that
//! have an opinion about what that means.
//!
//! Three platforms, three different amounts of help, and the difference is worth
//! knowing before relying on any of it:
//!
//! - **Windows does all of it.** An owned window is always above its owner in the
//!   z-order, hidden when the owner is minimised and destroyed when the owner is
//!   destroyed — and disabling the owner ([`set_enabled`]) is how Win32 has always
//!   built a modal dialog box. This is the real thing, enforced by the window
//!   manager rather than by us.
//! - **macOS has the z-order half.** `-[NSWindow addChildWindow:ordered:]` keeps
//!   the child above its parent and takes it along when the parent moves or
//!   minimises. There is no "disable this window": true application modality is
//!   `-[NSApplication runModalForWindow:]`, which runs a nested run loop of its
//!   own and would fight winit's for control of the process.
//! - **Linux gets nothing.** Neither X11 nor Wayland is reachable from here —
//!   winit exposes no `WM_TRANSIENT_FOR`, no `_NET_WM_STATE_MODAL` and no
//!   `xdg_toplevel.set_parent` — so both functions are no-ops and a secondary
//!   window is an ordinary top-level one the window manager may place wherever it
//!   likes.
//!
//! Which is why modality is **not** built on any of this. The runner blocks input
//! to a modal window's owner itself, on every platform, and these calls are the
//! layer that makes it look native where the platform can. Deleting this whole
//! module would cost appearance and no correctness.
//!
//! [`WindowAttributes::with_parent_window`] is deliberately not used: on both
//! Windows and X11 a *parent* window is a child control clipped to its parent's
//! client area, which is an embedded panel and not a dialog.
//!
//! [`WindowAttributes::with_parent_window`]: winit::window::WindowAttributes::with_parent_window

use winit::window::{Window, WindowAttributes};

/// Declares `owner` the owner of the window these attributes will create.
///
/// Applied at creation because that is when Windows wants it; platforms that tie
/// windows together afterwards do it in [`adopt`] instead.
#[cfg_attr(not(target_os = "windows"), expect(unused_variables))]
pub fn own(attrs: WindowAttributes, owner: &dyn Window) -> WindowAttributes {
    #[cfg(target_os = "windows")]
    {
        use winit::platform::windows::WindowAttributesWindows;
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

        if let Ok(handle) = owner.window_handle()
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            let owned = WindowAttributesWindows::default()
                .with_owner_window(handle.hwnd.get() as *mut core::ffi::c_void);
            return attrs.with_platform_attributes(Box::new(owned));
        }
    }
    attrs
}

/// Ties an already-created `child` to `owner`, for platforms that cannot say it
/// at creation.
#[cfg_attr(not(target_os = "macos"), expect(unused_variables))]
pub fn adopt(owner: &dyn Window, child: &dyn Window) {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWindowOrderingMode;

        if let (Some(owner), Some(child)) = (ns_window(owner), ns_window(child)) {
            // SAFETY: both windows are alive — the runner holds them — and this is
            // the main thread, which is the only thread winit runs its loop on.
            unsafe { owner.addChildWindow_ordered(&child, NSWindowOrderingMode::Above) };
        }
    }
}

/// Whether `window` accepts input from the user.
///
/// Windows only, where it is half of what makes a dialog modal. Everywhere else
/// the runner's own input blocking is the whole of it.
#[cfg_attr(not(target_os = "windows"), expect(unused_variables))]
pub fn set_enabled(window: &dyn Window, enabled: bool) {
    #[cfg(target_os = "windows")]
    {
        use winit::platform::windows::WindowExtWindows;
        window.set_enable(enabled);
    }
}

/// Whether what lies over a window damages it, as it does on X11. Everybody
/// else keeps what each window has drawn.
pub fn may_have_holes(window: &dyn Window) -> bool {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let handle = window.window_handle().map(|handle| handle.as_raw());
    matches!(
        handle,
        Ok(RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_))
    )
}

/// The `NSWindow` behind a winit window.
#[cfg(target_os = "macos")]
pub(crate) fn ns_window(
    window: &dyn Window,
) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    use objc2_app_kit::NSView;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let handle = window.window_handle().ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: winit promises the handle points at a live `NSView` for as long as
    // the window is alive, and the caller holds the window across this call.
    let view: &NSView = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
    view.window()
}
