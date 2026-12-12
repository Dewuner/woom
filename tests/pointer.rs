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
#[ignore = "started by tests/freeze.sh inside a private Sway session"]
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
    let snapshot = |path, delay_ms| {
        conn.roundtrip().unwrap();
        sleep(Duration::from_millis(delay_ms));
        assert!(
            Command::new("grim")
                .args([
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
    queue.roundtrip(&mut Device).unwrap();
    pointer.motion_absolute(1, x, y, 1440, 500);
    pointer.frame();
    conn.roundtrip().unwrap();
    // Let Woom bind the newly advertised pointer before scrolling.
    sleep(Duration::from_millis(80));
    if env::var_os("LIGHT").is_some() {
        snapshot("spot.ppm", 160);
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
    pointer.axis_discrete(2, Axis::VerticalScroll, -10.0, -1);
    pointer.frame();
    snapshot("zooming.ppm", 60);
    snapshot("zoom.ppm", 190);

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
    snapshot("out.ppm", 260);
    pointer.axis_discrete(1250, Axis::VerticalScroll, -10.0, -1);
    pointer.frame();
    snapshot("again.ppm", 250);
}
