//! What goes out on Windows, which winit sees to, and what it does not say of
//! what comes in.

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_SHIFT};
use winit::data_transfer::{DataTransferSendBuilder, SendData, TypeHint};
use winit::event_loop::{ActiveEventLoop, DndAction};
use winit::icon::{Icon, RgbaIcon};
use winit::window::Window;

use super::uri;
use crate::{Drag, DropAction, Picture, Waker};

pub(super) struct Outgoing;

impl Outgoing {
    pub(super) fn start(
        event_loop: &dyn ActiveEventLoop,
        window: &dyn Window,
        drag: Drag,
        _: Waker,
    ) -> Option<Self> {
        let uris: Option<Vec<_>> = drag.files.iter().map(|file| uri::of(file)).collect();
        let files = DataTransferSendBuilder::new(uris?)
            .with_type(TypeHint::UriList, |uris: &Vec<_>, _| {
                Some(SendData::Uris(uris.clone()))
            })
            .build();
        let actions = [DndAction::Copy, DndAction::Move];
        let icon = drag.picture.and_then(icon).map(Into::into);
        let started = event_loop.start_drag(window.id(), files, &actions, icon);
        started.is_ok().then_some(Self)
    }
}

fn icon(picture: Picture) -> Option<Icon> {
    // winit multiplies by the alpha itself.
    let apart = |colour: u32, alpha: u32| (colour * 255 / alpha.max(1)).min(255) as u8;
    let bytes = picture.pixels.iter().flat_map(|&pixel| {
        let [alpha, red, green, blue] = pixel.to_be_bytes().map(u32::from);
        let colours = [red, green, blue].map(|colour| apart(colour, alpha));
        [colours[0], colours[1], colours[2], alpha as u8]
    });
    let icon = RgbaIcon::new(bytes.collect(), picture.size.width, picture.size.height);
    icon.ok().map(Icon::from)
}

/// What the keys that are down ask for. The window they are dragged over need
/// not have the keyboard, so nobody has told it.
pub(super) fn by_keys() -> Option<DropAction> {
    let down = |key| {
        // SAFETY: it takes any key there is, and looks at nothing of ours.
        unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
    };
    match (down(VK_CONTROL), down(VK_SHIFT)) {
        (true, false) => Some(DropAction::Copy),
        (false, true) => Some(DropAction::Move),
        _ => None,
    }
}
