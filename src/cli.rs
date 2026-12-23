use std::{borrow::Cow, ffi::OsString, io::IsTerminal, path::Path};

use anyhow::{Context, Result, bail, ensure};

use crate::config::{self, Diagnostic};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recording {
    Region,
    Full,
}

#[derive(Debug, PartialEq)]
pub enum Command {
    Freeze,
    Region,
    Record(Recording),
    Status,
    InitConfig,
    PrintConfig,
    CheckConfig,
    Help,
    Version,
}

pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Command> {
    let Some(arg) = args.next() else {
        return Ok(Command::Freeze);
    };
    ensure!(
        args.next().is_none(),
        "{}",
        usage(std::io::stderr().is_terminal())
    );
    match arg.to_str() {
        Some("--region") => Ok(Command::Region),
        Some("--record") => Ok(Command::Record(Recording::Region)),
        Some("--record-full") => Ok(Command::Record(Recording::Full)),
        Some("--status") => Ok(Command::Status),
        Some("--init-config") => Ok(Command::InitConfig),
        Some("--print-config") => Ok(Command::PrintConfig),
        Some("--check-config") => Ok(Command::CheckConfig),
        Some("-h" | "--help") => Ok(Command::Help),
        Some("-V" | "--version") => Ok(Command::Version),
        _ => bail!(
            "Unknown option {arg:?}\n{}",
            usage(std::io::stderr().is_terminal())
        ),
    }
}

pub fn use_color(terminal: bool) -> bool {
    terminal
        && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
        && std::env::var_os("TERM").is_none_or(|v| v != "dumb")
}

pub(crate) fn plain_text(s: &str) -> Cow<'_, str> {
    if !s.contains(char::is_control) {
        return Cow::Borrowed(s);
    }
    let mut escaped = String::new();
    for ch in s.chars() {
        if ch.is_control() {
            escaped.extend(ch.escape_default());
        } else {
            escaped.push(ch);
        }
    }
    Cow::Owned(escaped)
}

pub(crate) fn display_path(path: &Path) -> String {
    plain_text(&path.to_string_lossy()).into_owned()
}

pub(crate) fn format_diagnostics(
    path: &Path,
    text: &str,
    diagnostics: &[Diagnostic],
    terminal: bool,
) -> String {
    let color = use_color(terminal);
    let (loc_style, field_style, err_style, reset) = if color {
        ("\x1b[1;33m", "\x1b[1;36m", "\x1b[1;31m", "\x1b[0m")
    } else {
        ("", "", "", "")
    };
    let path_text = display_path(path);
    let mut lines = Vec::with_capacity(diagnostics.len());
    for diag in diagnostics {
        let mut line = String::new();
        if let Some(span) = &diag.span {
            let (row, col) = line_col(text, span.start);
            line.push_str(&format!("{loc_style}{}:{row}:{col}{reset}: ", path_text));
        } else {
            line.push_str(&format!("{loc_style}{}{reset}: ", path_text));
        }
        line.push_str(&format!("{err_style}error{reset}: "));
        if let Some(field) = &diag.field {
            let field = plain_text(field);
            line.push_str(&format!("{field_style}{field}{reset}: "));
        }
        line.push_str(&plain_text(&diag.message));
        lines.push(line);
    }
    lines.join("\n")
}

pub fn check_config(stdout_tty: bool, stderr_tty: bool) -> Result<bool> {
    let path =
        config::config_path().context("set XDG_CONFIG_HOME or HOME to locate the config file")?;
    let (ok, accent, reset) = colors(stdout_tty);
    let Some(text) = config::read_file(&path)? else {
        println!(
            "{ok}No config file{reset} at {accent}{}{reset}; using defaults. Run `woom --init-config` to create one.",
            display_path(&path)
        );
        return Ok(true);
    };
    let diagnostics = config::validate_all(&text);
    if diagnostics.is_empty() {
        println!(
            "{ok}Config OK:{reset} {accent}{}{reset}",
            display_path(&path)
        );
        Ok(true)
    } else {
        eprintln!(
            "{}",
            format_diagnostics(&path, &text, &diagnostics, stderr_tty)
        );
        Ok(false)
    }
}

fn colors(terminal: bool) -> (&'static str, &'static str, &'static str) {
    if use_color(terminal) {
        ("\x1b[1;32m", "\x1b[33m", "\x1b[0m")
    } else {
        ("", "", "")
    }
}

fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(text.len());
    let prefix = &text[..offset];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let col = prefix
        .rsplit_once('\n')
        .map_or(prefix, |(_, tail)| tail)
        .chars()
        .count()
        + 1;
    (line, col)
}

pub fn usage(terminal: bool) -> String {
    let (heading, flag, accent, reset) = if use_color(terminal) {
        ("\x1b[1;36m", "\x1b[32m", "\x1b[33m", "\x1b[0m")
    } else {
        ("", "", "", "")
    };
    let mut help = format!(
        "{heading}Usage:{reset} {flag}woom{reset} [OPTION]
  Freeze the screen under the pointer.

{heading}Options:{reset}
      {flag}--region{reset}        Start with a region selection
      {flag}--record{reset}        Select a region to record
      {flag}--record-full{reset}   Record the display under the pointer
      {flag}--status{reset}        Print the recording state as JSON
      {flag}--init-config{reset}   Create a config file without overwriting existing edits
      {flag}--print-config{reset}  Print the default configuration
      {flag}--check-config{reset}  Validate the configuration file
  {flag}-h, --help{reset}          Show this help
  {flag}-V, --version{reset}       Show the installed version

Run either recording command again to stop and save (default: {accent}~/Videos/woom/{reset}).
Press {accent}?{reset} in Woom to see your active shortcuts."
    );
    if let Some(path) = config::config_path() {
        help.push_str(&format!(
            "\n{heading}Config:{reset} {accent}{}{reset}",
            display_path(&path)
        ));
    }
    help
}

#[test]
fn screen_commands_are_unambiguous() {
    assert_eq!(parse(std::iter::empty()).unwrap(), Command::Freeze);
    assert_eq!(
        parse([OsString::from("--region")].into_iter()).unwrap(),
        Command::Region
    );
    assert!(parse(["--region", "--help"].into_iter().map(OsString::from)).is_err());
    assert_eq!(
        parse([OsString::from("--record")].into_iter()).unwrap(),
        Command::Record(Recording::Region)
    );
    assert_eq!(
        parse([OsString::from("--record-full")].into_iter()).unwrap(),
        Command::Record(Recording::Full)
    );
    assert_eq!(
        parse([OsString::from("--check-config")].into_iter()).unwrap(),
        Command::CheckConfig
    );
    assert!(
        parse(
            ["--record", "--record-full"]
                .into_iter()
                .map(OsString::from)
        )
        .is_err()
    );
    assert!(parse(["--record", "--region"].into_iter().map(OsString::from)).is_err());
    assert!(
        parse(
            ["--check-config", "--print-config"]
                .into_iter()
                .map(OsString::from)
        )
        .is_err()
    );
}
