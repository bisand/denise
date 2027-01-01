//! Showing a popup's pixels on Wayland with their transparency, which
//! softbuffer leaves out: over winit's own connection, as `files` is.

use std::os::fd::AsFd as _;
use std::sync::Arc;

use denise::Size;
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy as _, QueueHandle, delegate_noop};
use winit::event_loop::{ActiveEventLoop, OwnedDisplayHandle};
use winit::raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle};
use winit::window::Window;

use super::super::files::{nameless, surface_of};
use crate::Error;

#[derive(Clone)]
pub(in crate::runner) struct Screen {
    conn: Connection,
    queue: QueueHandle<Deaf>,
    shm: WlShm,
    /// Keeps what `conn` speaks over open.
    _display: OwnedDisplayHandle,
}

/// Nothing that is said here is of interest.
struct Deaf;

impl Screen {
    /// `None` where there is no Wayland.
    pub(in crate::runner) fn new(event_loop: &dyn ActiveEventLoop) -> Option<Self> {
        let display = event_loop.owned_display_handle();
        let RawDisplayHandle::Wayland(raw) = display.display_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: the display is live for as long as one of winit's handles to
        // it is, and this one is kept beside the connection.
        let backend = unsafe { Backend::from_foreign_display(raw.display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let (globals, events) = registry_queue_init::<Deaf>(&conn).ok()?;
        let queue = events.handle();
        let shm = globals.bind(&queue, 1..=1, ()).ok()?;
        Some(Self {
            conn,
            queue,
            shm,
            _display: display,
        })
    }
}

pub(super) struct Canvas(Screen);

impl Canvas {
    pub(super) fn new(screen: &Screen, _: &Arc<dyn Window>) -> Result<Self, Error> {
        Ok(Self(screen.clone()))
    }

    pub(super) fn show(
        &mut self,
        window: &Arc<dyn Window>,
        pixels: &[u32],
        size: Size,
    ) -> Result<(), Error> {
        let Screen {
            conn, queue, shm, ..
        } = &self.0;
        let failed = |err: &dyn std::fmt::Display| Error::Present(err.to_string());
        let surface = surface_of(&**window).ok_or_else(|| failed(&"not a Wayland window"))?;
        // SAFETY: winit's window has this surface until it is dropped, and the
        // caller has the window.
        let surface = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.cast()) };
        let surface = surface.map_err(|err| failed(&err))?;
        let surface = WlSurface::from_id(conn, surface).map_err(|err| failed(&err))?;

        let bytes: Vec<u8> = pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
        let file = nameless(&bytes).map_err(|err| failed(&err))?;
        let (width, height) = (size.width as i32, size.height as i32);
        let pool = shm.create_pool(file.as_fd(), bytes.len() as i32, queue, ());
        let argb = wl_shm::Format::Argb8888;
        let buffer = pool.create_buffer(0, width, height, width * 4, argb, queue, ());
        pool.destroy();
        surface.attach(Some(&buffer), 0, 0);
        surface.damage(0, 0, i32::MAX, i32::MAX);
        surface.commit();
        // It stays shown: nothing else is ever put in its memory.
        buffer.destroy();
        // An error is the connection's end, which winit notices as well.
        let _ = conn.flush();
        Ok(())
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Deaf {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Deaf: WlShmPool);
delegate_noop!(Deaf: ignore WlShm);
delegate_noop!(Deaf: ignore WlBuffer);
