use std::time::Instant;

// Coordinates are fractions of the full, transformed screenshot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    left: f64,
    top: f64,
    span: f64,
}

impl Default for View {
    fn default() -> Self {
        Self {
            left: 0.0,
            top: 0.0,
            span: 1.0,
        }
    }
}

impl View {
    fn translate(&mut self, dx: f64, dy: f64) {
        self.left = (self.left + dx).clamp(0.0, 1.0 - self.span);
        self.top = (self.top + dy).clamp(0.0, 1.0 - self.span);
    }

    fn zoom_to(&mut self, (x, y): (f64, f64), span: f64) {
        let old = self.span;
        self.span = span;
        // Keep the point left + x * span under the cursor on both axes.
        self.translate(x * (old - self.span), y * (old - self.span));
    }

    fn drag(&mut self, dx: f64, dy: f64) {
        self.translate(-dx * self.span, -dy * self.span);
    }

    pub fn image_point(self, (x, y): (f64, f64)) -> (f64, f64) {
        (self.left + self.span * x, self.top + self.span * y)
    }

    pub fn screen_point(self, (x, y): (f64, f64), (w, h): (u32, u32)) -> (f32, f32) {
        (
            ((x - self.left) / self.span * f64::from(w)) as f32,
            ((y - self.top) / self.span * f64::from(h)) as f32,
        )
    }

    pub fn source(self, (width, height): (u32, u32)) -> (f64, f64, f64, f64) {
        let (w, h) = (f64::from(width), f64::from(height));
        (self.left * w, self.top * h, self.span * w, self.span * h)
    }
}

const ZOOM_SECONDS: f64 = 0.17;
const GLIDE_SECONDS: f64 = 0.30;

#[derive(Default)]
pub struct Camera {
    pub view: View,
    motion: Motion,
}

#[derive(Default, Clone, Copy)]
enum Motion {
    #[default]
    Idle,
    Drag {
        last: u32,
        vx: f64,
        vy: f64,
    },
    Zoom {
        start: Instant,
        anchor: (f64, f64),
        from: f64,
        to: f64,
    },
    Glide {
        start: Instant,
        from: View,
        dx: f64,
        dy: f64,
    },
}

impl Camera {
    pub fn animating(&self) -> bool {
        matches!(self.motion, Motion::Zoom { .. } | Motion::Glide { .. })
    }

    pub fn scroll(&mut self, anchor: (f64, f64), distance: f64, now: Instant) {
        if distance == 0.0 {
            return;
        }
        // Accumulate wheel ticks, but reverse from the currently visible scale.
        let base = match self.motion {
            Motion::Zoom { to, .. } if (to - self.view.span) * distance > 0.0 => {
                self.advance(now);
                to
            }
            _ => self.view.span,
        };
        let from = self.view.span;
        let to = (base * 1.25_f64.powf(distance / 10.0)).clamp(1.0 / 16.0, 1.0);
        self.motion = if to == from {
            Motion::Idle
        } else {
            Motion::Zoom {
                start: now,
                anchor,
                from,
                to,
            }
        };
    }

    pub fn stop(&mut self) {
        self.motion = Motion::Idle;
    }

    pub fn press(&mut self, time: u32) {
        self.motion = Motion::Drag {
            last: time,
            vx: 0.0,
            vy: 0.0,
        };
    }

    pub fn drag(&mut self, dx: f64, dy: f64, time: u32) {
        let Motion::Drag { last, vx, vy } = &mut self.motion else {
            return;
        };
        self.view.drag(dx, dy);
        let dt = f64::from(time.wrapping_sub(*last).max(1)) / 1000.0;
        *last = time;
        // Smooth noisy input velocities without delaying the actual drag.
        let weight = 1.0 - (-dt / 0.025).exp();
        let smooth = |previous: f64, delta: f64| {
            let carry = if previous * delta < 0.0 {
                0.0
            } else {
                previous
            };
            carry + (delta / dt - carry) * weight
        };
        *vx = smooth(*vx, dx);
        *vy = smooth(*vy, dy);
    }

    pub fn cancel_drag(&mut self) {
        if matches!(self.motion, Motion::Drag { .. }) {
            self.motion = Motion::Idle;
        }
    }

    pub fn release(&mut self, time: u32, now: Instant) {
        let Motion::Drag { last, vx, vy } = self.motion else {
            return;
        };
        self.motion = Motion::Idle;
        let speed = vx.hypot(vy);
        let freshness = 1.0 - f64::from(time.wrapping_sub(last)) / 80.0;
        if speed * freshness < 0.08 || self.view.span == 1.0 {
            return;
        }
        // Cubic ease-out starts at three times the average velocity.
        let travel = GLIDE_SECONDS / 3.0 * freshness * (2.5 / speed).min(1.0);
        self.motion = Motion::Glide {
            start: now,
            from: self.view,
            dx: vx * travel,
            dy: vy * travel,
        };
    }

    pub fn advance(&mut self, now: Instant) {
        let remaining = |start, duration: f64| {
            (1.0 - now.duration_since(start).as_secs_f64() / duration)
                .max(0.0)
                .powi(3)
        };
        match self.motion {
            Motion::Zoom {
                start,
                anchor,
                from,
                to,
            } => {
                let r = remaining(start, ZOOM_SECONDS);
                self.view.zoom_to(anchor, to + (from - to) * r);
                if r == 0.0 {
                    self.motion = Motion::Idle;
                }
            }
            Motion::Glide {
                start,
                from,
                dx,
                dy,
            } => {
                let r = remaining(start, GLIDE_SECONDS);
                let previous = self.view;
                self.view = from;
                self.view.drag(dx * (1.0 - r), dy * (1.0 - r));
                if r == 0.0 || (r < 1.0 && self.view == previous) {
                    self.motion = Motion::Idle;
                }
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn annotation_drawn_while_zoomed_tracks_pan_and_reset() {
        let size = (1600, 1000);
        let mut view = View::default();
        view.zoom_to((0.5, 0.5), 0.5);
        let mark = view.image_point((0.25, 0.75));
        assert_eq!(view.screen_point(mark, size), (400.0, 750.0));
        view.drag(0.25, -0.25);
        assert_eq!(view.screen_point(mark, size), (800.0, 500.0));
        assert_eq!(View::default().screen_point(mark, size), (600.0, 625.0));
    }

    #[test]
    fn off_center_anchor_survives_zoom_and_pan_on_fractional_output() {
        let mut view = View::default();
        let cursor = (300.0 / 1600.0, 625.0 / 1000.0);
        let point = |v: View| {
            let (x, y, w, h) = v.source((2880, 1800));
            (x + cursor.0 * w, y + cursor.1 * h)
        };
        let close = |a: (f64, f64), b: (f64, f64)| {
            assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9);
        };
        view.zoom_to(cursor, 0.8);
        close(point(view), (540.0, 1125.0));
        view.drag(20.0 / 1600.0, -10.0 / 1000.0);
        close(point(view), (511.2, 1139.4));
        let anchor = point(view);
        view.zoom_to(cursor, 0.72);
        close(point(view), anchor);
        view.zoom_to(cursor, 0.8);
        close(point(view), anchor);
    }

    #[test]
    fn edges_and_zoom_limits_never_expose_empty_space() {
        let mut camera = Camera::default();
        let now = Instant::now();
        camera.scroll((1.0, 0.0), -1000.0, now);
        camera.advance(now + Duration::from_secs(1));
        assert_eq!(camera.view.source((1920, 1080)), (1800.0, 0.0, 120.0, 67.5));
        camera.view.drag(20.0, -20.0);
        assert_eq!(camera.view.source((1920, 1080)), (0.0, 1012.5, 120.0, 67.5));
        camera.scroll((0.5, 0.5), 1000.0, now);
        camera.advance(now + Duration::from_secs(1));
        camera.view.drag(1.0, 1.0);
        assert_eq!(camera.view, View::default());
    }

    #[test]
    fn wheel_accumulates_and_reverses_without_overshoot() {
        let mut camera = Camera::default();
        let start = Instant::now();
        let anchor = (0.25, 0.7);
        camera.scroll(anchor, -10.0, start);
        camera.scroll(anchor, -10.0, start);
        let midway = start + Duration::from_millis(60);
        camera.advance(midway);
        let span = camera.view.span;
        assert!(span > 0.64 && span < 0.8);
        assert!((camera.view.left + span * anchor.0 - anchor.0).abs() < 1e-12);
        camera.scroll(anchor, 10.0, midway);
        camera.advance(midway + Duration::from_millis(8));
        assert!(camera.view.span > span);
        camera.advance(midway + Duration::from_millis(200));
        assert_eq!(camera.view.span, span * 1.25);
        assert!(!camera.animating());
    }

    #[test]
    fn flick_coasts_then_stops_on_press_or_slow_release() {
        let mut camera = Camera::default();
        camera.view.zoom_to((0.5, 0.5), 0.5);
        let start = Instant::now();
        camera.press(u32::MAX - 15);
        camera.drag(0.02, 0.0, 4);
        camera.release(5, start);
        let at_release = camera.view.left;
        camera.advance(start + Duration::from_millis(40));
        assert!(camera.view.left < at_release);
        camera.press(45);
        let stopped = camera.view;
        camera.advance(start + Duration::from_millis(90));
        assert_eq!(camera.view, stopped);
        camera.drag(-0.02, 0.0, 100);
        camera.release(200, start + Duration::from_millis(195));
        assert!(!camera.animating());
    }

    #[test]
    fn fast_reversal_coasts_in_the_new_direction_at_any_refresh_rate() {
        let start = Instant::now();
        let run = |step| {
            let mut camera = Camera::default();
            camera.view.zoom_to((0.5, 0.5), 0.5);
            camera.press(0);
            camera.drag(0.04, 0.0, 20);
            camera.drag(-0.01, 0.0, 25);
            camera.release(26, start);
            let at_release = camera.view.left;
            for ms in (step..300).step_by(step) {
                camera.advance(start + Duration::from_millis(ms as u64));
            }
            camera.advance(start + Duration::from_millis(300));
            assert!(camera.view.left > at_release);
            assert!(!camera.animating());
            camera.view
        };
        assert_eq!(run(7), run(17));
    }
}
