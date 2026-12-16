use crate::{App, annotations::COLORS, overlay::Overlay};
use anyhow::Result;
use std::time::Instant;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};
use wayland_client::{QueueHandle, protocol::wl_shm::WlShm};

#[derive(Clone, Copy, PartialEq)]
pub enum Panel {
    Help,
    Palette,
}

impl App {
    pub fn panel(&self, now: Instant) -> Option<Panel> {
        if self.help {
            Some(Panel::Help)
        } else if self.palette_until.is_some_and(|end| now < end) {
            Some(Panel::Palette)
        } else {
            None
        }
    }
}

impl Panel {
    fn image(self, selected: usize) -> Result<Pixmap> {
        // Static labels at 2x. Draw live swatches in RGBA before conversion to wl_shm.
        let mut image = Pixmap::decode_png(match self {
            Self::Help => include_bytes!("../assets/help.png"),
            Self::Palette => include_bytes!("../assets/palette.png"),
        })?;
        let y = image.height() as f32 - 86.;
        let mut paint = Paint::default();
        for (i, [r, g, b]) in COLORS.into_iter().enumerate() {
            let x = 80. + 80. * i as f32;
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
            Self::Help => (w - width - margin, margin),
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
    for kind in [Panel::Help, Panel::Palette] {
        let image = kind.image(2).unwrap();
        let y = image.height() - 86;
        for (i, [r, g, b]) in COLORS.into_iter().enumerate() {
            let x = 80 + i as u32 * 80;
            let p = image.pixel(x, y).unwrap();
            assert_eq!([p.blue(), p.green(), p.red()], [r, g, b]);
            assert_eq!(image.pixel(x + 29, y).unwrap().green() > 200, i == 2);
        }
    }
}
