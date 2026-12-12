use std::process::Command;

use anyhow::{Context, Result, ensure};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, delegate_noop, globals::GlobalList,
    protocol::wl_output::WlOutput,
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zxdg_output_v1::{Event, ZxdgOutputV1},
};

use crate::App;

#[derive(Default)]
pub struct Rect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Rect {
    fn contains(&self, x: i32, y: i32) -> bool {
        (self.x..self.x.saturating_add(self.width)).contains(&x)
            && (self.y..self.y.saturating_add(self.height)).contains(&y)
    }
}

fn parse_position(text: &str) -> Result<(i32, i32)> {
    let (x, y) = text
        .split_once(',')
        .context("expected hyprctl cursorpos to return x, y")?;
    Ok((x.trim().parse()?, y.trim().parse()?))
}

impl App {
    pub fn cursor_output(
        &mut self,
        globals: &GlobalList,
        queue: &mut EventQueue<Self>,
    ) -> Result<WlOutput> {
        let qh = queue.handle();
        let manager: ZxdgOutputManagerV1 = globals
            .bind(&qh, 3..=3, ())
            .context("xdg-output v3 unavailable")?;
        for global in globals.contents().clone_list() {
            if global.interface == "wl_output" {
                let output = globals.registry().bind(global.name, 2, &qh, ());
                manager.get_xdg_output(&output, &qh, self.outputs.len());
                self.outputs.push((output, Rect::default()));
            }
        }
        queue.roundtrip(self)?;
        let pos = Command::new("hyprctl")
            .arg("cursorpos")
            .output()
            .context("cannot run hyprctl")?;
        ensure!(
            pos.status.success(),
            "hyprctl cursorpos failed: {}",
            String::from_utf8_lossy(&pos.stderr).trim()
        );
        let (x, y) = parse_position(std::str::from_utf8(&pos.stdout)?)?;
        self.outputs
            .iter()
            .find(|(_, rect)| rect.contains(x, y))
            .map(|(output, _)| output.clone())
            .context("no Wayland output contains the Hyprland cursor")
    }
}

impl Dispatch<ZxdgOutputV1, usize> for App {
    fn event(
        app: &mut Self,
        _: &ZxdgOutputV1,
        event: Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let rect = &mut app.outputs[*index].1;
        match event {
            Event::LogicalPosition { x, y } => (rect.x, rect.y) = (x, y),
            Event::LogicalSize { width, height } => (rect.width, rect.height) = (width, height),
            _ => (),
        }
    }
}

delegate_noop!(App: ignore WlOutput);
delegate_noop!(App: ignore ZxdgOutputManagerV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_scale_outputs_share_a_logical_edge() {
        let laptop = Rect {
            x: 0,
            y: 0,
            width: 1600,
            height: 1000,
        };
        let external = Rect {
            x: 1600,
            y: -80,
            width: 1920,
            height: 1080,
        };
        assert!(laptop.contains(1599, 999));
        assert!(!laptop.contains(1600, 0));
        assert!(external.contains(1600, 0));
        assert!(external.contains(1600, -80));
        assert!(!external.contains(3520, 0));
        assert!(!external.contains(1600, 1000));
    }

    #[test]
    fn cursor_coordinates_are_signed() {
        assert_eq!(parse_position("-17, 42\n").unwrap(), (-17, 42));
        assert!(parse_position("no compositor").is_err());
        assert!(parse_position("10, invalid").is_err());
    }
}
