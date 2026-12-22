use crate::{
    App, CopyAction, Selection,
    annotations::Width,
    config::{
        self, Diagnostic, EXAMPLE, check_top_level, describe_value, format_diagnostics,
        parse_int_in_range,
    },
    panel::Panel,
    view,
};
use std::{
    collections::BTreeMap,
    fs,
    ops::Range,
    time::{Duration, Instant},
};
use toml::de::{DeTable, DeValue};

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

fn copy_triggers(
    name: &str,
    value: &DeValue<'_>,
    span: Range<usize>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Vec<Trigger>> {
    let full = format!("keybindings.{name}");
    let mut triggers = Vec::new();
    let mut push_one = |item: &DeValue<'_>, item_span: Range<usize>| -> bool {
        let Some(label) = item.as_str() else {
            diagnostics.push(Diagnostic::new(
                Some(item_span),
                Some(full.clone()),
                format!(
                    "expected a key name or a list of names, got {}",
                    describe_value(item)
                ),
            ));
            return false;
        };
        let trigger = match label.to_ascii_lowercase().as_str() {
            "mousemiddle" => Trigger::Middle { shift: false },
            "shift+mousemiddle" => Trigger::Middle { shift: true },
            _ => match Key::parse(label) {
                Some(key) => Trigger::Keyboard(key),
                None => {
                    diagnostics.push(Diagnostic::new(
                        Some(item_span),
                        Some(full.clone()),
                        format!("unsupported shortcut {label:?} for {name}"),
                    ));
                    return false;
                }
            },
        };
        if triggers.contains(&trigger) {
            diagnostics.push(Diagnostic::new(
                Some(item_span),
                Some(full.clone()),
                format!("duplicate shortcut {label:?} in {name}"),
            ));
            return false;
        }
        triggers.push(trigger);
        true
    };
    let mut ok = true;
    match value {
        DeValue::Array(list) if list.is_empty() => {
            diagnostics.push(Diagnostic::new(
                Some(span),
                Some(full),
                format!("{name} cannot be empty"),
            ));
            return None;
        }
        DeValue::Array(list) => {
            for item in list {
                ok &= push_one(item.get_ref(), item.span());
            }
        }
        single => ok &= push_one(single, span),
    }
    ok.then_some(triggers)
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

const SINGLE_KEY_ACTIONS: [&str; 12] = [
    "arrow",
    "line",
    "rectangle",
    "ellipse",
    "spotlight",
    "lock",
    "cursor",
    "reset",
    "undo",
    "ctrl_undo",
    "ctrl_redo",
    "region",
];

const KNOWN_KEYBINDINGS: [&str; 15] = [
    "arrow",
    "line",
    "rectangle",
    "ellipse",
    "stroke_width",
    "spotlight",
    "lock",
    "cursor",
    "reset",
    "undo",
    "ctrl_undo",
    "ctrl_redo",
    "region",
    "copy",
    "copy_exit",
];

impl Bindings {
    pub fn load() -> Self {
        let Some(path) = config::config_path() else {
            return Self::default();
        };
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                eprintln!("Woom: {}: {e}. Using default shortcuts.", path.display());
                return Self::default();
            }
        };
        match Self::parse_diagnostics(&text) {
            Ok(bindings) => bindings,
            Err(diags) => {
                eprintln!(
                    "Woom: {}\nUsing default shortcuts.",
                    format_diagnostics(&path, &text, &diags, false)
                );
                Self::default()
            }
        }
    }

    #[cfg(test)]
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        Self::parse_diagnostics(text).map_err(|diags| {
            let msg = diags
                .into_iter()
                .map(|d| d.message)
                .collect::<Vec<_>>()
                .join("; ");
            anyhow::anyhow!("{msg}")
        })
    }

    fn parse_diagnostics(text: &str) -> std::result::Result<Self, Vec<Diagnostic>> {
        let root = match DeTable::parse(text) {
            Ok(root) => root,
            Err(err) => return Err(vec![Diagnostic::from_toml_error(err)]),
        };
        let mut diagnostics = Vec::new();
        check_top_level(root.get_ref(), &mut diagnostics);
        let bindings = validate_sections(root.get_ref(), &mut diagnostics);
        if diagnostics.is_empty() {
            Ok(bindings.unwrap_or_default())
        } else {
            Err(diagnostics)
        }
    }

    fn from_table(overrides: &DeTable<'_>, diagnostics: &mut Vec<Diagnostic>) -> Option<Self> {
        let before = diagnostics.len();
        let default_root = DeTable::parse(EXAMPLE).expect("valid built-in config");
        let default_keys = default_root
            .get_ref()
            .get("keybindings")
            .and_then(|v| v.get_ref().as_table())
            .expect("missing built-in keybindings");

        for (key, _) in overrides {
            let name = key.get_ref().as_ref();
            if !KNOWN_KEYBINDINGS.contains(&name) {
                diagnostics.push(Diagnostic::new(
                    Some(key.span()),
                    Some(format!("keybindings.{name}")),
                    format!("unknown shortcut {name}"),
                ));
            }
        }

        let default_width = !overrides.contains_key("stroke_width");
        let default_copy = !overrides.contains_key("copy");
        let default_exit = !overrides.contains_key("copy_exit");

        let lookup = |name: &str| -> (&DeValue<'_>, Option<Range<usize>>) {
            if let Some(entry) = overrides.get(name) {
                (entry.get_ref(), Some(entry.span()))
            } else {
                let entry = default_keys.get(name).expect("missing built-in default");
                (entry.get_ref(), None)
            }
        };

        let mut used: Vec<(Key, bool, &'static str)> = Vec::new();
        let mut bound = BTreeMap::new();
        let mut bind = |name: &'static str| -> Option<Key> {
            let (value, span) = lookup(name);
            let full = format!("keybindings.{name}");
            let Some(label) = value.as_str() else {
                diagnostics.push(Diagnostic::new(
                    span,
                    Some(full),
                    format!(
                        "{name} must be a key name in quotes, got {}",
                        describe_value(value)
                    ),
                ));
                return None;
            };
            let Some(key) = Key::parse(label) else {
                diagnostics.push(Diagnostic::new(
                    span,
                    Some(full),
                    format!("unsupported key {label:?} for {name}"),
                ));
                return None;
            };
            // Chords and mouse combinations have room for one narrow key.
            if key.width() > 24 && !matches!(name, "cursor" | "lock" | "reset" | "spotlight") {
                diagnostics.push(Diagnostic::new(
                    span,
                    Some(full),
                    format!("{name} needs a single letter or digit"),
                ));
                return None;
            }
            let ctrl = name.starts_with("ctrl_");
            if let Some((_, _, other)) = used.iter().find(|&&(k, c, _)| k == key && c == ctrl) {
                diagnostics.push(Diagnostic::new(
                    span,
                    Some(full),
                    format!("{name} and {other} both use {label}"),
                ));
                return None;
            }
            used.push((key, ctrl, name));
            Some(key)
        };

        for name in SINGLE_KEY_ACTIONS {
            if let Some(key) = bind(name) {
                bound.insert(name, key);
            }
        }
        // Older configs may use W for a tool or copy. An implicit shortcut yields to those.
        let mut stroke_width = if default_width {
            None
        } else {
            bind("stroke_width")
        };

        let (copy_val, copy_span) = lookup("copy");
        let mut copy = copy_triggers(
            "copy",
            copy_val,
            copy_span.clone().unwrap_or(0..0),
            diagnostics,
        );
        let (exit_val, exit_span) = lookup("copy_exit");
        let mut copy_exit = copy_triggers(
            "copy_exit",
            exit_val,
            exit_span.clone().unwrap_or(0..0),
            diagnostics,
        );

        let owner = |trigger: &Trigger| {
            used.iter().find_map(|&(key, ctrl, name)| {
                (!ctrl && *trigger == Trigger::Keyboard(key)).then_some(name)
            })
        };

        if let (Some(copy_list), Some(exit_list)) = (copy.as_mut(), copy_exit.as_mut()) {
            if default_width {
                let key = default_keys
                    .get("stroke_width")
                    .and_then(|v| Key::parse(v.get_ref().as_str()?))
                    .expect("invalid built-in stroke width key");
                let trigger = Trigger::Keyboard(key);
                if owner(&trigger).is_none()
                    && !copy_list.contains(&trigger)
                    && !exit_list.contains(&trigger)
                {
                    stroke_width = Some(key);
                }
            }
            if default_copy {
                copy_list.retain(|t| owner(t).is_none() && !exit_list.contains(t));
            }
            if default_exit {
                exit_list.retain(|t| owner(t).is_none() && !copy_list.contains(t));
            }
            for (name, triggers, span) in [
                ("copy", &*copy_list, copy_span.clone()),
                ("copy_exit", &*exit_list, exit_span.clone()),
            ] {
                let full = format!("keybindings.{name}");
                if triggers.is_empty() {
                    diagnostics.push(Diagnostic::new(
                        span.clone(),
                        Some(full.clone()),
                        format!("no shortcuts left for {name}"),
                    ));
                }
                for t in triggers {
                    if let Some(other) = owner(t) {
                        diagnostics.push(Diagnostic::new(
                            span.clone(),
                            Some(full.clone()),
                            format!("{name} conflicts with {other}"),
                        ));
                    }
                }
            }
            if copy_list.iter().any(|t| exit_list.contains(t)) {
                diagnostics.push(Diagnostic::new(
                    exit_span.or(copy_span),
                    Some("keybindings.copy_exit".into()),
                    "copy and copy_exit share a shortcut",
                ));
            }
        }

        if diagnostics.len() != before {
            return None;
        }
        Some(Self {
            initial_width: Width::default(),
            arrow: bound["arrow"],
            line: bound["line"],
            rectangle: bound["rectangle"],
            ellipse: bound["ellipse"],
            spotlight: bound["spotlight"],
            lock: bound["lock"],
            cursor: bound["cursor"],
            reset: bound["reset"],
            undo: bound["undo"],
            ctrl_undo: bound["ctrl_undo"],
            ctrl_redo: bound["ctrl_redo"],
            region: bound["region"],
            stroke_width,
            copy: copy?,
            copy_exit: copy_exit?,
        })
    }
}

pub(crate) fn validate_sections(
    root: &DeTable<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Bindings> {
    let mut bindings = match root.get("keybindings") {
        None => Some(Bindings::default()),
        Some(section) => match section.get_ref().as_table() {
            Some(keys) => Bindings::from_table(keys, diagnostics),
            None => {
                diagnostics.push(Diagnostic::new(
                    Some(section.span()),
                    Some("keybindings".into()),
                    format!(
                        "expected a [keybindings] table, got {}",
                        describe_value(section.get_ref())
                    ),
                ));
                None
            }
        },
    };
    if let Some(drawing) = root.get("drawing") {
        match drawing.get_ref().as_table() {
            Some(settings) => {
                for (key, value) in settings {
                    let name = key.get_ref().as_ref();
                    let full = format!("drawing.{name}");
                    if name == "stroke_width" {
                        match parse_int_in_range(value.get_ref(), Width::MIN, Width::MAX) {
                            Ok(n) => {
                                if let Some(b) = bindings.as_mut() {
                                    b.initial_width = Width(n);
                                }
                            }
                            Err(msg) => diagnostics.push(Diagnostic::new(
                                Some(value.span()),
                                Some(full),
                                msg,
                            )),
                        }
                    } else {
                        diagnostics.push(Diagnostic::new(
                            Some(key.span()),
                            Some(full),
                            format!("unknown drawing setting {name}"),
                        ));
                    }
                }
            }
            None => diagnostics.push(Diagnostic::new(
                Some(drawing.span()),
                Some("drawing".into()),
                format!(
                    "expected a [drawing] table, got {}",
                    describe_value(drawing.get_ref())
                ),
            )),
        }
    }
    bindings
}

impl Default for Bindings {
    fn default() -> Self {
        let empty = DeTable::new();
        let mut diagnostics = Vec::new();
        Self::from_table(&empty, &mut diagnostics).expect("valid built-in shortcuts")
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
