use std::{env, fs, process::Command};

#[test]
fn config_commands_work_without_wayland_and_preserve_edits() {
    let root = env::temp_dir().join(format!("woom-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let path = root.join("woom/config.toml");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_woom"))
            .env_clear()
            .env("XDG_CONFIG_HOME", &root)
            .args(args)
            .output()
            .unwrap()
    };

    let help = run(&["--help"]);
    assert!(help.status.success());
    assert!(
        !help.stdout.contains(&0x1b),
        "piped help must be plain text"
    );
    let help_text = String::from_utf8(help.stdout).unwrap();
    assert!(help_text.contains(&path.display().to_string()));
    assert!(help_text.contains("--check-config"));

    assert_eq!(
        run(&["--version"]).stdout,
        concat!("woom ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
    );

    let example = run(&["--print-config"]);
    assert!(example.status.success());
    assert_eq!(
        example.stdout,
        include_bytes!("../assets/config.example.toml")
    );

    assert!(!run(&["--init-config", "--region"]).status.success());
    assert!(!run(&["--unknown"]).status.success());
    assert!(!path.exists());

    // Missing config file still succeeds under --check-config and explains defaults.
    let missing = run(&["--check-config"]);
    assert!(missing.status.success());
    assert!(!missing.stdout.contains(&0x1b));
    let missing_out = String::from_utf8(missing.stdout).unwrap();
    assert!(missing_out.contains("using defaults"));
    assert!(missing_out.contains(&path.display().to_string()));
    assert!(!path.exists());

    // Missing both XDG_CONFIG_HOME and HOME fails cleanly.
    let no_env = Command::new(env!("CARGO_BIN_EXE_woom"))
        .env_clear()
        .arg("--check-config")
        .output()
        .unwrap();
    assert!(!no_env.status.success());

    // Init creates the default template, and --check-config validates it without HOME.
    assert!(run(&["--init-config"]).status.success());
    assert_eq!(fs::read(&path).unwrap(), example.stdout);
    let ok = run(&["--check-config"]);
    assert!(ok.status.success());
    assert!(!ok.stdout.contains(&0x1b));
    assert!(!root.join("Videos").exists());

    // Minimal recording override and legacy config both pass validation.
    let minimal = "[recording]\nmax_fps = 30\n";
    fs::write(&path, minimal).unwrap();
    assert!(run(&["--check-config"]).status.success());
    assert!(!run(&["--init-config"]).status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), minimal);

    // Invalid config returns non-zero with line/column, field names, and no ANSI escapes.
    let bad = "[keybindings]\nline = 'A'\n[recording]\ndirectory = 'relative/dir'\nfilename = 'clip.mp4'\nmax_fps = 999\ncodec = 'avc'\n[recording.hud]\ntimer = 'yes'\n";
    fs::write(&path, bad).unwrap();
    let check_bad = run(&["--check-config"]);
    assert!(!check_bad.status.success());
    assert!(
        !check_bad.stderr.contains(&0x1b),
        "piped check-config stderr must be plain text"
    );
    let err_text = String::from_utf8(check_bad.stderr).unwrap();
    for needle in [
        "keybindings.line",
        "recording.directory",
        "recording.filename",
        "recording.max_fps",
        "recording.codec",
        "recording.hud.timer",
        ":6:",
        "h264",
        ".mp4",
    ] {
        assert!(
            err_text.contains(needle),
            "expected {needle:?} in stderr:\n{err_text}"
        );
    }

    // Quoted TOML keys can contain control characters after decoding.
    fs::write(
        &path,
        r#"[recording]
"\u001b[31m坏键\n" = 1
"#,
    )
    .unwrap();
    let escaped = run(&["--check-config"]);
    assert!(!escaped.status.success());
    let error = String::from_utf8(escaped.stderr).unwrap();
    assert!(!error.contains('\x1b'));
    assert!(error.contains("坏键"));
    assert_eq!(error.lines().count(), 1);

    // Invalid TOML syntax also returns non-zero cleanly.
    fs::write(&path, "[recording\nmax_fps = 30\n").unwrap();
    let syntax = run(&["--check-config"]);
    assert!(!syntax.status.success());
    assert!(!syntax.stderr.contains(&0x1b));
    assert!(
        String::from_utf8(syntax.stderr)
            .unwrap()
            .contains("TOML syntax error")
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn recording_entry_validates_config_and_notifies_without_ansi() {
    use std::os::unix::fs::PermissionsExt;

    let root = env::temp_dir().join(format!("woom-rec-cli-{}", std::process::id()));
    let bin = root.join("bin");
    let cfg_dir = root.join("config/woom");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&cfg_dir).unwrap();
    let cfg = cfg_dir.join("config.toml");
    let notices = root.join("notices");

    // Mock notify-send to record desktop notifications.
    let notify_script = bin.join("notify-send");
    fs::write(
        &notify_script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n",
            notices.display()
        ),
    )
    .unwrap();
    let mut perms = fs::metadata(&notify_script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&notify_script, perms).unwrap();

    // 1. Invalid [recording] rejects --record and --record-full with plain-text notification.
    fs::write(
        &cfg,
        r#"[recording]
"\u001b[31m" = 1
directory = '~/never-created'
max_fps = 999
codec = 'avc'
"#,
    )
    .unwrap();
    for flag in ["--record", "--record-full"] {
        let _ = fs::remove_file(&notices);
        let out = Command::new(env!("CARGO_BIN_EXE_woom"))
            .env_clear()
            .env("PATH", &bin)
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_RUNTIME_DIR", &root)
            .arg(flag)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{flag} must fail on invalid config");
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(stderr.contains("recording.max_fps"));
        assert!(stderr.contains("recording.codec"));
        assert!(stderr.contains("--check-config"));
        assert!(!stderr.contains('\x1b'));
        let notice = fs::read_to_string(&notices).unwrap();
        assert!(notice.contains("录屏失败："));
        assert!(notice.contains("--check-config"));
        assert_eq!(notice.lines().count(), 1);
        assert!(!notice.contains("recording.codec"));
        assert!(!notice.contains('\x1b'));
        assert!(!root.join("never-created").exists());
    }

    // 2. --status does not read or fail on invalid recording config.
    let status = Command::new(env!("CARGO_BIN_EXE_woom"))
        .env_clear()
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_RUNTIME_DIR", &root)
        .arg("--status")
        .output()
        .unwrap();
    assert!(status.status.success());
    assert_eq!(
        String::from_utf8(status.stdout).unwrap().trim(),
        r#"{"state":"idle"}"#
    );

    // 3. Invalid [keybindings] with valid [recording] passes config loading and reaches output selection.
    fs::write(
        &cfg,
        "[keybindings]\nline = 'A'\n[recording]\nmax_fps = 30\n",
    )
    .unwrap();
    let _ = fs::remove_file(&notices);
    let out = Command::new(env!("CARGO_BIN_EXE_woom"))
        .env_clear()
        .env("PATH", &bin)
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_RUNTIME_DIR", &root)
        .arg("--record-full")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        !stderr.contains("keybindings"),
        "recording should ignore keybinding errors, got: {stderr}"
    );

    fs::remove_dir_all(root).unwrap();
}
