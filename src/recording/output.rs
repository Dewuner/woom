//! Resolve a recording destination and reserve a new file before starting the encoder.
use std::{
    env,
    ffi::OsStr,
    fs::{self, File},
    io::ErrorKind,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use crate::cli::{Recording, display_path};
use anyhow::{Context, Result};

const MAX_EXPANDED_FILENAME_BYTES: usize = 200;

pub(super) fn create(directory: &str, template: &str, mode: Recording) -> Result<PathBuf> {
    let dir = resolve_directory(directory, env::var_os("HOME").as_deref())?;
    let (date, time) = local_date_time()?;
    let stem = expand_filename(template, &date, &time, mode);
    output_file(&dir, &stem)
}

fn resolve_directory(raw: &str, home: Option<&OsStr>) -> Result<PathBuf> {
    // Path::strip_prefix consumes repeated separators, so the suffix stays relative.
    let Ok(rest) = Path::new(raw).strip_prefix("~") else {
        return Ok(PathBuf::from(raw));
    };
    let home = Path::new(home.context("missing HOME")?);
    anyhow::ensure!(home.is_absolute(), "invalid HOME");
    Ok(home.join(rest))
}

pub(crate) fn validate_directory(raw: &str) -> std::result::Result<(), String> {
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

pub(crate) fn validate_filename(raw: &str) -> std::result::Result<(), String> {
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
    let sample = expand_filename(raw, "2026-12-22", "15-30-00", Recording::Region);
    if sample.contains(['{', '}']) {
        return Err(format!(
            "unknown placeholder or unmatched brace in {raw:?} (allowed: {{date}}, {{time}}, {{mode}})"
        ));
    }
    if sample.len() > MAX_EXPANDED_FILENAME_BYTES {
        return Err(format!(
            "expanded filename is too long ({} bytes, maximum is {MAX_EXPANDED_FILENAME_BYTES})",
            sample.len()
        ));
    }
    Ok(())
}

fn expand_filename(template: &str, date: &str, time: &str, mode: Recording) -> String {
    let mode = match mode {
        Recording::Region => "region",
        Recording::Full => "full",
    };
    template
        .replace("{date}", date)
        .replace("{time}", time)
        .replace("{mode}", mode)
}

fn local_date_time() -> Result<(String, String)> {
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

fn output_file(dir: &Path, stem: &str) -> Result<PathBuf> {
    fs::create_dir_all(dir)
        .with_context(|| format!("cannot create recording directory {}", display_path(dir)))?;
    let mut path = dir.join(format!("{stem}.mp4"));
    let mut suffix = 1u32;
    loop {
        match File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                path = dir.join(format!("{stem}-{suffix}.mp4"));
                suffix = suffix
                    .checked_add(1)
                    .context("too many recordings with the same name")?;
            }
            Err(e) => {
                return Err(e).with_context(|| format!("cannot create {}", display_path(&path)));
            }
        }
    }
}

#[test]
fn same_second_recordings_preserve_previous_files() {
    let dir = std::env::temp_dir().join(format!("woom-record-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let first = output_file(&dir, "2026-12-22_12-00-00").unwrap();
    fs::write(&first, b"first").unwrap();
    let second = output_file(&dir, "2026-12-22_12-00-00").unwrap();
    assert_eq!(second, dir.join("2026-12-22_12-00-00-1.mp4"));
    let third = output_file(&dir, "2026-12-22_12-00-00").unwrap();
    assert_eq!(third, dir.join("2026-12-22_12-00-00-2.mp4"));
    assert_eq!(fs::read(first).unwrap(), b"first");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn output_directories_keep_home_even_with_repeated_separators() {
    let home = Some(OsStr::new("/home/u"));
    for (dir, expected) in [
        ("~", "/home/u"),
        ("~/", "/home/u"),
        ("~///", "/home/u"),
        ("~//Videos/woom", "/home/u/Videos/woom"),
        ("~///my clips", "/home/u/my clips"),
        ("~/Videos/woom", "/home/u/Videos/woom"),
    ] {
        validate_directory(dir).unwrap();
        assert_eq!(resolve_directory(dir, home).unwrap(), Path::new(expected));
    }
    assert_eq!(
        resolve_directory("/tmp/my videos", None).unwrap(),
        Path::new("/tmp/my videos")
    );
    assert!(resolve_directory("~/test", None).is_err());
    assert!(resolve_directory("~/test", Some(OsStr::new("relative"))).is_err());
}

#[test]
fn filename_uses_one_local_timestamp_and_the_selected_mode() {
    let (date, time) = local_date_time().unwrap();
    assert_eq!(date.len(), 10);
    assert_eq!(time.len(), 8);
    assert_eq!(&date[4..5], "-");
    assert_eq!(&time[2..3], "-");
    let template = "Woom-{mode}-{date}_{time}";
    for (mode, name) in [(Recording::Region, "region"), (Recording::Full, "full")] {
        assert_eq!(
            expand_filename(template, "2026-12-22", "15-30-00", mode),
            format!("Woom-{name}-2026-12-22_15-30-00")
        );
    }
}
