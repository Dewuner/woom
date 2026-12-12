use std::io::Write;

use anyhow::Result;
use wayland_client::{
    QueueHandle, delegate_noop,
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_pointer::WlPointer,
        wl_region::WlRegion,
        wl_shm::{Format, WlShm},
        wl_subcompositor::WlSubcompositor,
        wl_subsurface::WlSubsurface,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};

use crate::{App, capture::shm_buffer};

pub struct Crosshair {
    surface: WlSurface,
    buffer: WlBuffer,
}

impl Crosshair {
    const RADIUS: i32 = 14;

    pub fn new(qh: &QueueHandle<App>, compositor: &WlCompositor, shm: &WlShm) -> Result<Self> {
        let side = 2 * Self::RADIUS as u32;
        let (buffer, mut file) = shm_buffer(shm, qh, (side, side), Format::Argb8888)?;
        let mut pixels = Vec::with_capacity((side * side * 4) as usize);
        // Mirror one arm around the hotspot, leaving the center transparent.
        for y in -Self::RADIUS..Self::RADIUS {
            for x in -Self::RADIUS..Self::RADIUS {
                let dx = x.max(-x - 1);
                let dy = y.max(-y - 1);
                let pixel: u32 = match (dx.min(dy), dx.max(dy)) {
                    (0, 4..=12) => 0xffffffff,
                    (0..=1, 3..=13) => 0xff000000,
                    _ => 0,
                };
                pixels.extend_from_slice(&pixel.to_ne_bytes());
            }
        }
        file.write_all(&pixels)?;
        Ok(Self {
            surface: compositor.create_surface(qh, ()),
            buffer,
        })
    }

    pub fn show(&self, pointer: &WlPointer, serial: u32) {
        pointer.set_cursor(serial, Some(&self.surface), Self::RADIUS, Self::RADIUS);
        self.surface.attach(Some(&self.buffer), 0, 0);
        self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        self.surface.commit();
    }
}

pub struct Overlay {
    surface: WlSurface,
    pub viewport: WpViewport,
    pub subsurface: WlSubsurface,
    buffer: Option<WlBuffer>,
}

impl Overlay {
    pub fn new(
        qh: &QueueHandle<App>,
        compositor: &WlCompositor,
        subcompositor: &WlSubcompositor,
        viewporter: &WpViewporter,
        parent: &WlSurface,
    ) -> Self {
        let surface = compositor.create_surface(qh, ());
        let subsurface = subcompositor.get_subsurface(&surface, parent, qh, ());
        let empty = compositor.create_region(qh, ());
        surface.set_input_region(Some(&empty));
        empty.destroy();
        let viewport = viewporter.get_viewport(&surface, qh, ());
        Self {
            surface,
            subsurface,
            viewport,
            buffer: None,
        }
    }

    pub fn upload(
        &mut self,
        qh: &QueueHandle<App>,
        shm: &WlShm,
        size: (u32, u32),
        pixels: &[u8],
    ) -> Result<()> {
        let (buffer, mut file) = shm_buffer(shm, qh, size, Format::Argb8888)?;
        file.write_all(pixels)?;
        self.surface.attach(Some(&buffer), 0, 0);
        if let Some(old) = self.buffer.replace(buffer) {
            old.destroy();
        }
        Ok(())
    }

    pub fn hide(&mut self) {
        if let Some(old) = self.buffer.take() {
            self.surface.attach(None, 0, 0);
            self.surface.commit();
            old.destroy();
        }
    }

    pub fn commit(&self) {
        self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        self.surface.commit();
    }
}

delegate_noop!(App: ignore WlSubcompositor);
delegate_noop!(App: ignore WlSubsurface);
delegate_noop!(App: ignore WlRegion);
