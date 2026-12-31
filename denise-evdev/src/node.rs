//! One `/dev/input/event*` node: what it can report, and its events.
//!
//! The kernel's interface is a `read` that returns fixed-size records and a
//! handful of ioctls that fill a buffer, so this asks it directly. Only what
//! [`device`](crate::device) needs is here: no force feedback, no LEDs, no
//! `uinput`.
//!
//! Everything but [`Node`] itself is platform-independent, so that the part
//! with decisions in it, which is what to do when the kernel has dropped
//! events, is tested without a device.

use std::time::Duration;

use crate::codes::{ev, syn};
use crate::translate::RawEvent;

/// A kernel bitmap, `N` bytes long: bit `n` is the thing with code `n`.
///
/// The kernel fills an array of `unsigned long`, which on a little-endian
/// machine is the same as an array of bytes. Every target is little-endian.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bits<const N: usize>([u8; N]);

impl<const N: usize> Bits<N> {
    const NONE: Self = Self([0; N]);

    pub(crate) fn has(&self, code: u16) -> bool {
        self.0
            .get(usize::from(code / 8))
            .is_some_and(|byte| byte & (1 << (code % 8)) != 0)
    }

    fn set(&mut self, code: u16, on: bool) {
        if let Some(byte) = self.0.get_mut(usize::from(code / 8)) {
            let bit = 1 << (code % 8);
            if on { *byte |= bit } else { *byte &= !bit }
        }
    }

    /// The codes set, lowest first.
    pub(crate) fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        (0..(N * 8) as u16).filter(|&code| self.has(code))
    }
}

/// `KEY_CNT`, in bytes.
pub(crate) type Keys = Bits<96>;
/// `ABS_CNT`, in bytes.
pub(crate) type Axes = Bits<8>;

/// `ABS_MT_SLOT`, where the multitouch axes start. The kernel keeps those per
/// slot, and has no one value to give for them.
const MT_FIRST: u16 = 0x2f;

/// What the kernel says is the case now, asked for after it dropped events.
pub(crate) trait Now {
    /// The keys held down, or `None` if the device would not say.
    fn held(&self) -> Option<Keys>;
    /// Where an absolute axis is.
    fn axis(&self, code: u16) -> Option<i32>;
}

/// Follows a device's events so that a gap in them can be made good.
///
/// When a reader falls behind, the kernel throws its queue away and says so
/// with `SYN_DROPPED`. A key let go in the gap is then never reported: it
/// would stay down for good. So after one, the device is asked how things
/// stand, and what differs from what was last heard is reported as events.
#[derive(Debug)]
pub(crate) struct Follow {
    held: Keys,
    axes: [i32; 64],
    /// Between a `SYN_DROPPED` and the `SYN_REPORT` that ends it, where
    /// events belong to a frame whose beginning is gone.
    dropped: bool,
}

impl Follow {
    pub(crate) const fn new() -> Self {
        Self {
            held: Keys::NONE,
            axes: [0; 64],
            dropped: false,
        }
    }

    /// Passes one read's events on to `out`, making good any gap.
    pub(crate) fn batch(
        &mut self,
        events: impl Iterator<Item = (RawEvent, Duration)>,
        supported: &Axes,
        now: &impl Now,
        out: &mut Vec<(RawEvent, Duration)>,
    ) {
        // Keys read in the same batch as a gap are older than the answer the
        // device gave about it, and would undo it.
        let mut asked = false;
        for (event, at) in events {
            let is = |code| event.kind == ev::SYN && event.code == code;
            if is(syn::DROPPED) {
                self.dropped = true;
                // The translator has half a frame to forget.
                out.push((event, at));
            } else if self.dropped {
                if is(syn::REPORT) {
                    self.dropped = false;
                    asked = true;
                    self.catch_up(supported, now, at, out);
                    out.push((event, at));
                }
            } else if !(asked && event.kind == ev::KEY) {
                self.note(event);
                out.push((event, at));
            }
        }
    }

    fn note(&mut self, event: RawEvent) {
        match event.kind {
            ev::KEY => self.held.set(event.code, event.value != 0),
            ev::ABS => {
                if let Some(axis) = self.axes.get_mut(usize::from(event.code)) {
                    *axis = event.value;
                }
            }
            _ => {}
        }
    }

    /// Reports what changed in a gap.
    fn catch_up(
        &mut self,
        supported: &Axes,
        now: &impl Now,
        at: Duration,
        out: &mut Vec<(RawEvent, Duration)>,
    ) {
        let mut events = Vec::new();
        if let Some(held) = now.held() {
            for code in 0..(96 * 8) {
                if held.has(code) != self.held.has(code) {
                    events.push(RawEvent::new(ev::KEY, code, i32::from(held.has(code))));
                }
            }
        }
        for code in supported.iter().filter(|&code| code < MT_FIRST) {
            if let Some(value) = now.axis(code)
                && value != self.axes[usize::from(code)]
            {
                events.push(RawEvent::new(ev::ABS, code, value));
            }
        }
        for event in events {
            self.note(event);
            out.push((event, at));
        }
    }
}

/// `sizeof(struct input_event)`: two `unsigned long`s of time, whatever the C
/// library's `time_t` is, then a type, a code and a value.
const RECORD: usize = 2 * size_of::<usize>() + 8;

/// Reads the records out of what `read` returned.
fn records(bytes: &[u8]) -> impl Iterator<Item = (RawEvent, Duration)> + '_ {
    const WORD: usize = size_of::<usize>();
    bytes.as_chunks::<RECORD>().0.iter().map(|r| {
        let word = |i: usize| usize::from_ne_bytes(r[i..i + WORD].try_into().unwrap());
        let half = |i: usize| u16::from_ne_bytes([r[i], r[i + 1]]);
        let rest = 2 * WORD;
        let value = i32::from_ne_bytes(r[rest + 4..rest + 8].try_into().unwrap());
        (
            RawEvent::new(half(rest), half(rest + 2), value),
            Duration::from_secs(word(0) as u64) + Duration::from_micros(word(WORD) as u64),
        )
    })
}

#[cfg(target_os = "linux")]
pub(crate) use linux::Node;

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::c_void;
    use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
    use std::path::Path;
    use std::time::Duration;

    use rustix::fs::{Mode, OFlags};
    use rustix::io::{self, Errno};
    use rustix::ioctl::{self, Direction, Ioctl, IoctlOutput, Opcode, opcode};

    use super::{Axes, Bits, Follow, Keys, Now, RECORD, records};
    use crate::codes::ev;
    use crate::translate::{AbsAxis, RawEvent};

    /// `EVIOCGNAME`.
    const NAME: u8 = 0x06;
    /// `EVIOCGPROP`.
    const PROPERTIES: u8 = 0x09;
    /// `EVIOCGKEY`: the keys held down now.
    const HELD: u8 = 0x18;
    /// `EVIOCGBIT`, to which the event type is added.
    const SUPPORTED: u8 = 0x20;
    /// `EVIOCGABS`, to which the axis is added.
    const AXIS: u8 = 0x40;
    /// `INPUT_PROP_DIRECT`: where it is touched is where it points.
    const DIRECT: u16 = 0x01;

    /// How many events one read takes at most.
    const BATCH: usize = 64;

    /// One of evdev's reading ioctls, all of which fill a buffer whose length
    /// is part of the request.
    struct Fill<'a> {
        number: u8,
        buf: &'a mut [u8],
    }

    // SAFETY: the opcode carries the length of the very buffer `as_ptr` points
    // at, and is a reading one, so the kernel writes into that buffer and no
    // further. The buffer is initialised before the call and any bytes are
    // valid in it after, so nothing is assumed about how much was written.
    unsafe impl Ioctl for Fill<'_> {
        type Output = ();

        const IS_MUTATING: bool = true;

        fn opcode(&self) -> Opcode {
            opcode::from_components(Direction::Read, b'E', self.number, self.buf.len())
        }

        fn as_ptr(&mut self) -> *mut c_void {
            self.buf.as_mut_ptr().cast()
        }

        unsafe fn output_from_ptr(_: IoctlOutput, _: *mut c_void) -> io::Result<()> {
            Ok(())
        }
    }

    fn fill<const N: usize>(fd: BorrowedFd<'_>, number: u8) -> io::Result<[u8; N]> {
        let mut buf = [0; N];
        // SAFETY: see `Fill`. On a descriptor that is not evdev's the request
        // is one its driver does not know, and is refused.
        unsafe {
            ioctl::ioctl(
                fd,
                Fill {
                    number,
                    buf: &mut buf,
                },
            )
        }?;
        Ok(buf)
    }

    /// `EVIOCGABS`: value, minimum, maximum, fuzz, flat and resolution.
    fn axis(fd: BorrowedFd<'_>, code: u16) -> io::Result<[i32; 3]> {
        let number = u8::try_from(code)
            .ok()
            .and_then(|code| AXIS.checked_add(code));
        let info: [u8; 24] = fill(fd, number.ok_or(Errno::INVAL)?)?;
        let int = |i: usize| i32::from_ne_bytes([info[i], info[i + 1], info[i + 2], info[i + 3]]);
        Ok([int(0), int(4), int(8)])
    }

    /// The device itself, as [`Follow`] asks it how things stand.
    impl Now for BorrowedFd<'_> {
        fn held(&self) -> Option<Keys> {
            fill(*self, HELD).ok().map(Bits)
        }

        fn axis(&self, code: u16) -> Option<i32> {
            axis(*self, code).ok().map(|[value, ..]| value)
        }
    }

    /// An open device node.
    #[derive(Debug)]
    pub(crate) struct Node {
        fd: OwnedFd,
        pub(crate) name: String,
        pub(crate) keys: Keys,
        pub(crate) axes: Axes,
        /// A screen, rather than a pad beside one.
        pub(crate) direct: bool,
        follow: Follow,
    }

    impl Node {
        /// Opens a node for reading, never to wait in a read: the loop decides
        /// when to sleep, and does that on the descriptors.
        pub(crate) fn open(path: &Path) -> io::Result<Self> {
            let fd = rustix::fs::open(
                path,
                OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )?;
            let at = fd.as_fd();
            let keys = Bits(fill(at, SUPPORTED + ev::KEY as u8)?);
            let axes = Bits(fill(at, SUPPORTED + ev::ABS as u8)?);
            let direct = Bits::<4>(fill(at, PROPERTIES)?).has(DIRECT);
            // A device need not have a name, and then the kernel says ENOENT.
            let name: [u8; 256] = fill(at, NAME).unwrap_or([0; 256]);
            let name = name.split(|&b| b == 0).next().unwrap_or_default();
            let name = match String::from_utf8_lossy(name) {
                name if name.is_empty() => "<unnamed>".to_owned(),
                name => name.into_owned(),
            };
            Ok(Self {
                fd,
                name,
                keys,
                axes,
                direct,
                follow: Follow::new(),
            })
        }

        /// What an absolute axis' readings are out of.
        pub(crate) fn range(&self, code: u16) -> Option<AbsAxis> {
            let [_, min, max] = axis(self.fd.as_fd(), code).ok()?;
            Some(AbsAxis::new(min, max))
        }

        /// Reads what is waiting into `out`, each with when the kernel took it.
        /// Nothing waiting is `Err(WOULDBLOCK)`.
        pub(crate) fn read(&mut self, out: &mut Vec<(RawEvent, Duration)>) -> io::Result<()> {
            let mut buf = [0u8; BATCH * RECORD];
            let n = io::read(&self.fd, &mut buf)?;
            self.follow
                .batch(records(&buf[..n]), &self.axes, &self.fd.as_fd(), out);
            Ok(())
        }
    }

    impl AsFd for Node {
        fn as_fd(&self) -> BorrowedFd<'_> {
            self.fd.as_fd()
        }
    }

    impl AsRawFd for Node {
        fn as_raw_fd(&self) -> RawFd {
            self.fd.as_raw_fd()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codes::abs;

    /// A device that says these keys are down and every axis is at `axis`.
    struct Is {
        held: Vec<u16>,
        axis: i32,
    }

    impl Now for Is {
        fn held(&self) -> Option<Keys> {
            let mut keys = Keys::NONE;
            for &key in &self.held {
                keys.set(key, true);
            }
            Some(keys)
        }

        fn axis(&self, _: u16) -> Option<i32> {
            Some(self.axis)
        }
    }

    const REPORT: RawEvent = RawEvent::new(ev::SYN, syn::REPORT, 0);
    const DROPPED: RawEvent = RawEvent::new(ev::SYN, syn::DROPPED, 0);

    const fn key(code: u16, value: i32) -> RawEvent {
        RawEvent::new(ev::KEY, code, value)
    }

    fn run(follow: &mut Follow, axes: &[u16], now: &Is, events: &[RawEvent]) -> Vec<RawEvent> {
        let mut supported = Axes::NONE;
        for &axis in axes {
            supported.set(axis, true);
        }
        let mut out = Vec::new();
        let events = events.iter().map(|&event| (event, Duration::ZERO));
        follow.batch(events, &supported, now, &mut out);
        out.into_iter().map(|(event, _)| event).collect()
    }

    #[test]
    fn events_with_no_gap_pass_as_they_are() {
        let now = Is {
            held: vec![],
            axis: 0,
        };
        let events = [key(30, 1), REPORT, key(30, 0), REPORT];
        assert_eq!(run(&mut Follow::new(), &[], &now, &events), events);
    }

    #[test]
    fn a_key_let_go_in_a_gap_is_let_go() {
        let mut follow = Follow::new();
        let down = Is {
            held: vec![42],
            axis: 0,
        };
        run(&mut follow, &[], &down, &[key(42, 1), REPORT]);

        let up = Is {
            held: vec![],
            axis: 0,
        };
        // Events between the two belong to a frame whose beginning is lost.
        let out = run(&mut follow, &[], &up, &[DROPPED, key(30, 1), REPORT]);
        assert_eq!(out, [DROPPED, key(42, 0), REPORT]);
    }

    #[test]
    fn a_gap_that_ends_in_the_next_read_is_still_a_gap() {
        let mut follow = Follow::new();
        let now = Is {
            held: vec![30],
            axis: 0,
        };
        assert_eq!(
            run(&mut follow, &[], &now, &[DROPPED, key(31, 1)]),
            [DROPPED]
        );
        let out = run(&mut follow, &[], &now, &[key(32, 1), REPORT]);
        assert_eq!(out, [key(30, 1), REPORT]);
    }

    #[test]
    fn keys_read_with_a_gap_do_not_undo_the_answer() {
        // Pressed after the gap and already up again when the device was asked.
        let now = Is {
            held: vec![],
            axis: 0,
        };
        let events = [DROPPED, REPORT, key(30, 1), REPORT];
        let out = run(&mut Follow::new(), &[], &now, &events);
        assert_eq!(out, [DROPPED, REPORT, REPORT]);
    }

    #[test]
    fn an_axis_moved_in_a_gap_is_put_right_and_a_slot_is_left_alone() {
        let now = Is {
            held: vec![],
            axis: 7,
        };
        let axes = [abs::X, abs::MT_POSITION_X];
        let out = run(&mut Follow::new(), &axes, &now, &[DROPPED, REPORT]);
        assert_eq!(out, [DROPPED, RawEvent::new(ev::ABS, abs::X, 7), REPORT]);
    }

    #[test]
    fn records_are_read_as_the_kernel_lays_them_out() {
        let mut bytes = Vec::new();
        bytes.extend(3usize.to_ne_bytes());
        bytes.extend(250_000usize.to_ne_bytes());
        bytes.extend(ev::KEY.to_ne_bytes());
        bytes.extend(30u16.to_ne_bytes());
        bytes.extend((-1i32).to_ne_bytes());
        assert_eq!(bytes.len(), RECORD);
        // A read never ends inside a record; one that did is not guessed at.
        bytes.push(0);
        let read: Vec<_> = records(&bytes).collect();
        assert_eq!(read, [(key(30, -1), Duration::from_millis(3250))]);
    }

    #[test]
    fn a_code_past_the_end_of_a_bitmap_is_not_in_it() {
        let mut keys = Keys::NONE;
        keys.set(u16::MAX, true);
        assert!(!keys.has(u16::MAX));
        assert_eq!(keys.iter().count(), 0);
    }
}
