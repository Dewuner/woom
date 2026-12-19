use crate::{App, Tool, annotations::COLORS, overlay::Overlay};
use anyhow::Result;
use std::time::Instant;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};
use wayland_client::{QueueHandle, protocol::wl_shm::WlShm};

#[derive(Clone, Copy, PartialEq)]
pub enum Panel {
    Help {
        tool: Tool,
        shift: bool,
        spotlight: bool,
        locked: bool,
    },
    Palette,
}

impl App {
    pub fn panel(&self, now: Instant) -> Option<Panel> {
        if self.help {
            Some(Panel::Help {
                tool: self
                    .annotations
                    .preview_tool()
                    .unwrap_or_else(|| self.tool()),
                shift: self.shift,
                spotlight: self.spotlight.enabled(),
                locked: self.spotlight.is_locked(),
            })
        } else if self.palette_until.is_some_and(|end| now < end) {
            Some(Panel::Palette)
        } else {
            None
        }
    }
}

// Reverse the keycap and glyph colors, preserving the antialiased glyph edges.
fn highlight(image: &mut Pixmap, x: usize, y: usize, width: usize) {
    let stride = image.width() as usize;
    let pixels = image.data_mut().as_chunks_mut::<4>().0;
    for row in 2 * y - 20..2 * y + 20 {
        let center = row * stride + 2 * x;
        for pixel in &mut pixels[center - width..center + width] {
            if pixel[3] < 255 {
                continue;
            }
            let ink = u16::from(pixel[1].saturating_sub(46)).min(185);
            for (channel, (light, dark)) in
                pixel.iter_mut().zip([(118u16, 18), (231, 20), (212, 33)])
            {
                *channel = (light - (light - dark) * ink / 185) as u8;
            }
        }
    }
}

impl Panel {
    fn image(self, selected: usize) -> Result<Pixmap> {
        // Static labels at 2x. Draw live swatches in RGBA before conversion to wl_shm.
        let mut image = Pixmap::decode_png(match self {
            Self::Help { .. } => include_bytes!("../assets/help.png"),
            Self::Palette => include_bytes!("../assets/palette.png"),
        })?;
        let help = matches!(self, Self::Help { .. });
        if let Self::Help {
            tool,
            shift,
            spotlight,
            locked,
        } = self
        {
            // Keycap centers and widths in help.svg logical pixels.
            let mut key = |x, y, w| highlight(&mut image, x, y, w);
            match tool {
                Tool::Pen => (),
                Tool::Arrow => key(216, 338, 24),
                Tool::Line => key(216, 363, 24),
                Tool::Rectangle => key(216, 388, 24),
                Tool::Ellipse => key(216, 413, 24),
                Tool::Circle => {
                    key(158, 438, 52);
                    key(216, 438, 24);
                }
            }
            if shift && matches!(tool, Tool::Arrow | Tool::Line) {
                key(46, 465, 52);
            }
            if spotlight {
                key(292, 211, 24);
            }
            if locked {
                key(278, 236, 52);
            }
            key(42 + 48 * selected, 748, 24);
        }
        let y = image.height() as f32 - if help { 94. } else { 86. };
        let mut paint = Paint::default();
        for (i, [r, g, b]) in COLORS.into_iter().enumerate() {
            let x = if help {
                84. + 96. * i as f32
            } else {
                80. + 80. * i as f32
            };
            let mut circle = |radius, [r, g, b]: [u8; 3]| {
                paint.set_color_rgba8(r, g, b, 255);
                image.fill_path(
                    &PathBuilder::from_circle(x, y, radius).unwrap(),
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            };
            if i == selected {
                circle(31., [238, 242, 255]);
                circle(27., [18, 20, 33]);
                circle(21., [r, g, b]);
            } else {
                circle(17., [r, g, b]);
            }
        }
        for pixel in image.data_mut().as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Ok(image)
    }

    pub fn draw(
        self,
        layer: &mut Overlay,
        qh: &QueueHandle<App>,
        shm: &WlShm,
        (w, h): (u32, u32),
        selected: usize,
    ) -> Result<()> {
        let image = self.image(selected)?;
        let margin = 24.min(w / 16).min(h / 16);
        let scale = 0.5_f64
            .min(f64::from(w - 2 * margin) / f64::from(image.width()))
            .min(f64::from(h - 2 * margin) / f64::from(image.height()));
        let width = (f64::from(image.width()) * scale).round().max(1.) as u32;
        let height = (f64::from(image.height()) * scale).round().max(1.) as u32;
        let (x, y) = match self {
            Self::Help { .. } => (w - width - margin, margin),
            Self::Palette => ((w - width) / 2, h - height - margin),
        };
        layer.upload(qh, shm, (image.width(), image.height()), image.data())?;
        layer.subsurface.set_position(x as i32, y as i32);
        layer.viewport.set_destination(width as i32, height as i32);
        layer.commit();
        Ok(())
    }
}

#[test]
fn panel_swatches_use_the_same_colors_as_ink() {
    let mut app = App {
        help: true,
        line: true,
        shift: true,
        ..Default::default()
    };
    let help = app.panel(Instant::now()).unwrap();
    let active = help.image(2).unwrap();
    app.line = false;
    let idle = app.panel(Instant::now()).unwrap().image(2).unwrap();
    for (x, y) in [(208, 363), (27, 465)] {
        assert!(active.pixel(2 * x, 2 * y).unwrap().green() > 200);
        assert!(idle.pixel(2 * x, 2 * y).unwrap().green() < 100);
    }
    for (image, y, x0, step) in [
        (active, 1438, 84, 96),
        (Panel::Palette.image(2).unwrap(), 54, 80, 80),
    ] {
        for (i, [r, g, b]) in COLORS.into_iter().enumerate() {
            let x = x0 + i as u32 * step;
            let p = image.pixel(x, y).unwrap();
            assert_eq!([p.blue(), p.green(), p.red()], [r, g, b]);
            assert_eq!(image.pixel(x + 29, y).unwrap().green() > 200, i == 2);
        }
    }
}
