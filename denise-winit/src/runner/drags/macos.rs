//! What goes out on macOS.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{
    AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send,
};
use objc2_app_kit::{
    NSApplication, NSBitmapImageRep, NSDeviceRGBColorSpace, NSDragOperation, NSDraggingContext,
    NSDraggingItem, NSDraggingSession, NSDraggingSource, NSEventType, NSImage,
};
use objc2_foundation::{NSArray, NSObject, NSPoint, NSRect, NSSize, NSString, NSURL};
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use super::uri;
use crate::{Drag, Picture, Waker};

pub(super) struct Outgoing(Retained<Source>);

impl Outgoing {
    /// To be called while a move of the pointer is being heard of: that is what
    /// the system begins it with.
    pub(super) fn start(
        _: &dyn ActiveEventLoop,
        window: &dyn Window,
        drag: Drag,
        waker: Waker,
    ) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let view = crate::owner::ns_window(window)?.contentView()?;
        let event = NSApplication::sharedApplication(mtm).currentEvent()?;
        if event.r#type() != NSEventType::LeftMouseDragged {
            return None;
        }

        let scale = window.scale_factor();
        let at = view.convertPoint_fromView(event.locationInWindow(), None);
        let picture = drag.picture.and_then(|picture| image(&picture, scale));
        // There has to be some room for it, if there is nothing to see.
        let size = picture
            .as_ref()
            .map_or(NSSize::new(16.0, 16.0), |p| p.size());
        let down = if view.isFlipped() { 0.0 } else { size.height };
        let frame = NSRect::new(NSPoint::new(at.x, at.y - down), size);

        let mut items = Vec::with_capacity(drag.files.len());
        for file in &drag.files {
            let url = NSURL::URLWithString(&NSString::from_str(&uri::of(file)?))?;
            let writer = ProtocolObject::from_ref(&*url);
            let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), writer);
            // One picture is of them all.
            let picture = picture.as_ref().filter(|_| items.is_empty());
            // SAFETY: an image is one of the things it may be given.
            unsafe { item.setDraggingFrame_contents(frame, picture.map(|p| p.as_ref())) };
            items.push(item);
        }
        let source = Source::new(mtm, waker);
        view.beginDraggingSessionWithItems_event_source(
            &NSArray::from_retained_slice(&items),
            &event,
            ProtocolObject::from_ref(&*source),
        );
        Some(Self(source))
    }

    pub(super) fn is_over(&self) -> bool {
        self.0.ivars().over.get()
    }
}

/// As large on the screen as its pixels are.
fn image(picture: &Picture, scale: f64) -> Option<Retained<NSImage>> {
    let (width, height) = (picture.size.width as isize, picture.size.height as isize);
    if picture.pixels.is_empty() || picture.pixels.len() != picture.size.area() as usize {
        return None;
    }
    // SAFETY: it makes room for the pixels itself, and the numbers agree: four
    // colours of eight bits are 32, and as many bytes as that to each row.
    let bitmap = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            width,
            height,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            width * 4,
            32,
        )
    }?;
    // SAFETY: that is the room it just made, and nobody else has it yet.
    let room =
        unsafe { std::slice::from_raw_parts_mut(bitmap.bitmapData(), picture.pixels.len() * 4) };
    for (to, pixel) in room.as_chunks_mut().0.iter_mut().zip(&picture.pixels) {
        let [alpha, red, green, blue] = pixel.to_be_bytes();
        *to = [red, green, blue, alpha];
    }
    let size = NSSize::new(width as f64 / scale, height as f64 / scale);
    bitmap.setSize(size);
    let image = NSImage::initWithSize(NSImage::alloc(), size);
    image.addRepresentation(&bitmap);
    Some(image)
}

struct State {
    over: Cell<bool>,
    waker: Waker,
}

define_class!(
    // SAFETY: NSObject asks nothing of what is made of it, and nothing is done
    // when it goes.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DeniseDragSource"]
    #[ivars = State]
    struct Source;

    // SAFETY: there is nothing to it.
    unsafe impl NSObjectProtocol for Source {}

    // SAFETY: both are as AppKit declares them.
    unsafe impl NSDraggingSource for Source {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn to_have(&self, _: &NSDraggingSession, _: NSDraggingContext) -> NSDragOperation {
            // The last is what Command asks for, which Finder moves them at.
            NSDragOperation::Copy | NSDragOperation::Move | NSDragOperation::Generic
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _: &NSDraggingSession, _: NSPoint, _: NSDragOperation) {
            self.ivars().over.set(true);
            self.ivars().waker.wake();
        }
    }
);

impl Source {
    fn new(mtm: MainThreadMarker, waker: Waker) -> Retained<Self> {
        let state = State {
            over: Cell::new(false),
            waker,
        };
        let this = Self::alloc(mtm).set_ivars(state);
        // SAFETY: this is how an NSObject is made ready.
        unsafe { msg_send![super(this), init] }
    }
}
