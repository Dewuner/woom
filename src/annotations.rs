use anyhow::{Context, Result};
use tiny_skia::{
    IntRect, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Rect, Stroke, Transform,
};
use wayland_client::{QueueHandle, protocol::wl_shm::WlShm};

use crate::{App, overlay::Overlay, view::View};

type Point = (f64, f64);

#[derive(Clone, Copy, PartialEq)]
pub enum Tool {
    Pen,
    Arrow,
    Rectangle,
    Ellipse,
    Circle,
}

struct Mark {
    tool: Tool,
    points: Vec<Point>,
}

#[derive(Default)]
pub struct Annotations {
    history: Vec<Mark>,
    undone: Vec<Mark>,
    preview: Option<Mark>,
    dirty: bool,
}

impl Annotations {
    pub fn drawing(&self) -> bool {
        self.preview.is_some()
    }

    pub fn begin(&mut self, tool: Tool, point: Point) {
        self.preview = Some(Mark {
            tool,
            points: vec![point],
        });
    }

    pub fn extend(&mut self, point: Point) {
        let Some(mark) = &mut self.preview else {
            return;
        };
        if mark.points.last() == Some(&point) {
            return;
        }
        if mark.tool != Tool::Pen {
            mark.points.truncate(1);
        }
        mark.points.push(point);
        self.dirty = true;
    }

    pub fn finish(&mut self) {
        if let Some(mark) = self.preview.take()
            && mark.visible()
        {
            self.history.push(mark);
            self.undone.clear();
        }
    }

    pub fn cancel(&mut self) {
        self.dirty |= self.preview.take().is_some();
    }

    pub fn undo(&mut self) {
        if self.drawing() {
            self.cancel();
        } else if let Some(mark) = self.history.pop() {
            self.undone.push(mark);
            self.dirty = true;
        }
    }

    pub fn redo(&mut self) {
        if !self.drawing()
            && let Some(mark) = self.undone.pop()
        {
            self.history.push(mark);
            self.dirty = true;
        }
    }

    pub fn needs_redraw(&self, view_changed: bool) -> bool {
        self.dirty || (view_changed && (!self.history.is_empty() || self.drawing()))
    }

    pub fn path(&self, view: View, size: (u32, u32)) -> Option<Path> {
        let mut builder = PathBuilder::new();
        for mark in self.history.iter().chain(&self.preview) {
            if mark.visible() {
                mark.append(&mut builder, view, size);
            }
        }
        builder.finish()
    }

    pub fn draw(
        &mut self,
        layer: &mut Overlay,
        qh: &QueueHandle<App>,
        shm: &WlShm,
        view: View,
        size: (u32, u32),
        pixels: (u32, u32),
    ) -> Result<()> {
        self.dirty = false;
        let Some(path) = self.path(view, size) else {
            layer.hide();
            return Ok(());
        };
        // Limit the shared buffer to the visible ink plus the outline.
        let screen = IntRect::from_xywh(0, 0, size.0, size.1).context("invalid drawing area")?;
        let Some(bounds) = path
            .bounds()
            .outset(5.0, 5.0)
            .and_then(|b| b.round_out())
            .and_then(|b| b.intersect(&screen))
        else {
            layer.hide();
            return Ok(());
        };
        let (w, h) = (bounds.width(), bounds.height());
        let physical = |n: u32, p: u32, logical: u32| {
            (u64::from(n) * u64::from(p)).div_ceil(u64::from(logical)) as u32
        };
        let raster = (physical(w, pixels.0, size.0), physical(h, pixels.1, size.1));
        let mut pixmap =
            Pixmap::new(raster.0, raster.1).context("invalid annotation dimensions")?;
        let sx = raster.0 as f32 / w as f32;
        let sy = raster.1 as f32 / h as f32;
        let transform = Transform::from_row(
            sx,
            0.0,
            0.0,
            sy,
            -bounds.x() as f32 * sx,
            -bounds.y() as f32 * sy,
        );
        Self::stroke(&mut pixmap, &path, transform);
        layer.upload(qh, shm, raster, pixmap.data())?;
        layer.subsurface.set_position(bounds.x(), bounds.y());
        layer.viewport.set_destination(w.try_into()?, h.try_into()?);
        layer.commit();
        Ok(())
    }

    pub fn stroke(pixmap: &mut Pixmap, path: &Path, transform: Transform) {
        let mut paint = Paint::default();
        // ARGB8888 stores premultiplied BGRA bytes. Supply blue first to tiny-skia.
        for (width, [b, g, r, a]) in [(5.5, [24, 16, 16, 190]), (3.0, [56, 76, 255, 255])] {
            paint.set_color_rgba8(b, g, r, a);
            let stroke = Stroke {
                width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(path, &paint, &stroke, transform, None);
        }
    }
}

impl Mark {
    fn visible(&self) -> bool {
        let start = self.points[0];
        let end = self.points[self.points.len() - 1];
        match self.tool {
            Tool::Pen => self.points.len() > 1,
            Tool::Arrow | Tool::Circle => start != end,
            Tool::Rectangle | Tool::Ellipse => start.0 != end.0 && start.1 != end.1,
        }
    }

    fn append(&self, path: &mut PathBuilder, view: View, size: (u32, u32)) {
        let (x, y) = view.screen_point(self.points[0], size);
        if self.tool == Tool::Pen {
            path.move_to(x, y);
            for &point in &self.points[1..] {
                let (x, y) = view.screen_point(point, size);
                path.line_to(x, y);
            }
            return;
        }
        let (mut u, mut v) = view.screen_point(self.points[1], size);
        if self.tool == Tool::Arrow {
            path.move_to(x, y);
            path.line_to(u, v);
            let (dx, dy) = (x - u, y - v);
            let scale = (16.0 / dx.hypot(dy)).min(0.45);
            let (dx, dy) = (dx * scale, dy * scale);
            path.line_to(u + dx - dy * 0.5, v + dy + dx * 0.5);
            path.move_to(u, v);
            path.line_to(u + dx + dy * 0.5, v + dy - dx * 0.5);
            return;
        }
        if self.tool == Tool::Circle {
            let diameter = (u - x).abs().max((v - y).abs());
            u = x + diameter.copysign(u - x);
            v = y + diameter.copysign(v - y);
        }
        if let Some(rect) = Rect::from_ltrb(x.min(u), y.min(v), x.max(u), y.max(v)) {
            if self.tool == Tool::Rectangle {
                path.push_rect(rect);
            } else {
                path.push_oval(rect);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_cancels_preview_before_removing_a_finished_stroke() {
        let mut ink = Annotations::default();
        let points = [(0.1, 0.2), (0.2, 0.1), (0.3, 0.2)];
        ink.begin(Tool::Pen, points[0]);
        for point in points {
            ink.extend(point);
        }
        ink.finish();
        ink.begin(Tool::Arrow, points[0]);
        ink.extend(points[1]);
        ink.extend(points[2]);
        assert_eq!(ink.preview.as_ref().unwrap().points, [points[0], points[2]]);
        ink.undo();
        ink.finish();
        assert_eq!(ink.history.len(), 1);
        assert_eq!(ink.history[0].points, points);
        ink.undo();
        assert!(ink.history.is_empty());
        assert!(ink.needs_redraw(false));
    }

    #[test]
    fn redo_survives_a_cancel_but_not_a_new_stroke() {
        let mut ink = Annotations::default();
        ink.begin(Tool::Ellipse, (0.1, 0.2));
        ink.extend((0.4, 0.4));
        ink.finish();
        let original = ink.path(View::default(), (800, 500)).unwrap().bounds();
        assert_eq!((original.width(), original.height()), (240., 100.));
        ink.undo();
        ink.begin(Tool::Pen, (0.2, 0.3));
        ink.cancel();
        ink.redo();
        assert_eq!(
            ink.path(View::default(), (800, 500)).unwrap().bounds(),
            original
        );
        ink.undo();
        ink.begin(Tool::Circle, (0.4, 0.4));
        ink.extend((0.3, 0.2));
        ink.finish();
        ink.redo();
        assert_eq!(ink.history.len(), 1);
        let circle = ink.path(View::default(), (800, 500)).unwrap().bounds();
        assert!((circle.width() - 100.).abs() < 0.001);
        assert!((circle.height() - 100.).abs() < 0.001);
    }

    #[test]
    fn clicks_and_collapsed_shapes_do_not_consume_undo_steps() {
        let mut ink = Annotations::default();
        ink.undo();
        assert!(!ink.needs_redraw(true));
        ink.begin(Tool::Pen, (0.1, 0.2));
        ink.finish();
        ink.begin(Tool::Arrow, (0.1, 0.2));
        ink.extend((0.3, 0.4));
        ink.extend((0.1, 0.2));
        ink.finish();
        ink.begin(Tool::Rectangle, (0.1, 0.2));
        ink.extend((0.1, 0.4));
        ink.finish();
        assert!(ink.history.is_empty());
    }
}
