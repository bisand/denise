//! Files dragged to and from other programs, everywhere but on Wayland.
//!
//! winit has both halves of it on Windows, and only what comes in on X11. What
//! goes out on macOS is this backend's own (see `macos`): winit's first file
//! arrives there as a file and the others as a piece of text each.
//!
//! What goes out is handed to the system when the pointer leaves the window,
//! and not before. Until then the application has all it has without any of
//! this, the keys and the wheel among them, which the system keeps to itself.

use std::path::PathBuf;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::time::Instant;

use denise::Point;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use denise::{InputEvent, Rect, Size};
use winit::data_transfer::{DataTransferId, TypeHint};
use winit::dpi::PhysicalPosition;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, DndAction};
use winit::window::WindowId;

use super::{Runner, uri};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use crate::Drag;
use crate::{DropAction, FilesOver};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::Outgoing;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows::Outgoing;

#[derive(Default)]
pub(super) struct Drags {
    over: Option<Over>,
    /// What goes out if the pointer leaves the window.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    wanted: Option<(WindowId, Drag)>,
    /// What has gone out, and the window it is from.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    ours: Option<(WindowId, Outgoing)>,
}

/// What is held over one of the windows.
struct Over {
    id: DataTransferId,
    window: WindowId,
    /// `None` until they have been read, and empty if there is nothing here
    /// for an application.
    files: Option<Vec<PathBuf>>,
    at: Option<Point>,
    /// What the application wants, as last told.
    wish: Option<DropAction>,
    /// What the system makes of it, where that is something else.
    settled: Option<DropAction>,
    /// Whether the program they are from lets go of them, where that is to be
    /// asked: see [`Over::hear`].
    #[cfg(target_os = "windows")]
    moves: Option<bool>,
    dropped: bool,
}

impl Over {
    /// What winit says of it each time it moves: the first of the actions it was
    /// given last that there is to have.
    #[cfg(not(target_os = "windows"))]
    fn hear(&mut self, said: Option<DndAction>) {
        self.settled = other_than(self.wish, said);
    }

    /// On Windows a program that is told that its files were moved may delete
    /// them, and it is told before the application has begun. So it is told of
    /// a copy, whatever is done. The keys are not in what winit says.
    #[cfg(target_os = "windows")]
    fn hear(&mut self, said: Option<DndAction>) {
        let moves = *self.moves.get_or_insert(said == Some(DndAction::Move));
        self.settled = if moves {
            windows::by_keys()
        } else {
            Some(DropAction::Copy)
        };
    }

    /// What there is to be had here, the best first.
    fn actions(&self) -> &'static [DndAction] {
        match self.wish {
            // So that the next thing said is whether it can be.
            #[cfg(target_os = "windows")]
            _ if self.moves.is_none() => &[DndAction::Move],
            None => &[],
            Some(_) if cfg!(target_os = "windows") => &[DndAction::Copy],
            Some(DropAction::Copy) => &[DndAction::Copy, DndAction::Move],
            Some(DropAction::Move) => &[DndAction::Move, DndAction::Copy],
        }
    }
}

/// What the system has settled on, if that is not what was wished for. To say
/// so when it is would only hold on to a wish that has changed since.
#[cfg(any(not(target_os = "windows"), test))]
fn other_than(wish: Option<DropAction>, said: Option<DndAction>) -> Option<DropAction> {
    let said = match said? {
        DndAction::Copy => DropAction::Copy,
        DndAction::Move => DropAction::Move,
        _ => return None,
    };
    (wish != Some(said)).then_some(said)
}

fn point(at: PhysicalPosition<f64>) -> Point {
    Point::new(at.x as i32, at.y as i32)
}

impl Runner {
    /// Whether the event was about something dragged here, or the end of what
    /// was dragged away.
    pub(super) fn of_drag(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        window: WindowId,
        event: &WindowEvent,
    ) -> bool {
        let Some(mut drags) = self.drags.take() else {
            return false;
        };
        let known = drags.hear(self, event_loop, window, event);
        self.drags = Some(drags);
        if known {
            self.draw_soon(event_loop, window);
        }
        known
    }

    #[cfg_attr(not(target_os = "windows"), expect(unused_variables))]
    fn draw_soon(&mut self, event_loop: &dyn ActiveEventLoop, window: WindowId) {
        // Until what goes out has come to an end Windows draws nothing by
        // itself: winit is inside a call then that does not return before.
        #[cfg(target_os = "windows")]
        if self.drags.as_ref().is_some_and(|d| d.ours.is_some()) {
            return self.draw(event_loop, window);
        }
        if let Some(state) = self.windows.get_mut(&window) {
            state.next_frame = Some(std::time::Instant::now());
        }
    }

    /// Hears what a window's application wants dragged, and not any more, and
    /// asks again about what is over it: it may have moved, and not the pointer.
    pub(super) fn ask_drags(&mut self, event_loop: &dyn ActiveEventLoop, id: WindowId) {
        let Some(mut drags) = self.drags.take() else {
            return;
        };
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if let Some(state) = self.windows.get_mut(&id) {
            if let Some(drag) = state.app.take_drag() {
                drags.wanted = Some((id, drag));
            }
            if !state.app.still_dragging() {
                drags.wanted.take_if(|(from, _)| *from == id);
            }
        }
        if drags.over.as_ref().is_some_and(|over| over.window == id) {
            drags.ask(self, event_loop);
        }
        self.drags = Some(drags);
    }

    /// Ends what the system says is over, on macOS, where that is not an event.
    #[cfg(target_os = "macos")]
    pub(super) fn end_drag(&mut self) {
        let Some(drags) = &mut self.drags else { return };
        if let Some((from, _)) = drags.ours.take_if(|(_, ours)| ours.is_over())
            && let Some(state) = self.windows.get_mut(&from)
        {
            state.app.drag_ended();
        }
    }
}

impl Drags {
    fn hear(
        &mut self,
        runner: &mut Runner,
        event_loop: &dyn ActiveEventLoop,
        window: WindowId,
        event: &WindowEvent,
    ) -> bool {
        match event {
            WindowEvent::DragEntered { id, position } => {
                self.leave(runner);
                let read = event_loop.fetch_data_transfer(*id, &TypeHint::UriList);
                let over = self.over.insert(Over {
                    id: *id,
                    window,
                    files: read.is_err().then(Vec::new),
                    at: position.map(point),
                    wish: None,
                    settled: None,
                    #[cfg(target_os = "windows")]
                    moves: None,
                    dropped: false,
                });
                let _ = event_loop.set_valid_dnd_actions(*id, over.actions());
            }
            WindowEvent::DataTransferReceived { id, value, .. } => {
                let Some(over) = self.over.as_mut().filter(|over| over.id == *id) else {
                    return true;
                };
                // All of them or none: part of what was dragged is worse than
                // nothing.
                let uris = value.try_as_uris().unwrap_or_default();
                let uris = uris.iter().filter(|uri| !uri.starts_with('#'));
                let files = uris.map(|uri| uri::path(uri.as_bytes())).collect();
                over.files = Some(Option::unwrap_or_default(files));
                self.ask(runner, event_loop);
                self.take(runner);
            }
            WindowEvent::DragPosition {
                id,
                position,
                proposed_action,
            } => {
                let Some(over) = self.over.as_mut().filter(|over| over.id == *id) else {
                    return true;
                };
                over.at = Some(point(*position));
                over.hear(*proposed_action);
                self.ask(runner, event_loop);
            }
            WindowEvent::DragDropped { id, .. } => {
                if let Some(over) = self.over.as_mut().filter(|over| over.id == *id) {
                    over.dropped = true;
                    self.take(runner);
                }
            }
            WindowEvent::DragLeft { .. } => self.leave(runner),
            _ => return self.hear_ours(runner, event_loop, window, event),
        }
        true
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    fn hear_ours(
        &mut self,
        _: &mut Runner,
        _: &dyn ActiveEventLoop,
        _: WindowId,
        _: &WindowEvent,
    ) -> bool {
        false
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn hear_ours(
        &mut self,
        runner: &mut Runner,
        event_loop: &dyn ActiveEventLoop,
        window: WindowId,
        event: &WindowEvent,
    ) -> bool {
        match event {
            WindowEvent::OutgoingDragDropped { .. } | WindowEvent::OutgoingDragCanceled { .. } => {
                self.end(runner);
                return true;
            }
            WindowEvent::PointerButton { state, .. } => {
                // It is let go of inside, or the button is down again, so that
                // the end of what went out was never heard.
                self.wanted = None;
                if state.is_pressed() {
                    self.end(runner);
                }
            }
            WindowEvent::PointerMoved { position, .. } => {
                let Some(state) = runner.windows.get_mut(&window) else {
                    return false;
                };
                let size = state.window.surface_size();
                let inside = Rect::from_size(Size::new(size.width, size.height));
                if inside.contains(point(*position)) {
                    return false;
                }
                let Some((_, drag)) = self.wanted.take_if(|(from, _)| *from == window) else {
                    return false;
                };
                let waker = runner.waker.clone();
                if let Some(ours) = Outgoing::start(event_loop, &*state.window, drag, waker) {
                    self.ours = Some((window, ours));
                    state.surface.push_event(InputEvent::PointerLeft);
                    state.next_frame = Some(Instant::now());
                    return true;
                }
            }
            _ => {}
        }
        false
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn end(&mut self, runner: &mut Runner) {
        let from = self.ours.take().map(|(from, _)| from);
        if let Some(state) = from.and_then(|id| runner.windows.get_mut(&id)) {
            state.app.drag_ended();
            state.next_frame = Some(Instant::now());
        }
    }

    /// Asks the application what dropping it here would do, and passes it on.
    fn ask(&mut self, runner: &mut Runner, event_loop: &dyn ActiveEventLoop) {
        let Some(over) = &mut self.over else { return };
        let (Some(files), Some(at)) = (&over.files, over.at) else {
            return;
        };
        let blocked = files.is_empty() || runner.blocker(over.window).is_some();
        let state = runner.windows.get_mut(&over.window).filter(|_| !blocked);
        let settled = over.settled;
        over.wish = state.and_then(|s| s.app.files_over(&FilesOver { files, at, settled }));
        let _ = event_loop.set_valid_dnd_actions(over.id, over.actions());
    }

    /// Hands over what was dropped, once it is known what that is.
    fn take(&mut self, runner: &mut Runner) {
        let ready = |over: &mut Over| over.dropped && over.files.is_some();
        let Some(over) = self.over.take_if(ready) else {
            return;
        };
        let Some(state) = runner.windows.get_mut(&over.window) else {
            return;
        };
        match (over.wish, over.files, over.at) {
            (Some(wish), Some(files), Some(at)) => {
                let action = over.settled.unwrap_or(wish);
                state.app.files_dropped(files, at, action);
            }
            _ => state.app.files_left(),
        }
    }

    fn leave(&mut self, runner: &mut Runner) {
        let Some(over) = self.over.take() else { return };
        if let Some(state) = runner.windows.get_mut(&over.window) {
            state.app.files_left();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_not_wished_for_is_settled() {
        use DropAction::{Copy, Move};
        let (copy, moved) = (Some(DndAction::Copy), Some(DndAction::Move));
        assert_eq!(other_than(Some(Move), moved), None);
        assert_eq!(other_than(Some(Move), copy), Some(Copy));
        assert_eq!(other_than(Some(Copy), moved), Some(Move));
        assert_eq!(other_than(None, copy), Some(Copy));
        assert_eq!(other_than(Some(Copy), None), None);
        assert_eq!(other_than(Some(Copy), Some(DndAction::Link)), None);
    }
}
