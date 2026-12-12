//! Agent integration: installing our hook entries into Claude Code's
//! `~/.claude/settings.json` and Codex's `~/.codex/hooks.json` (both use the
//! same layout: `hooks.<Event>` = list of groups, each with `hooks`
//! handlers), and for pi, which has extensions instead of hooks, a small
//! extension in `~/.pi/agent/extensions/agentally.ts`. What each event means is
//! the daemon's `[hooks.<agent>]` config table.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Agent {
    /// Claude Code: ~/.claude/settings.json.
    Claude,
    /// Codex CLI: $CODEX_HOME/hooks.json, default ~/.codex/hooks.json.
    Codex,
    /// pi coding agent: an extension in $PI_CODING_AGENT_DIR/extensions,
    /// default ~/.pi/agent/extensions/agentally.ts.
    Pi,
}

/// Claude Code events we register. Every name here appears in real Claude
/// Code settings files written by other tools (Orca, Ulanzi Studio) on this
/// version, so the settings validator accepts them.
pub const CLAUDE_EVENTS: [&str; 16] = [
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

/// Codex events we register (Codex hooks documentation, 2026-12; Codex
/// 0.172). Left out: the subagent events, which carry the parent's session
/// id, and the per-model-request events, which fire too often to be worth a
/// process each.
pub const CODEX_EVENTS: [&str; 10] = [
    "SessionStart",
    "SessionEnd",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PermissionRequest",
    "PreCompact",
    "PostCompact",
    "Stop",
    "Interrupt",
];

/// pi events the extension passes on (pi 1.10 extension API). `agent_settled`
/// is pi's "nothing more will run" event; the extension adds `aborted`,
/// `error` or `completed` as the detail.
pub const PI_EVENTS: [&str; 7] = [
    "session_start",
    "agent_start",
    "tool_execution_start",
    "ui_prompt_start",
    "ui_prompt_end",
    "agent_settled",
    "session_shutdown",
];

/// First line of the pi extension we write; marks the file as ours.
const PI_MARKER: &str = "// agentally: written by `agentally hooks install pi`";
/// What the extension was called, and began with, before 0.3.0.
const OLD_PI_FILE: &str = "vibekey.ts";
const OLD_PI_MARKER: &str = "// vibekey: written by `vibekey hooks install pi`";

/// Claude Code tool events take a matcher; `*` matches every tool. Codex
/// matches everything when the matcher is left out.
const CLAUDE_TOOL_EVENTS: [&str; 4] = [
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PermissionRequest",
];

impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Pi => "pi",
        }
    }

    pub fn events(self) -> &'static [&'static str] {
        match self {
            Agent::Claude => &CLAUDE_EVENTS,
            Agent::Codex => &CODEX_EVENTS,
            Agent::Pi => &PI_EVENTS,
        }
    }

    /// The agent's own directory: present when it is installed for this user.
    pub fn home_dir(self) -> PathBuf {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
        match self {
            Agent::Claude => home.join(".claude"),
            Agent::Codex => var("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex")),
            Agent::Pi => var("PI_CODING_AGENT_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".pi").join("agent")),
        }
    }

    /// The file our install writes to.
    pub fn settings_path(self) -> PathBuf {
        let dir = self.home_dir();
        match self {
            Agent::Claude => dir.join("settings.json"),
            Agent::Codex => dir.join("hooks.json"),
            Agent::Pi => dir.join("extensions").join("agentally.ts"),
        }
    }

    /// Seconds. Codex allows at most 3 for SessionEnd and Interrupt; the
    /// hook returns within about 100 ms anyway.
    fn timeout(self) -> u64 {
        match self {
            Agent::Codex => 3,
            Agent::Claude | Agent::Pi => 5,
        }
    }

    fn command(self, exe: &Path) -> String {
        format!(
            "'{}' hook {}",
            exe.display().to_string().replace('\'', r"'\''"),
            self.name()
        )
    }

    fn is_ours(self, entry: &Value) -> bool {
        let tail = format!(" hook {}", self.name());
        entry
            .get("hooks")
            .and_then(Value::as_array)
            .is_some_and(|hs| {
                hs.iter().any(|h| {
                    h.get("command")
                        .and_then(Value::as_str)
                        // Also the entries written before 0.3.0, so that an
                        // install replaces them.
                        .is_some_and(|c| {
                            c.ends_with(&tail) && (c.contains("agentally") || c.contains("vibekey"))
                        })
                })
            })
    }

    fn entry(self, event: &str, exe: &Path) -> Value {
        let mut e = Map::new();
        if self == Agent::Claude && CLAUDE_TOOL_EVENTS.contains(&event) {
            e.insert("matcher".into(), json!("*"));
        }
        e.insert(
            "hooks".into(),
            json!([{ "type": "command", "command": self.command(exe), "timeout": self.timeout() }]),
        );
        Value::Object(e)
    }
}

/// The `hooks` object our install adds, for printing.
pub fn snippet(agent: Agent, exe: &Path) -> Value {
    let mut hooks = Map::new();
    for ev in agent.events() {
        hooks.insert((*ev).into(), json!([agent.entry(ev, exe)]));
    }
    json!({ "hooks": hooks })
}

/// Add our entry to every event. An entry of ours already there is replaced
/// where it stands, so the others keep their places: Codex keys its trust
/// to each hook's position in the list.
pub fn install(agent: Agent, settings: &mut Value, exe: &Path) -> Result<usize, String> {
    let root = settings
        .as_object_mut()
        .ok_or("the settings file is not a JSON object")?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("\"hooks\" is not an object")?;
    let mut added = 0;
    for ev in agent.events() {
        let list = hooks
            .entry(*ev)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| format!("hooks.{ev} is not an array"))?;
        let new = agent.entry(ev, exe);
        match list.iter().position(|e| agent.is_ours(e)) {
            Some(i) => {
                list[i] = new;
                let mut seen = false;
                list.retain(|e| {
                    if !agent.is_ours(e) {
                        return true;
                    }
                    !std::mem::replace(&mut seen, true)
                });
            }
            None => list.push(new),
        }
        added += 1;
    }
    Ok(added)
}

/// Whether every event has our entry (for `agentally check`).
pub fn installed(agent: Agent, settings: &Value) -> bool {
    agent.events().iter().all(|ev| {
        settings["hooks"][*ev]
            .as_array()
            .is_some_and(|l| l.iter().any(|e| agent.is_ours(e)))
    })
}

/// Remove our entries; drop event lists and the `hooks` object if that
/// leaves them empty.
pub fn uninstall(agent: Agent, settings: &mut Value) -> usize {
    let Some(root) = settings.as_object_mut() else {
        return 0;
    };
    let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) else {
        return 0;
    };
    let mut removed = 0;
    hooks.retain(|_, list| {
        if let Some(arr) = list.as_array_mut() {
            let before = arr.len();
            arr.retain(|e| !agent.is_ours(e));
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

/// The pi extension: passes pi's events to `agentally hook pi`, one short
/// process each, never waiting for it except at shutdown.
pub fn pi_extension(exe: &Path) -> String {
    let exe = serde_json::to_string(&exe.display().to_string()).unwrap_or_default();
    format!(
        r#"{PI_MARKER}; `agentally hooks uninstall pi` removes it.
// Reports this pi session's state to agentallyd for the Vibe Key keypad's LEDs.
// Rewritten by every install: edit the daemon's [hooks.pi] table instead.
import {{ spawn }} from "node:child_process";

const AGENTALLY = {exe};

export default function (pi: any) {{
  let lastStop: string | undefined;
  // Resolves when agentally has the event, or after 500 ms.
  const send = (ctx: any, event: string, detail?: string): Promise<void> =>
    new Promise((done) => {{
      try {{
        const id = ctx?.sessionManager?.getSessionId?.();
        const payload = JSON.stringify({{
          hook_event_name: event,
          session_id: typeof id === "string" && id ? id : `pi-${{process.pid}}`,
          cwd: ctx?.cwd ?? process.cwd(),
          detail,
        }});
        const child = spawn(AGENTALLY, ["hook", "pi"], {{ stdio: ["pipe", "ignore", "ignore"] }});
        const timer = setTimeout(done, 500);
        child.on("error", () => {{ clearTimeout(timer); done(); }});
        child.on("close", () => {{ clearTimeout(timer); done(); }});
        child.stdin.on("error", () => {{}});
        child.stdin.end(payload);
        child.unref();
      }} catch {{
        done();
      }}
    }});
  for (const name of ["session_start", "agent_start", "tool_execution_start", "ui_prompt_start", "ui_prompt_end"]) {{
    pi.on(name, (_event: any, ctx: any) => {{
      void send(ctx, name);
    }});
  }}
  pi.on("agent_end", (event: any) => {{
    const last = [...(event?.messages ?? [])].reverse().find((m: any) => m?.role === "assistant");
    lastStop = last?.stopReason;
  }});
  pi.on("agent_settled", (event: any, ctx: any) => {{
    const outcome = event?.aborted ? "aborted" : lastStop === "error" ? "error" : "completed";
    lastStop = undefined;
    void send(ctx, "agent_settled", outcome);
  }});
  pi.on("session_shutdown", (_event: any, ctx: any) => send(ctx, "session_shutdown"));
}}
"#
    )
}

/// Remove the extension written before 0.3.0 next to `path`, if it is ours:
/// pi would load both and report every event twice.
fn remove_old_pi(path: &Path) -> bool {
    let Some(old) = path.parent().map(|d| d.join(OLD_PI_FILE)) else {
        return false;
    };
    fs::read_to_string(&old).is_ok_and(|t| t.starts_with(OLD_PI_MARKER))
        && fs::remove_file(&old).is_ok()
}

/// Write the pi extension; `false` if it was already the same.
pub fn install_pi(path: &Path, exe: &Path) -> Result<bool, String> {
    let removed_old = remove_old_pi(path);
    let text = pi_extension(exe);
    match fs::read_to_string(path) {
        Ok(old) if old == text => return Ok(removed_old),
        Ok(old) if !old.starts_with(PI_MARKER) => {
            return Err(format!(
                "{} exists and is not agentally's; move it away first",
                path.display()
            ))
        }
        _ => {}
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    // Rename into place: pi may be loading extensions right now.
    let tmp = path.with_extension("ts.agentally-tmp");
    fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(true)
}

/// Remove the pi extension if it is ours; `false` if there was none.
pub fn uninstall_pi(path: &Path) -> Result<bool, String> {
    let removed_old = remove_old_pi(path);
    match fs::read_to_string(path) {
        Ok(t) if t.starts_with(PI_MARKER) => {
            fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(true)
        }
        Ok(_) => Err(format!("{} is not agentally's; left alone", path.display())),
        Err(_) => Ok(removed_old),
    }
}

/// Whether the pi extension is ours (for `agentally check`).
pub fn pi_installed(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|t| t.starts_with(PI_MARKER))
}

/// Read, edit and write the settings file, keeping a timestamped backup.
pub fn edit_settings(
    path: &Path,
    f: impl FnOnce(&mut Value) -> Result<usize, String>,
) -> Result<(usize, Option<PathBuf>), String> {
    let (mut value, old) = match fs::read_to_string(path) {
        Ok(text) => (
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?,
            Some(text),
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (json!({}), None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let before = value.clone();
    let n = f(&mut value)?;
    // Set up again (an update): leave the file alone.
    if old.is_some() && value == before {
        return Ok((n, None));
    }
    let backup = match old {
        Some(text) => {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let b = path.with_extension(format!("json.agentally-backup-{stamp}"));
            fs::write(&b, &text).map_err(|e| format!("backup {}: {e}", b.display()))?;
            Some(b)
        }
        None => None,
    };
    let mut text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
    text.push('\n');
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // Write to a temp file and rename so Claude Code never reads half a file.
    let tmp = path.with_extension("json.agentally-tmp");
    fs::write(&tmp, text).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok((n, backup))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installing_twice_leaves_the_file_and_makes_one_backup() {
        let dir = std::env::temp_dir().join(format!("agentally-hooks-test-{}", std::process::id()));
        let path = dir.join("settings.json");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, r#"{"model":"x"}"#).unwrap();
        let exe = Path::new("/usr/bin/agentally");
        let first = edit_settings(&path, |v| install(Agent::Claude, v, exe)).unwrap();
        assert_eq!(
            fs::read_to_string(first.1.unwrap()).unwrap(),
            r#"{"model":"x"}"#
        );
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            edit_settings(&path, |v| install(Agent::Claude, v, exe)).unwrap(),
            (first.0, None)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn install_keeps_other_hooks_and_uninstall_restores() {
        let exe = Path::new("/home/u/.local/bin/agentally");
        let original = json!({
            "model": "x",
            "hooks": {
                "Stop": [{ "hooks": [{ "type": "command", "command": "orca-hook" }] }]
            }
        });
        let mut s = original.clone();
        install(Agent::Claude, &mut s, exe).unwrap();
        // Idempotent: a second install replaces, not duplicates.
        install(Agent::Claude, &mut s, exe).unwrap();
        let stop = s["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(stop[0]["hooks"][0]["command"], "orca-hook");
        assert_eq!(s["hooks"]["PreToolUse"][0]["matcher"], "*");
        assert!(s["hooks"]["Stop"][1]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .ends_with(" hook claude"));
        assert_eq!(uninstall(Agent::Claude, &mut s), CLAUDE_EVENTS.len());
        assert_eq!(s, original);
    }

    #[test]
    fn install_replaces_entries_from_before_the_rename() {
        let mut s = json!({ "hooks": { "Stop": [
            { "hooks": [{ "type": "command", "command": "orca-hook" }] },
            { "hooks": [{ "type": "command", "command": "'/usr/bin/vibekey' hook claude" }] }
        ] } });
        install(Agent::Claude, &mut s, Path::new("/usr/bin/agentally")).unwrap();
        let stop = s["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(
            stop[1]["hooks"][0]["command"],
            "'/usr/bin/agentally' hook claude"
        );
    }

    #[test]
    fn installing_pi_removes_the_old_extension_only_if_ours() {
        let dir = std::env::temp_dir().join(format!("agentally-pi-old-{}", std::process::id()));
        let ext = dir.join("extensions");
        fs::create_dir_all(&ext).unwrap();
        let path = ext.join("agentally.ts");
        let exe = Path::new("/usr/bin/agentally");
        fs::write(ext.join("vibekey.ts"), format!("{OLD_PI_MARKER}; …\n")).unwrap();
        assert!(install_pi(&path, exe).unwrap());
        assert!(!ext.join("vibekey.ts").exists());
        // Someone else's file of that name stays.
        fs::write(ext.join("vibekey.ts"), "// mine\n").unwrap();
        assert!(!install_pi(&path, exe).unwrap());
        assert!(ext.join("vibekey.ts").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn codex_entries_go_after_orca_and_keep_their_place() {
        let exe = Path::new("/usr/bin/agentally");
        let orca = json!({ "hooks": [{ "type": "command", "command": "orca-hook" }] });
        let mut s = json!({ "hooks": { "Stop": [orca.clone()] } });
        install(Agent::Codex, &mut s, exe).unwrap();
        let stop = s["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop[0], orca);
        assert_eq!(
            stop[1]["hooks"][0]["command"],
            "'/usr/bin/agentally' hook codex"
        );
        assert_eq!(stop[1]["hooks"][0]["timeout"], 3);
        assert!(stop[1].get("matcher").is_none());
        assert!(installed(Agent::Codex, &s));
        assert!(!installed(Agent::Claude, &s));
        // Another tool appends after ours; a reinstall keeps ours in place.
        let later = json!({ "hooks": [{ "type": "command", "command": "later" }] });
        s["hooks"]["Stop"]
            .as_array_mut()
            .unwrap()
            .push(later.clone());
        let before = s.clone();
        install(Agent::Codex, &mut s, exe).unwrap();
        assert_eq!(s, before);
        assert_eq!(s["hooks"]["Stop"][2], later);
        // Claude's entries are not Codex's.
        install(Agent::Claude, &mut s, exe).unwrap();
        assert_eq!(uninstall(Agent::Codex, &mut s), CODEX_EVENTS.len());
        assert!(installed(Agent::Claude, &s));
        assert_eq!(s["hooks"]["Stop"][0], orca);
    }

    #[test]
    fn pi_extension_is_ours_and_quotes_the_path() {
        let dir = std::env::temp_dir().join(format!("agentally-pi-test-{}", std::process::id()));
        let path = dir.join("extensions").join("agentally.ts");
        let exe = Path::new("/opt/it's \"odd\"/agentally");
        assert!(install_pi(&path, exe).unwrap());
        assert!(
            !install_pi(&path, exe).unwrap(),
            "same text: not written again"
        );
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(r#"const AGENTALLY = "/opt/it's \"odd\"/agentally";"#));
        for ev in PI_EVENTS {
            assert!(text.contains(&format!("\"{ev}\"")), "{ev}");
        }
        assert!(pi_installed(&path));
        assert!(uninstall_pi(&path).unwrap());
        assert!(!pi_installed(&path));
        // Someone else's file of that name is left alone.
        fs::write(&path, "export default function () {}").unwrap();
        assert!(install_pi(&path, exe).is_err());
        assert!(uninstall_pi(&path).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
