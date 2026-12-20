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
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .contains(&path.display().to_string())
    );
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
    assert!(run(&["--init-config"]).status.success());
    assert_eq!(fs::read(&path).unwrap(), example.stdout);
    let edited = "[keybindings]\nline = 'E'\n";
    fs::write(&path, edited).unwrap();
    assert!(!run(&["--init-config"]).status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), edited);
    fs::remove_dir_all(root).unwrap();
}
