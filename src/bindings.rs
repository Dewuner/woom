use crate::{App, CopyAction, Selection, view};
use anyhow::{Context, Result, bail};
use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};

// Linux evdev codes also index the rows of assets/keys.svg.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key(u32);

impl Key {
    pub const ESC: Self = Self(1);
    pub const TAB: Self = Self(15);
    pub const ENTER: Self = Self(28);
    pub const CTRL: Self = Self(29);
    pub const SHIFT: Self = Self(42);
    pub const QUESTION: Self = Self(53); // Shift + slash
    pub const SPACE: Self = Self(57);
    pub const COLORS: [Self; 6] = [Self(2), Self(3), Self(4), Self(5), Self(6), Self(7)];

    fn parse(label: &str) -> Option<Self> {
        let label = label.to_ascii_uppercase();
        match label.as_str() {
            "TAB" => Some(Self::TAB),
            "SPACE" => Some(Self::SPACE),
            "ENTER" => Some(Self::ENTER),
            _ if label.len() == 1 => [
                (8, "7890"),
                (16, "QWERTYUIOP"),
                (30, "ASDFGHJKL"),
                (44, "ZXCVBNM"),
            ]
            .into_iter()
            .find_map(|(start, row)| row.find(&label).map(|i| Self(start + i as u32))),
            _ => None,
        }
    }

    pub fn code(self) -> u32 {
        self.0
    }

    pub fn width(self) -> usize {
        match self {
            Self::ESC | Self::TAB => 36,
            Self::CTRL => 44,
            Self::SHIFT | Self::SPACE | Self::ENTER => 52,
            _ => 24,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Bindings {
    pub arrow: Key,
    pub line: Key,
    pub rectangle: Key,
    pub ellipse: Key,
    pub spotlight: Key,
    pub lock: Key,
    pub cursor: Key,
    pub reset: Key,
    pub undo: Key,
    pub ctrl_undo: Key,
    pub ctrl_redo: Key,
    pub region: Key,
    pub copy: Key,
    pub copy_exit: Key,
}

pub const EXAMPLE: &str = include_str!("../assets/config.example.toml");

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

impl Bindings {
    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self::default();
        };
        let result = match fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(e) => Err(e.into()),
        };
        result.unwrap_or_else(|e| {
            eprintln!("Woom: {}: {e:#}. Using default shortcuts.", path.display());
            Self::default()
        })
    }

    fn parse(text: &str) -> Result<Self> {
        let mut root = text.parse::<toml::Table>()?;
        let section = root.remove("keybindings");
        if let Some(name) = root.keys().next() {
            bail!("unknown setting {name}");
        }
        match section {
            None => Ok(Self::default()),
            Some(toml::Value::Table(keys)) => Self::from_table(keys),
            _ => bail!("expected a [keybindings] table"),
        }
    }

    fn from_table(overrides: toml::Table) -> Result<Self> {
        let mut defaults = EXAMPLE.parse::<toml::Table>()?;
        let keys = defaults["keybindings"]
            .as_table_mut()
            .context("missing built-in keybindings")?;
        keys.extend(overrides);
        let mut used = Vec::new();
        let mut bind = |name: &'static str| -> Result<Key> {
            let value = keys
                .remove(name)
                .with_context(|| format!("missing default for {name}"))?;
            let label = value
                .as_str()
                .with_context(|| format!("{name} must be a key name in quotes"))?;
            let key = Key::parse(label)
                .with_context(|| format!("unsupported key {label:?} for {name}"))?;
            // Chords and mouse combinations have room for one narrow key.
            if key.width() > 24
                && !matches!(
                    name,
                    "cursor" | "lock" | "copy_exit" | "reset" | "copy" | "spotlight"
                )
            {
                bail!("{name} needs a single letter or digit");
            }
            let ctrl = name.starts_with("ctrl_");
            if let Some((_, _, other)) = used.iter().find(|&&(k, c, _)| k == key && c == ctrl) {
                bail!("{name} and {other} both use {label}");
            }
            used.push((key, ctrl, name));
            Ok(key)
        };
        let result = Self {
            arrow: bind("arrow")?,
            line: bind("line")?,
            rectangle: bind("rectangle")?,
            ellipse: bind("ellipse")?,
            spotlight: bind("spotlight")?,
            lock: bind("lock")?,
            cursor: bind("cursor")?,
            reset: bind("reset")?,
            undo: bind("undo")?,
            ctrl_undo: bind("ctrl_undo")?,
            ctrl_redo: bind("ctrl_redo")?,
            region: bind("region")?,
            copy: bind("copy")?,
            copy_exit: bind("copy_exit")?,
        };
        if let Some(name) = keys.keys().next() {
            bail!("unknown shortcut {name}");
        }
        Ok(result)
    }
}

impl Default for Bindings {
    fn default() -> Self {
        Self::from_table(toml::Table::new()).expect("valid built-in shortcuts")
    }
}

impl App {
    pub fn restore_tools(&mut self, keys: &[u8]) {
        let (held, _) = keys.as_chunks::<4>();
        let down = |key: Key| held.contains(&key.code().to_ne_bytes());
        self.line = down(self.bindings.line);
        self.arrow = down(self.bindings.arrow);
        self.rectangle = down(self.bindings.rectangle);
        self.circle = down(self.bindings.ellipse);
    }

    pub fn key(&mut self, code: u32, pressed: bool) {
        let key = Key(code);
        let b = self.bindings;
        if pressed && self.ctrl && key == b.ctrl_redo {
            self.annotations.redo();
        } else if pressed && self.ctrl && key == b.ctrl_undo {
            self.annotations.undo();
        } else if key == b.line {
            self.line = pressed;
        } else if key == b.arrow {
            self.arrow = pressed;
        } else if key == b.ellipse {
            self.circle = pressed;
        } else if key == b.rectangle {
            self.rectangle = pressed;
        } else if pressed {
            if key == Key::ESC {
                if self.help {
                    self.help = false;
                } else {
                    self.quit = true;
                }
            } else if key == Key::QUESTION && self.shift {
                self.help = !self.help;
                self.palette_until = None;
            } else if key == b.cursor {
                self.style = self.style.next();
            } else if key == b.undo && !self.ctrl {
                self.annotations.undo();
            } else if key == b.spotlight {
                self.spotlight.toggle(Instant::now());
            } else if key == b.lock {
                self.spotlight.toggle_lock(self.cursor);
            } else if key == b.region && !self.ctrl {
                self.camera.stop();
                self.annotations.cancel();
                self.copy = None;
                self.selection = Selection::Waiting;
            } else if (key == b.copy || key == b.copy_exit)
                && !self.ctrl
                && !self.selection.selecting()
            {
                self.copy = Some(if key == b.copy {
                    CopyAction::Stay
                } else {
                    CopyAction::Exit
                });
            } else if key == b.reset {
                self.annotations.cancel();
                self.camera = view::Camera::default();
            } else if !self.ctrl
                && !self.shift
                && let Some(i) = Key::COLORS.iter().position(|&k| k == key)
            {
                self.annotations.color = i;
                if !self.help {
                    self.palette_until = Some(Instant::now() + Duration::from_millis(1200));
                }
            }
        }
    }
}

#[test]
fn template_matches_default_bindings() {
    assert!(Bindings::parse(EXAMPLE).unwrap() == Bindings::default());
}

#[test]
fn changed_binding_drives_press_release_and_focus() {
    let mut app = App {
        bindings: Bindings::parse("[keybindings]\nline = 'e'").unwrap(),
        ..Default::default()
    };
    app.key(32, true);
    assert!(app.tool() == crate::Tool::Pen);
    app.key(18, true);
    assert!(app.tool() == crate::Tool::Line);
    app.ctrl = true;
    app.key(18, false);
    assert!(app.tool() == crate::Tool::Pen);
    app.restore_tools(&18_u32.to_ne_bytes());
    assert!(app.tool() == crate::Tool::Line);
    app.restore_tools(&[]);
    assert!(app.tool() == crate::Tool::Pen);
}

#[test]
fn reject_conflicts_reserved_keys_and_unknown_names() {
    for entry in [
        "line='A'",
        "line='Esc'",
        "line='1'",
        "line='Shift'",
        "line='Tab'",
        "line=2",
        "lin='D'",
        "ctrl_redo='z'",
        "line='D'\nline='E'",
    ] {
        assert!(
            Bindings::parse(&format!("[keybindings]\n{entry}")).is_err(),
            "{entry}"
        );
    }
    assert!(Bindings::parse("line='A'").is_err());
    assert!(Bindings::parse("").unwrap() == Bindings::default());
    let swapped = Bindings::parse("[keybindings]\narrow='D'\nline='A'").unwrap();
    assert_eq!(swapped.arrow, Bindings::default().line);
    assert_eq!(swapped.line, Bindings::default().arrow);
}
