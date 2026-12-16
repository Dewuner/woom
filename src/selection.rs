use anyhow::{Context, Result};
use tiny_skia::{BlendMode, Color, IntRect, Paint, Pixmap, Transform};
use wayland_client::{QueueHandle, protocol::wl_shm::WlShm};

use crate::{App, overlay::Overlay};

type Point = (f64, f64);

#[derive(Default, Clone, Copy, PartialEq)]
pub enum Selection {
    #[default]
    Full,
    Waiting,
    Drag(Point, Point),
    Area(Point, Point),
}

impl Selection {
    pub fn selecting(self) -> bool {
        matches!(self, Self::Waiting | Self::Drag(..))
    }

    pub fn cancel_drag(&mut self) {
        if matches!(self, Self::Drag(..)) {
            *self = Self::Waiting;
        }
    }

    pub fn rect(self, (w, h): (u32, u32)) -> Option<IntRect> {
        match self {
            Self::Full => IntRect::from_xywh(0, 0, w, h),
            Self::Waiting => None,
            Self::Drag(a, b) | Self::Area(a, b) => {
                let edge = |p: f64, n: u32| (p.clamp(0.0, 1.0) * f64::from(n)).round() as i32;
                IntRect::from_ltrb(
                    edge(a.0.min(b.0), w),
                    edge(a.1.min(b.1), h),
                    edge(a.0.max(b.0), w),
                    edge(a.1.max(b.1), h),
                )
            }
        }
    }

    pub fn finish(&mut self, size: (u32, u32)) {
        if let Self::Drag(a, b) = *self {
            *self = if self.rect(size).is_some() {
                Self::Area(a, b)
            } else {
                Self::Waiting
            };
        }
    }

    pub fn draw(
        self,
        layer: &mut Overlay,
        qh: &QueueHandle<App>,
        shm: &WlShm,
        size: (u32, u32),
    ) -> Result<()> {
        if self == Self::Full {
            layer.hide();
            return Ok(());
        }
        let mut mask = Pixmap::new(size.0, size.1).context("invalid selection size")?;
        mask.fill(Color::from_rgba8(0, 0, 0, 140));
        if let Some(rect) = self.rect(size) {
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
        layer.upload(qh, shm, size, mask.data())?;
        layer.commit();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversed_selection_rounds_edges_at_output_scale_and_clips() {
        let mut selection = Selection::Drag((0.75, 1.1), (-0.2, 0.25));
        selection.finish((800, 500));
        assert!(!selection.selecting());
        assert_eq!(
            selection.rect((1440, 900)),
            IntRect::from_xywh(0, 225, 1080, 675)
        );
        selection = Selection::Drag((0.25, 0.1), (0.25, 0.6));
        selection.finish((800, 500));
        assert!(selection.selecting());
        assert!(selection.rect((1440, 900)).is_none());
    }
}
