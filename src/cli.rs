use std::{ffi::OsString, io::IsTerminal};

use anyhow::{Result, bail, ensure};

use crate::config;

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
            path.display()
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
