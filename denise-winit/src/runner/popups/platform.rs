//! Showing a popup's pixels on macOS and Windows: as any window's.

use std::sync::Arc;

use denise::{Rect, Size, Surface as _};
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::{Error, PlatformSurface};

pub(in crate::runner) struct Screen;

impl Screen {
    pub(in crate::runner) fn new(_: &dyn ActiveEventLoop) -> Option<Self> {
        Some(Self)
    }
}

pub(super) struct Canvas(PlatformSurface);

impl Canvas {
    pub(super) fn new(_: &Screen, window: &Arc<dyn Window>) -> Result<Self, Error> {
        Ok(Self(PlatformSurface::new(window.clone())?))
    }

    pub(super) fn show(
        &mut self,
        window: &Arc<dyn Window>,
        pixels: &[u32],
        size: Size,
    ) -> Result<(), Error> {
        self.0.resize(size, window.scale_factor() as f32);
        let mut frame = self.0.acquire()?;
        let stride = frame.stride() as usize;
        let width = size.width as usize;
        let rows = frame.pixels_mut().chunks_mut(stride);
        for (row, from) in rows.zip(pixels.chunks_exact(width)) {
            row[..width].copy_from_slice(from);
        }
        drop(frame);
        self.0.present(&[Rect::from_size(size)])?;
        // The shadow is of the shape that was there when it was last made.
        #[cfg(target_os = "macos")]
        if let Some(window) = crate::owner::ns_window(&**window) {
            window.invalidateShadow();
        }
        Ok(())
    }
}
