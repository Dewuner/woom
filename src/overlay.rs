use std::io::Write;
use tiny_skia::{
    BlendMode, Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform,
};

use anyhow::{Context, Result};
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

use crate::{App, Selection, capture::shm_buffer};

#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub enum CursorStyle {
    #[default]
    Cross,
    Dot,
    Ring,
    Target,
}

impl CursorStyle {
    pub fn next(self) -> Self {
        match self {
            Self::Cross => Self::Dot,
            Self::Dot => Self::Ring,
            Self::Ring => Self::Target,
            Self::Target => Self::Cross,
        }
    }

    fn pixels(self, [r, g, b]: [u8; 3]) -> Pixmap {
        let mut image = Pixmap::new(28, 28).unwrap();
        let mut shape = PathBuilder::new();
        if matches!(self, Self::Cross | Self::Target) {
            for (x, y) in [(1., 0.), (-1., 0.), (0., 1.), (0., -1.)] {
                shape.move_to(14. + 5. * x, 14. + 5. * y);
                shape.line_to(14. + 12. * x, 14. + 12. * y);
            }
        }
        if self != Self::Cross {
            shape.push_circle(
                14.,
                14.,
                match self {
                    Self::Dot => 2.,
                    Self::Ring => 10.,
                    _ => 8.,
                },
            );
        }
        let path = shape.finish().unwrap();
        let mut paint = Paint::default();
        for (width, color) in [(4., Color::BLACK), (2., Color::from_rgba8(b, g, r, 255))] {
            paint.set_color(color);
            if self == Self::Dot {
                image.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
            image.stroke_path(
                &path,
                &paint,
                &Stroke {
                    width,
                    line_cap: LineCap::Square,
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }
        image
    }
}

pub struct Crosshair {
    surface: WlSurface,
    buffer: Option<WlBuffer>,
}

impl Crosshair {
    pub fn new(qh: &QueueHandle<App>, compositor: &WlCompositor) -> Self {
        Self {
            surface: compositor.create_surface(qh, ()),
            buffer: None,
        }
    }

    pub fn update(
        &mut self,
        qh: &QueueHandle<App>,
        shm: &WlShm,
        style: CursorStyle,
        color: [u8; 3],
    ) -> Result<()> {
        let (buffer, mut file) = shm_buffer(shm, qh, (28, 28), Format::Argb8888)?;
        file.write_all(style.pixels(color).data())?;
        self.attach(&buffer);
        if let Some(old) = self.buffer.replace(buffer) {
            old.destroy();
        }
        Ok(())
    }

    fn attach(&self, buffer: &WlBuffer) {
        self.surface.attach(Some(buffer), 0, 0);
        self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        self.surface.commit();
    }

    pub fn show(&self, pointer: &WlPointer, serial: u32) {
        pointer.set_cursor(serial, Some(&self.surface), 14, 14);
        if let Some(buffer) = &self.buffer {
            self.attach(buffer);
        }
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

    pub fn draw_selection(
        &mut self,
        qh: &QueueHandle<App>,
        shm: &WlShm,
        size: (u32, u32),
        selection: Selection,
    ) -> Result<()> {
        if selection == Selection::Full {
            self.hide();
            return Ok(());
        }
        let mut mask = Pixmap::new(size.0, size.1).context("invalid selection size")?;
        mask.fill(Color::from_rgba8(0, 0, 0, 140));
        if let Some(rect) = selection.preview_rect(size) {
            let mut paint = Paint {
                blend_mode: BlendMode::Source,
                anti_alias: false,
                ..Paint::default()
            };
            let rect = rect.to_rect();
            paint.set_color(Color::WHITE);
            mask.fill_rect(rect, &paint, Transform::identity(), None);
            if let Some(inner) = rect.inset(1.0, 1.0) {
                paint.set_color(Color::TRANSPARENT);
                mask.fill_rect(inner, &paint, Transform::identity(), None);
            }
        }
        self.upload(qh, shm, size, mask.data())?;
        self.commit();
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

#[test]
fn cursor_cycle_keeps_the_hotspot_and_color() {
    use CursorStyle::*;
    let mut style = Cross;
    for expected in [Cross, Dot, Ring, Target] {
        assert_eq!(style, expected);
        let image = style.pixels([137, 180, 250]);
        let sample = |x| image.pixel(x, 14).unwrap();
        assert_eq!(sample(14).alpha() == 255, style == Dot);
        let x = match style {
            Dot => 14,
            Ring => 24,
            _ => 21,
        };
        assert_eq!(
            &image.data()[(14 * 28 + x) * 4..][..4],
            &[250, 180, 137, 255]
        );
        style = style.next();
    }
    assert_eq!(style, Cross);
}
