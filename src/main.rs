mod annotations;
mod bindings;
mod capture;
mod cli;
mod config;
mod export;
mod hud;
mod input;
mod output;
mod overlay;
mod panel;
mod recording;
mod selection;
mod session;
mod spotlight;
mod view;

use std::{
    io::{self, IsTerminal, Write},
    process::ExitCode,
    time::Instant,
};

use annotations::{Annotations, Tool};
use anyhow::Result;
use cli::Command;
use selection::Selection;
use wayland_client::protocol::{wl_keyboard, wl_output, wl_pointer};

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
    bindings: bindings::Bindings,
    help: bool,
    notice: Option<(Instant, panel::Panel)>,
    width_held: bool,
    width_scroll: f64,
    wheel_steps: Option<i32>,
    camera: view::Camera,
    spotlight: spotlight::Spotlight,
    ctrl: bool,
    shift: bool,
    arrow: bool,
    line: bool,
    rectangle: bool,
    circle: bool,
    selection: Selection,
    picking_recording: bool,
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

fn dispatch() -> Result<ExitCode> {
    match cli::parse(std::env::args_os().skip(1))? {
        Command::Freeze => session::run(Selection::Full)?,
        Command::Region => session::run(Selection::Waiting)?,
        Command::Record(mode) => recording::toggle(mode)?,
        Command::Status => recording::status()?,
        Command::InitConfig => config::init_config()?,
        Command::PrintConfig => io::stdout().write_all(config::EXAMPLE.as_bytes())?,
        Command::CheckConfig => {
            if !config::check_config(io::stdout().is_terminal(), io::stderr().is_terminal())? {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Help => println!("{}", cli::usage(io::stdout().is_terminal())),
        Command::Version => println!("woom {}", env!("CARGO_PKG_VERSION")),
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match dispatch() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("Error: {e:#}");
            ExitCode::FAILURE
        }
    }
}
