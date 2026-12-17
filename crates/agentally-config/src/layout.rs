//! Per-device layouts: each device's controls and gestures bound to actions,
//! from `[devices.<id>.bindings.*]` (the AU05's from the legacy top-level
//! `[bindings.*]`, which keep meaning the AU05).

use std::collections::{BTreeMap, HashMap};

use agentally_api::devices::{self, ControlSpec, DeviceKind};
use agentally_api::Gesture;
use toml::{Table, Value};

use crate::{parse_action, Action, Step};

/// One device's bindings, and the control that cancels a recording.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    bindings: BTreeMap<&'static str, BTreeMap<Gesture, Action>>,
    voice_cancel: Option<&'static str>,
    /// The device's controls, in catalog order (for [`Layout::bindings`]).
    controls: &'static [ControlSpec],
}

/// The layout of a device agentally does not know.
pub(crate) static EMPTY: Layout = Layout {
    bindings: BTreeMap::new(),
    voice_cancel: None,
    controls: &[],
};

impl Layout {
    pub(crate) fn new(kind: &'static DeviceKind) -> Layout {
        Layout {
            controls: kind.controls,
            ..Layout::default()
        }
    }

    pub fn action(&self, control: &str, gesture: Gesture) -> &Action {
        self.bindings
            .get(control)
            .and_then(|g| g.get(&gesture))
            .unwrap_or(&Action::None)
    }

    /// Whether a gesture has a binding (a bound `double` delays `tap`, a
    /// bound `hold` ends a press as a hold rather than a tap).
    pub fn is_bound(&self, control: &str, gesture: Gesture) -> bool {
        !matches!(self.action(control, gesture), Action::None)
    }

    /// Whether a press of `control` may start a recording, so capture should
    /// begin at key-down (before the gesture is known) to keep the first
    /// syllable.
    pub fn voice_starts_on(&self, control: &str) -> bool {
        [Gesture::Tap, Gesture::Double, Gesture::Hold]
            .iter()
            .any(|g| {
                matches!(
                    self.action(control, *g),
                    Action::Voice { .. } | Action::VoiceToggle { .. }
                )
            })
    }

    /// Pressing this control while recording discards the recording.
    pub fn voice_cancel(&self) -> Option<&'static str> {
        self.voice_cancel
    }

    /// Every binding (`"none"` ones too), by control in the device's order,
    /// then by gesture.
    pub fn bindings(&self) -> Vec<(&'static str, Gesture, &Action)> {
        let pos = |c: &str| {
            self.controls
                .iter()
                .position(|s| s.name == c)
                .unwrap_or(usize::MAX)
        };
        let mut v: Vec<_> = self
            .bindings
            .iter()
            .flat_map(|(c, gs)| gs.iter().map(move |(g, a)| (*c, *g, a)))
            .collect();
        v.sort_by_key(|(c, g, _)| (pos(c), *c, *g));
        v
    }

    /// `over`'s bindings laid over these, gesture by gesture.
    pub(crate) fn overlay(&mut self, over: &Layout) {
        for (c, gs) in &over.bindings {
            let mine = self.bindings.entry(c).or_default();
            for (g, a) in gs {
                mine.insert(*g, a.clone());
            }
        }
    }

    pub(crate) fn set_voice_cancel(&mut self, control: Option<&'static str>) {
        self.voice_cancel = control;
    }
}

fn control_list(kind: &DeviceKind) -> String {
    kind.controls
        .iter()
        .map(|c| c.name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The device named by a `devices.<id>` key; `at` is that key's path.
pub(crate) fn device(id: &str, at: &str) -> Result<&'static DeviceKind, String> {
    devices::find(id).ok_or_else(|| {
        let ids: Vec<&str> = devices::ALL.iter().map(|d| d.id).collect();
        format!("{at}: unknown device ({})", ids.join(", "))
    })
}

/// A voice-cancel setting (`""` or `"none"` for none); `at` is its path.
pub(crate) fn parse_cancel(
    kind: &DeviceKind,
    value: &str,
    at: &str,
) -> Result<Option<&'static str>, String> {
    match value {
        "" | "none" => Ok(None),
        c => kind
            .control(c)
            .map(|s| Some(s.name))
            .ok_or_else(|| format!("{at} = {c:?} ({} or \"none\")", control_list(kind))),
    }
}

/// A `bindings` table for `kind`; `prefix` is its path, for errors.
pub(crate) fn parse_layout(
    kind: &'static DeviceKind,
    raw: &BTreeMap<String, BTreeMap<String, Value>>,
    macros: &HashMap<String, Vec<Step>>,
    prefix: &str,
) -> Result<Layout, String> {
    let mut layout = Layout::new(kind);
    for (control, gestures) in raw {
        let spec = kind.control(control).ok_or_else(|| {
            format!(
                "{prefix}.{control}: unknown control ({})",
                control_list(kind)
            )
        })?;
        for (gname, value) in gestures {
            let at = format!("{prefix}.{control}.{gname}");
            let gesture = Gesture::parse(gname)
                .filter(|g| *g != Gesture::Release)
                .ok_or_else(|| format!("{at}: unknown gesture (tap, double, hold, left, right, press_left, press_right)"))?;
            if gesture.is_rotation() && !spec.turns {
                return Err(if kind.id == devices::AU05.id {
                    format!("{at}: only the knob turns")
                } else {
                    format!("{at}: {control} does not turn")
                });
            }
            let action = parse_action(value, macros).map_err(|e| format!("{at}: {e}"))?;
            if matches!(action, Action::Hold { .. }) && gesture != Gesture::Hold {
                return Err(format!(
                    "{at}: {{ hold = … }} only works on the hold gesture"
                ));
            }
            if matches!(action, Action::Voice { .. }) && gesture != Gesture::Hold {
                return Err(format!("{at}: \"voice\" (push-to-talk) only works on the hold gesture; use \"voice_toggle\""));
            }
            if matches!(action, Action::VoiceToggle { .. })
                && !matches!(gesture, Gesture::Tap | Gesture::Double)
            {
                return Err(format!(
                    "{at}: \"voice_toggle\" only works on tap or double"
                ));
            }
            layout
                .bindings
                .entry(spec.name)
                .or_default()
                .insert(gesture, action);
        }
    }
    Ok(layout)
}

/// The path of a bindings table: the AU05's are the legacy top-level ones.
pub(crate) fn bindings_at(profile: Option<&str>, device: &str) -> String {
    let base = match profile {
        Some(p) => format!("profiles.{p}."),
        None => String::new(),
    };
    if device == devices::AU05.id {
        format!("{base}bindings")
    } else {
        format!("{base}devices.{device}.bindings")
    }
}

/// Move the user's `devices.au05.*` tables to the legacy places they mean
/// (`bindings`, `lights`, `voice.cancel`, `profiles.<n>.bindings`), so the
/// rest of the config sees one form. Setting both is an error naming both.
pub(crate) fn canonicalize_au05(user: &mut Table) -> Result<(), String> {
    if let Some(au05) = take_au05(user) {
        let mut rest = Table::new();
        for (k, v) in au05 {
            match k.as_str() {
                "bindings" => put(user, &["bindings"], v, "devices.au05.bindings")?,
                "lights" => put(user, &["lights"], v, "devices.au05.lights")?,
                "voice_cancel" => put(user, &["voice", "cancel"], v, "devices.au05.voice_cancel")?,
                _ => {
                    rest.insert(k, v);
                }
            }
        }
        // Anything else is left for validation to report.
        if !rest.is_empty() {
            restore_au05(user, rest);
        }
    }
    if let Some(Value::Table(profiles)) = user.get_mut("profiles") {
        for (name, p) in profiles.iter_mut() {
            let Value::Table(p) = p else { continue };
            let Some(au05) = take_au05(p) else { continue };
            let mut rest = Table::new();
            for (k, v) in au05 {
                if k == "bindings" {
                    let from = format!("profiles.{name}.devices.au05.bindings");
                    put_named(
                        p,
                        &["bindings"],
                        v,
                        &from,
                        &format!("profiles.{name}.bindings"),
                    )?;
                } else {
                    rest.insert(k, v);
                }
            }
            if !rest.is_empty() {
                restore_au05(p, rest);
            }
        }
    }
    Ok(())
}

/// Remove `devices.au05` from `t` if it is a table (dropping an emptied
/// `devices`).
fn take_au05(t: &mut Table) -> Option<Table> {
    let Some(Value::Table(devices)) = t.get_mut("devices") else {
        return None;
    };
    if !matches!(devices.get("au05"), Some(Value::Table(_))) {
        return None;
    }
    let Some(Value::Table(au05)) = devices.remove("au05") else {
        return None;
    };
    if devices.is_empty() {
        t.remove("devices");
    }
    Some(au05)
}

fn restore_au05(t: &mut Table, au05: Table) {
    let devices = t
        .entry("devices")
        .or_insert_with(|| Value::Table(Table::new()));
    if let Value::Table(d) = devices {
        d.insert("au05".into(), Value::Table(au05));
    }
}

fn put(user: &mut Table, path: &[&str], v: Value, from: &str) -> Result<(), String> {
    put_named(user, path, v, from, &path.join("."))
}

/// Set `path` in `t` to `v`, unless something is there already.
fn put_named(t: &mut Table, path: &[&str], v: Value, from: &str, to: &str) -> Result<(), String> {
    let both = || format!("{from} and {to} both set; keep one");
    let (last, dirs) = path.split_last().expect("a path");
    let mut t = t;
    for d in dirs {
        let next = t
            .entry(d.to_string())
            .or_insert_with(|| Value::Table(Table::new()));
        t = match next {
            Value::Table(n) => n,
            _ => return Err(both()),
        };
    }
    if t.contains_key(*last) {
        return Err(both());
    }
    t.insert(last.to_string(), v);
    Ok(())
}
