//! Claude Code integration: hook event → agent state, and installing the hook
//! entries into `~/.claude/settings.json`.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use vibekey_api::AgentState;

/// What a hook event means for the session.
#[derive(Debug, PartialEq, Eq)]
pub enum HookAction {
    Update(AgentState),
    End,
    Ignore,
}

/// Hook events we register. Every name here appears in real Claude Code
/// settings files written by other tools (Orca, Ulanzi Studio) on this
/// version, so the settings validator accepts them.
pub const EVENTS: [&str; 16] = [
    "SessionStart",
    "SessionEnd",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PermissionRequest",
    "Notification",
    "Stop",
    "StopFailure",
    "SubagentStart",
    "SubagentStop",
    "PreCompact",
    "PostCompact",
    "Elicitation",
    "ElicitationResult",
];

/// Tool events take a matcher; `*` matches every tool.
const TOOL_EVENTS: [&str; 4] = ["PreToolUse", "PostToolUse", "PostToolUseFailure", "PermissionRequest"];

pub fn claude_action(event: &str, payload: &Value) -> HookAction {
    use AgentState::*;
    match event {
        "SessionStart" => HookAction::Update(Idle),
        "SessionEnd" => HookAction::End,
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" | "PreCompact" | "PostCompact"
        | "ElicitationResult" => HookAction::Update(Working),
        // Claude Code runs background subagents after Stop (seen: SubagentStop
        // 3 s after Stop, same session id), which would undo `done`. Inside a
        // turn the tool events already report Working.
        "SubagentStart" | "SubagentStop" => HookAction::Ignore,
        // A failed tool call is routine inside a turn; only a failed turn is an error.
        "PostToolUseFailure" => HookAction::Update(Working),
        "PermissionRequest" | "Elicitation" => HookAction::Update(Waiting),
        "Notification" => match payload.get("notification_type").and_then(Value::as_str) {
            Some("auth_success") => HookAction::Ignore,
            // permission_prompt, idle_prompt, elicitation_dialog, or unknown.
            _ => HookAction::Update(Waiting),
        },
        "Stop" => HookAction::Update(Done),
        "StopFailure" => HookAction::Update(Error),
        _ => HookAction::Ignore,
    }
}

pub fn settings_path() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join(".claude").join("settings.json")
}

fn hook_command(exe: &Path) -> String {
    format!("'{}' hook claude", exe.display().to_string().replace('\'', r"'\''"))
}

fn is_ours(entry: &Value) -> bool {
    entry
        .get("hooks")
        .and_then(Value::as_array)
        .is_some_and(|hs| {
            hs.iter().any(|h| {
                h.get("command")
                    .and_then(Value::as_str)
                    .is_some_and(|c| c.ends_with(" hook claude") && c.contains("vibekey"))
            })
        })
}

/// The `hooks` object our install adds, for printing.
pub fn snippet(exe: &Path) -> Value {
    let mut hooks = Map::new();
    for ev in EVENTS {
        hooks.insert(ev.into(), json!([entry(ev, exe)]));
    }
    json!({ "hooks": hooks })
}

fn entry(event: &str, exe: &Path) -> Value {
    let mut e = Map::new();
    if TOOL_EVENTS.contains(&event) {
        e.insert("matcher".into(), json!("*"));
    }
    e.insert(
        "hooks".into(),
        json!([{ "type": "command", "command": hook_command(exe), "timeout": 5 }]),
    );
    Value::Object(e)
}

/// Add our entry to every event, replacing an older one of ours. Other
/// entries are kept in place.
pub fn install(settings: &mut Value, exe: &Path) -> Result<usize, String> {
    let root = settings.as_object_mut().ok_or("settings.json is not a JSON object")?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("\"hooks\" is not an object")?;
    let mut added = 0;
    for ev in EVENTS {
        let list = hooks
            .entry(ev)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| format!("hooks.{ev} is not an array"))?;
        list.retain(|e| !is_ours(e));
        list.push(entry(ev, exe));
        added += 1;
    }
    Ok(added)
}

/// Remove our entries; drop event lists and the `hooks` object if that
/// leaves them empty.
pub fn uninstall(settings: &mut Value) -> usize {
    let Some(root) = settings.as_object_mut() else { return 0 };
    let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) else { return 0 };
    let mut removed = 0;
    hooks.retain(|_, list| {
        if let Some(arr) = list.as_array_mut() {
            let before = arr.len();
            arr.retain(|e| !is_ours(e));
            removed += before - arr.len();
            !(arr.is_empty() && before > 0)
        } else {
            true
        }
    });
    if hooks.is_empty() {
        root.remove("hooks");
    }
    removed
}

/// Read, edit and write the settings file, keeping a timestamped backup.
pub fn edit_settings(path: &Path, f: impl FnOnce(&mut Value) -> Result<usize, String>) -> Result<(usize, Option<PathBuf>), String> {
    let (mut value, backup) = match fs::read_to_string(path) {
        Ok(text) => {
            let v: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let b = path.with_extension(format!("json.vibekey-backup-{stamp}"));
            fs::write(&b, &text).map_err(|e| format!("backup {}: {e}", b.display()))?;
            (v, Some(b))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (json!({}), None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let n = f(&mut value)?;
    let mut text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
    text.push('\n');
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // Write to a temp file and rename so Claude Code never reads half a file.
    let tmp = path.with_extension("json.vibekey-tmp");
    fs::write(&tmp, text).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok((n, backup))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_claude_events() {
        let none = json!({});
        assert_eq!(claude_action("UserPromptSubmit", &none), HookAction::Update(AgentState::Working));
        assert_eq!(claude_action("PermissionRequest", &none), HookAction::Update(AgentState::Waiting));
        assert_eq!(claude_action("Stop", &none), HookAction::Update(AgentState::Done));
        assert_eq!(claude_action("StopFailure", &none), HookAction::Update(AgentState::Error));
        assert_eq!(claude_action("SessionEnd", &none), HookAction::End);
        assert_eq!(
            claude_action("Notification", &json!({"notification_type": "auth_success"})),
            HookAction::Ignore
        );
        assert_eq!(
            claude_action("Notification", &json!({"notification_type": "idle_prompt"})),
            HookAction::Update(AgentState::Waiting)
        );
        assert_eq!(claude_action("TeammateIdle", &none), HookAction::Ignore);
        assert_eq!(claude_action("SubagentStop", &none), HookAction::Ignore);
    }

    #[test]
    fn install_keeps_other_hooks_and_uninstall_restores() {
        let exe = Path::new("/home/u/.local/bin/vibekey");
        let original = json!({
            "model": "x",
            "hooks": {
                "Stop": [{ "hooks": [{ "type": "command", "command": "orca-hook" }] }]
            }
        });
        let mut s = original.clone();
        install(&mut s, exe).unwrap();
        // Idempotent: a second install replaces, not duplicates.
        install(&mut s, exe).unwrap();
        let stop = s["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(stop[0]["hooks"][0]["command"], "orca-hook");
        assert_eq!(s["hooks"]["PreToolUse"][0]["matcher"], "*");
        assert!(s["hooks"]["Stop"][1]["hooks"][0]["command"].as_str().unwrap().ends_with(" hook claude"));
        assert_eq!(uninstall(&mut s), EVENTS.len());
        assert_eq!(s, original);
    }
}
