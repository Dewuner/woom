use std::{
    ffi::OsStr,
    fmt::Write,
    os::unix::{ffi::OsStrExt, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
};

use crate::{cli::display_path, config::RecordingConfig};

fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        match byte {
            b'/' | b'-' | b'.' | b'_' | b'~' | b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => {
                uri.push(byte as char)
            }
            _ => write!(uri, "%{byte:02X}").unwrap(),
        }
    }
    uri
}

pub(super) fn after_save(path: &Path, config: &RecordingConfig) -> std::io::Result<()> {
    if !config.notify_on_save && !config.copy_on_save {
        return Ok(());
    }
    let label = display_path(path)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    // The listener outlives Woom. Pass paths only as arguments, never as shell code.
    Command::new("sh")
        .args(["-c", include_str!("actions.sh"), "woom-saved"])
        .arg(format!("录屏已保存到 {label}"))
        .arg(file_uri(path))
        .arg(path.parent().unwrap())
        .arg(config.copy_on_save.to_string())
        .arg(config.notify_on_save.to_string())
        .args(config.reveal_command.iter().flatten().map(|arg| {
            if arg == "{file}" {
                path.as_os_str()
            } else {
                OsStr::new(arg)
            }
        }))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_preserves_unix_bytes_and_escapes_list_delimiters() {
        let path = Path::new(OsStr::from_bytes(b"/a-._~/'#%? \r\n\xff.mp4"));
        assert_eq!(file_uri(path), "file:///a-._~/%27%23%25%3F%20%0D%0A%FF.mp4");
    }
}
