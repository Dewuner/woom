use std::time::Instant;

use crate::{hud::Target, recording};
use anyhow::{Context, Result, ensure};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_callback, wl_compositor, wl_output, wl_registry, wl_seat,
        wl_shm::{Format, WlShm},
        wl_subcompositor::WlSubcompositor,
        wl_surface,
    },
};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self as layer, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

use crate::{
    App, CopyAction, Selection, annotations, bindings, export,
    overlay::{Crosshair, CursorStyle, Overlay},
    panel::Panel,
    spotlight::Mask,
    view::View,
};

pub fn run(selection: Selection) -> Result<()> {
    freeze(selection, false).map(drop)
}

pub fn pick_recording() -> Result<Option<Target>> {
    freeze(Selection::Waiting, true)
}

fn freeze(selection: Selection, picking_recording: bool) -> Result<Option<Target>> {
    let mut app = App {
        bindings: if picking_recording {
            bindings::Bindings::default()
        } else {
            bindings::Bindings::load()
        },
        selection,
        picking_recording,
        ..Default::default()
    };
    app.annotations.width = app.bindings.initial_width;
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
    let index = app.cursor_output_index(&globals, &mut queue)?;
    let output = app.outputs[index].0.clone();
    ensure!(app.keyboard.is_some(), "no keyboard available for Esc");

    // Capture before mapping the layer so the snapshot cannot include itself.
    let shm: WlShm = globals.bind(&qh, 1..=1, ())?;
    let guard = recording::hide_for_snapshot()?;
    let (buffer, original) = app.snapshot(&globals, &mut queue, &output, &shm)?;
    drop(guard);
    app.crosshair = Some(Crosshair::new(&qh, &compositor));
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
    let new_layer = || Overlay::new(&qh, &compositor, &subcompositor, &viewporter, &surface);
    let mut scene = Scene {
        ink: new_layer(),
        light: new_layer(),
        shade: new_layer(),
        panel_layer: new_layer(),
        surface,
        viewport,
        buffer,
        pixels,
        last_size: None,
        last_view: app.camera.view,
        last_panel: None,
        last_selection: Selection::Full,
        last_mask: None,
        last_cursor: app.cursor,
        cursor_look: None,
    };

    while !app.quit {
        dispatch(&conn, &mut queue, &mut app)?;
        ensure!(app.keyboard.is_some(), "keyboard disconnected");
        // A monitor change can return keyboard focus in the same event batch.
        if app.quit || app.focus_lost {
            break;
        }
        let Some(size) = app.size else {
            continue;
        };
        ensure!(size.0 > 0 && size.1 > 0, "invalid layer dimensions");
        if picking_recording && matches!(app.selection, Selection::Area(..)) {
            let local = app
                .selection
                .completed_rect(size)
                .context("empty recording area")?;
            let region = app.outputs[index].1.global_region(local)?;
            scene.clear_for_recording(&qh, &shm)?;
            conn.roundtrip()?;
            layer.destroy();
            scene.surface.destroy();
            conn.roundtrip()?;
            let screen = app.outputs[index]
                .1
                .bounds()
                .context("invalid recording output")?;
            ensure!(
                (screen.width(), screen.height()) == size,
                "output changed during selection"
            );
            return Ok(Some(Target { region, screen }));
        }
        if let Some(action) = app.copy.take() {
            match app.copy_image(&original, size, pixels) {
                Ok(()) if matches!(action, CopyAction::Exit) => break,
                Ok(()) => (),
                Err(e) => export::report_error(&e),
            }
        }
        scene.draw(&mut app, &qh, &shm, size)?;
    }
    Ok(None)
}

// A temporary panel needs a wakeup at its deadline, even on an idle desktop.
fn dispatch(conn: &Connection, queue: &mut EventQueue<App>, app: &mut App) -> Result<()> {
    use rustix::event::{PollFd, PollFlags, poll};
    while let Some((end, _)) = app.notice {
        queue.flush()?;
        let timeout = end.saturating_duration_since(Instant::now()).try_into()?;
        match poll(&mut [PollFd::new(conn, PollFlags::IN)], Some(&timeout)) {
            Ok(0) => {
                app.notice = None;
                return Ok(());
            }
            Ok(_) => break,
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    queue.blocking_dispatch(app)?;
    Ok(())
}

struct Scene {
    surface: wl_surface::WlSurface,
    viewport: wp_viewport::WpViewport,
    buffer: WlBuffer,
    pixels: (u32, u32),
    ink: Overlay,
    light: Overlay,
    shade: Overlay,
    panel_layer: Overlay,
    last_size: Option<(u32, u32)>,
    last_view: View,
    last_panel: Option<(Panel, usize)>,
    last_selection: Selection,
    last_mask: Option<Mask>,
    last_cursor: (f64, f64),
    cursor_look: Option<(CursorStyle, usize)>,
}

impl Scene {
    fn clear_for_recording(&mut self, qh: &QueueHandle<App>, shm: &WlShm) -> Result<()> {
        // Leave a transparent surface for compositors that animate layer dismissal.
        self.shade.hide();
        let (blank, _) = crate::capture::shm_buffer(shm, qh, (1, 1), Format::Argb8888)?;
        self.viewport.set_source(0., 0., 1., 1.);
        self.surface.attach(Some(&blank), 0, 0);
        self.surface.damage_buffer(0, 0, 1, 1);
        self.surface.commit();
        Ok(())
    }

    fn draw(
        &mut self,
        app: &mut App,
        qh: &QueueHandle<App>,
        shm: &WlShm,
        size: (u32, u32),
    ) -> Result<()> {
        let color = app.annotations.color;
        let look = (app.style, color);
        if self.cursor_look != Some(look) {
            app.crosshair.as_mut().unwrap().update(
                qh,
                shm,
                app.style,
                annotations::COLORS[color],
            )?;
            self.cursor_look = Some(look);
        }
        let panel = app.panel(Instant::now()).map(|kind| (kind, color));
        let mask = app.spotlight.mask(size);
        let center = app.spotlight.center(app.cursor);
        let resized = self.last_size != Some(size);
        let panel_changed = panel != self.last_panel || (resized && panel.is_some());
        let rebuild = self.last_mask != mask || (resized && mask.is_some());
        let moved = mask.is_some() && self.last_cursor != center;
        let selection_changed =
            self.last_selection != app.selection || (resized && app.selection != Selection::Full);
        let animate = app.camera.animating() || app.spotlight.animating();
        let view_changed = resized || self.last_view != app.camera.view;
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
            return Ok(());
        }
        if resized {
            self.viewport
                .set_destination(size.0.try_into()?, size.1.try_into()?);
            self.surface.attach(Some(&self.buffer), 0, 0);
        }
        if animate || moved || redraw_ink || selection_changed {
            self.surface.frame(qh, ());
            app.frame_pending = true;
        }
        if redraw_ink {
            app.annotations
                .draw(&mut self.ink, qh, shm, app.camera.view, size, self.pixels)?;
        }
        if rebuild || moved {
            self.light
                .update_spotlight(qh, shm, size, mask, center, rebuild)?;
            self.last_mask = mask;
            self.last_cursor = center;
        }
        if selection_changed {
            self.shade.draw_selection(qh, shm, size, app.selection)?;
            self.last_selection = app.selection;
        }
        if panel_changed {
            match panel {
                Some((kind, _)) => {
                    kind.draw(&mut self.panel_layer, qh, shm, size, color, &app.bindings)?
                }
                None => self.panel_layer.hide(),
            }
            self.last_panel = panel;
        }
        if view_changed {
            let (x, y, w, h) = app.camera.view.source(self.pixels);
            self.viewport.set_source(x, y, w, h);
            self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
            self.last_size = Some(size);
            self.last_view = app.camera.view;
        }
        self.surface.commit();
        Ok(())
    }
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
