use std::{
    env,
    ffi::OsStr,
    fs,
    io::Write,
    ops::Range,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use toml::de::{DeInteger, DeTable, DeValue};

use crate::{bindings, cli};

pub const EXAMPLE: &str = include_str!("../assets/config.example.toml");

pub const MIN_FPS: u16 = 1;
pub const MAX_FPS: u16 = 240;
pub const MIN_BITRATE_MBPS: u16 = 1;
pub const MAX_BITRATE_MBPS: u16 = 500;
const MAX_EXPANDED_FILENAME_BYTES: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Auto,
    H264,
    Hevc,
    Av1,
}

impl Codec {
    pub fn cli_value(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::H264 => Some("avc"),
            Self::Hevc => Some("hevc"),
            Self::Av1 => Some("av1"),
        }
    }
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
            hud: HudConfig::default(),
        }
    }
}

impl RecordingConfig {
    pub fn load() -> Result<Self> {
        let Some(path) = config_path() else {
            return Ok(Self::default());
        };
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
        };
        Self::parse(&text).map_err(|diags| {
            let detail = format_diagnostics(&path, &text, &diags, false);
            anyhow::anyhow!("{detail}")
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

    pub fn resolve_directory(&self) -> Result<PathBuf> {
        self.resolve_directory_with_home(env::var_os("HOME").as_deref())
    }

    pub fn resolve_directory_with_home(&self, home: Option<&OsStr>) -> Result<PathBuf> {
        if self.directory == "~" {
            return home_dir(home);
        }
        if let Some(rest) = self.directory.strip_prefix("~/") {
            let base = home_dir(home)?;
            return Ok(if rest.is_empty() {
                base
            } else {
                base.join(rest)
            });
        }
        Ok(PathBuf::from(&self.directory))
    }

    pub fn render_filename(&self, date: &str, time: &str, mode: cli::Recording) -> String {
        let mode = match mode {
            cli::Recording::Region => "region",
            cli::Recording::Full => "full",
        };
        expand_filename(&self.filename, date, time, mode)
    }

    pub fn bitrate_arg(&self) -> String {
        format!("{}B", u64::from(self.bitrate_mbps) * 125_000)
    }

    pub fn backend_args(&self) -> Vec<String> {
        let mut args = vec![
            "--max-fps".into(),
            self.max_fps.to_string(),
            "--bitrate".into(),
            self.bitrate_arg(),
        ];
        if let Some(codec) = self.codec.cli_value() {
            args.push("--codec".into());
            args.push(codec.into());
        }
        if !self.capture_cursor {
            args.push("--no-cursor".into());
        }
        args
    }
}

fn home_dir(home: Option<&OsStr>) -> Result<PathBuf> {
    let home = PathBuf::from(home.context("missing HOME")?);
    anyhow::ensure!(home.is_absolute(), "invalid HOME");
    Ok(home)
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

pub fn init_config() -> Result<()> {
    let path = config_path().context("set XDG_CONFIG_HOME or HOME to create a config file")?;
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let mut file = fs::File::create_new(&path).with_context(|| {
        format!(
            "cannot create {} (existing files are never overwritten)",
            path.display()
        )
    })?;
    file.write_all(EXAMPLE.as_bytes())
        .with_context(|| format!("cannot write {}", path.display()))?;
    println!(
        "Created {}. Edit it and reopen Woom to apply changes.",
        path.display()
    );
    Ok(())
}

pub fn check_config(stdout_tty: bool, stderr_tty: bool) -> Result<bool> {
    let path = config_path().context("set XDG_CONFIG_HOME or HOME to locate the config file")?;
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let (ok, accent, reset) = colors(stdout_tty);
            println!(
                "{ok}No config file{reset} at {accent}{}{reset}; using defaults. Run `woom --init-config` to create one.",
                path.display()
            );
            return Ok(true);
        }
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    let diagnostics = validate_all(&text);
    if diagnostics.is_empty() {
        let (ok, accent, reset) = colors(stdout_tty);
        println!("{ok}Config OK:{reset} {accent}{}{reset}", path.display());
        Ok(true)
    } else {
        eprintln!(
            "{}",
            format_diagnostics(&path, &text, &diagnostics, stderr_tty)
        );
        Ok(false)
    }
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
            "capture_cursor" => match value.get_ref().as_bool() {
                Some(flag) => cfg.capture_cursor = flag,
                None => diagnostics.push(Diagnostic::new(
                    Some(value.span()),
                    Some(full),
                    format!(
                        "expected a boolean (true or false), got {}",
                        describe_value(value.get_ref())
                    ),
                )),
            },
            "notify_on_save" => match value.get_ref().as_bool() {
                Some(flag) => cfg.notify_on_save = flag,
                None => diagnostics.push(Diagnostic::new(
                    Some(value.span()),
                    Some(full),
                    format!(
                        "expected a boolean (true or false), got {}",
                        describe_value(value.get_ref())
                    ),
                )),
            },
            "hud" => parse_hud_section(value.get_ref(), value.span(), &mut cfg.hud, diagnostics),
            _ => diagnostics.push(Diagnostic::new(
                Some(key.span()),
                Some(full),
                "unknown recording setting (allowed: directory, filename, max_fps, codec, bitrate_mbps, capture_cursor, notify_on_save, hud)",
            )),
        }
    }
    cfg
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
            "timer" => match val.get_ref().as_bool() {
                Some(flag) => hud.timer = flag,
                None => diagnostics.push(Diagnostic::new(
                    Some(val.span()),
                    Some(full),
                    format!(
                        "expected a boolean (true or false), got {}",
                        describe_value(val.get_ref())
                    ),
                )),
            },
            "corners" => match val.get_ref().as_bool() {
                Some(flag) => hud.corners = flag,
                None => diagnostics.push(Diagnostic::new(
                    Some(val.span()),
                    Some(full),
                    format!(
                        "expected a boolean (true or false), got {}",
                        describe_value(val.get_ref())
                    ),
                )),
            },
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

fn validate_directory(raw: &str) -> std::result::Result<(), String> {
    if raw.is_empty() || raw.trim().is_empty() {
        return Err(
            r#"cannot be empty (use an absolute path or a path starting with "~/")"#.into(),
        );
    }
    if raw != raw.trim() {
        return Err(format!(
            "value {raw:?} has leading or trailing whitespace (remove extra spaces)"
        ));
    }
    if raw.contains('\0') {
        return Err("cannot contain NUL characters".into());
    }
    if raw.starts_with('/') || raw == "~" || raw.starts_with("~/") {
        return Ok(());
    }
    if raw.starts_with('~') {
        return Err(format!(
            r#"value {raw:?} is unsupported (only "~/" is expanded, not "~user")"#
        ));
    }
    Err(format!(
        r#"value {raw:?} must be an absolute path or start with "~/""#
    ))
}

fn validate_filename(raw: &str) -> std::result::Result<(), String> {
    if raw.is_empty() || raw.trim().is_empty() {
        return Err(r#"cannot be empty (example: "{date}_{time}")"#.into());
    }
    if raw != raw.trim() {
        return Err(format!(
            "value {raw:?} has leading or trailing whitespace (remove extra spaces)"
        ));
    }
    if raw.chars().any(char::is_control) {
        return Err(format!("value {raw:?} cannot contain control characters"));
    }
    if raw.contains('/') || raw.contains('\\') {
        return Err(format!(
            "value {raw:?} cannot contain path separators (set recording.directory for folders)"
        ));
    }
    if raw == "." || raw == ".." {
        return Err(format!(r#"value {raw:?} cannot be "." or "..""#));
    }
    if raw.to_ascii_lowercase().ends_with(".mp4") {
        return Err(format!(
            r#"value {raw:?} should not include the ".mp4" extension (remove ".mp4"; Woom adds it automatically)"#
        ));
    }
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len() && bytes[end] != b'}' {
                    if bytes[end] == b'{' {
                        return Err(format!(
                            "unmatched '{{' in {raw:?} (allowed placeholders: {{date}}, {{time}}, {{mode}})"
                        ));
                    }
                    end += 1;
                }
                if end == bytes.len() {
                    return Err(format!(
                        "unmatched '{{' in {raw:?} (allowed placeholders: {{date}}, {{time}}, {{mode}})"
                    ));
                }
                let name = &raw[start..end];
                if !matches!(name, "date" | "time" | "mode") {
                    return Err(format!(
                        "unknown placeholder \"{{{name}}}\" in {raw:?} (allowed placeholders: {{date}}, {{time}}, {{mode}})"
                    ));
                }
                i = end + 1;
            }
            b'}' => {
                return Err(format!(
                    "unmatched '}}' in {raw:?} (allowed placeholders: {{date}}, {{time}}, {{mode}})"
                ));
            }
            _ => i += 1,
        }
    }
    let sample = expand_filename(raw, "2026-12-22", "15-30-00", "region");
    if sample.len() > MAX_EXPANDED_FILENAME_BYTES {
        return Err(format!(
            "expanded filename is too long ({} bytes, maximum is {MAX_EXPANDED_FILENAME_BYTES})",
            sample.len()
        ));
    }
    if sample == "." || sample == ".." {
        return Err(format!(
            r#"expanded value {sample:?} cannot be "." or "..""#
        ));
    }
    Ok(())
}

fn expand_filename(template: &str, date: &str, time: &str, mode: &str) -> String {
    let mut out = String::with_capacity(template.len() + 24);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push('{');
            rest = after;
            continue;
        };
        match &after[..close] {
            "date" => out.push_str(date),
            "time" => out.push_str(time),
            "mode" => out.push_str(mode),
            other => {
                out.push('{');
                out.push_str(other);
                out.push('}');
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn format_diagnostics(
    path: &Path,
    text: &str,
    diagnostics: &[Diagnostic],
    terminal: bool,
) -> String {
    let color = cli::use_color(terminal);
    let (loc_style, field_style, err_style, reset) = if color {
        ("\x1b[1;33m", "\x1b[1;36m", "\x1b[1;31m", "\x1b[0m")
    } else {
        ("", "", "", "")
    };
    let mut lines = Vec::with_capacity(diagnostics.len());
    for diag in diagnostics {
        let mut line = String::new();
        if let Some(span) = &diag.span {
            let (row, col) = line_col(text, span.start);
            line.push_str(&format!(
                "{loc_style}{}:{row}:{col}{reset}: ",
                path.display()
            ));
        } else {
            line.push_str(&format!("{loc_style}{}{reset}: ", path.display()));
        }
        line.push_str(&format!("{err_style}error{reset}: "));
        if let Some(field) = &diag.field {
            line.push_str(&format!("{field_style}{field}{reset}: "));
        }
        line.push_str(&diag.message);
        lines.push(line);
    }
    lines.join("\n")
}

fn colors(terminal: bool) -> (&'static str, &'static str, &'static str) {
    if cli::use_color(terminal) {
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

pub fn short_error_summary(err: &anyhow::Error) -> String {
    let full = format!("{err:#}");
    let first = full.lines().next().unwrap_or(&full).trim();
    if full.lines().count() > 1 {
        format!("{first} (and more; run `woom --check-config`)")
    } else {
        first.to_owned()
    }
}

pub fn local_date_time() -> Result<(String, String)> {
    // SAFETY: `time` and `localtime_r` operate on stack-allocated C structs with no shared global buffer.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        if now == -1 {
            return Err(std::io::Error::last_os_error()).context("failed to read local time");
        }
        let mut tm = std::mem::zeroed::<libc::tm>();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return Err(std::io::Error::last_os_error()).context("failed to convert local time");
        }
        let date = format!(
            "{:04}-{:02}-{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday
        );
        let time = format!("{:02}-{:02}-{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec);
        Ok((date, time))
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
    fn backend_args_and_filename_rendering_cover_all_options() {
        let cfg = RecordingConfig::parse(
            r#"
[recording]
directory = "/tmp/my videos"
filename = "Woom-{mode}-{date}_{time}"
max_fps = 240
codec = "h264"
bitrate_mbps = 20
capture_cursor = false
notify_on_save = false

[recording.hud]
timer = false
corners = true
"#,
        )
        .unwrap();
        assert_eq!(
            cfg.backend_args(),
            vec![
                "--max-fps",
                "240",
                "--bitrate",
                "2500000B",
                "--codec",
                "avc",
                "--no-cursor",
            ]
        );
        assert_eq!(
            cfg.render_filename("2026-12-22", "15-30-00", cli::Recording::Region),
            "Woom-region-2026-12-22_15-30-00"
        );
        assert_eq!(
            cfg.render_filename("2026-12-22", "15-30-00", cli::Recording::Full),
            "Woom-full-2026-12-22_15-30-00"
        );
        assert_eq!(
            cfg.resolve_directory_with_home(None).unwrap(),
            PathBuf::from("/tmp/my videos")
        );

        let home_cfg = RecordingConfig::default();
        assert_eq!(
            home_cfg
                .resolve_directory_with_home(Some(OsStr::new("/home/tester")))
                .unwrap(),
            PathBuf::from("/home/tester/Videos/woom")
        );
        assert!(home_cfg.resolve_directory_with_home(None).is_err());
        assert_eq!(
            home_cfg.backend_args(),
            vec!["--max-fps", "60", "--bitrate", "5000000B"]
        );

        for (codec, expected) in [
            ("auto", None),
            ("h264", Some("avc")),
            ("hevc", Some("hevc")),
            ("av1", Some("av1")),
        ] {
            let parsed =
                RecordingConfig::parse(&format!("[recording]\ncodec = '{codec}'\n")).unwrap();
            assert_eq!(parsed.codec.cli_value(), expected);
        }
    }

    #[test]
    fn boundary_values_and_local_time_work() {
        for (fps, bitrate) in [(1, 1), (240, 500)] {
            let parsed = RecordingConfig::parse(&format!(
                "[recording]\nmax_fps = {fps}\nbitrate_mbps = {bitrate}\ndirectory = '~'\n"
            ))
            .unwrap();
            assert_eq!(parsed.max_fps, fps);
            assert_eq!(parsed.bitrate_mbps, bitrate);
            assert_eq!(
                parsed
                    .resolve_directory_with_home(Some(OsStr::new("/home/u")))
                    .unwrap(),
                PathBuf::from("/home/u")
            );
        }
        let (date, time) = local_date_time().unwrap();
        assert_eq!(date.len(), 10);
        assert_eq!(time.len(), 8);
        assert_eq!(&date[4..5], "-");
        assert_eq!(&date[7..8], "-");
        assert_eq!(&time[2..3], "-");
        assert_eq!(&time[5..6], "-");
    }
}
