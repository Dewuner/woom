use std::{
    env, fs,
    io::Write,
    ops::Range,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use toml::de::{DeInteger, DeTable, DeValue};

use crate::{
    bindings, cli,
    recording::output::{validate_directory, validate_filename},
};

pub const EXAMPLE: &str = include_str!("../assets/config.example.toml");

pub const MIN_FPS: u16 = 1;
pub const MAX_FPS: u16 = 240;
pub const MIN_BITRATE_MBPS: u16 = 1;
pub const MAX_BITRATE_MBPS: u16 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Auto,
    H264,
    Hevc,
    Av1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudConfig {
    pub timer: bool,
    pub corners: bool,
}

impl Default for HudConfig {
    fn default() -> Self {
        Self {
            timer: true,
            corners: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordingConfig {
    pub directory: String,
    pub filename: String,
    pub max_fps: u16,
    pub codec: Codec,
    pub bitrate_mbps: u16,
    pub capture_cursor: bool,
    pub notify_on_save: bool,
    pub copy_on_save: bool,
    pub reveal_command: Option<Vec<String>>,
    pub hud: HudConfig,
}

impl Default for RecordingConfig {
    fn default() -> Self {
        Self {
            directory: "~/Videos/woom".into(),
            filename: "{date}_{time}".into(),
            max_fps: 60,
            codec: Codec::Auto,
            bitrate_mbps: 40,
            capture_cursor: true,
            notify_on_save: true,
            copy_on_save: false,
            reveal_command: None,
            hud: HudConfig::default(),
        }
    }
}

impl RecordingConfig {
    pub fn load() -> Result<Self> {
        let Some(path) = config_path() else {
            return Ok(Self::default());
        };
        let Some(text) = read_file(&path)? else {
            return Ok(Self::default());
        };
        Self::parse(&text).map_err(|mut diags| {
            // The desktop notification shows only the first diagnostic.
            if let Some(first) = diags.first_mut() {
                first.message.push_str(" (run `woom --check-config`)");
            }
            anyhow::Error::msg(cli::format_diagnostics(&path, &text, &diags, false))
        })
    }

    pub fn parse(text: &str) -> std::result::Result<Self, Vec<Diagnostic>> {
        let root = match DeTable::parse(text) {
            Ok(root) => root,
            Err(err) => return Err(vec![Diagnostic::from_toml_error(err)]),
        };
        let mut diagnostics = Vec::new();
        check_top_level(root.get_ref(), &mut diagnostics);
        let config = parse_recording_section(root.get_ref(), &mut diagnostics);
        if diagnostics.is_empty() {
            Ok(config)
        } else {
            Err(diagnostics)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub span: Option<Range<usize>>,
    pub field: Option<String>,
    pub message: String,
}

impl Diagnostic {
    pub fn new(
        span: Option<Range<usize>>,
        field: impl Into<Option<String>>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            span,
            field: field.into(),
            message: message.into(),
        }
    }

    pub fn from_toml_error(err: toml::de::Error) -> Self {
        Self {
            span: err.span(),
            field: None,
            message: format!("TOML syntax error: {}", err.message()),
        }
    }
}

pub fn config_path() -> Option<PathBuf> {
    let dir = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(|h| PathBuf::from(h).join(".config"))
        });
    Some(dir?.join("woom/config.toml"))
}

pub(crate) fn read_file(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", cli::display_path(path))),
    }
}

pub fn init_config() -> Result<()> {
    let path = config_path().context("set XDG_CONFIG_HOME or HOME to create a config file")?;
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", cli::display_path(dir)))?;
    let mut file = fs::File::create_new(&path).with_context(|| {
        format!(
            "cannot create {} (existing files are never overwritten)",
            cli::display_path(&path)
        )
    })?;
    file.write_all(EXAMPLE.as_bytes())
        .with_context(|| format!("cannot write {}", cli::display_path(&path)))?;
    println!(
        "Created {}. Edit it and reopen Woom to apply changes.",
        cli::display_path(&path)
    );
    Ok(())
}

pub fn validate_all(text: &str) -> Vec<Diagnostic> {
    let root = match DeTable::parse(text) {
        Ok(root) => root,
        Err(err) => return vec![Diagnostic::from_toml_error(err)],
    };
    let mut diagnostics = Vec::new();
    check_top_level(root.get_ref(), &mut diagnostics);
    bindings::validate_sections(root.get_ref(), &mut diagnostics);
    parse_recording_section(root.get_ref(), &mut diagnostics);
    diagnostics
}

pub(crate) fn check_top_level(root: &DeTable<'_>, diagnostics: &mut Vec<Diagnostic>) {
    for (key, _) in root {
        let name = key.get_ref().as_ref();
        if !matches!(name, "keybindings" | "drawing" | "recording") {
            diagnostics.push(Diagnostic::new(
                Some(key.span()),
                Some(name.to_owned()),
                "unknown top-level setting (expected [keybindings], [drawing], or [recording])",
            ));
        }
    }
}

fn parse_recording_section(
    root: &DeTable<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> RecordingConfig {
    let mut cfg = RecordingConfig::default();
    let Some(section) = root.get("recording") else {
        return cfg;
    };
    let Some(table) = section.get_ref().as_table() else {
        diagnostics.push(Diagnostic::new(
            Some(section.span()),
            Some("recording".into()),
            format!(
                "expected a [recording] table, got {}",
                describe_value(section.get_ref())
            ),
        ));
        return cfg;
    };
    for (key, value) in table {
        let name = key.get_ref().as_ref();
        let full = format!("recording.{name}");
        match name {
            "directory" => match value.get_ref().as_str() {
                Some(dir) => match validate_directory(dir) {
                    Ok(()) => cfg.directory = dir.to_owned(),
                    Err(msg) => diagnostics.push(Diagnostic::new(Some(value.span()), Some(full), msg)),
                },
                None => diagnostics.push(Diagnostic::new(
                    Some(value.span()),
                    Some(full),
                    format!(
                        "expected a string path, got {}",
                        describe_value(value.get_ref())
                    ),
                )),
            },
            "filename" => match value.get_ref().as_str() {
                Some(tmpl) => match validate_filename(tmpl) {
                    Ok(()) => cfg.filename = tmpl.to_owned(),
                    Err(msg) => diagnostics.push(Diagnostic::new(Some(value.span()), Some(full), msg)),
                },
                None => diagnostics.push(Diagnostic::new(
                    Some(value.span()),
                    Some(full),
                    format!(
                        "expected a string template, got {}",
                        describe_value(value.get_ref())
                    ),
                )),
            },
            "max_fps" => match parse_int_in_range(value.get_ref(), MIN_FPS, MAX_FPS) {
                Ok(fps) => cfg.max_fps = fps,
                Err(msg) => diagnostics.push(Diagnostic::new(Some(value.span()), Some(full), msg)),
            },
            "codec" => match value.get_ref().as_str() {
                Some("auto") => cfg.codec = Codec::Auto,
                Some("h264") => cfg.codec = Codec::H264,
                Some("hevc") => cfg.codec = Codec::Hevc,
                Some("av1") => cfg.codec = Codec::Av1,
                Some("avc") => diagnostics.push(Diagnostic::new(
                    Some(value.span()),
                    Some(full),
                    r#"unsupported codec "avc"; use "h264" (expected one of "auto", "h264", "hevc", "av1")"#,
                )),
                Some(other) => diagnostics.push(Diagnostic::new(
                    Some(value.span()),
                    Some(full),
                    format!(
                        r#"unsupported codec {other:?} (expected one of "auto", "h264", "hevc", "av1")"#
                    ),
                )),
                None => diagnostics.push(Diagnostic::new(
                    Some(value.span()),
                    Some(full),
                    format!(
                        r#"expected a string ("auto", "h264", "hevc", or "av1"), got {}"#,
                        describe_value(value.get_ref())
                    ),
                )),
            },
            "bitrate_mbps" => {
                match parse_int_in_range(value.get_ref(), MIN_BITRATE_MBPS, MAX_BITRATE_MBPS) {
                    Ok(mbps) => cfg.bitrate_mbps = mbps,
                    Err(msg) => {
                        diagnostics.push(Diagnostic::new(Some(value.span()), Some(full), msg))
                    }
                }
            }
            "capture_cursor" => set_bool(&mut cfg.capture_cursor, value, full, diagnostics),
            "notify_on_save" => set_bool(&mut cfg.notify_on_save, value, full, diagnostics),
            "copy_on_save" => set_bool(&mut cfg.copy_on_save, value, full, diagnostics),
            "reveal_command" => match parse_reveal_command(value.get_ref()) {
                Ok(args) => cfg.reveal_command = Some(args),
                Err(msg) => diagnostics.push(Diagnostic::new(Some(value.span()), Some(full), msg)),
            },
            "hud" => parse_hud_section(value.get_ref(), value.span(), &mut cfg.hud, diagnostics),
            _ => diagnostics.push(Diagnostic::new(
                Some(key.span()),
                Some(full),
                "unknown recording setting (allowed: directory, filename, max_fps, codec, bitrate_mbps, capture_cursor, notify_on_save, copy_on_save, reveal_command, hud)",
            )),
        }
    }
    cfg
}

fn parse_reveal_command(value: &DeValue<'_>) -> Result<Vec<String>, &'static str> {
    let DeValue::Array(items) = value else {
        return Err(r#"expected an argument array, e.g. ["kitty", "elio", "{file}"]"#);
    };
    let mut args = Vec::new();
    for item in items {
        let arg = item
            .get_ref()
            .as_str()
            .ok_or("all arguments must be strings")?;
        if arg.contains('\0') || (arg != "{file}" && arg.contains(['{', '}'])) {
            return Err("arguments cannot contain NUL or braces except for a standalone {file}");
        }
        args.push(arg.to_owned());
    }
    let Some(program) = args.first() else {
        return Err("expected a program and arguments");
    };
    // env treats a leading NAME=value as an assignment even after "--".
    if program.trim().is_empty()
        || program == "{file}"
        || program.starts_with('-')
        || program.contains('=')
    {
        return Err("first item must be a program name or path");
    }
    if args.iter().filter(|arg| *arg == "{file}").count() != 1 {
        return Err("include exactly one standalone {file} argument");
    }
    Ok(args)
}

fn set_bool(
    option: &mut bool,
    value: &toml::Spanned<DeValue<'_>>,
    field: String,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match value.get_ref().as_bool() {
        Some(flag) => *option = flag,
        None => diagnostics.push(Diagnostic::new(
            Some(value.span()),
            field,
            format!(
                "expected a boolean (true or false), got {}",
                describe_value(value.get_ref())
            ),
        )),
    }
}

fn parse_hud_section(
    value: &DeValue<'_>,
    span: Range<usize>,
    hud: &mut HudConfig,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(table) = value.as_table() else {
        diagnostics.push(Diagnostic::new(
            Some(span),
            Some("recording.hud".into()),
            format!(
                "expected a [recording.hud] table, got {}",
                describe_value(value)
            ),
        ));
        return;
    };
    for (key, val) in table {
        let name = key.get_ref().as_ref();
        let full = format!("recording.hud.{name}");
        match name {
            "timer" => set_bool(&mut hud.timer, val, full, diagnostics),
            "corners" => set_bool(&mut hud.corners, val, full, diagnostics),
            _ => diagnostics.push(Diagnostic::new(
                Some(key.span()),
                Some(full),
                "unknown recording.hud setting (allowed: timer, corners)",
            )),
        }
    }
}

pub(crate) fn parse_integer(int: &DeInteger<'_>) -> Option<i128> {
    i128::from_str_radix(int.as_str(), int.radix()).ok()
}

pub(crate) fn parse_int_in_range(
    value: &DeValue<'_>,
    min: u16,
    max: u16,
) -> std::result::Result<u16, String> {
    let Some(int) = value.as_integer() else {
        return Err(format!(
            "expected an integer from {min} to {max}, got {}",
            describe_value(value)
        ));
    };
    match parse_integer(int).and_then(|n| u16::try_from(n).ok()) {
        Some(n) if (min..=max).contains(&n) => Ok(n),
        _ => Err(format!(
            "value {int} is out of range (expected an integer from {min} to {max})"
        )),
    }
}

pub(crate) fn describe_value(value: &DeValue<'_>) -> String {
    match value {
        DeValue::String(s) => format!("string {s:?}"),
        DeValue::Integer(n) => format!("integer {n}"),
        DeValue::Float(f) => format!("float {}", f.as_str()),
        DeValue::Boolean(b) => format!("boolean {b}"),
        DeValue::Datetime(dt) => format!("datetime {dt}"),
        DeValue::Array(_) => "array".into(),
        DeValue::Table(_) => "table".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_matches_default_recording_config_and_validates_cleanly() {
        assert!(validate_all(EXAMPLE).is_empty());
        assert_eq!(
            RecordingConfig::parse(EXAMPLE).unwrap(),
            RecordingConfig::default()
        );
    }

    #[test]
    fn partial_and_legacy_configs_fill_defaults() {
        let minimal = RecordingConfig::parse("[recording]\nmax_fps = 30\n").unwrap();
        assert_eq!(minimal.max_fps, 30);
        assert_eq!(minimal.bitrate_mbps, 40);
        assert_eq!(minimal.codec, Codec::Auto);
        assert_eq!(minimal.directory, "~/Videos/woom");
        assert_eq!(minimal.filename, "{date}_{time}");
        assert!(minimal.capture_cursor);
        assert!(minimal.notify_on_save);
        assert!(!minimal.copy_on_save);
        assert!(minimal.reveal_command.is_none());
        assert_eq!(minimal.hud, HudConfig::default());

        let legacy =
            "[keybindings]\ncopy = 'Y'\ncopy_exit = 'Enter'\n[drawing]\nstroke_width = 150\n";
        assert!(validate_all(legacy).is_empty());
        assert_eq!(
            RecordingConfig::parse(legacy).unwrap(),
            RecordingConfig::default()
        );
    }

    #[test]
    fn reveal_command_requires_one_file_argument() {
        let config = RecordingConfig::parse(
            "[recording]\ncopy_on_save = true\nreveal_command = ['kitty', 'elio', '{file}']",
        )
        .unwrap();
        assert!(config.copy_on_save);
        assert_eq!(config.reveal_command.unwrap(), ["kitty", "elio", "{file}"]);
        for invalid in [
            "'elio {file}'",
            "[]",
            "['', '{file}']",
            "['PATH=bin', '{file}']",
            "['-S', '{file}']",
            "['{file}']",
            "['elio']",
            "['elio', 1]",
            "['elio', '--select={file}']",
            "['elio', '{dir}', '{file}']",
            "['elio', '{file}', '{file}']",
            r#"["el\u0000io", "{file}"]"#,
        ] {
            let input = format!("[recording]\nreveal_command = {invalid}");
            assert!(RecordingConfig::parse(&input).is_err(), "{input}");
            assert_eq!(
                validate_all(&input)[0].field.as_deref(),
                Some("recording.reveal_command")
            );
        }
    }

    #[test]
    fn recording_and_shortcuts_isolate_section_errors() {
        let bad_recording = "[keybindings]\nline = 'E'\n[recording]\nmax_fps = 999\n";
        assert!(RecordingConfig::parse(bad_recording).is_err());
        assert_eq!(
            bindings::Bindings::parse(bad_recording).unwrap().line,
            bindings::Bindings::parse("[keybindings]\nline = 'E'")
                .unwrap()
                .line
        );

        let bad_shortcuts = "[keybindings]\nline = 'A'\n[recording]\nmax_fps = 30\n";
        assert!(bindings::Bindings::parse(bad_shortcuts).is_err());
        assert_eq!(RecordingConfig::parse(bad_shortcuts).unwrap().max_fps, 30);
        assert!(!validate_all(bad_shortcuts).is_empty());

        let typo_section = "[recoding]\nmax_fps = 30\n";
        assert!(RecordingConfig::parse(typo_section).is_err());
        assert!(bindings::Bindings::parse(typo_section).is_err());
    }

    #[test]
    fn reject_invalid_recording_settings_with_field_and_line() {
        let cases = [
            ("recording = 1", "recording"),
            ("[recording]\nmax_fps = 0", "recording.max_fps"),
            ("[recording]\nmax_fps = 241", "recording.max_fps"),
            ("[recording]\nmax_fps = 60.0", "recording.max_fps"),
            ("[recording]\nmax_fps = '60'", "recording.max_fps"),
            ("[recording]\nbitrate_mbps = 0", "recording.bitrate_mbps"),
            ("[recording]\nbitrate_mbps = 501", "recording.bitrate_mbps"),
            ("[recording]\nbitrate_mbps = '20'", "recording.bitrate_mbps"),
            ("[recording]\ncodec = 'avc'", "recording.codec"),
            ("[recording]\ncodec = 'H264'", "recording.codec"),
            ("[recording]\ncodec = 'vp9'", "recording.codec"),
            ("[recording]\ncodec = 264", "recording.codec"),
            (
                "[recording]\ncapture_cursor = 'yes'",
                "recording.capture_cursor",
            ),
            (
                "[recording]\nnotify_on_save = 1",
                "recording.notify_on_save",
            ),
            ("[recording]\nunknown = true", "recording.unknown"),
            ("[recording]\ncopy_on_save = 1", "recording.copy_on_save"),
            ("[recording]\nhud = true", "recording.hud"),
            ("[recording.hud]\ntimer = 'on'", "recording.hud.timer"),
            ("[recording.hud]\ncorners = 0", "recording.hud.corners"),
            ("[recording.hud]\nextra = true", "recording.hud.extra"),
            ("[recording]\ndirectory = ''", "recording.directory"),
            ("[recording]\ndirectory = '   '", "recording.directory"),
            (
                "[recording]\ndirectory = 'Videos/woom'",
                "recording.directory",
            ),
            (
                "[recording]\ndirectory = '~root/Videos'",
                "recording.directory",
            ),
            ("[recording]\ndirectory = ' /tmp'", "recording.directory"),
            ("[recording]\nfilename = ''", "recording.filename"),
            ("[recording]\nfilename = '   '", "recording.filename"),
            ("[recording]\nfilename = ' demo '", "recording.filename"),
            ("[recording]\nfilename = 'a/b'", "recording.filename"),
            ("[recording]\nfilename = 'a\\\\b'", "recording.filename"),
            ("[recording]\nfilename = '.'", "recording.filename"),
            ("[recording]\nfilename = '..'", "recording.filename"),
            ("[recording]\nfilename = 'clip.mp4'", "recording.filename"),
            ("[recording]\nfilename = 'clip.MP4'", "recording.filename"),
            ("[recording]\nfilename = '{unknown}'", "recording.filename"),
            ("[recording]\nfilename = '{DATE}'", "recording.filename"),
            ("[recording]\nfilename = '{date'", "recording.filename"),
            ("[recording]\nfilename = 'date}'", "recording.filename"),
            ("[recording]\nfilename = '{{date}}'", "recording.filename"),
            ("[recording]\nfilename = \"a\\nb\"", "recording.filename"),
        ];
        for (input, expected_field) in cases {
            let errs = RecordingConfig::parse(input).unwrap_err();
            assert!(
                errs.iter()
                    .any(|e| e.field.as_deref() == Some(expected_field)),
                "expected field {expected_field} for {input:?}, got {errs:?}"
            );
            assert!(errs[0].span.is_some(), "missing span for {input:?}");
        }
        let avc_err = RecordingConfig::parse("[recording]\ncodec = 'avc'").unwrap_err();
        assert!(avc_err[0].message.contains("h264"));
        let mp4_err = RecordingConfig::parse("[recording]\nfilename = 'clip.mp4'").unwrap_err();
        assert!(mp4_err[0].message.contains(".mp4"));
        let long = format!("[recording]\nfilename = '{}'\n", "a".repeat(201));
        assert!(RecordingConfig::parse(&long).is_err());
    }

    #[test]
    fn accept_recording_limits() {
        for (fps, bitrate) in [(1, 1), (240, 500)] {
            let parsed = RecordingConfig::parse(&format!(
                "[recording]\nmax_fps = {fps}\nbitrate_mbps = {bitrate}\ndirectory = '~'\n"
            ))
            .unwrap();
            assert_eq!(parsed.max_fps, fps);
            assert_eq!(parsed.bitrate_mbps, bitrate);
        }
    }
}
