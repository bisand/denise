//! Files dragged to and from other programs, on Wayland.
//!
//! winit has no word for it there, in either direction, so this speaks to the
//! compositor itself: over winit's own connection, because a drag is refused
//! from any other, and with an event queue of its own, which a thread waits at.
//! The thread only passes on what it hears; everything is decided on the
//! loop's thread, in [`Runner::hear_files`].
//!
//! Hyprland (0.54) is the odd one out and is handled where it differs: it
//! announces an action before anybody has been asked for one and then never
//! again, drops what was refused, and says that a drag comes in at the middle
//! of the window wherever it does.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read as _, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use denise::Point;
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_client::protocol::wl_data_source::{self, WlDataSource};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::{
    wl_buffer::WlBuffer, wl_compositor::WlCompositor, wl_shm_pool::WlShmPool, wl_surface::WlSurface,
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child,
};
use winit::event_loop::ActiveEventLoop;
use winit::raw_window_handle::{
    HasDisplayHandle as _, HasWindowHandle as _, RawDisplayHandle, RawWindowHandle,
};
use winit::window::{Window, WindowId};

use super::Runner;
use crate::{Drag, DropAction, FilesOver, Picture, Waker};

/// What every program that drags files calls a list of them.
const LIST: &str = "text/uri-list";

/// Far more than all the files anyone drags.
const MOST: u64 = 64 << 20;

/// `BTN_LEFT`, from Linux's `input-event-codes.h`.
const LEFT: u32 = 0x110;

pub(super) struct Files {
    conn: Connection,
    queue: QueueHandle<Ears>,
    manager: WlDataDeviceManager,
    compositor: WlCompositor,
    shm: WlShm,
    said: Receiver<Said>,
    /// For the threads that read what is dragged here.
    tell: Tell,
    /// What a drag out has to be started with: the last press, and where.
    press: Option<(u32, WlDataDevice, usize)>,
    over: Option<Over>,
    /// How many have come over a window, so that a list that was read too
    /// late is known.
    seen: u64,
    ours: Option<Ours>,
}

/// What is held over one of the windows.
struct Over {
    offer: WlDataOffer,
    serial: u32,
    /// `None` over what is not one of the windows, such as its title bar.
    window: Option<WindowId>,
    offered: Offered,
    /// `None` until they have been read, and empty if there is nothing here
    /// for an application: no files, or some that are on another computer.
    files: Option<Vec<PathBuf>>,
    /// `None` until it has moved here, as Hyprland's first word is not true.
    at: Option<Point>,
    /// What the application wants and there is to have, as last told.
    wish: Option<DropAction>,
    /// What the compositor made of that.
    settled: Option<DropAction>,
    dropped: bool,
}

/// What is dragged from one of the windows.
struct Ours {
    window: WindowId,
    source: WlDataSource,
    picture: Option<(WlSurface, WlBuffer)>,
}

/// What a program that drags something says of it before it is anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Offered {
    files: bool,
    copy: bool,
    moves: bool,
    /// Whether an action was settled before one was asked for, which is how
    /// Hyprland is known.
    early: bool,
}

impl Offered {
    /// What there is to have instead of `wish`, if not that.
    fn instead_of(self, wish: DropAction) -> Option<DropAction> {
        // One that says nothing of it is older than the question, and copies.
        let copy = self.copy || !self.moves;
        match wish {
            DropAction::Move if self.moves => Some(DropAction::Move),
            _ if copy => Some(DropAction::Copy),
            _ => Some(DropAction::Move),
        }
    }

    /// The only thing there is to have, if there is no choice.
    fn only(self) -> Option<DropAction> {
        let copy = self.instead_of(DropAction::Copy);
        copy.filter(|_| copy == self.instead_of(DropAction::Move))
    }
}

enum Said {
    Pressed(u32, WlDataDevice, usize),
    Enter(u32, usize, WlDataOffer, Offered),
    Motion(f64, f64),
    Leave,
    Drop,
    Settled(Option<DropAction>),
    Read(u64, Vec<PathBuf>),
    /// Ours is over, whatever came of it.
    Ended,
}

#[derive(Clone)]
struct Tell(Sender<Said>, Waker);

impl Tell {
    fn tell(&self, said: Said) {
        // Nobody listens once the run is over.
        let _ = self.0.send(said);
        self.1.wake();
    }
}

impl Files {
    /// `None` where there is no Wayland, or one from before 2016.
    pub(super) fn new(event_loop: &dyn ActiveEventLoop, waker: Waker) -> Option<Self> {
        let display = event_loop.owned_display_handle();
        let RawDisplayHandle::Wayland(raw) = display.display_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: the display is live for as long as one of winit's handles to
        // it is, and this one is never given back: see `forget` below.
        let backend = unsafe { Backend::from_foreign_display(raw.display.as_ptr().cast()) };
        // shortcut: the connection stays open until the process ends, since the
        // thread below waits at it until then. To be seen to if a run is ever
        // something a process has more than one of, which winit rules out.
        std::mem::forget(display);

        let conn = Connection::from_backend(backend);
        let (globals, mut events) = registry_queue_init::<Ears>(&conn).ok()?;
        let queue = events.handle();
        let manager: WlDataDeviceManager = globals.bind(&queue, 3..=3, ()).ok()?;
        let compositor = globals.bind(&queue, 3..=4, ()).ok()?;
        let shm = globals.bind(&queue, 1..=1, ()).ok()?;
        // shortcut: a seat that is added later drags no files, until somebody
        // with two of them asks.
        let seats = globals.contents().with_list(|list| {
            let seats = list.iter().filter(|g| g.interface == "wl_seat");
            seats.map(|g| (g.name, g.version)).collect::<Vec<_>>()
        });
        let (tell, said) = channel();
        let tell = Tell(tell, waker);
        let mut ears = Ears {
            tell: tell.clone(),
            devices: HashMap::new(),
            pointers: HashMap::new(),
            under: 0,
        };
        for (name, version) in seats {
            let seat: WlSeat = globals.registry().bind(name, version.min(5), &queue, ());
            let device = manager.get_data_device(&seat, &queue, ());
            ears.devices.insert(seat.id(), device);
        }
        std::thread::Builder::new()
            .name("denise-files".into())
            // An error is the connection's end, which winit notices as well.
            .spawn(move || while events.blocking_dispatch(&mut ears).is_ok() {})
            .ok()?;
        Some(Self {
            conn,
            queue,
            manager,
            compositor,
            shm,
            said,
            tell,
            press: None,
            over: None,
            seen: 0,
            ours: None,
        })
    }

    fn start(&mut self, id: WindowId, window: &dyn Window, drag: Drag) -> Option<()> {
        let surface = surface_of(window)?;
        let (serial, device, _) = self.press.take().filter(|p| p.2 == surface as usize)?;
        // SAFETY: winit's window has this surface until it is dropped, and the
        // caller has the window.
        let origin = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.cast()) };
        let origin = WlSurface::from_id(&self.conn, origin.ok()?).ok()?;

        let list: Arc<[u8]> = list(&drag.files).into_bytes().into();
        let source = self.manager.create_data_source(&self.queue, list);
        source.offer(LIST.into());
        source.set_actions(DndAction::Copy | DndAction::Move);
        let scale = window.scale_factor();
        let picture = drag.picture.and_then(|p| self.picture(&p, scale));
        let icon = picture.as_ref().map(|(surface, _)| surface);
        device.start_drag(Some(&source), &origin, icon, serial);
        self.ours = Some(Ours {
            window: id,
            source,
            picture,
        });
        self.show_picture(true);
        Some(())
    }

    fn picture(&self, picture: &Picture, scale: f64) -> Option<(WlSurface, WlBuffer)> {
        // shortcut: between two whole scales it is shown somewhat too small or
        // large, until that is worth `wp_viewporter`.
        let scale = (scale.round() as i32).max(1);
        let stride = picture.size.width as usize;
        // A buffer has to be a whole number of the surface's own pixels.
        let whole = |size: u32| size as i32 / scale * scale;
        let (width, height) = (whole(picture.size.width), whole(picture.size.height));
        if width == 0 || height == 0 || picture.pixels.len() < stride * height as usize {
            return None;
        }
        let rows = picture.pixels.chunks_exact(stride).take(height as usize);
        let pixels = rows.flat_map(|row| &row[..width as usize]);
        let bytes: Vec<u8> = pixels.flat_map(|pixel| pixel.to_le_bytes()).collect();
        let file = nameless(&bytes).ok()?;
        let (size, queue) = (bytes.len() as i32, &self.queue);
        let pool = self.shm.create_pool(file.as_fd(), size, queue, ());
        let argb = wl_shm::Format::Argb8888;
        let buffer = pool.create_buffer(0, width, height, width * 4, argb, queue, ());
        pool.destroy();
        let surface = self.compositor.create_surface(queue, ());
        surface.set_buffer_scale(scale);
        Some((surface, buffer))
    }

    /// Only outside the window it came from, which has better to show there.
    fn show_picture(&self, shown: bool) {
        if let Some((surface, buffer)) = self.ours.as_ref().and_then(|o| o.picture.as_ref()) {
            surface.attach(shown.then_some(buffer), 0, 0);
            surface.damage(0, 0, i32::MAX, i32::MAX);
            surface.commit();
        }
        self.flush();
    }

    /// Ends ours, and says which window it was from.
    fn end(&mut self) -> Option<WindowId> {
        let ours = self.ours.take()?;
        // The picture first: that is what Hyprland ends a drag at that is still
        // going on, while all the others do at the source.
        if let Some((surface, buffer)) = ours.picture {
            surface.destroy();
            buffer.destroy();
        }
        ours.source.destroy();
        self.flush();
        Some(ours.window)
    }

    fn flush(&self) {
        // An error is the connection's end, which winit notices as well.
        let _ = self.conn.flush();
    }

    fn on(&mut self, said: Said, runner: &mut Runner) {
        match said {
            Said::Pressed(serial, device, surface) => {
                self.press = Some((serial, device, surface));
                // Nobody can press while they drag, so that was never begun.
                self.end();
            }
            Said::Ended => {
                if let Some(state) = self.end().and_then(|id| runner.windows.get_mut(&id)) {
                    state.app.drag_ended();
                }
            }
            Said::Enter(serial, surface, offer, offered) => {
                self.leave(runner);
                let windows = runner.windows.iter();
                let mut ids = windows.map(|(id, state)| (*id, surface_of(&*state.window)));
                let window = ids.find(|(_, s)| s.is_some_and(|s| s as usize == surface));
                let window = window.map(|(id, _)| id);
                if self.ours.as_ref().is_some_and(|o| Some(o.window) == window) {
                    self.show_picture(false);
                }
                self.seen += 1;
                let here = offered.files && window.is_some();
                let read = here && self.read(&offer);
                self.over = Some(Over {
                    offer,
                    serial,
                    window,
                    offered,
                    files: (!read).then(Vec::new),
                    at: None,
                    wish: None,
                    settled: None,
                    dropped: false,
                });
            }
            Said::Motion(x, y) => {
                let Some(over) = &mut self.over else { return };
                let window = over.window.and_then(|id| runner.windows.get(&id));
                let Some(window) = window else { return };
                let scale = window.window.scale_factor();
                over.at = Some(Point::new((x * scale) as i32, (y * scale) as i32));
                self.ask(runner);
            }
            Said::Settled(action) => {
                if let Some(over) = &mut self.over {
                    over.settled = action;
                    self.ask(runner);
                }
            }
            Said::Read(which, files) => {
                let Some(over) = self.over.as_mut().filter(|_| which == self.seen) else {
                    return;
                };
                over.files = Some(files);
                self.ask(runner);
                self.take(runner);
            }
            Said::Drop => {
                if let Some(over) = &mut self.over {
                    over.dropped = true;
                    // A key may have been pressed since it last moved.
                    self.ask(runner);
                    self.take(runner);
                }
            }
            // Some say it after the drop as well, which is no going back.
            Said::Leave if self.over.as_ref().is_some_and(|o| o.dropped) => {}
            Said::Leave => self.leave(runner),
        }
    }

    /// Reads what is held, on a thread: the program it is from is asked for it.
    fn read(&self, offer: &WlDataOffer) -> bool {
        let Ok((from, to)) = std::io::pipe() else {
            return false;
        };
        offer.receive(LIST.into(), to.as_fd());
        self.flush();
        // Or the end of it would never come.
        drop(to);
        let (tell, which) = (self.tell.clone(), self.seen);
        let reading = move || {
            let mut said = Vec::new();
            let read = from.take(MOST).read_to_end(&mut said);
            let whole = read.is_ok() && (said.len() as u64) < MOST;
            let files = whole.then(|| paths(&said)).flatten();
            tell.tell(Said::Read(which, files.unwrap_or_default()));
        };
        std::thread::Builder::new().spawn(reading).is_ok()
    }

    /// Asks the application what dropping it here would do, and passes it on.
    fn ask(&mut self, runner: &mut Runner) {
        let Some(over) = &mut self.over else { return };
        let (Some(id), Some(files), Some(at)) = (over.window, &over.files, over.at) else {
            return;
        };
        let blocked = files.is_empty() || runner.blocker(id).is_some();
        let state = runner.windows.get_mut(&id).filter(|_| !blocked);
        let settled = over.settled.or(over.offered.only());
        let wish = state.and_then(|s| s.app.files_over(&FilesOver { files, at, settled }));
        let wish = wish.and_then(|wish| over.offered.instead_of(wish));
        if wish == over.wish {
            return;
        }
        over.wish = wish;
        over.offer.accept(over.serial, wish.map(|_| LIST.into()));
        let (any, rather) = match wish {
            Some(DropAction::Copy) => (DndAction::Copy | DndAction::Move, DndAction::Copy),
            Some(DropAction::Move) => (DndAction::Copy | DndAction::Move, DndAction::Move),
            None => (DndAction::None, DndAction::None),
        };
        over.offer.set_actions(any, rather);
        self.flush();
    }

    /// Hands over what was dropped, once it is known what that is.
    fn take(&mut self, runner: &mut Runner) {
        let ready = |over: &Over| over.dropped && over.files.is_some();
        if !self.over.as_ref().is_some_and(ready) {
            return;
        }
        let Some(over) = self.over.take() else { return };
        let state = over.window.and_then(|id| runner.windows.get_mut(&id));
        if let Some(state) = state {
            match (over.wish, over.files, over.at) {
                (Some(wish), Some(files), Some(at)) => {
                    let action = over.settled.unwrap_or(wish);
                    state.app.files_dropped(files, at, action);
                }
                _ => state.app.files_left(),
            }
        }
        // To finish what was not accepted is an error that ends the connection,
        // except on Hyprland, which drops that as well and waits to be told.
        if over.offered.early || over.wish.is_some() && over.settled.is_some() {
            over.offer.finish();
        }
        over.offer.destroy();
        self.flush();
    }

    fn leave(&mut self, runner: &mut Runner) {
        let Some(over) = self.over.take() else { return };
        over.offer.destroy();
        let state = over.window.and_then(|id| runner.windows.get_mut(&id));
        if let Some(state) = state {
            state.app.files_left();
        }
        self.show_picture(true);
    }
}

impl Runner {
    /// Does what has been said since the last time.
    pub(super) fn hear_files(&mut self) {
        let Some(mut files) = self.files.take() else {
            return;
        };
        while let Ok(said) = files.said.try_recv() {
            files.on(said, self);
        }
        self.files = Some(files);
    }

    /// Starts the drag a window's application wants, and ends the one it does
    /// not any more.
    pub(super) fn drag_files(&mut self, id: WindowId) {
        let Some(state) = self.windows.get_mut(&id).filter(|_| self.files.is_some()) else {
            return;
        };
        let wanted = state.app.take_drag();
        let kept = state.app.still_dragging();
        // The press it began with may not have been heard of yet.
        self.hear_files();
        let Some(mut files) = self.files.take() else {
            return;
        };
        if !kept && files.ours.as_ref().is_some_and(|o| o.window == id) {
            files.end();
        }
        if let Some(drag) = wanted
            && let Some(state) = self.windows.get(&id)
        {
            files.start(id, &*state.window, drag);
        }
        // What is under the pointer may have moved, and not the pointer.
        if files.over.as_ref().is_some_and(|o| o.window == Some(id)) {
            files.ask(self);
        }
        self.files = Some(files);
    }
}

/// The window's `wl_surface`.
pub(super) fn surface_of(window: &dyn Window) -> Option<*mut std::ffi::c_void> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Wayland(handle) => Some(handle.surface.as_ptr()),
        _ => None,
    }
}

/// A file with `bytes` in it that only whoever is given it can get at.
pub(super) fn nameless(bytes: &[u8]) -> std::io::Result<File> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").ok_or(std::io::ErrorKind::NotFound)?;
    let path = Path::new(&dir).join(format!("denise-{}", std::process::id()));
    let mut options = File::options();
    let options = options.read(true).write(true).create_new(true).mode(0o600);
    let mut file = options.open(&path)?;
    std::fs::remove_file(&path)?;
    file.write_all(bytes)?;
    Ok(file)
}

fn list(files: &[PathBuf]) -> String {
    let mut list = String::new();
    for file in files {
        list += "file://";
        for &byte in file.as_os_str().as_bytes() {
            match byte {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'.' | b'_' | b'~' => {
                    list.push(byte.into());
                }
                _ => list += &format!("%{byte:02X}"),
            }
        }
        list += "\r\n";
    }
    list
}

/// All of them or none: part of what was dragged is worse than nothing.
fn paths(list: &[u8]) -> Option<Vec<PathBuf>> {
    list.split(|&b| b == b'\n')
        .map(<[u8]>::trim_ascii)
        .filter(|line| !line.is_empty() && !line.starts_with(b"#"))
        .map(|uri| {
            let path = uri.strip_prefix(b"file://")?;
            let path = path.strip_prefix(b"localhost").unwrap_or(path);
            path.starts_with(b"/").then_some(())?;
            Some(OsString::from_vec(decoded(path)).into())
        })
        .collect()
}

fn decoded(path: &[u8]) -> Vec<u8> {
    let hex = |at: usize| (*path.get(at)? as char).to_digit(16).map(|d| d as u8);
    let (mut out, mut at) = (Vec::with_capacity(path.len()), 0);
    while at < path.len() {
        match (path[at], hex(at + 1), hex(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push(high << 4 | low);
                at += 3;
            }
            (byte, ..) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

/// What the thread hears, and passes on.
struct Ears {
    tell: Tell,
    /// By the seat they are of.
    devices: HashMap<ObjectId, WlDataDevice>,
    pointers: HashMap<ObjectId, WlPointer>,
    /// The surface the pointer is over.
    under: usize,
}

fn address(surface: &WlSurface) -> usize {
    surface.id().as_ptr() as usize
}

fn settled(action: WEnum<DndAction>) -> Option<DropAction> {
    match action {
        WEnum::Value(DndAction::Copy) => Some(DropAction::Copy),
        WEnum::Value(DndAction::Move) => Some(DropAction::Move),
        _ => None,
    }
}

impl Dispatch<WlDataDevice, ()> for Ears {
    fn event(
        ears: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_data_device::Event;
        match event {
            Event::Enter {
                serial,
                surface,
                id: Some(offer),
                ..
            } => {
                let offered = offer.data::<Mutex<Offered>>().and_then(|o| o.lock().ok());
                if let Some(offered) = offered.map(|o| *o) {
                    let said = Said::Enter(serial, address(&surface), offer, offered);
                    ears.tell.tell(said);
                }
            }
            Event::Motion { x, y, .. } => ears.tell.tell(Said::Motion(x, y)),
            Event::Leave => ears.tell.tell(Said::Leave),
            Event::Drop => ears.tell.tell(Said::Drop),
            // The clipboard, which is none of this.
            Event::Selection { id: Some(offer) } => offer.destroy(),
            _ => {}
        }
    }

    event_created_child!(Ears, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, Mutex::new(Offered {
            files: false,
            copy: false,
            moves: false,
            early: false,
        })),
    ]);
}

impl Dispatch<WlDataOffer, Mutex<Offered>> for Ears {
    fn event(
        ears: &mut Self,
        _: &WlDataOffer,
        event: wl_data_offer::Event,
        offered: &Mutex<Offered>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Ok(mut offered) = offered.lock() else {
            return;
        };
        match event {
            wl_data_offer::Event::Offer { mime_type } => offered.files |= mime_type == LIST,
            wl_data_offer::Event::SourceActions {
                source_actions: WEnum::Value(actions),
            } => {
                offered.copy = actions.contains(DndAction::Copy);
                offered.moves = actions.contains(DndAction::Move);
            }
            wl_data_offer::Event::Action { dnd_action } => {
                let action = settled(dnd_action);
                offered.early |= action.is_some();
                ears.tell.tell(Said::Settled(action));
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataSource, Arc<[u8]>> for Ears {
    fn event(
        ears: &mut Self,
        _: &WlDataSource,
        event: wl_data_source::Event,
        list: &Arc<[u8]>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { fd, .. } => {
                let list = list.clone();
                // Whoever asked may be slow to read, or never do. If there is no
                // thread to be had they get nothing, and the end of it.
                let giving = move || {
                    let _ = File::from(fd).write_all(&list);
                };
                let _ = std::thread::Builder::new().spawn(giving);
            }
            wl_data_source::Event::Cancelled | wl_data_source::Event::DndFinished => {
                ears.tell.tell(Said::Ended);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for Ears {
    fn event(
        ears: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        (): &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(has),
        } = event
        else {
            return;
        };
        if !has.contains(wl_seat::Capability::Pointer) {
            if let Some(pointer) = ears.pointers.remove(&seat.id())
                && pointer.version() >= 3
            {
                pointer.release();
            }
        } else if let Some(device) = ears.devices.get(&seat.id()) {
            let device = device.clone();
            let pointer = || seat.get_pointer(queue, device);
            ears.pointers.entry(seat.id()).or_insert_with(pointer);
        }
    }
}

impl Dispatch<WlPointer, WlDataDevice> for Ears {
    fn event(
        ears: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        device: &WlDataDevice,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter { surface, .. } => ears.under = address(&surface),
            wl_pointer::Event::Button {
                serial,
                button: LEFT,
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } => {
                // Nothing is to be done about it, so nobody is woken.
                let said = Said::Pressed(serial, device.clone(), ears.under);
                let _ = ears.tell.0.send(said);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Ears {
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

delegate_noop!(Ears: WlDataDeviceManager);
delegate_noop!(Ears: WlCompositor);
delegate_noop!(Ears: WlShmPool);
delegate_noop!(Ears: ignore WlShm);
delegate_noop!(Ears: ignore WlBuffer);
delegate_noop!(Ears: ignore WlSurface);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_back_as_they_were_and_other_computers_are_refused() {
        let odd = OsString::from_vec(b"/x/\xff".to_vec());
        let files = vec!["/a b/å%20#\n&.txt".into(), PathBuf::from(odd)];
        assert_eq!(paths(list(&files).as_bytes()), Some(files));
        let of = |list: &str| paths(list.as_bytes());
        let plain = Some(vec![PathBuf::from("/a%zz%4")]);
        assert_eq!(of("# one\r\nfile://localhost/a%zz%4\r\n"), plain);
        assert_eq!(of("file:///a\nhttps://there/b"), None);
        assert_eq!(of("file://there/b"), None);
    }

    #[test]
    fn what_is_not_to_be_had_is_not_asked_for() {
        use DropAction::{Copy, Move};
        let of = |copy, moves| Offered {
            files: true,
            copy,
            moves,
            early: false,
        };
        assert_eq!(of(true, true).instead_of(Move), Some(Move));
        assert_eq!(of(true, true).instead_of(Copy), Some(Copy));
        assert_eq!(of(true, false).instead_of(Move), Some(Copy));
        assert_eq!(of(false, false).instead_of(Move), Some(Copy));
        assert_eq!(of(false, true).instead_of(Copy), Some(Move));
        assert_eq!(of(true, true).only(), None);
        assert_eq!(of(true, false).only(), Some(Copy));
        assert_eq!(of(false, true).only(), Some(Move));
    }
}
