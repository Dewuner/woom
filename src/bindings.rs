use crate::{App, CopyAction, Selection, annotations::Width, panel::Panel, view};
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trigger {
    Keyboard(Key),
    Middle { shift: bool },
}

fn copy_triggers(name: &str, value: &toml::Value) -> Result<Vec<Trigger>> {
    let values = match value {
        toml::Value::Array(list) if list.is_empty() => bail!("{name} cannot be empty"),
        toml::Value::Array(list) => list.as_slice(),
        single => std::slice::from_ref(single),
    };
    let mut triggers = Vec::new();
    for value in values {
        let label = value
            .as_str()
            .with_context(|| format!("{name} expects a key name or a list of names"))?;
        let trigger = match label.to_ascii_lowercase().as_str() {
            "mousemiddle" => Trigger::Middle { shift: false },
            "shift+mousemiddle" => Trigger::Middle { shift: true },
            _ => Trigger::Keyboard(
                Key::parse(label)
                    .with_context(|| format!("unsupported shortcut {label:?} for {name}"))?,
            ),
        };
        if triggers.contains(&trigger) {
            bail!("duplicate shortcut {label:?} in {name}");
        }
        triggers.push(trigger);
    }
    Ok(triggers)
}

#[derive(PartialEq)]
pub struct Bindings {
    pub stroke_width: Option<Key>,
    pub initial_width: Width,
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
    pub copy: Vec<Trigger>,
    pub copy_exit: Vec<Trigger>,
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
        let drawing = root.remove("drawing");
        if let Some(name) = root.keys().next() {
            bail!("unknown setting {name}");
        }
        let mut bindings = match section {
            None => Self::default(),
            Some(toml::Value::Table(keys)) => Self::from_table(keys)?,
            _ => bail!("expected a [keybindings] table"),
        };
        if let Some(mut drawing) = drawing {
            let settings = drawing
                .as_table_mut()
                .context("expected a [drawing] table")?;
            if let Some(value) = settings.remove("stroke_width") {
                let n = value
                    .as_integer()
                    .and_then(|n| u16::try_from(n).ok())
                    .filter(|n| (Width::MIN..=Width::MAX).contains(n))
                    .context("drawing.stroke_width must be an integer from 25 to 300")?;
                bindings.initial_width = Width(n);
            }
            if let Some(name) = settings.keys().next() {
                bail!("unknown drawing setting {name}");
            }
        }
        Ok(bindings)
    }

    fn from_table(overrides: toml::Table) -> Result<Self> {
        let mut defaults = EXAMPLE.parse::<toml::Table>()?;
        let keys = defaults["keybindings"]
            .as_table_mut()
            .context("missing built-in keybindings")?;
        let default_width = !overrides.contains_key("stroke_width");
        let default_copy = !overrides.contains_key("copy");
        let default_exit = !overrides.contains_key("copy_exit");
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
            if key.width() > 24 && !matches!(name, "cursor" | "lock" | "reset" | "spotlight") {
                bail!("{name} needs a single letter or digit");
            }
            let ctrl = name.starts_with("ctrl_");
            if let Some((_, _, other)) = used.iter().find(|&&(k, c, _)| k == key && c == ctrl) {
                bail!("{name} and {other} both use {label}");
            }
            used.push((key, ctrl, name));
            Ok(key)
        };
        // Older configs may use W for a tool or copy. An implicit shortcut yields to those.
        let mut result = Self {
            initial_width: Width::default(),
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
            stroke_width: if default_width {
                None
            } else {
                Some(bind("stroke_width")?)
            },
            copy: copy_triggers("copy", &keys.remove("copy").context("missing copy")?)?,
            copy_exit: copy_triggers(
                "copy_exit",
                &keys.remove("copy_exit").context("missing copy_exit")?,
            )?,
        };
        // Older partial configs may already use E or Q for another action.
        let owner = |trigger: &Trigger| {
            used.iter().find_map(|&(key, ctrl, name)| {
                (!ctrl && *trigger == Trigger::Keyboard(key)).then_some(name)
            })
        };
        if default_width {
            let key = keys
                .remove("stroke_width")
                .and_then(|v| Key::parse(v.as_str()?))
                .context("invalid built-in stroke width key")?;
            let trigger = Trigger::Keyboard(key);
            if owner(&trigger).is_none()
                && !result.copy.contains(&trigger)
                && !result.copy_exit.contains(&trigger)
            {
                result.stroke_width = Some(key);
            }
        }
        if default_copy {
            result
                .copy
                .retain(|t| owner(t).is_none() && !result.copy_exit.contains(t));
        }
        if default_exit {
            result
                .copy_exit
                .retain(|t| owner(t).is_none() && !result.copy.contains(t));
        }
        for (name, triggers) in [("copy", &result.copy), ("copy_exit", &result.copy_exit)] {
            if triggers.is_empty() {
                bail!("no shortcuts left for {name}");
            }
            for t in triggers {
                if let Some(other) = owner(t) {
                    bail!("{name} conflicts with {other}");
                }
            }
        }
        if result.copy.iter().any(|t| result.copy_exit.contains(t)) {
            bail!("copy and copy_exit share a shortcut");
        }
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
        if self.picking_recording {
            return;
        }
        let (held, _) = keys.as_chunks::<4>();
        let down = |key: Key| held.contains(&key.code().to_ne_bytes());
        self.line = down(self.bindings.line);
        self.arrow = down(self.bindings.arrow);
        self.rectangle = down(self.bindings.rectangle);
        self.circle = down(self.bindings.ellipse);
        self.hold_width(self.bindings.stroke_width.is_some_and(down));
    }

    fn hold_width(&mut self, held: bool) {
        if held != self.width_held {
            self.width_held = held;
            self.width_scroll = 0.;
            self.notice = (!held).then(|| {
                (
                    Instant::now() + Duration::from_millis(800),
                    Panel::Width(self.annotations.width),
                )
            });
        }
    }

    pub fn request_copy(&mut self, trigger: Trigger) {
        if self.ctrl || self.selection.selecting() || self.annotations.drawing() {
            return;
        }
        if self.bindings.copy.contains(&trigger) {
            self.copy = Some(CopyAction::Stay);
        } else if self.bindings.copy_exit.contains(&trigger) {
            self.copy = Some(CopyAction::Exit);
        }
    }

    pub fn key(&mut self, code: u32, pressed: bool) {
        let key = Key(code);
        if self.picking_recording && key != Key::ESC {
            return;
        }
        let b = &self.bindings;
        if pressed && self.ctrl && key == b.ctrl_redo {
            self.annotations.redo();
        } else if pressed && self.ctrl && key == b.ctrl_undo {
            self.annotations.undo();
        } else if Some(key) == b.stroke_width {
            self.hold_width(pressed);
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
                self.notice = None;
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
            } else if key == b.reset {
                self.annotations.cancel();
                self.camera = view::Camera::default();
            } else if !self.ctrl
                && !self.shift
                && let Some(i) = Key::COLORS.iter().position(|&k| k == key)
            {
                self.annotations.color = i;
                if !self.help {
                    self.notice =
                        Some((Instant::now() + Duration::from_millis(1200), Panel::Palette));
                }
            } else {
                self.request_copy(Trigger::Keyboard(key));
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
        "copy=[]",
        "copy=[1]",
        "copy=['Y', 'y']",
        "copy_exit=['Q', 'A']",
        "copy='Shift+MouseLeft'",
        "copy='MouseMiddle'\ncopy_exit='mousemiddle'",
        "copy=['E', 'T']\ncopy_exit='t'",
        "line=['W']",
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

#[test]
fn only_left_hand_keys_and_middle_clicks_copy_by_default() {
    let mut app = App::default();
    for code in [21, 28] {
        // Y, Enter
        app.key(code, true);
        app.key(code, false);
        assert!(app.copy.is_none());
    }
    app.key(18, true); // E
    assert!(matches!(app.copy.take(), Some(CopyAction::Stay)));
    app.key(18, false);
    assert!(app.copy.is_none());
    app.key(16, true); // Q
    assert!(matches!(app.copy.take(), Some(CopyAction::Exit)));
    app.request_copy(Trigger::Middle { shift: true });
    assert!(matches!(app.copy.take(), Some(CopyAction::Stay)));
    app.request_copy(Trigger::Middle { shift: false });
    assert!(matches!(app.copy.take(), Some(CopyAction::Exit)));
}

#[test]
fn copy_is_blocked_during_selection_drawing_and_ctrl() {
    let mut app = App {
        selection: Selection::Waiting,
        ..Default::default()
    };
    let blocked = |app: &mut App| {
        app.key(16, true);
        app.request_copy(Trigger::Middle { shift: false });
        app.request_copy(Trigger::Middle { shift: true });
        assert!(app.copy.is_none());
    };
    blocked(&mut app);
    app.selection = Selection::Drag((0., 0.), (0.5, 0.5));
    blocked(&mut app);
    app.selection = Selection::Full;
    app.annotations.begin(crate::Tool::Pen, (0., 0.));
    blocked(&mut app);
    app.annotations.cancel();
    app.ctrl = true;
    blocked(&mut app);
}

#[test]
fn explicit_keys_override_implicit_copy_shortcuts() {
    let old = Bindings::parse("[keybindings]\ncopy='Y'\ncopy_exit='Enter'").unwrap();
    assert_eq!(old.copy, [Trigger::Keyboard(Key(21))]);
    assert_eq!(old.copy_exit, [Trigger::Keyboard(Key::ENTER)]);
    let partial = Bindings::parse("[keybindings]\nline='E'\narrow='Q'").unwrap();
    assert_eq!(partial.line, Key(18));
    assert_eq!(partial.arrow, Key(16));
    assert_eq!(partial.copy, [Trigger::Middle { shift: true }]);
    assert_eq!(partial.copy_exit, [Trigger::Middle { shift: false }]);
    let mouse =
        Bindings::parse("[keybindings]\ncopy='mousemiddle'\ncopy_exit=['Shift+MouseMiddle']")
            .unwrap();
    assert_eq!(mouse.copy, [Trigger::Middle { shift: false }]);
    assert_eq!(mouse.copy_exit, [Trigger::Middle { shift: true }]);
}

#[test]
fn width_binding_uses_config_and_preserves_existing_w_shortcuts() {
    let mut app = App {
        bindings: Bindings::parse(
            "[keybindings]\nline='W'\nstroke_width='T'\n[drawing]\nstroke_width=175",
        )
        .unwrap(),
        ..Default::default()
    };
    assert_eq!(app.bindings.initial_width, Width(175));
    app.key(17, true);
    assert!(app.line && !app.width_held);
    app.restore_tools(&20u32.to_ne_bytes());
    assert!(!app.line && app.width_held);
    app.key(20, false);
    assert!(!app.width_held);
    for old in ["line='W'", "copy=['W','Y']"] {
        let b = Bindings::parse(&format!("[keybindings]\n{old}")).unwrap();
        assert!(b.stroke_width.is_none());
    }
    for invalid in [
        "[drawing]\nstroke_width=24",
        "[drawing]\nstroke_width=301",
        "[drawing]\nstroke_width='100'",
        "[drawing]\nother=100",
        "[keybindings]\nstroke_width='D'",
        "[keybindings]\nstroke_width='W'\ncopy='W'",
    ] {
        assert!(Bindings::parse(invalid).is_err(), "{invalid}");
    }
}
