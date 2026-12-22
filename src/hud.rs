//! A click-through recording indicator. All coordinates here are logical pixels.
use crate::{App, capture::shm_buffer, config::HudConfig, overlay::Overlay};
use anyhow::{Context, Result, ensure};
use tiny_skia::{IntRect, Pixmap, Transform};
use wayland_client::{
    Connection, EventQueue,
    globals::registry_queue_init,
    protocol::{
        wl_compositor::WlCompositor,
        wl_shm::{Format, WlShm},
        wl_subcompositor::WlSubcompositor,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity},
};

#[derive(Clone, Copy)]
pub struct Target {
    pub region: IntRect,
    pub screen: IntRect,
}

const WIDTH: i32 = 104;
const HEIGHT: i32 = 30;

impl Target {
    // Clip the two arms independently so a flush edge cannot push a marker inwards.
    fn corners(self) -> Vec<IntRect> {
        let r = self.region;
        let mut bars = Vec::new();
        let mut add = |x, y, w, h| {
            if let Some(bar) =
                IntRect::from_xywh(x, y, w, h).and_then(|b| b.intersect(&self.screen))
            {
                bars.push(bar);
            }
        };
        let w = (r.width() / 2 + 6).min(18);
        let h = (r.height() / 2 + 4).min(16);
        for (x, left) in [(r.left() - 6, true), (r.right() + 4, false)] {
            for (y, top) in [(r.top() - 6, true), (r.bottom() + 4, false)] {
                add(if left { x } else { x + 2 - w as i32 }, y, w, 2);
                add(x, if top { y + 2 } else { y - h as i32 }, 2, h);
            }
        }
        bars
    }

    fn layout(self, config: HudConfig) -> (Vec<IntRect>, Option<IntRect>) {
        let corners = if config.corners {
            self.corners()
        } else {
            Vec::new()
        };
        let clock = if config.timer { self.clock() } else { None };
        (corners, clock)
    }

    fn clock(self) -> Option<IntRect> {
        let (s, r) = (self.screen, self.region);
        if s.width() < WIDTH as u32 || s.height() < HEIGHT as u32 {
            return None;
        }
        let x = (r.x() + (r.width() as i32 - WIDTH) / 2).clamp(s.left(), s.right() - WIDTH);
        let y = (r.y() + (r.height() as i32 - HEIGHT) / 2).clamp(s.top(), s.bottom() - HEIGHT);
        [
            (x, r.top() - HEIGHT - 12),
            (x, r.bottom() + 12),
            (r.right() + 12, y),
            (r.left() - WIDTH - 12, y),
        ]
        .into_iter()
        .filter_map(|(x, y)| IntRect::from_xywh(x, y, WIDTH as u32, HEIGHT as u32))
        .find(|b| s.contains(b))
    }
}

pub fn elapsed(seconds: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn clock_image(seconds: u64) -> Result<Pixmap> {
    let atlas = Pixmap::decode_png(include_bytes!("../assets/record.png"))?;
    let mut image = atlas
        .clone_rect(IntRect::from_xywh(0, 0, 208, 60).unwrap())
        .unwrap();
    let text = elapsed(seconds);
    let pitch = 16.min(132 / text.len() as i32);
    for (i, digit) in text.bytes().enumerate() {
        let cell = IntRect::from_xywh(20 * i32::from(digit - b'0'), 60, 20, 48).unwrap();
        let glyph = atlas.clone_rect(cell).unwrap();
        image.draw_pixmap(
            52 + i as i32 * pitch,
            6,
            glyph.as_ref(),
            &Default::default(),
            Transform::identity(),
            None,
        );
    }
    for p in image.data_mut().as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    Ok(image)
}

pub struct Hud {
    queue: EventQueue<App>,
    app: App,
    index: usize,
    target: Target,
    parent: WlSurface,
    shm: WlShm,
    marks: Vec<Overlay>,
    clock: Option<Overlay>,
    visible: Option<u64>,
}

impl Hud {
    pub fn new(target: Target, config: HudConfig) -> Result<Option<Self>> {
        let screen = target.screen;
        let (corner_rects, clock_rect) = target.layout(config);
        if clock_rect.is_none() && corner_rects.is_empty() {
            return Ok(None);
        }
        // A fresh connection releases the frozen image, keyboard and pointer while recording.
        let conn = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<App>(&conn)?;
        let mut app = App::default();
        app.collect_outputs(&globals, &mut queue)?;
        let index = app
            .outputs
            .iter()
            .position(|(_, r)| r.bounds() == Some(screen))
            .context("recording output changed")?;
        let qh = queue.handle();
        let compositor: WlCompositor = globals.bind(&qh, 4..=4, ())?;
        let shell: ZwlrLayerShellV1 = globals.bind(&qh, 1..=1, ())?;
        let sub: WlSubcompositor = globals.bind(&qh, 1..=1, ())?;
        let vp: WpViewporter = globals.bind(&qh, 1..=1, ())?;
        let shm: WlShm = globals.bind(&qh, 1..=1, ())?;
        let parent = compositor.create_surface(&qh, ());
        let layer = shell.get_layer_surface(
            &parent,
            Some(&app.outputs[index].0),
            Layer::Overlay,
            "woom-recording-hud".into(),
            &qh,
            (),
        );
        layer.set_anchor(Anchor::all());
        layer.set_size(0, 0);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        let empty = compositor.create_region(&qh, ());
        parent.set_input_region(Some(&empty));
        empty.destroy();
        parent.commit();
        queue.roundtrip(&mut app)?;
        ensure!(
            app.size == Some((screen.width(), screen.height())) && !app.quit,
            "HUD size mismatch"
        );

        // Map a transparent parent first. Only the small clock buffer changes each second.
        let (blank, _) = shm_buffer(&shm, &qh, (1, 1), Format::Argb8888)?;
        vp.get_viewport(&parent, &qh, ())
            .set_destination(screen.width() as i32, screen.height() as i32);
        parent.attach(Some(&blank), 0, 0);
        parent.commit();
        let new_overlay = || Overlay::new(&qh, &compositor, &sub, &vp, &parent);
        let marks = corner_rects
            .into_iter()
            .map(|bar| {
                let arm = new_overlay();
                arm.subsurface
                    .set_position(bar.x() - screen.x(), bar.y() - screen.y());
                arm.viewport
                    .set_destination(bar.width() as i32, bar.height() as i32);
                arm
            })
            .collect();
        let clock = clock_rect.map(|b| {
            let overlay = new_overlay();
            overlay
                .subsurface
                .set_position(b.x() - screen.x(), b.y() - screen.y());
            overlay.viewport.set_destination(WIDTH, HEIGHT);
            overlay
        });
        queue.roundtrip(&mut app)?;
        Ok(Some(Self {
            queue,
            app,
            index,
            target,
            parent,
            shm,
            marks,
            clock,
            visible: None,
        }))
    }

    pub fn has_clock(&self) -> bool {
        self.clock.is_some()
    }

    pub fn update(&mut self, seconds: Option<u64>) -> Result<()> {
        let next = seconds.map(|t| if self.clock.is_some() { t } else { 0 });
        if next == self.visible {
            return Ok(());
        }
        let s = self.target.screen;
        let qh = self.queue.handle();
        if let Some(t) = next {
            if self.visible.is_none() {
                // Stretch one premultiplied BGRA pixel per arm, never a full-screen bitmap.
                for arm in &mut self.marks {
                    arm.upload(&qh, &self.shm, (1, 1), &[83, 73, 195, 195])?;
                    arm.commit();
                }
            }
            if let Some(clock) = &mut self.clock {
                let image = clock_image(t)?;
                clock.upload(
                    &qh,
                    &self.shm,
                    (image.width(), image.height()),
                    image.data(),
                )?;
                clock.commit();
            }
        } else {
            for arm in &mut self.marks {
                arm.hide();
            }
            if let Some(clock) = &mut self.clock {
                clock.hide();
            }
        }
        self.parent.commit();
        self.queue.roundtrip(&mut self.app)?;
        ensure!(
            !self.app.quit
                && self.app.size == Some((s.width(), s.height()))
                && self.app.outputs[self.index].1.bounds() == Some(s),
            "recording output changed"
        );
        self.visible = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_moves_outside_the_region_or_disappears() {
        let screen = IntRect::from_xywh(-800, -50, 800, 500).unwrap();
        let layout = |x, y, w, h| Target {
            screen,
            region: IntRect::from_xywh(x - 800, y - 50, w, h).unwrap(),
        };
        for (target, expected) in [
            (layout(80, 60, 400, 260), (228, 18)),
            (layout(80, 0, 400, 260), (228, 272)),
            (layout(0, 0, 400, 500), (412, 235)),
            (layout(400, 0, 400, 500), (284, 235)),
            (layout(0, 70, 10, 20), (0, 28)),
        ] {
            let clock = target.clock().unwrap();
            assert_eq!((clock.x() + 800, clock.y() + 50), expected);
            assert!(screen.contains(&clock));
            assert!(clock.intersect(&target.region).is_none());
        }
        let full = layout(0, 0, 800, 500);
        assert!(full.corners().is_empty() && full.clock().is_none());
        assert!(layout(10, 10, 780, 480).clock().is_none());
    }

    #[test]
    fn corner_arms_keep_a_gap_even_when_clipped() {
        let screen = IntRect::from_xywh(0, 0, 800, 500).unwrap();
        for margin in [0, 1, 4, 5, 6, 7, 50] {
            for (w, h) in [(1, 1), (32, 20), (800 - 2 * margin, 500 - 2 * margin)] {
                let region = IntRect::from_xywh(margin as i32, margin as i32, w, h).unwrap();
                let bars = Target { screen, region }.corners();
                if margin >= 6 {
                    assert_eq!(bars.len(), 8);
                }
                for bar in bars {
                    assert!(screen.contains(&bar));
                    assert!(region.make_outset(4, 4).unwrap().intersect(&bar).is_none());
                }
            }
        }
    }

    #[test]
    fn timer_shows_hours_minutes_and_seconds() {
        assert_eq!(elapsed(3661), "01:01:01");
        let zero = clock_image(0).unwrap();
        assert_eq!((zero.width(), zero.height()), (208, 60));
        assert_ne!(zero.data(), clock_image(1).unwrap().data());
    }

    #[test]
    fn hud_config_toggles_timer_and_corners_independently() {
        let target = Target {
            screen: IntRect::from_xywh(0, 0, 800, 500).unwrap(),
            region: IntRect::from_xywh(80, 60, 400, 260).unwrap(),
        };
        let (corners, clock) = target.layout(HudConfig {
            timer: true,
            corners: true,
        });
        assert_eq!(corners.len(), 8);
        assert!(clock.is_some());

        let (corners, clock) = target.layout(HudConfig {
            timer: true,
            corners: false,
        });
        assert!(corners.is_empty());
        assert!(clock.is_some());

        let (corners, clock) = target.layout(HudConfig {
            timer: false,
            corners: true,
        });
        assert_eq!(corners.len(), 8);
        assert!(clock.is_none());

        let (corners, clock) = target.layout(HudConfig {
            timer: false,
            corners: false,
        });
        assert!(corners.is_empty());
        assert!(clock.is_none());
    }
}
