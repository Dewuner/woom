use std::{env, os::unix::net::UnixStream, process::Command, thread::sleep, time::Duration};

use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_pointer::{Axis, ButtonState},
        wl_registry,
    },
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

struct Device;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Device {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Device: ZwlrVirtualPointerManagerV1);
delegate_noop!(Device: ZwlrVirtualPointerV1);

#[test]
#[ignore = "started by integration scripts inside a private Sway session"]
fn virtual_pointer() {
    assert_eq!(env::var("WLR_BACKENDS").unwrap(), "headless");
    let conn = Connection::from_socket(UnixStream::connect("./wayland-1").unwrap()).unwrap();
    let (globals, mut queue) = registry_queue_init::<Device>(&conn).unwrap();
    let manager: ZwlrVirtualPointerManagerV1 = globals.bind(&queue.handle(), 1..=1, ()).unwrap();
    let pointer = manager.create_virtual_pointer(None, &queue.handle(), ());
    let target = env::var("TARGET").unwrap();
    let (x, y, scale) = match target.as_str() {
        "1" => (200, 100, "1.8"),
        "2" => (960, 96, "1"),
        _ => unreachable!(),
    };
    let capture = |path, delay_ms, cursor: bool| {
        conn.roundtrip().unwrap();
        sleep(Duration::from_millis(delay_ms));
        let mut grim = Command::new("grim");
        if cursor {
            grim.arg("-c");
        }
        assert!(
            grim.args([
                "-t",
                "ppm",
                "-s",
                scale,
                "-o",
                &format!("HEADLESS-{target}"),
                path
            ])
            .status()
            .unwrap()
            .success()
        );
    };
    let snapshot = |path, delay_ms| capture(path, delay_ms, false);
    let move_to = |px, py| {
        pointer.motion_absolute(100, px, py, 1440, 500);
        pointer.frame();
    };
    // Headless Sway composites the software cursor even without grim -c.
    // Park it on the other output for pixel-exact comparisons.
    let park = || move_to(if target == "1" { 960 } else { 200 }, 100);
    queue.roundtrip(&mut Device).unwrap();
    move_to(x, y);
    conn.roundtrip().unwrap();
    // Let Woom bind the newly advertised pointer before scrolling.
    sleep(Duration::from_millis(80));
    if env::var_os("RECORD_MOTION").is_some() {
        for i in 0..100 {
            move_to(x + 4 * i, y);
            conn.roundtrip().unwrap();
            sleep(Duration::from_millis(10));
        }
        return;
    }
    let width_test = env::var_os("WIDTH").is_some();
    let record_test = env::var_os("RECORD").is_some();
    if record_test || width_test || env::var_os("INK").is_some() || env::var_os("REGION").is_some()
    {
        let wait_key = |key: u32, count: usize| {
            let suffix = format!(", {key}, 1)");
            for _ in 0..200 {
                let log = std::fs::read_to_string("client.log").unwrap();
                if log
                    .lines()
                    .filter(|s| {
                        s.contains("wl_keyboard@") && s.contains(".key,") && s.ends_with(&suffix)
                    })
                    .count()
                    >= count
                {
                    return;
                }
                sleep(Duration::from_millis(10));
            }
            panic!("missing key {key} press {count}");
        };
        let offset = if target == "1" { 0 } else { 800 };
        let drag = |button, points: &[(u32, u32)]| {
            for (i, &(px, py)) in points.iter().enumerate() {
                move_to(offset + px, py);
                if i == 0 {
                    pointer.button(100, button, ButtonState::Pressed);
                    pointer.frame();
                }
            }
            pointer.button(150, button, ButtonState::Released);
            pointer.frame();
            park();
        };
        let draw = |points: &[(u32, u32)]| drag(0x111, points);
        if record_test {
            let start = if target == "1" {
                (480, 320)
            } else {
                (481, 321)
            };
            drag(0x110, &[start, (80, 60)]);
            conn.roundtrip().unwrap();
            return;
        }
        let middle_click = || {
            pointer.button(900, 0x112, ButtonState::Pressed);
            pointer.frame();
            pointer.button(910, 0x112, ButtonState::Released);
            pointer.frame();
            conn.roundtrip().unwrap();
        };
        if width_test {
            wait_key(17, 1); // W
            snapshot("initial.ppm", 100);
            pointer.axis_discrete(200, Axis::VerticalScroll, -10., -1);
            pointer.frame();
            snapshot("up.ppm", 100);
            middle_click();
            snapshot("restored.ppm", 100);
            pointer.axis_discrete(950, Axis::VerticalScroll, -80., -8);
            pointer.frame();
            snapshot("thick.ppm", 120);
            wait_key(34, 1); // F1 after releasing W
            snapshot("lingering.ppm", 150);
            snapshot("expired.ppm", 900);
            wait_key(32, 1); // D
            draw(&[(140, 240), (500, 240)]);
            snapshot("stroke.ppm", 140);
            wait_key(17, 2);
            snapshot("over-ink.ppm", 100);
            return;
        }
        if env::var_os("REGION").is_some() {
            wait_key(31, 1);
            drag(0x110, &[(480, 320), (80, 60)]);
            snapshot("selected.ppm", 120);
            wait_key(46, 1);
            draw(&[(120, 100), (260, 180)]);
            snapshot("ellipse.ppm", 100);
            wait_key(22, 1);
            snapshot("undone.ppm", 100);
            wait_key(19, 1);
            snapshot("redone.ppm", 100);
            move_to(offset + 190, 140);
            conn.roundtrip().unwrap();
            wait_key(57, 1);
            move_to(offset + 450, 280);
            snapshot("locked.ppm", 100);
            if target == "1" {
                wait_key(18, 1); // E
            } else {
                wait_key(34, 1); // F1 with Shift
                middle_click();
            }
            wait_key(15, 1);
            capture("dot.ppm", 80, true);
            wait_key(46, 2);
            draw(&[(280, 140), (350, 170)]);
            snapshot("circle.ppm", 110);
            wait_key(if target == "1" { 32 } else { 18 }, 1);
            move_to(offset + 100, 240);
            pointer.button(200, 0x111, ButtonState::Pressed);
            pointer.frame();
            move_to(offset + 300, 280);
            snapshot("free-line.ppm", 100);
            // Shift changes the preview while the pointer is stationary.
            snapshot("snapped-line.ppm", 420);
            if target == "2" {
                middle_click(); // Ignored during a stroke.
            }
            pointer.button(800, 0x111, ButtonState::Released);
            pointer.frame();
            conn.roundtrip().unwrap();
            if target == "2" {
                wait_key(35, 1); // F2 after releasing Shift
                middle_click();
            }
            return;
        }
        wait_key(11, 2);
        draw(&[(80, 200), (120, 160), (160, 200)]);
        snapshot("pen.ppm", 110);
        move_to(offset + 220, 150);
        conn.roundtrip().unwrap();
        wait_key(30, 1);
        capture("cursor-arrow.ppm", 40, true);
        draw(&[(220, 150), (300, 150)]);
        snapshot("arrow.ppm", 110);
        wait_key(19, 1);
        draw(&[(480, 300), (360, 220)]);
        snapshot("rectangle.ppm", 110);
        move_to(offset + 360, 220);
        pointer.axis_discrete(200, Axis::VerticalScroll, -10.0, -1);
        pointer.frame();
        snapshot("ink-zoom.ppm", 260);
        pointer.button(500, 0x110, ButtonState::Pressed);
        pointer.motion(525, 20.0, 10.0);
        pointer.button(650, 0x110, ButtonState::Released);
        pointer.frame();
        snapshot("ink-pan.ppm", 120);
        park();
        conn.roundtrip().unwrap();
        wait_key(11, 3);
        snapshot("ink-reset.ppm", 110);
        for (index, path) in ["undo1.ppm", "undo2.ppm", "undo3.ppm"]
            .into_iter()
            .enumerate()
        {
            wait_key(44, index + 1);
            snapshot(path, 110);
        }
        return;
    }
    if env::var_os("LIGHT").is_some() {
        snapshot("spot.ppm", 160);
        capture("cursor-spot.ppm", 0, true);
        pointer.axis_discrete(2, Axis::VerticalScroll, -10.0, -1);
        pointer.frame();
        snapshot("larger.ppm", 260);
        pointer.motion(3, 280.0, 100.0);
        pointer.frame();
        snapshot("moved.ppm", 120);
        pointer.motion_absolute(4, x, y, 1440, 500);
        pointer.frame();
        sleep(Duration::from_millis(740));
        pointer.axis_discrete(5, Axis::VerticalScroll, -10.0, -1);
        pointer.frame();
        snapshot("lit-zoom.ppm", 260);
        return;
    }
    capture("cursor.ppm", 0, true);
    pointer.axis_discrete(2, Axis::VerticalScroll, -10.0, -1);
    pointer.frame();
    snapshot("zooming.ppm", 60);
    park();
    snapshot("zoom.ppm", 190);
    move_to(x, y);

    // Hold still before releasing, then move with no button down.
    pointer.button(300, 0x110, ButtonState::Pressed);
    pointer.frame();
    pointer.motion(340, 20.0, 10.0);
    pointer.frame();
    pointer.button(450, 0x110, ButtonState::Released);
    pointer.frame();
    pointer.motion(460, 40.0, 20.0);
    pointer.frame();
    snapshot("drag.ppm", 90);

    // Flick left and release while moving.
    pointer.button(500, 0x110, ButtonState::Pressed);
    pointer.frame();
    pointer.motion(525, -10.0, 0.0);
    pointer.frame();
    pointer.button(527, 0x110, ButtonState::Released);
    pointer.frame();
    snapshot("glide.ppm", 390);
    pointer.axis_discrete(950, Axis::VerticalScroll, 10.0, 1);
    pointer.frame();
    park();
    snapshot("out.ppm", 260);
    move_to(x, y);
    pointer.axis_discrete(1250, Axis::VerticalScroll, -10.0, -1);
    pointer.frame();
    snapshot("again.ppm", 250);
}
