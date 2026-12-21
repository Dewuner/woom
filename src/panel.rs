use crate::{
    App, Tool,
    annotations::{Annotations, COLORS, Width},
    bindings::{Bindings, Key, Trigger},
    overlay::Overlay,
};
use anyhow::Result;
use std::time::Instant;
use tiny_skia::{FillRule, IntRect, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};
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
    Width(Width),
}

impl App {
    pub fn panel(&self, now: Instant) -> Option<Panel> {
        if self.width_held {
            Some(Panel::Width(self.annotations.width))
        } else if let Some((deadline, panel)) = self.notice
            && now < deadline
        {
            Some(panel)
        } else if self.help {
            Some(Panel::Help {
                tool: self
                    .annotations
                    .preview_tool()
                    .unwrap_or_else(|| self.tool()),
                shift: self.shift,
                spotlight: self.spotlight.enabled(),
                locked: self.spotlight.is_locked(),
            })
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

fn width_image(width: Width, color: usize) -> Result<Pixmap> {
    const TRACK_Y: f32 = 133.;
    let atlas = Pixmap::decode_png(include_bytes!("../assets/width.png"))?;
    let height = atlas.height() - 48; // The bottom row holds the percentage digits.
    let mut image = atlas
        .clone_rect(IntRect::from_xywh(0, 0, atlas.width(), height).unwrap())
        .unwrap();
    for (i, digit) in width.0.to_string().bytes().rev().enumerate() {
        let left = 28 * i32::from(digit - b'0');
        let glyph = atlas
            .clone_rect(IntRect::from_xywh(left, height as i32, 28, 48).unwrap())
            .unwrap();
        image.draw_pixmap(
            485 - 23 * i as i32,
            174,
            glyph.as_ref(),
            &Default::default(),
            Transform::identity(),
            None,
        );
    }
    let fraction = f32::from(width.0 - Width::MIN) / f32::from(Width::MAX - Width::MIN);
    let x = 24. + fraction * 240.;
    let scale = Transform::from_scale(2., 2.);
    let mut paint = Paint::default();
    paint.set_color_rgba8(118, 231, 212, 255);
    let mut bar = PathBuilder::new();
    bar.move_to(24., TRACK_Y);
    bar.line_to(x, TRACK_Y);
    image.stroke_path(
        &bar.finish().unwrap(),
        &paint,
        &Stroke {
            width: 5.,
            line_cap: LineCap::Round,
            ..Default::default()
        },
        scale,
        None,
    );
    for (radius, rgb) in [(7., [18, 20, 33]), (5., [118, 231, 212])] {
        paint.set_color_rgba8(rgb[0], rgb[1], rgb[2], 255);
        image.fill_path(
            &PathBuilder::from_circle(x, TRACK_Y, radius).unwrap(),
            &paint,
            FillRule::Winding,
            scale,
            None,
        );
    }
    // Convert the panel before drawing the sample with the same BGRA renderer as real ink.
    for pixel in image.data_mut().as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let mut line = PathBuilder::new();
    line.move_to(26., 52.);
    line.line_to(262., 52.);
    Annotations::stroke(&mut image, &[(color, line.finish().unwrap(), width)], scale);
    Ok(image)
}

impl Panel {
    fn image(self, selected: usize, b: &Bindings) -> Result<Pixmap> {
        // Composite at 2x in RGBA before conversion to wl_shm.
        let mut image = Pixmap::decode_png(match self {
            Self::Help { .. } => include_bytes!("../assets/help.png"),
            Self::Width(width) => return width_image(width, selected),
            Self::Palette => include_bytes!("../assets/palette.png"),
        })?;
        if let Self::Help {
            tool,
            shift,
            spotlight,
            locked,
        } = self
        {
            let atlas = Pixmap::decode_png(include_bytes!("../assets/keys.png"))?;
            // Each 56 × 22 logical cell contains a centered keycap at 2x.
            let mut stamp = |row: u32, x: usize, y: usize, highlight_width: Option<usize>| {
                let start = row as usize * 112 * 44 * 4;
                let sprite =
                    tiny_skia::PixmapRef::from_bytes(&atlas.data()[start..], 112, 44).unwrap();
                image.draw_pixmap(
                    2 * x as i32 - 56,
                    2 * y as i32 - 22,
                    sprite,
                    &Default::default(),
                    Transform::identity(),
                    None,
                );
                if let Some(width) = highlight_width {
                    highlight(&mut image, x, y, width);
                }
            };
            // The last three atlas rows are symbols rather than evdev keys.
            const MIDDLE: u32 = 58;
            const PLUS: u32 = 59;
            const SLASH: u32 = 60;
            const LEFT: usize = 23;
            for (triggers, y) in [(&b.copy, 794), (&b.copy_exit, 822)] {
                let mut x = LEFT;
                let mut place = |row, width| {
                    stamp(row, x + width / 2, y, None);
                    x += width;
                };
                let key = triggers.iter().find(|t| matches!(t, Trigger::Keyboard(_)));
                if let Some(Trigger::Keyboard(key)) = key {
                    place(key.code(), key.width());
                }
                let mut separate = key.is_some();
                for shift in [true, false] {
                    if triggers.contains(&Trigger::Middle { shift }) {
                        if separate {
                            place(SLASH, 16);
                        }
                        if shift {
                            place(Key::SHIFT.code(), Key::SHIFT.width());
                            place(PLUS, 16);
                        }
                        place(MIDDLE, 20);
                        separate = true;
                    }
                }
            }
            let mut cap = |key: Key, left, y, active: bool| {
                let width = key.width();
                stamp(key.code(), left + width / 2, y, active.then_some(width));
            };
            cap(Key::QUESTION, 279, 26, false);
            cap(Key::ESC, 325, 26, false);
            for (key, y, active) in [
                (b.reset, 162, false),
                (b.cursor, 190, false),
                (b.spotlight, 250, spotlight),
                (b.lock, 278, locked),
                (Key::CTRL, 306, false),
                (b.arrow, 394, tool == Tool::Arrow),
                (b.line, 422, tool == Tool::Line),
                (b.rectangle, 450, tool == Tool::Rectangle),
                (b.ellipse, 478, tool == Tool::Ellipse),
                (Key::SHIFT, 506, tool == Tool::Circle),
                (
                    Key::SHIFT,
                    534,
                    shift && matches!(tool, Tool::Arrow | Tool::Line),
                ),
                (b.undo, 678, false),
                (Key::CTRL, 706, false),
                (b.region, 766, false),
                (Key::ESC, 850, false),
            ] {
                cap(key, LEFT, y, active);
            }
            cap(b.ellipse, 95, 506, tool == Tool::Circle);
            cap(Key::CTRL, 67, 678, false);
            cap(b.ctrl_undo, 131, 678, false);
            cap(b.ctrl_redo, 87, 706, false);

            let color_y = if let Some(key) = b.stroke_width {
                cap(key, LEFT, 562, false);
                cap(key, LEFT, 590, false);
                618.
            } else {
                // Omit both width rows when a legacy binding occupies the default key.
                let stride = image.width() as usize * 4;
                image
                    .data_mut()
                    .copy_within(2 * 604 * stride.., 2 * 548 * stride);
                image = image
                    .clone_rect(
                        IntRect::from_xywh(0, 0, image.width(), image.height() - 112).unwrap(),
                    )
                    .unwrap();
                562.
            };

            let mut paint = Paint::default();
            paint.set_color_rgba8(238, 242, 255, 255);
            let ring =
                PathBuilder::from_circle(35. + 29. * selected as f32, color_y, 12.5).unwrap();
            image.stroke_path(
                &ring,
                &paint,
                &Stroke {
                    width: 1.5,
                    ..Default::default()
                },
                Transform::from_scale(2., 2.),
                None,
            );
        } else {
            let mut paint = Paint::default();
            for (i, [r, g, b]) in COLORS.into_iter().enumerate() {
                let x = 80. + 80. * i as f32;
                let mut circle = |radius, [r, g, b]: [u8; 3]| {
                    paint.set_color_rgba8(r, g, b, 255);
                    image.fill_path(
                        &PathBuilder::from_circle(x, 54., radius).unwrap(),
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
        bindings: &Bindings,
    ) -> Result<()> {
        let image = self.image(selected, bindings)?;
        let margin = 24.min(w / 16).min(h / 16);
        let scale = 0.5_f64
            .min(f64::from(w - 2 * margin) / f64::from(image.width()))
            .min(f64::from(h - 2 * margin) / f64::from(image.height()));
        let width = (f64::from(image.width()) * scale).round().max(1.) as u32;
        let height = (f64::from(image.height()) * scale).round().max(1.) as u32;
        let (x, y) = match self {
            Self::Help { .. } => (w - width - margin, margin),
            Self::Width(_) => ((w - width) / 2, (h - height) / 2),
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
    let active = help.image(2, &app.bindings).unwrap();
    app.line = false;
    let idle = app
        .panel(Instant::now())
        .unwrap()
        .image(2, &app.bindings)
        .unwrap();
    for (x, y) in [(27, 422), (27, 534)] {
        assert!(active.pixel(2 * x, 2 * y).unwrap().green() > 200);
        assert!(idle.pixel(2 * x, 2 * y).unwrap().green() < 100);
    }
    let palette = Panel::Palette.image(2, &app.bindings).unwrap();
    for (image, y, x0, step, ring) in [(active, 1236, 70, 58, 25), (palette, 54, 80, 80, 29)] {
        for (i, [r, g, b]) in COLORS.into_iter().enumerate() {
            let x = x0 + i as u32 * step;
            let p = image.pixel(x + 14, y).unwrap(); // Clear of the number on the swatch.
            assert_eq!([p.blue(), p.green(), p.red()], [r, g, b]);
            assert_eq!(image.pixel(x + ring, y).unwrap().green() > 200, i == 2);
        }
    }
}

#[test]
fn swapping_line_and_arrow_swaps_the_highlighted_glyph() {
    let mut app = App {
        help: true,
        ..Default::default()
    };
    let render = |app: &App| {
        app.panel(Instant::now())
            .unwrap()
            .image(0, &app.bindings)
            .unwrap()
    };
    app.key(30, true);
    let before = render(&app);
    app.key(30, false);
    std::mem::swap(&mut app.bindings.line, &mut app.bindings.arrow);
    app.key(30, true);
    let after = render(&app);
    let cap = |image: &Pixmap, y| {
        image
            .clone_rect(tiny_skia::IntRect::from_xywh(46, 2 * y - 20, 48, 40).unwrap())
            .unwrap()
    };
    assert_ne!(cap(&before, 394), cap(&before, 422));
    assert_eq!(cap(&before, 394), cap(&after, 422));
    assert_eq!(cap(&before, 422), cap(&after, 394));
}

#[test]
fn copy_rows_follow_the_primary_key_and_mouse_gesture() {
    let mut app = App {
        help: true,
        ..Default::default()
    };
    let panel = app.panel(Instant::now()).unwrap();
    let render = |app: &App| panel.image(0, &app.bindings).unwrap();
    let default = render(&app);
    app.bindings.copy.push(Trigger::Keyboard(Key::ENTER)); // Extra alias stays hidden.
    assert_eq!(default, render(&app));
    app.bindings
        .copy
        .retain(|t| matches!(t, Trigger::Middle { .. }));
    let mouse = render(&app);
    assert_ne!(default, mouse);
    std::mem::swap(&mut app.bindings.copy, &mut app.bindings.copy_exit);
    let swapped = render(&app);
    let row = |image: &Pixmap, y| {
        image
            .clone_rect(tiny_skia::IntRect::from_xywh(40, 2 * y - 22, 406, 44).unwrap())
            .unwrap()
    };
    assert_eq!(row(&mouse, 794), row(&swapped, 822));
    assert_eq!(row(&mouse, 822), row(&swapped, 794));

    // Even the widest key and both gestures must leave the description column clear.
    app.bindings.copy_exit = vec![app.bindings.copy[0]];
    app.bindings.copy = vec![
        Trigger::Keyboard(Key::ENTER),
        Trigger::Middle { shift: true },
        Trigger::Middle { shift: false },
    ];
    let longest = render(&app);
    assert_eq!(longest.pixel(46, 2 * 794), default.pixel(46, 2 * 794));
    assert!(longest.pixel(2 * 205, 2 * 789).unwrap().green() > 180);
    let description = IntRect::from_xywh(2 * 218, 2 * 794 - 22, 320, 44).unwrap();
    assert_eq!(
        default.clone_rect(description),
        longest.clone_rect(description)
    );
}

#[test]
fn width_panel_tracks_steps_and_expires_back_to_help() {
    let mut app = App {
        help: true,
        ..Default::default()
    };
    app.key(17, true);
    for (steps, percent) in [(-1, 125), (-20, 300), (1, 275), (30, 25)] {
        app.annotations.width.scroll(steps);
        let panel = app.panel(Instant::now()).unwrap();
        assert!(panel == Panel::Width(Width(percent)));
        let image = panel.image(0, &app.bindings).unwrap();
        assert!(image.pixel(240, 104).unwrap().blue() > 100);
        let midpoint = (Width::MIN + Width::MAX) / 2;
        assert_eq!(
            image.pixel(288, 266).unwrap().green() > 150,
            percent > midpoint
        );
    }
    app.key(17, false);
    let deadline = app.notice.unwrap().0;
    assert!(
        app.panel(deadline - std::time::Duration::from_millis(1)) == Some(Panel::Width(Width(25)))
    );
    assert!(matches!(app.panel(deadline), Some(Panel::Help { .. })));
    app.bindings.stroke_width = None;
    let legacy = app
        .panel(deadline)
        .unwrap()
        .image(0, &app.bindings)
        .unwrap();
    assert_eq!(legacy.height(), 1652);
    assert!(legacy.pixel(70 + 25, 2 * 562).unwrap().green() > 200);
}
