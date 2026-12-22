use std::time::Instant;

use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum,
    protocol::{wl_keyboard, wl_pointer, wl_seat},
};

use crate::{App, bindings, panel};

impl App {
    fn cancel_drag(&mut self) {
        self.camera.cancel_drag();
        self.annotations.cancel();
        self.selection.cancel_drag();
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
                app.cancel_drag();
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
        const BTN_MIDDLE: u32 = 0x112;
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
                app.selection.update(app.cursor);
                app.annotations
                    .extend(app.camera.view.image_point(app.cursor));
            }
            Event::Leave { .. } => {
                app.cancel_drag();
            }
            Event::Button {
                button: BTN_LEFT,
                state: WEnum::Value(state),
                ..
            } if app.selection.selecting() => match state {
                ButtonState::Pressed => app.selection.begin(app.cursor),
                ButtonState::Released => app.selection.finish((width, height)),
                _ => (),
            },
            Event::AxisDiscrete {
                axis: WEnum::Value(Axis::VerticalScroll),
                discrete,
                ..
            } => {
                app.wheel_steps = Some(discrete);
            }
            Event::Axis {
                axis: WEnum::Value(Axis::VerticalScroll),
                value,
                ..
            } => {
                let steps = app.wheel_steps.take();
                if app.width_held {
                    // Seat v5 pairs each wheel step count with one continuous axis event.
                    let steps = steps.unwrap_or_else(|| {
                        app.width_scroll += value / 10.;
                        let whole = app.width_scroll.trunc();
                        app.width_scroll -= whole;
                        whole as i32
                    });
                    app.annotations.width.scroll(steps);
                } else if !app.selection.selecting() {
                    if app.ctrl && app.spotlight.enabled() {
                        app.spotlight.resize(value, (width, height), Instant::now());
                    } else if !app.annotations.drawing() {
                        app.camera.scroll(app.cursor, value, Instant::now());
                    }
                }
            }
            Event::Button {
                button: BTN_MIDDLE,
                state: WEnum::Value(ButtonState::Pressed),
                ..
            } if app.width_held => {
                app.annotations.width = app.bindings.initial_width;
                app.width_scroll = 0.;
            }
            Event::Button { .. } if app.selection.selecting() => {}
            Event::Button {
                button: BTN_MIDDLE,
                state: WEnum::Value(ButtonState::Pressed),
                ..
            } => app.request_copy(bindings::Trigger::Middle { shift: app.shift }),
            Event::Button {
                button: BTN_RIGHT,
                state: WEnum::Value(state),
                ..
            } => match state {
                ButtonState::Pressed => {
                    if matches!(app.notice, Some((_, panel::Panel::Width(_)))) {
                        app.notice = None;
                    }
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
                app.key(key, state == wl_keyboard::KeyState::Pressed);
            }
            wl_keyboard::Event::Leave { .. } => app.focus_lost = true,
            wl_keyboard::Event::Enter { keys, .. } => {
                app.focus_lost = false;
                app.restore_tools(&keys);
            }
            _ => (),
        }
    }
}
