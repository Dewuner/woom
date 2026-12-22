use tiny_skia::IntRect;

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

    pub fn begin(&mut self, cursor: Point) {
        *self = Self::Drag(cursor, cursor);
    }

    pub fn update(&mut self, cursor: Point) {
        if let Self::Drag(_, end) = self {
            *end = cursor;
        }
    }

    pub fn cancel_drag(&mut self) {
        if matches!(self, Self::Drag(..)) {
            *self = Self::Waiting;
        }
    }

    pub fn completed_rect(self, size: (u32, u32)) -> Option<IntRect> {
        if self.selecting() {
            return None;
        }
        self.preview_rect(size)
    }

    pub fn preview_rect(self, (w, h): (u32, u32)) -> Option<IntRect> {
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
            *self = if self.preview_rect(size).is_some() {
                Self::Area(a, b)
            } else {
                Self::Waiting
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_finished_regions_are_available_outside_the_preview() {
        let size = (800, 500);
        let mut selection = Selection::Waiting;
        selection.begin((0.75, 0.6));
        selection.update((0.25, 0.2));
        let rect = IntRect::from_xywh(200, 100, 400, 200);
        assert_eq!(selection.preview_rect(size), rect);
        assert!(selection.completed_rect(size).is_none());
        let mut cancelled = selection;
        cancelled.cancel_drag();
        cancelled.finish(size);
        assert!(cancelled == Selection::Waiting);

        selection.finish(size);
        selection.update((0.9, 0.9));
        assert_eq!(selection.completed_rect(size), rect);
        assert_eq!(
            selection.completed_rect((1440, 900)),
            IntRect::from_xywh(360, 180, 720, 360)
        );
    }

    #[test]
    fn reversed_selection_rounds_edges_at_output_scale_and_clips() {
        let mut selection = Selection::Drag((0.75, 1.1), (-0.2, 0.25));
        selection.finish((800, 500));
        assert!(!selection.selecting());
        assert_eq!(
            selection.completed_rect((1440, 900)),
            IntRect::from_xywh(0, 225, 1080, 675)
        );
        selection = Selection::Drag((0.25, 0.1), (0.25, 0.6));
        selection.finish((800, 500));
        assert!(selection.selecting());
        assert!(selection.completed_rect((1440, 900)).is_none());
    }
}
