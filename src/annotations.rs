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
    Line,
    Rectangle,
    Ellipse,
    Circle,
}

pub const COLORS: [[u8; 3]; 6] = [
    [255, 76, 56],
    [249, 226, 175],
    [166, 227, 161],
    [137, 180, 250],
    [203, 166, 247],
    [255, 255, 255],
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Width(pub u16);

impl Default for Width {
    fn default() -> Self {
        Self(100)
    }
}

impl Width {
    pub const MIN: u16 = 25;
    pub const MAX: u16 = 300;

    pub fn scroll(&mut self, steps: i32) {
        self.0 = (i64::from(self.0) - 25 * i64::from(steps))
            .clamp(Self::MIN.into(), Self::MAX.into()) as u16;
    }

    fn scale(self) -> f32 {
        f32::from(self.0) / 100.0
    }
}

struct Mark {
    width: Width,
    color: usize,
    tool: Tool,
    snapped: bool,
    points: Vec<Point>,
}

#[derive(Default)]
pub struct Annotations {
    pub color: usize,
    pub width: Width,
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
            color: self.color,
            width: self.width,
            tool,
            snapped: false,
            points: vec![point],
        });
    }

    pub fn preview_tool(&self) -> Option<Tool> {
        self.preview.as_ref().map(|mark| mark.tool)
    }

    pub fn set_snap(&mut self, enabled: bool) {
        if let Some(mark) = &mut self.preview
            && matches!(mark.tool, Tool::Arrow | Tool::Line)
            && mark.snapped != enabled
        {
            mark.snapped = enabled;
            self.dirty = true;
        }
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

    pub fn paths(&self, view: View, size: (u32, u32)) -> Vec<(usize, Path, Width)> {
        let mut paths = Vec::new();
        let mut builder = PathBuilder::new();
        let mut color = self.color;
        let mut width = self.width;
        for mark in self
            .history
            .iter()
            .chain(&self.preview)
            .filter(|m| m.visible())
        {
            // Batch adjacent strokes with identical styles so crossing strokes stay in drawing order.
            if mark.color != color || mark.width != width {
                if let Some(path) = builder.finish() {
                    paths.push((color, path, width));
                }
                builder = PathBuilder::new();
                color = mark.color;
                width = mark.width;
            }
            mark.append(&mut builder, view, size);
        }
        if let Some(path) = builder.finish() {
            paths.push((color, path, width));
        }
        paths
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
        let paths = self.paths(view, size);
        let Some(bounds) = paths.iter().map(|(_, p, _)| p.bounds()).reduce(|a, b| {
            Rect::from_ltrb(
                a.left().min(b.left()),
                a.top().min(b.top()),
                a.right().max(b.right()),
                a.bottom().max(b.bottom()),
            )
            .unwrap()
        }) else {
            layer.hide();
            return Ok(());
        };
        // Limit the shared buffer to the visible ink plus the outline.
        let screen = IntRect::from_xywh(0, 0, size.0, size.1).context("invalid drawing area")?;
        let Some(bounds) = bounds
            .outset(7.0, 7.0)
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
        Self::stroke(&mut pixmap, &paths, transform);
        layer.upload(qh, shm, raster, pixmap.data())?;
        layer.subsurface.set_position(bounds.x(), bounds.y());
        layer.viewport.set_destination(w.try_into()?, h.try_into()?);
        layer.commit();
        Ok(())
    }

    pub fn stroke(pixmap: &mut Pixmap, paths: &[(usize, Path, Width)], transform: Transform) {
        let mut paint = Paint::default();
        // ARGB8888 stores premultiplied BGRA bytes. Supply blue first to tiny-skia.
        for (color, path, size) in paths {
            let ink = 3.0 * size.scale();
            let outline = ink + 2.5 * size.scale().min(1.0);
            let [red, green, blue] = COLORS[*color];
            for (width, [b, g, r, a]) in
                [(outline, [24, 16, 16, 190]), (ink, [blue, green, red, 255])]
            {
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
}

impl Mark {
    fn visible(&self) -> bool {
        let start = self.points[0];
        let end = self.points[self.points.len() - 1];
        match self.tool {
            Tool::Pen => self.points.len() > 1,
            Tool::Arrow | Tool::Line | Tool::Circle => start != end,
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
        if matches!(self.tool, Tool::Line | Tool::Arrow) {
            if self.snapped {
                // Project onto the nearest axis or diagonal in logical screen pixels.
                let (dx, dy) = (u - x, v - y);
                let cutoff = std::f32::consts::SQRT_2 - 1.0; // tan(22.5°)
                if dy.abs() <= cutoff * dx.abs() {
                    v = y;
                } else if dx.abs() <= cutoff * dy.abs() {
                    u = x;
                } else {
                    let step = (dx.abs() + dy.abs()) * 0.5;
                    u = x + step.copysign(dx);
                    v = y + step.copysign(dy);
                }
            }
            path.move_to(x, y);
            path.line_to(u, v);
            if self.tool == Tool::Line {
                return;
            }
            let (dx, dy) = (x - u, y - v);
            let scale = (16.0 * self.width.scale().sqrt() / dx.hypot(dy)).min(0.45);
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
    fn snap_previews_use_screen_angles_and_survive_undo() {
        let mut ink = Annotations::default();
        let size = (1024, 512);
        let endpoints = |ink: &Annotations| {
            let paths = ink.paths(View::default(), size);
            let points = paths[0].1.points();
            (
                points[1].x - points[0].x,
                points[1].y - points[0].y,
                points.len(),
            )
        };
        for tool in [Tool::Line, Tool::Arrow] {
            for (dx, dy, sx, sy) in [
                (100., 40., 100., 0.),
                (-20., -100., 0., -100.),
                (-100., 60., -80., 80.),
                (60., -100., 80., -80.),
            ] {
                ink.begin(tool, (0.5, 0.5));
                ink.extend((0.5 + dx / 1024., 0.5 + dy / 512.));
                let raw = endpoints(&ink);
                assert_eq!((raw.0, raw.1), (dx as f32, dy as f32));
                assert_eq!(raw.2 == 2, tool == Tool::Line);
                ink.set_snap(true);
                let snapped = endpoints(&ink);
                assert_eq!((snapped.0, snapped.1), (sx, sy));
                ink.set_snap(false);
                assert_eq!(endpoints(&ink), raw);
                ink.set_snap(true);
                ink.finish();
                ink.set_snap(false);
                ink.undo();
                assert!(ink.paths(View::default(), size).is_empty());
                ink.redo();
                assert_eq!(endpoints(&ink), snapped);
                ink.undo();
            }
        }
        ink.begin(Tool::Line, (0., 0.));
        ink.set_snap(true);
        ink.finish();
        assert!(ink.history.is_empty());
    }

    #[test]
    fn colors_are_locked_at_press_and_preserve_overlap_order() {
        let mut ink = Annotations::default();
        for color in [0, 3, 0] {
            ink.color = color;
            ink.begin(Tool::Pen, (0.1, 0.5));
            ink.color = 5;
            ink.extend((0.9, 0.5));
            ink.finish();
        }
        let sample = |ink: &Annotations| {
            let paths = ink.paths(View::default(), (100, 100));
            let mut image = Pixmap::new(100, 100).unwrap();
            Annotations::stroke(&mut image, &paths, Transform::identity());
            let p = image.pixel(50, 50).unwrap();
            [p.blue(), p.green(), p.red()]
        };
        assert_eq!(sample(&ink), COLORS[0]);
        ink.undo();
        assert_eq!(sample(&ink), COLORS[3]);
        ink.redo();
        assert_eq!(sample(&ink), COLORS[0]);
    }

    #[test]
    fn width_is_locked_at_press_and_preserved_by_redo() {
        let mut ink = Annotations::default();
        for (y, width) in [(0.25, 25), (0.75, 300)] {
            ink.width = Width(width);
            ink.begin(Tool::Line, (0.1, y));
            ink.width = Width::default();
            ink.extend((0.9, y));
            ink.finish();
        }
        ink.undo();
        ink.redo();
        let paths = ink.paths(View::default(), (100, 100));
        assert_eq!(paths.len(), 2);
        let mut raster = Pixmap::new(100, 100).unwrap();
        Annotations::stroke(&mut raster, &paths, Transform::identity());
        assert_eq!(raster.pixel(50, 28).unwrap().alpha(), 0);
        assert_eq!(raster.pixel(50, 78).unwrap().blue(), COLORS[0][0]);
    }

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
        let original = ink.paths(View::default(), (800, 500))[0].1.bounds();
        assert_eq!((original.width(), original.height()), (240., 100.));
        ink.undo();
        ink.begin(Tool::Pen, (0.2, 0.3));
        ink.cancel();
        ink.redo();
        assert_eq!(
            ink.paths(View::default(), (800, 500))[0].1.bounds(),
            original
        );
        ink.undo();
        ink.begin(Tool::Circle, (0.4, 0.4));
        ink.extend((0.3, 0.2));
        ink.finish();
        ink.redo();
        assert_eq!(ink.history.len(), 1);
        let circle = ink.paths(View::default(), (800, 500))[0].1.bounds();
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
