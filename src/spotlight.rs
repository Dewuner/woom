use std::{io::Write, time::Instant};

use anyhow::Result;
use wayland_client::{
    QueueHandle, delegate_noop,
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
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

#[derive(Clone, Copy, PartialEq)]
pub struct Mask {
    radius: f64,
    opacity: f64,
}

impl Default for Mask {
    fn default() -> Self {
        Self {
            radius: 180.0,
            opacity: 0.0,
        }
    }
}

#[derive(Default)]
pub struct Spotlight {
    current: Mask,
    target: Mask,
    transition: Option<(Instant, Mask)>,
}

impl Spotlight {
    pub fn toggle(&mut self, now: Instant) {
        self.advance(now);
        self.target.opacity = if self.enabled() { 0.0 } else { 0.75 };
        self.transition = Some((now, self.current));
    }

    pub fn enabled(&self) -> bool {
        self.target.opacity > 0.0
    }

    pub fn resize(&mut self, distance: f64, size: (u32, u32), now: Instant) {
        let limit = max_radius(size);
        let radius =
            (self.target.radius.min(limit) * 1.2_f64.powf(-distance / 10.0)).clamp(40.0, limit);
        if radius != self.target.radius {
            self.advance(now);
            self.target.radius = radius;
            self.transition = Some((now, self.current));
        }
    }

    pub fn animating(&self) -> bool {
        self.transition.is_some()
    }

    pub fn advance(&mut self, now: Instant) {
        let Some((start, from)) = self.transition else {
            return;
        };
        let t = now.duration_since(start).as_secs_f64() / 0.15;
        if t >= 1.0 {
            self.current = self.target;
            self.transition = None;
        } else {
            let mix = t * (2.0 - t);
            self.current.opacity = from.opacity + (self.target.opacity - from.opacity) * mix;
            self.current.radius = from.radius + (self.target.radius - from.radius) * mix;
        }
    }

    pub fn mask(&self, size: (u32, u32)) -> Option<Mask> {
        (self.current.opacity > 0.0).then_some(Mask {
            radius: self.current.radius.min(max_radius(size)),
            ..self.current
        })
    }
}

fn max_radius((w, h): (u32, u32)) -> f64 {
    (0.8 * f64::from(w.min(h))).max(40.0)
}

impl Mask {
    fn pixels(self, width: u32, height: u32, w: u32, h: u32) -> Vec<u8> {
        let sx = f64::from(width) / f64::from(w);
        let sy = f64::from(height) / f64::from(h);
        let stride = 8 * w as usize;
        let mut pixels = vec![0; stride * 2 * h as usize];
        // Reflect one quadrant so each radial sample serves four pixels.
        for y in 0..h as usize {
            let dy = (f64::from(h) - y as f64 - 0.5) * sy;
            let start = y * stride;
            let row = &mut pixels[start..start + stride];
            for x in 0..w as usize {
                let dx = (f64::from(w) - x as f64 - 0.5) * sx;
                let alpha = self.alpha((dx * dx + dy * dy).sqrt());
                row[4 * x + 3] = alpha;
                row[stride - 4 * x - 1] = alpha;
            }
            let mirror = pixels.len() - start - stride;
            pixels.copy_within(start..start + stride, mirror);
        }
        pixels
    }

    fn alpha(self, distance: f64) -> u8 {
        let t = ((distance - self.radius + 20.0) / 40.0).clamp(0.0, 1.0);
        (255.0 * self.opacity * t * t * (3.0 - 2.0 * t)).round() as u8
    }
}

pub struct Overlay {
    surface: WlSurface,
    viewport: WpViewport,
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
        subcompositor.get_subsurface(&surface, parent, qh, ());
        let empty = compositor.create_region(qh, ());
        surface.set_input_region(Some(&empty));
        empty.destroy();
        let viewport = viewporter.get_viewport(&surface, qh, ());
        Self {
            surface,
            viewport,
            buffer: None,
        }
    }

    pub fn update(
        &mut self,
        qh: &QueueHandle<App>,
        shm: &WlShm,
        (width, height): (u32, u32),
        mask: Option<Mask>,
        cursor: (f64, f64),
        rebuild: bool,
    ) -> Result<()> {
        // The mask spans twice the screen at quarter resolution. Movement only crops it.
        let w = width.div_ceil(4);
        let h = height.div_ceil(4);
        if rebuild {
            let next = if let Some(mask) = mask {
                let (buffer, mut file) = shm_buffer(shm, qh, (2 * w, 2 * h), Format::Argb8888)?;
                file.write_all(&mask.pixels(width, height, w, h))?;
                self.viewport
                    .set_destination(width.try_into()?, height.try_into()?);
                Some(buffer)
            } else {
                None
            };
            self.surface.attach(next.as_ref(), 0, 0);
            if let Some(old) = self.buffer.take() {
                old.destroy();
            }
            self.buffer = next;
        }
        if mask.is_some() {
            let (w, h) = (f64::from(w), f64::from(h));
            self.viewport.set_source(
                (1.0 - cursor.0.clamp(0.0, 1.0)) * w,
                (1.0 - cursor.1.clamp(0.0, 1.0)) * h,
                w,
                h,
            );
        }
        self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        self.surface.commit();
        Ok(())
    }
}

delegate_noop!(App: ignore WlSubcompositor);
delegate_noop!(App: ignore WlSubsurface);
delegate_noop!(App: ignore WlRegion);

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn feather_and_fade_can_reverse_midway() {
        let start = Instant::now();
        let mut light = Spotlight::default();
        let size = (1600, 1000);
        light.toggle(start);
        light.advance(start + Duration::from_millis(75));
        let partial = light.mask(size).unwrap().alpha(250.0);
        assert!((1..191).contains(&partial));
        light.toggle(start + Duration::from_millis(75));
        assert_eq!(light.mask(size).unwrap().alpha(250.0), partial);
        light.advance(start + Duration::from_millis(225));
        assert!(light.mask(size).is_none());
        assert!(!light.animating());
        light.toggle(start + Duration::from_millis(250));
        light.advance(start + Duration::from_millis(400));
        let mask = light.mask(size).unwrap();
        assert_eq!(mask.alpha(160.0), 0);
        assert_eq!(mask.alpha(180.0), 96);
        assert_eq!(mask.alpha(200.0), 191);
    }

    #[test]
    fn radius_animates_in_logical_units_and_stays_bounded() {
        let start = Instant::now();
        let size = (1600, 1000);
        let mut light = Spotlight::default();
        light.toggle(start);
        light.resize(-1000.0, size, start + Duration::from_millis(200));
        light.advance(start + Duration::from_millis(275));
        assert!((180.0..800.0).contains(&light.mask(size).unwrap().radius));
        light.advance(start + Duration::from_millis(350));
        assert_eq!(light.mask(size).unwrap().radius, 800.0);
        light.resize(1000.0, size, start + Duration::from_millis(400));
        light.advance(start + Duration::from_millis(550));
        assert_eq!(light.mask(size).unwrap().radius, 40.0);
    }
}
