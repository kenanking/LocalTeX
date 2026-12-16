use std::collections::BTreeMap;
use std::str::FromStr;

use global_hotkey::hotkey::{Code, HotKey, Modifiers as HotMods};
use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, OperatingSystem};
use serde::{Deserialize, Serialize};

use crate::actions::{
    Capture, CopyExport, DeleteSelected, OpenSettings, PasteSnip, StartDraw, UploadImage,
};

const HOST_OS: OperatingSystem = if cfg!(target_os = "windows") {
    OperatingSystem::Windows
} else if cfg!(target_os = "macos") {
    OperatingSystem::Mac
} else {
    OperatingSystem::Linux
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutId {
    Capture,
    Show,
    Upload,
    Paste,
    Draw,
    Copy,
    Delete,
    Settings,
}

impl ShortcutId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Capture => "capture",
            Self::Show => "show",
            Self::Upload => "upload",
            Self::Paste => "paste",
            Self::Draw => "draw",
            Self::Copy => "copy",
            Self::Delete => "delete",
            Self::Settings => "settings",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Capture,
    Document,
    Window,
}

impl Group {
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Capture => "shortcut.group.capture",
            Self::Document => "shortcut.group.document",
            Self::Window => "shortcut.group.window",
        }
    }
}

/// Catalog-facing OS commands. Tray Quit is not a shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlobalCmd {
    Capture,
    Show,
}

pub struct Spec {
    pub id: ShortcutId,
    pub group: Group,
    pub label: &'static str,
    pub default: &'static str,
    pub context: Option<&'static str>,
    pub required: bool,
    pub os: Option<GlobalCmd>,
}

impl Spec {
    pub fn global(&self) -> bool {
        self.os.is_some()
    }
}

/// Missing key means catalog default. JSON `null` means unbound.
pub type Overrides = BTreeMap<ShortcutId, Option<String>>;

/// Ignore removed or newer shortcut IDs without discarding the user's other settings.
pub fn deserialize_overrides<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Overrides, D::Error> {
    let raw = BTreeMap::<String, Option<String>>::deserialize(d)?;
    Ok(raw
        .into_iter()
        .filter_map(|(key, chord)| {
            CATALOG
                .iter()
                .find(|spec| spec.id.as_str() == key)
                .map(|spec| (spec.id, chord))
        })
        .collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignError {
    Invalid,
    ModifierOnly,
    TakenByRequired,
}

pub const CATALOG: &[Spec] = &[
    Spec {
        id: ShortcutId::Capture,
        group: Group::Capture,
        label: "shortcut.capture",
        default: "ctrl-alt-m",
        context: None,
        required: false,
        os: Some(GlobalCmd::Capture),
    },
    Spec {
        id: ShortcutId::Show,
        group: Group::Window,
        label: "shortcut.show",
        default: "ctrl-alt-l",
        context: None,
        required: false,
        os: Some(GlobalCmd::Show),
    },
    Spec {
        id: ShortcutId::Upload,
        group: Group::Capture,
        label: "shortcut.upload",
        default: "ctrl-o",
        context: None,
        required: false,
        os: None,
    },
    Spec {
        id: ShortcutId::Paste,
        group: Group::Capture,
        label: "shortcut.paste",
        default: "ctrl-v",
        context: None,
        required: true,
        os: None,
    },
    Spec {
        id: ShortcutId::Draw,
        group: Group::Capture,
        label: "shortcut.draw",
        default: "ctrl-d",
        context: None,
        required: false,
        os: None,
    },
    Spec {
        id: ShortcutId::Copy,
        group: Group::Document,
        label: "shortcut.copy",
        default: "ctrl-c",
        context: None,
        required: true,
        os: None,
    },
    Spec {
        id: ShortcutId::Delete,
        group: Group::Document,
        label: "shortcut.delete",
        default: "delete",
        context: Some("SnipList && !SearchField"),
        required: true,
        os: None,
    },
    Spec {
        id: ShortcutId::Settings,
        group: Group::Window,
        label: "shortcut.settings",
        default: "ctrl-,",
        context: None,
        required: false,
        os: None,
    },
];

pub fn spec(id: ShortcutId) -> &'static Spec {
    CATALOG
        .iter()
        .find(|s| s.id == id)
        .expect("catalog covers every ShortcutId")
}

pub fn effective(over: &Overrides, id: ShortcutId) -> Option<String> {
    match over.get(&id) {
        Some(None) => None,
        Some(Some(chord)) => Some(chord.clone()),
        None => Some(spec(id).default.to_string()),
    }
}

pub fn global_bindings(over: &Overrides) -> Vec<(ShortcutId, String, GlobalCmd)> {
    CATALOG
        .iter()
        .filter_map(|s| {
            let cmd = s.os?;
            let chord = effective(over, s.id)?;
            Some((s.id, chord, cmd))
        })
        .collect()
}

pub fn is_customized(over: &Overrides, id: ShortcutId) -> bool {
    effective(over, id).as_deref() != Some(spec(id).default)
}

pub fn normalize(raw: &str) -> Result<String, AssignError> {
    let ks = Keystroke::parse_with_os(raw, HOST_OS).map_err(|_| AssignError::Invalid)?;
    if matches!(
        ks.key.as_str(),
        "control" | "shift" | "alt" | "platform" | "fn" | "function"
    ) {
        return Err(AssignError::ModifierOnly);
    }
    Ok(ks.unparse(HOST_OS))
}

pub fn assign(
    over: &mut Overrides,
    id: ShortcutId,
    chord: String,
) -> Result<Option<ShortcutId>, AssignError> {
    let chord = normalize(&chord)?;
    if spec(id).global() && to_global_hotkey(&chord).is_none() {
        return Err(AssignError::Invalid);
    }
    if effective(over, id).as_deref() == Some(chord.as_str()) {
        return Ok(None);
    }
    let mut stolen = None;
    if let Some(other) = holder(over, &chord, id) {
        if spec(other).required {
            return Err(AssignError::TakenByRequired);
        }
        over.insert(other, None);
        stolen = Some(other);
    }
    if chord == spec(id).default {
        over.remove(&id);
    } else {
        over.insert(id, Some(chord));
    }
    Ok(stolen)
}

pub fn restore(over: &mut Overrides, id: ShortcutId) -> Result<Option<ShortcutId>, AssignError> {
    assign(over, id, spec(id).default.to_string())
}

pub fn unbind(over: &mut Overrides, id: ShortcutId) {
    over.insert(id, None);
}

pub fn reset(over: &mut Overrides) {
    over.clear();
}

pub fn chips(chord: &str) -> Vec<String> {
    let Ok(ks) = Keystroke::parse_with_os(chord, HOST_OS) else {
        return vec![chord.to_string()];
    };
    let mut out = Vec::new();
    if ks.modifiers.control {
        out.push("Ctrl".into());
    }
    if ks.modifiers.alt {
        out.push("Alt".into());
    }
    if ks.modifiers.platform {
        out.push(if cfg!(target_os = "macos") {
            "Cmd".into()
        } else if cfg!(target_os = "windows") {
            "Win".into()
        } else {
            "Super".into()
        });
    }
    if ks.modifiers.shift {
        out.push("Shift".into());
    }
    let key = if ks.key.len() == 1 {
        ks.key.to_ascii_uppercase()
    } else if ks.key == "delete" {
        "Delete".into()
    } else {
        let mut s = ks.key;
        if let Some(c) = s.get_mut(0..1) {
            c.make_ascii_uppercase();
        }
        s
    };
    out.push(key);
    out
}

pub fn to_global_hotkey(chord: &str) -> Option<HotKey> {
    let ks = Keystroke::parse_with_os(chord, HOST_OS).ok()?;
    let mut mods = HotMods::empty();
    if ks.modifiers.control {
        mods |= HotMods::CONTROL;
    }
    if ks.modifiers.alt {
        mods |= HotMods::ALT;
    }
    if ks.modifiers.shift {
        mods |= HotMods::SHIFT;
    }
    if ks.modifiers.platform {
        mods |= HotMods::SUPER;
    }
    if mods.is_empty() {
        return None;
    }
    let code = gpui_key_to_code(&ks.key)?;
    Some(HotKey::new(Some(mods), code))
}

pub fn apply(cx: &mut App, over: &Overrides) {
    use crate::actions::{
        CloseSheet, CloseWindow, DrawEraser, DrawPen, DrawRedo, DrawUndo, QuitApp, RetryOcr,
        SelectNext, SelectPrev, ToggleSidebar, ToggleSource,
    };
    cx.clear_key_bindings();
    cx.bind_keys([
        KeyBinding::new("ctrl-n", Capture, None),
        KeyBinding::new("escape", CloseSheet, None),
        KeyBinding::new("ctrl-shift-c", CopyExport, None),
        KeyBinding::new("down", SelectNext, None),
        KeyBinding::new("j", SelectNext, Some("SnipList && !SearchField")),
        KeyBinding::new("up", SelectPrev, None),
        KeyBinding::new("k", SelectPrev, Some("SnipList && !SearchField")),
        KeyBinding::new("left", SelectPrev, Some("OrigView")),
        KeyBinding::new("right", SelectNext, Some("OrigView")),
        KeyBinding::new(
            "backspace",
            DeleteSelected,
            Some("SnipList && !SearchField"),
        ),
        KeyBinding::new("ctrl-r", RetryOcr, None),
        KeyBinding::new("ctrl-e", ToggleSource, None),
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-q", QuitApp, None),
        KeyBinding::new("ctrl-w", CloseWindow, None),
    ]);
    cx.bind_keys([
        KeyBinding::new("1", DrawPen, Some("DrawBoard")),
        KeyBinding::new("2", DrawEraser, Some("DrawBoard")),
        KeyBinding::new("3", DrawUndo, Some("DrawBoard")),
        KeyBinding::new("4", DrawRedo, Some("DrawBoard")),
        KeyBinding::new("ctrl-z", DrawUndo, Some("DrawBoard")),
        KeyBinding::new("ctrl-shift-z", DrawRedo, Some("DrawBoard")),
    ]);
    for spec in CATALOG {
        let Some(chord) = effective(over, spec.id) else {
            continue;
        };
        bind_catalog(cx, spec, &chord);
    }
    crate::ui::search_field::bind_keys(cx);
    crate::ui::source_editor::bind_keys(cx);
}

fn bind_catalog(cx: &mut App, spec: &Spec, chord: &str) {
    let action: Box<dyn Action> = match spec.id {
        ShortcutId::Capture => Box::new(Capture),
        ShortcutId::Show => return,
        ShortcutId::Upload => Box::new(UploadImage),
        ShortcutId::Paste => Box::new(PasteSnip),
        ShortcutId::Draw => Box::new(StartDraw),
        ShortcutId::Copy => Box::new(CopyExport),
        ShortcutId::Delete => Box::new(DeleteSelected),
        ShortcutId::Settings => Box::new(OpenSettings),
    };
    let context = spec
        .context
        .map(|s| KeyBindingContextPredicate::parse(s).unwrap().into());
    if let Ok(binding) = KeyBinding::load(chord, action, context, false, None, cx) {
        cx.bind_keys([binding]);
    }
}

fn holder(over: &Overrides, chord: &str, except: ShortcutId) -> Option<ShortcutId> {
    CATALOG.iter().find_map(|s| {
        if s.id == except {
            return None;
        }
        (effective(over, s.id).as_deref() == Some(chord)).then_some(s.id)
    })
}

fn gpui_key_to_code(key: &str) -> Option<Code> {
    if key.len() == 1 {
        let c = key.chars().next()?;
        if c.is_ascii_lowercase() {
            return Code::from_str(&format!("Key{}", c.to_ascii_uppercase())).ok();
        }
        if c.is_ascii_digit() {
            return Code::from_str(&format!("Digit{c}")).ok();
        }
    }
    let name = match key {
        "," => "Comma",
        "." => "Period",
        "/" => "Slash",
        ";" => "Semicolon",
        "'" => "Quote",
        "[" => "BracketLeft",
        "]" => "BracketRight",
        "\\" => "Backslash",
        "-" => "Minus",
        "=" => "Equal",
        "`" => "Backquote",
        "delete" => "Delete",
        "backspace" => "Backspace",
        "enter" => "Enter",
        "tab" => "Tab",
        "space" => "Space",
        "escape" => "Escape",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        _ => return None,
    };
    Code::from_str(name).ok()
}

#[cfg(any(test, target_os = "windows"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChordParts {
    pub key: String,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
}

/// Split a catalog chord for OS matching. Requires at least one modifier.
#[cfg(any(test, target_os = "windows"))]
pub(crate) fn chord_parts(chord: &str) -> Option<ChordParts> {
    let ks = Keystroke::parse_with_os(chord, HOST_OS).ok()?;
    if !(ks.modifiers.control || ks.modifiers.alt || ks.modifiers.shift || ks.modifiers.platform) {
        return None;
    }
    Some(ChordParts {
        key: ks.key,
        control: ks.modifiers.control,
        alt: ks.modifiers.alt,
        shift: ks.modifiers.shift,
        platform: ks.modifiers.platform,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_catalog() {
        let over = Overrides::new();
        assert_eq!(
            effective(&over, ShortcutId::Capture).as_deref(),
            Some("ctrl-alt-m")
        );
        assert_eq!(
            effective(&over, ShortcutId::Show).as_deref(),
            Some("ctrl-alt-l")
        );
        assert!(!is_customized(&over, ShortcutId::Capture));
    }

    #[test]
    fn chord_parts_require_a_modifier() {
        assert!(chord_parts("l").is_none());
        assert_eq!(
            chord_parts("ctrl-alt-l"),
            Some(ChordParts {
                key: "l".into(),
                control: true,
                alt: true,
                shift: false,
                platform: false,
            })
        );
        assert_eq!(
            chord_parts("ctrl-alt-m"),
            Some(ChordParts {
                key: "m".into(),
                control: true,
                alt: true,
                shift: false,
                platform: false,
            })
        );
    }

    #[test]
    fn assign_stores_override_and_restore_clears_it() {
        let mut over = Overrides::new();
        assert_eq!(
            assign(&mut over, ShortcutId::Draw, "ctrl-shift-d".into()).unwrap(),
            None
        );
        assert_eq!(
            effective(&over, ShortcutId::Draw).as_deref(),
            Some("ctrl-shift-d")
        );
        assert!(is_customized(&over, ShortcutId::Draw));
        restore(&mut over, ShortcutId::Draw).unwrap();
        assert!(!is_customized(&over, ShortcutId::Draw));
        assert!(over.is_empty());
    }

    #[test]
    fn steal_unbinds_non_required() {
        let mut over = Overrides::new();
        let stolen = assign(&mut over, ShortcutId::Capture, "ctrl-o".into()).unwrap();
        assert_eq!(stolen, Some(ShortcutId::Upload));
        assert_eq!(effective(&over, ShortcutId::Upload), None);
        assert_eq!(
            effective(&over, ShortcutId::Capture).as_deref(),
            Some("ctrl-o")
        );
    }

    #[test]
    fn steal_from_required_is_refused() {
        let mut over = Overrides::new();
        assert_eq!(
            assign(&mut over, ShortcutId::Capture, "ctrl-c".into()),
            Err(AssignError::TakenByRequired)
        );
        assert_eq!(
            effective(&over, ShortcutId::Copy).as_deref(),
            Some("ctrl-c")
        );
        assert!(!is_customized(&over, ShortcutId::Capture));
    }

    #[test]
    fn restore_steals_default_back() {
        let mut over = Overrides::new();
        assign(&mut over, ShortcutId::Capture, "ctrl-o".into()).unwrap();
        restore(&mut over, ShortcutId::Upload).unwrap();
        assert_eq!(
            effective(&over, ShortcutId::Upload).as_deref(),
            Some("ctrl-o")
        );
        assert_eq!(effective(&over, ShortcutId::Capture), None);
    }

    #[test]
    fn chips_split_modifiers() {
        assert_eq!(chips("ctrl-shift-s"), ["Ctrl", "Shift", "S"]);
        assert_eq!(chips("delete"), ["Delete"]);
        assert_eq!(chips("ctrl-,"), ["Ctrl", ","]);
    }

    #[test]
    fn global_hotkey_needs_a_modifier() {
        assert!(to_global_hotkey("ctrl-shift-s").is_some());
        assert!(to_global_hotkey("s").is_none());
    }

    #[test]
    fn global_assignment_rejects_a_bare_key() {
        let mut over = Overrides::new();
        assert_eq!(
            assign(&mut over, ShortcutId::Show, "l".into()),
            Err(AssignError::Invalid)
        );
        assert!(!is_customized(&over, ShortcutId::Show));
    }

    #[test]
    fn normalize_rejects_modifier_only() {
        assert_eq!(normalize("ctrl"), Err(AssignError::ModifierOnly));
        assert_eq!(normalize("Ctrl-Shift-S").unwrap(), "ctrl-shift-s");
    }

    #[test]
    fn saved_platform_shortcuts_use_native_modifier_names() {
        let saved = String::from("cmd-shift-v");
        let chord = normalize(&saved).unwrap();
        #[cfg(target_os = "windows")]
        assert_eq!(chord, "win-shift-v");
        #[cfg(target_os = "linux")]
        assert_eq!(chord, "super-shift-v");
        assert_eq!(normalize(&chord).unwrap(), chord);
        assert_eq!(to_global_hotkey(&chord), to_global_hotkey(&saved));
    }

    #[test]
    fn unbind_required_stores_null() {
        let mut over = Overrides::new();
        unbind(&mut over, ShortcutId::Copy);
        assert_eq!(over.get(&ShortcutId::Copy), Some(&None));
        assert_eq!(effective(&over, ShortcutId::Copy), None);
        assert!(is_customized(&over, ShortcutId::Copy));
    }

    #[test]
    fn restore_after_unbind_brings_default_back() {
        let mut over = Overrides::new();
        unbind(&mut over, ShortcutId::Copy);
        restore(&mut over, ShortcutId::Copy).unwrap();
        assert_eq!(
            effective(&over, ShortcutId::Copy).as_deref(),
            Some("ctrl-c")
        );
        assert!(!is_customized(&over, ShortcutId::Copy));
        assert!(over.is_empty());
    }

    #[test]
    fn unbind_then_assign_new_chord() {
        let mut over = Overrides::new();
        unbind(&mut over, ShortcutId::Draw);
        assert_eq!(effective(&over, ShortcutId::Draw), None);
        assign(&mut over, ShortcutId::Draw, "ctrl-shift-d".into()).unwrap();
        assert_eq!(
            effective(&over, ShortcutId::Draw).as_deref(),
            Some("ctrl-shift-d")
        );
    }

    #[test]
    fn global_bindings_empty_overrides_capture_and_show() {
        let over = Overrides::new();
        let binds = global_bindings(&over);
        assert_eq!(
            binds
                .iter()
                .map(|(id, chord, cmd)| (*id, chord.as_str(), *cmd))
                .collect::<Vec<_>>(),
            vec![
                (ShortcutId::Capture, "ctrl-alt-m", GlobalCmd::Capture),
                (ShortcutId::Show, "ctrl-alt-l", GlobalCmd::Show),
            ]
        );
    }

    #[test]
    fn catalog_os_rows_are_global() {
        for spec in CATALOG {
            assert_eq!(spec.global(), spec.os.is_some());
            if let Some(cmd) = spec.os {
                assert!(matches!(cmd, GlobalCmd::Capture | GlobalCmd::Show));
            }
        }
        assert_eq!(spec(ShortcutId::Show).default, "ctrl-alt-l");
        assert_eq!(spec(ShortcutId::Show).group, Group::Window);
        let id: ShortcutId = serde_json::from_str("\"show\"").unwrap();
        assert_eq!(id, ShortcutId::Show);
        assert_eq!(id.as_str(), "show");
    }

    #[test]
    fn catalog_does_not_advertise_ctrl_w() {
        assert!(CATALOG.iter().all(|s| s.default != "ctrl-w"));
    }
}
