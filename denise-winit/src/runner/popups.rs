//! The small windows that show what of an application does not fit inside its
//! own: an open menu, a dialog. See [`DeniseApp::outside`](crate::DeniseApp::outside).
//!
//! They take no keyboard and hold nothing. The tree is still one tree in the
//! coordinates of the window it belongs to, so the keyboard, the focus and what
//! a press elsewhere does stay as they are when everything fits.

use std::sync::Arc;

use denise::{BufferAge, Frame, PixelFormat, Point, Rect, Size};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::raw_window_handle::HasWindowHandle as _;
use winit::window::{
    Window, WindowAnchor, WindowAttributes, WindowConstraintAdjustment, WindowGravity, WindowId,
    WindowPositioner, WindowType,
};

use super::{Runner, WindowState};
use crate::Error;

#[cfg(not(all(unix, not(target_os = "macos"))))]
mod platform;
#[cfg(not(all(unix, not(target_os = "macos"))))]
use platform::Canvas;
#[cfg(not(all(unix, not(target_os = "macos"))))]
pub(super) use platform::Screen;

#[cfg(all(unix, not(target_os = "macos")))]
mod wayland;
#[cfg(all(unix, not(target_os = "macos")))]
use wayland::Canvas;
#[cfg(all(unix, not(target_os = "macos")))]
pub(super) use wayland::Screen;

pub(super) struct Popup {
    canvas: Canvas,
    window: Arc<dyn Window>,
    /// What it shows, in the coordinates of the window it belongs to.
    rect: Rect,
}

impl Popup {
    /// Opens it over `parent`, which shows `of`.
    fn open(
        screen: &Screen,
        event_loop: &dyn ActiveEventLoop,
        parent: &dyn Window,
        of: Rect,
        rect: Rect,
    ) -> Result<Self, Error> {
        // Wayland wants the anchor on the parent, and the rest as an offset.
        let at = Point::new(rect.x - of.x, rect.y - of.y);
        let held = Point::new(
            at.x.clamp(0, (of.width - 1).max(0)),
            at.y.clamp(0, (of.height - 1).max(0)),
        );
        let positioner = WindowPositioner::new(
            WindowAnchor::TopLeft,
            (
                PhysicalPosition::new(held.x, held.y).into(),
                PhysicalSize::new(1, 1).into(),
            ),
            PhysicalPosition::new(at.x - held.x, at.y - held.y).into(),
            WindowGravity::BottomRight,
            // The tree has chosen the side already where it knows the screen.
            // shortcut: on Wayland, which does not say where a window is, a menu
            // at the screen's edge slides over what opened it. Flipping there
            // needs the tree to hand out the anchor as well.
            WindowConstraintAdjustment::SLIDE_X | WindowConstraintAdjustment::SLIDE_Y,
        );
        let handle = parent
            .window_handle()
            .map_err(|err| Error::Present(err.to_string()))?
            .as_raw();
        let attrs = WindowAttributes::default()
            .with_window_type(WindowType::Popup)
            .with_active(false)
            .with_decorations(false)
            .with_resizable(false)
            .with_transparent(true)
            .with_surface_size(PhysicalSize::new(rect.width, rect.height))
            .with_positioner(positioner);
        // SAFETY: the parent is a live window: its popups are closed before it.
        let attrs = unsafe { attrs.with_parent_window(Some(handle)) };
        #[cfg(target_os = "windows")]
        let attrs = {
            use winit::platform::windows::{CornerPreference, WindowAttributesWindows};
            let round =
                WindowAttributesWindows::default().with_corner_preference(CornerPreference::Round);
            attrs.with_platform_attributes(Box::new(round))
        };
        let window: Arc<dyn Window> = Arc::from(event_loop.create_window(attrs)?);
        let canvas = Canvas::new(screen, &window)?;
        Ok(Self {
            canvas,
            window,
            rect,
        })
    }
}

impl WindowState {
    /// Closes all but the first `kept`, the topmost first, as Wayland demands.
    pub(super) fn close_popups(&mut self, kept: usize) {
        while self.popups.len() > kept {
            self.popups.pop();
        }
    }

    fn draw_popup(&mut self, index: usize) -> Result<(), Error> {
        let Popup {
            canvas,
            window,
            rect,
        } = &mut self.popups[index];
        let size = window.surface_size();
        let size = Size::new(size.width, size.height);
        if size.is_empty() {
            return Ok(());
        }
        let mut pixels = vec![0; size.area() as usize];
        let age = BufferAge::Undefined;
        let mut frame = Frame::new(&mut pixels, size, size.width, FORMAT, age)?;
        let mut pen = denise_render::Canvas::new(&mut frame);
        self.app.paint_outside(*rect, &mut pen.pen());
        canvas.show(window, &pixels, size)
    }
}

/// softbuffer has no transparency, which leaves Windows without.
const FORMAT: PixelFormat = match cfg!(target_os = "windows") {
    true => PixelFormat::Xrgb8888,
    false => PixelFormat::Argb8888,
};

impl Runner {
    /// Tells the application of the room around its window, if that is news.
    pub(super) fn tell_room(&mut self, id: WindowId) {
        let Some(state) = self.windows.get_mut(&id) else {
            return;
        };
        let room = self
            .popups
            .as_ref()
            .and_then(|_| room_around(&*state.window));
        if state.room != room {
            state.room = room;
            state.app.set_room(room);
        }
    }

    /// Opens, closes and draws popups, until they are what the applications
    /// that have just drawn want shown.
    pub(super) fn show_popups(&mut self, event_loop: &dyn ActiveEventLoop) {
        let Some(screen) = &self.popups else {
            return;
        };
        let mut failed = None;
        for state in self.windows.values_mut() {
            if !std::mem::take(&mut state.popups_due) {
                continue;
            }
            let wanted = state.app.outside();
            let open = state.popups.iter().zip(&wanted);
            let kept = open.take_while(|(popup, rect)| popup.rect == **rect);
            let kept = kept.count();
            state.close_popups(kept);
            let mut shown = (0..kept).try_for_each(|index| state.draw_popup(index));
            for &rect in &wanted[kept..] {
                shown = shown.and_then(|()| {
                    let size = state.window.surface_size();
                    let whole = Rect::new(0, 0, size.width as i32, size.height as i32);
                    let (parent, of) = match state.popups.last() {
                        Some(popup) => (&popup.window, popup.rect),
                        None => (&state.window, whole),
                    };
                    let popup = Popup::open(screen, event_loop, &**parent, of, rect)?;
                    state.popups.push(popup);
                    state.draw_popup(state.popups.len() - 1)
                });
            }
            failed = failed.or(shown.err());
        }
        // Inside the window is not as good, and is better than not at all.
        if let Some(err) = failed {
            eprintln!("denise: cannot show anything outside a window ({err})");
            self.popups = None;
            for state in self.windows.values_mut() {
                state.close_popups(0);
                state.next_frame = Some(std::time::Instant::now());
            }
        }
    }

    /// The window an event is for, and the event as that window would have had
    /// it. `None` when it is for none, or was about the popup itself.
    pub(super) fn of_popup(
        &mut self,
        id: WindowId,
        mut event: WindowEvent,
    ) -> Option<(WindowId, WindowEvent)> {
        if self.windows.contains_key(&id) {
            return Some((id, event));
        }
        let (owner, state, index) = self.windows.iter_mut().find_map(|(owner, state)| {
            let mut popups = state.popups.iter();
            let index = popups.position(|popup| popup.window.id() == id)?;
            Some((*owner, state, index))
        })?;
        let corner = state.popups[index].rect;
        match &mut event {
            WindowEvent::PointerMoved { position, .. }
            | WindowEvent::PointerEntered { position, .. }
            | WindowEvent::PointerButton { position, .. } => {
                position.x += f64::from(corner.x);
                position.y += f64::from(corner.y);
            }
            WindowEvent::PointerLeft { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::ModifiersChanged(_)
            | WindowEvent::KeyboardInput { .. } => {}
            WindowEvent::RedrawRequested
            | WindowEvent::SurfaceResized(_)
            | WindowEvent::ScaleFactorChanged { .. } => {
                state.popups_due = true;
                return None;
            }
            _ => return None,
        }
        Some((owner, event))
    }
}

/// The screen a window is on, in the window's coordinates.
fn room_around(window: &dyn Window) -> Option<Rect> {
    let monitor = window.current_monitor()?;
    let screen = monitor.current_video_mode()?.size();
    let (width, height) = (screen.width as i32, screen.height as i32);
    if let (Ok(at), Some(origin)) = (window.outer_position(), monitor.position()) {
        let inner = window.surface_position();
        let (x, y) = (at.x + inner.x, at.y + inner.y);
        return Some(Rect::new(origin.x - x, origin.y - y, width, height));
    }
    // Wayland does not say where a window is. Half a screen each way is enough
    // for a menu, and the compositor moves what does not fit.
    let size = window.surface_size();
    Some(Rect::new(
        -width / 2,
        -height / 2,
        size.width as i32 + width,
        size.height as i32 + height,
    ))
}
