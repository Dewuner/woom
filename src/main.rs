mod annotations;
mod capture;
mod export;
mod output;
mod overlay;
mod panel;
mod selection;
mod spotlight;
mod view;

use std::time::{Duration, Instant};

use annotations::{Annotations, Tool};
use anyhow::{Context, Result, ensure};
use selection::Selection;
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry, wl_seat,
        wl_shm::WlShm, wl_subcompositor::WlSubcompositor, wl_surface,
    },
};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self as layer, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

#[derive(Default)]
struct App {
    outputs: Vec<(wl_output::WlOutput, output::Rect)>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    focus_lost: bool,
    capture: capture::Capture,
    size: Option<(u32, u32)>,
    pointer: Option<wl_pointer::WlPointer>,
    crosshair: Option<overlay::Crosshair>,
    cursor: (f64, f64),
    style: overlay::CursorStyle,
    help: bool,
    palette_until: Option<Instant>,
    camera: view::Camera,
    spotlight: spotlight::Spotlight,
    ctrl: bool,
    shift: bool,
    arrow: bool,
    line: bool,
    rectangle: bool,
    circle: bool,
    selection: Selection,
    copy: Option<CopyAction>,
    annotations: Annotations,
    frame_pending: bool,
    quit: bool,
}

impl App {
    fn tool(&self) -> Tool {
        if self.arrow {
            Tool::Arrow
        } else if self.line {
            Tool::Line
        } else if self.rectangle {
            Tool::Rectangle
        } else if self.circle && self.shift {
            Tool::Circle
        } else if self.circle {
            Tool::Ellipse
        } else {
            Tool::Pen
        }
    }
}

enum CopyAction {
    Stay,
    Exit,
}

fn main() -> Result<()> {
    let mut app = App::default();
    let mut args = std::env::args_os().skip(1);
    if let Some(arg) = args.next() {
        ensure!(
            arg == "--region" && args.next().is_none(),
            "usage: woom [--region]"
        );
        app.selection = Selection::Waiting;
    }
    let conn = Connection::connect_to_env().context("cannot connect to Wayland")?;
    let (globals, mut queue) = registry_queue_init::<App>(&conn)?;
    let qh = queue.handle();

    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 4..=4, ())?;
    let shell: ZwlrLayerShellV1 = globals
        .bind(&qh, 1..=1, ())
        .context("layer shell unavailable")?;
    let viewporter: wp_viewporter::WpViewporter = globals
        .bind(&qh, 1..=1, ())
        .context("viewporter unavailable")?;
    let _seat: wl_seat::WlSeat = globals.bind(&qh, 5..=5, ()).context("no Wayland seat")?;
    let output = app.cursor_output(&globals, &mut queue)?;
    ensure!(app.keyboard.is_some(), "no keyboard available for Esc");

    // Capture before mapping the layer so the snapshot cannot include itself.
    let shm: WlShm = globals.bind(&qh, 1..=1, ())?;
    let (buffer, original) = app.snapshot(&globals, &mut queue, &output, &shm)?;
    app.crosshair = Some(overlay::Crosshair::new(&qh, &compositor));
    let mut cursor_look = None;
    let surface = compositor.create_surface(&qh, ());
    let transform = app.capture.transform.context("missing frame transform")?;
    surface.set_buffer_transform(transform);
    let (w, h) = app.capture.size;
    use wl_output::Transform;
    let pixels = match transform {
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270 => (h, w),
        _ => (w, h),
    };
    let viewport = viewporter.get_viewport(&surface, &qh, ());
    let layer = shell.get_layer_surface(
        &surface,
        Some(&output),
        Layer::Overlay,
        "woom".into(),
        &qh,
        (),
    );
    layer.set_anchor(Anchor::all());
    layer.set_size(0, 0);
    layer.set_exclusive_zone(-1);
    layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    surface.commit();

    let subcompositor: WlSubcompositor = globals
        .bind(&qh, 1..=1, ())
        .context("subsurfaces unavailable")?;
    let new_layer =
        || overlay::Overlay::new(&qh, &compositor, &subcompositor, &viewporter, &surface);
    let mut ink = new_layer();
    let mut light = new_layer();
    let mut shade = new_layer();
    let mut panel_layer = new_layer();
    let mut last_panel = None;
    let mut last_selection = Selection::Full;
    let mut drawn = (None, app.camera.view);
    let mut last_mask = None;
    let mut last_cursor = app.cursor;
    while !app.quit {
        // Only the palette has a deadline. Sleep until input or expiry without requesting frames.
        if let Some(end) = app.palette_until {
            use rustix::event::{PollFd, PollFlags, poll};
            queue.flush()?;
            let timeout = end.saturating_duration_since(Instant::now()).try_into()?;
            match poll(&mut [PollFd::new(&conn, PollFlags::IN)], Some(&timeout)) {
                Ok(0) => app.palette_until = None,
                Err(rustix::io::Errno::INTR) => continue,
                result => {
                    result?;
                    queue.blocking_dispatch(&mut app)?;
                }
            }
        } else {
            queue.blocking_dispatch(&mut app)?;
        }
        ensure!(app.keyboard.is_some(), "keyboard disconnected");
        // A monitor change can return keyboard focus in the same event batch.
        if app.quit || app.focus_lost {
            break;
        }
        let Some(size @ (width, height)) = app.size else {
            continue;
        };
        ensure!(width > 0 && height > 0, "invalid layer dimensions");
        if let Some(action) = app.copy.take() {
            match app.copy_image(&original, size, pixels) {
                Ok(()) if matches!(action, CopyAction::Exit) => break,
                Ok(()) => (),
                Err(e) => export::report_error(&e),
            }
        }
        let color = app.annotations.color;
        let look = (app.style, color);
        if cursor_look != Some(look) {
            app.crosshair.as_mut().unwrap().update(
                &qh,
                &shm,
                app.style,
                annotations::COLORS[color],
            )?;
            cursor_look = Some(look);
        }
        let panel = app.panel(Instant::now()).map(|kind| (kind, color, size));
        let panel_changed = panel != last_panel;
        let mask = app.spotlight.mask(size);
        let center = app.spotlight.center(app.cursor);
        let resized = drawn.0 != app.size;
        let rebuild = last_mask != mask || (resized && mask.is_some());
        let moved = mask.is_some() && last_cursor != center;
        let selection_changed =
            last_selection != app.selection || (resized && app.selection != Selection::Full);
        let animate = app.camera.animating() || app.spotlight.animating();
        let view_changed = drawn != (app.size, app.camera.view);
        let redraw_ink = app.annotations.needs_redraw(view_changed);
        if app.frame_pending
            || !(animate
                || rebuild
                || moved
                || view_changed
                || redraw_ink
                || selection_changed
                || panel_changed)
        {
            continue;
        }
        if resized {
            viewport.set_destination(width.try_into()?, height.try_into()?);
            surface.attach(Some(&buffer), 0, 0);
        }
        if animate || moved || redraw_ink || selection_changed {
            surface.frame(&qh, ());
            app.frame_pending = true;
        }
        if redraw_ink {
            app.annotations
                .draw(&mut ink, &qh, &shm, app.camera.view, size, pixels)?;
        }
        if rebuild || moved {
            light.update_spotlight(&qh, &shm, size, mask, center, rebuild)?;
            last_mask = mask;
            last_cursor = center;
        }
        if selection_changed {
            app.selection.draw(&mut shade, &qh, &shm, size)?;
            last_selection = app.selection;
        }
        if panel_changed {
            match panel {
                Some((kind, _, _)) => kind.draw(&mut panel_layer, &qh, &shm, size, color)?,
                None => panel_layer.hide(),
            }
            last_panel = panel;
        }
        if view_changed {
            let (x, y, w, h) = app.camera.view.source(pixels);
            viewport.set_source(x, y, w, h);
            surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
            drawn = (app.size, app.camera.view);
        }
        surface.commit();
    }
    Ok(())
}

impl Dispatch<wl_callback::WlCallback, ()> for App {
    fn event(
        app: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        app.frame_pending = false;
        let now = Instant::now();
        app.camera.advance(now);
        app.spotlight.advance(now);
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for App {
    fn event(
        app: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: layer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            layer::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                app.size = Some((width, height));
            }
            layer::Event::Closed => app.quit = true,
            _ => (),
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for App {
    fn event(
        app: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if !caps.contains(wl_seat::Capability::Keyboard) {
                if let Some(keyboard) = app.keyboard.take() {
                    keyboard.release();
                }
            } else if app.keyboard.is_none() {
                app.keyboard = Some(seat.get_keyboard(qh, ()));
            }
            if !caps.contains(wl_seat::Capability::Pointer) {
                if let Some(pointer) = app.pointer.take() {
                    pointer.release();
                }
                app.camera.cancel_drag();
                app.annotations.cancel();
                app.selection.cancel_drag();
            } else if app.pointer.is_none() {
                app.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for App {
    fn event(
        app: &mut Self,
        pointer: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_pointer::{Axis, ButtonState, Event};
        const BTN_LEFT: u32 = 0x110;
        const BTN_RIGHT: u32 = 0x111;
        let Some((width, height)) = app.size else {
            return;
        };
        match event {
            Event::Enter {
                serial,
                surface_x,
                surface_y,
                ..
            } => {
                app.cursor = (surface_x / f64::from(width), surface_y / f64::from(height));
                if let Some(crosshair) = &app.crosshair {
                    crosshair.show(pointer, serial);
                }
            }
            Event::Motion {
                time,
                surface_x,
                surface_y,
            } => {
                let x = surface_x / f64::from(width);
                let y = surface_y / f64::from(height);
                app.camera.drag(x - app.cursor.0, y - app.cursor.1, time);
                app.cursor = (x, y);
                if let Selection::Drag(_, end) = &mut app.selection {
                    *end = app.cursor;
                }
                app.annotations
                    .extend(app.camera.view.image_point(app.cursor));
            }
            Event::Leave { .. } => {
                app.camera.cancel_drag();
                app.annotations.cancel();
                app.selection.cancel_drag();
            }
            Event::Button {
                button: BTN_LEFT,
                state: WEnum::Value(state),
                ..
            } if app.selection.selecting() => match state {
                ButtonState::Pressed => app.selection = Selection::Drag(app.cursor, app.cursor),
                ButtonState::Released => app.selection.finish((width, height)),
                _ => (),
            },
            Event::Button { .. } | Event::Axis { .. } if app.selection.selecting() => {}
            Event::Button {
                button: BTN_RIGHT,
                state: WEnum::Value(state),
                ..
            } => match state {
                ButtonState::Pressed => {
                    app.camera.stop();
                    let tool = app.tool();
                    app.annotations
                        .begin(tool, app.camera.view.image_point(app.cursor));
                    app.annotations.set_snap(app.shift);
                }
                ButtonState::Released => app.annotations.finish(),
                _ => (),
            },
            Event::Button {
                button: BTN_LEFT,
                state: WEnum::Value(state),
                time,
                ..
            } => match state {
                ButtonState::Pressed if !app.annotations.drawing() => app.camera.press(time),
                ButtonState::Released => app.camera.release(time, Instant::now()),
                _ => (),
            },
            Event::Axis {
                axis: WEnum::Value(Axis::VerticalScroll),
                value,
                ..
            } => {
                if app.ctrl && app.spotlight.enabled() {
                    app.spotlight.resize(value, (width, height), Instant::now());
                } else if !app.annotations.drawing() {
                    app.camera.scroll(app.cursor, value, Instant::now());
                }
            }
            _ => (),
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for App {
    fn event(
        app: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        const KEY_ESC: u32 = 1;
        const KEY_1: u32 = 2;
        const KEY_6: u32 = 7;
        const KEY_0: u32 = 11;
        const KEY_TAB: u32 = 15;
        const KEY_R: u32 = 19;
        const KEY_Y: u32 = 21;
        const KEY_U: u32 = 22;
        const KEY_ENTER: u32 = 28;
        const KEY_A: u32 = 30;
        const KEY_S: u32 = 31;
        const KEY_D: u32 = 32;
        const KEY_F: u32 = 33;
        const KEY_Z: u32 = 44;
        const KEY_C: u32 = 46;
        const KEY_SLASH: u32 = 53;
        const KEY_SPACE: u32 = 57;
        // shortcut: standard XKB Control bit, resolve by name for custom modifier maps.
        const CONTROL: u32 = 1 << 2;
        match event {
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                ..
            } => {
                let modifiers = mods_depressed | mods_latched | mods_locked;
                app.ctrl = modifiers & CONTROL != 0;
                app.shift = modifiers & 1 != 0;
                app.annotations.set_snap(app.shift);
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(state),
                ..
            } => {
                let pressed = state == wl_keyboard::KeyState::Pressed;
                match key {
                    KEY_1..=KEY_6 if pressed && !app.ctrl && !app.shift => {
                        app.annotations.color = (key - KEY_1) as usize;
                        if !app.help {
                            app.palette_until = Some(Instant::now() + Duration::from_millis(1200));
                        }
                    }
                    KEY_TAB if pressed => app.style = app.style.next(),
                    KEY_SLASH if pressed && app.shift => {
                        app.help = !app.help;
                        app.palette_until = None;
                    }
                    KEY_ESC if pressed && app.help => app.help = false,
                    KEY_D => app.line = pressed,
                    KEY_A => app.arrow = pressed,
                    KEY_C => app.circle = pressed,
                    KEY_R if pressed && app.ctrl => app.annotations.redo(),
                    KEY_R => app.rectangle = pressed,
                    KEY_U if pressed && !app.ctrl => app.annotations.undo(),
                    KEY_Z if pressed && app.ctrl => app.annotations.undo(),
                    KEY_F if pressed => app.spotlight.toggle(Instant::now()),
                    KEY_SPACE if pressed => app.spotlight.toggle_lock(app.cursor),
                    KEY_S if pressed && !app.ctrl => {
                        app.camera.stop();
                        app.annotations.cancel();
                        app.copy = None;
                        app.selection = Selection::Waiting;
                    }
                    KEY_Y | KEY_ENTER if pressed && !app.ctrl && !app.selection.selecting() => {
                        app.copy = Some(if key == KEY_Y {
                            CopyAction::Stay
                        } else {
                            CopyAction::Exit
                        });
                    }
                    KEY_0 if pressed => {
                        app.annotations.cancel();
                        app.camera = view::Camera::default();
                    }
                    KEY_ESC if pressed => app.quit = true,
                    _ => (),
                }
            }
            wl_keyboard::Event::Leave { .. } => app.focus_lost = true,
            wl_keyboard::Event::Enter { keys, .. } => {
                app.focus_lost = false;
                let (held, _) = keys.as_chunks::<4>();
                app.line = held.contains(&KEY_D.to_ne_bytes());
                app.arrow = held.contains(&KEY_A.to_ne_bytes());
                app.rectangle = held.contains(&KEY_R.to_ne_bytes());
                app.circle = held.contains(&KEY_C.to_ne_bytes());
            }
            _ => (),
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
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

delegate_noop!(App: ignore wl_compositor::WlCompositor);
delegate_noop!(App: ignore wl_surface::WlSurface);
delegate_noop!(App: ignore ZwlrLayerShellV1);
delegate_noop!(App: ignore wp_viewporter::WpViewporter);
delegate_noop!(App: ignore wp_viewport::WpViewport);
