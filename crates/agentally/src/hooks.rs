//! Agent integration: installing our hook entries into each agent's hook
//! settings, which mostly follow Claude Code's layout (`hooks.<Event>` = list
//! of groups, each with `hooks` handlers): Claude Code, Codex, Gemini CLI,
//! Qwen Code, Factory Droid (the event map at the top of its own file) and
//! GitHub Copilot CLI (a file of ours, one handler per entry). pi and
//! opencode have plugins instead of hooks: we write a small one that runs
//! `agentally hook`. What each event means is the daemon's
//! `[hooks.<agent>]` config table.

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
    /// Gemini CLI: ~/.gemini/settings.json ($GEMINI_CLI_HOME/.gemini).
    Gemini,
    /// Qwen Code: ~/.qwen/settings.json.
    Qwen,
    /// Factory Droid: ~/.factory/hooks.json.
    Droid,
    /// GitHub Copilot CLI: a file of ours, ~/.copilot/hooks/agentally.json
    /// ($COPILOT_HOME/hooks).
    Copilot,
    /// opencode: a plugin in ~/.config/opencode/plugins/agentally.js.
    Opencode,
}

/// Every agent, in the order `agentally hooks status` lists them.
pub const AGENTS: [Agent; 8] = [
    Agent::Claude,
    Agent::Codex,
    Agent::Pi,
    Agent::Gemini,
    Agent::Qwen,
    Agent::Droid,
    Agent::Copilot,
    Agent::Opencode,
];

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

/// Gemini CLI events we register (hooks reference, 2026-12; Gemini CLI
/// 0.75). Gemini sends no error or interrupt event.
pub const GEMINI_EVENTS: [&str; 8] = [
    "SessionStart",
    "SessionEnd",
    "BeforeAgent",
    "BeforeTool",
    "AfterTool",
    "Notification",
    "AfterAgent",
    "PreCompress",
];

/// Qwen Code events we register (hooks documentation, 2026-12; Qwen Code
/// 0.29): Claude Code's names, without the subagent events.
pub const QWEN_EVENTS: [&str; 12] = [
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
    "PreCompact",
    "PostCompact",
];

/// Factory Droid events we register (hooks documentation, 2026-12; CLI
/// 1.29). Droid sends no error event, and no Stop for a turn you stop.
pub const DROID_EVENTS: [&str; 8] = [
    "SessionStart",
    "SessionEnd",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Notification",
    "Stop",
    "PreCompact",
];

/// Copilot CLI events we register (hooks reference, 2026-12; Copilot CLI
/// 1.0.125). The PascalCase names get Claude Code's snake_case payload,
/// with `hook_event_name`; `notification` has only a camelCase name, and
/// its payload has `hook_event_name` and `notification_type` anyway.
pub const COPILOT_EVENTS: [&str; 9] = [
    "SessionStart",
    "SessionEnd",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "notification",
    "Stop",
    "ErrorOccurred",
];

/// Events the opencode plugin sends, its own names for what opencode 1 and
/// 2 report in different ways. `turn_end` comes with how the turn ended.
pub const OPENCODE_EVENTS: [&str; 6] = [
    "session_start",
    "turn_start",
    "ask",
    "answer",
    "turn_end",
    "session_end",
];

/// First line of the pi extension we write; marks the file as ours.
const PI_MARKER: &str = "// agentally: written by `agentally hooks install pi`";
/// What the extension was called, and began with, before 0.3.0.
const OLD_PI_FILE: &str = "vibekey.ts";
const OLD_PI_MARKER: &str = "// vibekey: written by `vibekey hooks install pi`";

/// First line of the opencode plugin we write; marks the file as ours.
const OPENCODE_MARKER: &str = "// agentally: written by `agentally hooks install opencode`";

/// Claude Code and Qwen Code tool events take a matcher; `*` matches every
/// tool. Codex and Droid match everything when the matcher is left out.
const CLAUDE_TOOL_EVENTS: [&str; 4] = [
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PermissionRequest",
];

/// Gemini CLI's tool matchers are regular expressions.
const GEMINI_TOOL_EVENTS: [&str; 2] = ["BeforeTool", "AfterTool"];

/// Where in the settings file the event map is.
enum Layout {
    /// Under `hooks`, each entry a group with its own `hooks` handlers.
    Groups,
    /// At the top of the file (Droid's hooks.json), entries as above.
    TopGroups,
    /// Under `hooks`, each entry one handler (Copilot).
    Handlers,
    /// Not a settings file: a plugin of ours (pi, opencode).
    Plugin,
}

impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Pi => "pi",
            Agent::Gemini => "gemini",
            Agent::Qwen => "qwen",
            Agent::Droid => "droid",
            Agent::Copilot => "copilot",
            Agent::Opencode => "opencode",
        }
    }

    pub fn events(self) -> &'static [&'static str] {
        match self {
            Agent::Claude => &CLAUDE_EVENTS,
            Agent::Codex => &CODEX_EVENTS,
            Agent::Pi => &PI_EVENTS,
            Agent::Gemini => &GEMINI_EVENTS,
            Agent::Qwen => &QWEN_EVENTS,
            Agent::Droid => &DROID_EVENTS,
            Agent::Copilot => &COPILOT_EVENTS,
            Agent::Opencode => &OPENCODE_EVENTS,
        }
    }

    fn layout(self) -> Layout {
        match self {
            Agent::Claude | Agent::Codex | Agent::Gemini | Agent::Qwen => Layout::Groups,
            Agent::Droid => Layout::TopGroups,
            Agent::Copilot => Layout::Handlers,
            Agent::Pi | Agent::Opencode => Layout::Plugin,
        }
    }

    /// Whether we write a plugin (pi, opencode) instead of hook entries.
    pub fn plugin(self) -> bool {
        matches!(self.layout(), Layout::Plugin)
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
            // A home of its own, with .gemini in it.
            Agent::Gemini => var("GEMINI_CLI_HOME")
                .map(PathBuf::from)
                .unwrap_or(home)
                .join(".gemini"),
            Agent::Qwen => home.join(".qwen"),
            Agent::Droid => home.join(".factory"),
            Agent::Copilot => var("COPILOT_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".copilot")),
            // opencode keeps its config in ~/.config on macOS too.
            Agent::Opencode => var("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"))
                .join("opencode"),
        }
    }

    /// The file our install writes to.
    pub fn settings_path(self) -> PathBuf {
        let dir = self.home_dir();
        match self {
            Agent::Claude => dir.join("settings.json"),
            Agent::Codex => dir.join("hooks.json"),
            Agent::Pi => dir.join("extensions").join("agentally.ts"),
            Agent::Gemini | Agent::Qwen => dir.join("settings.json"),
            // Its settings.json can hold hooks too, but an event in
            // hooks.json replaces the same event there, and Droid's /hooks
            // menu saves to hooks.json.
            Agent::Droid => dir.join("hooks.json"),
            Agent::Copilot => dir.join("hooks").join("agentally.json"),
            Agent::Opencode => dir.join("plugins").join("agentally.js"),
        }
    }

    /// The handler's `timeout`: seconds, but milliseconds for Gemini. Codex
    /// allows at most 3 s for SessionEnd and Interrupt; the hook returns
    /// within about 100 ms anyway.
    fn timeout(self) -> u64 {
        match self {
            Agent::Codex => 3,
            Agent::Gemini => 5000,
            _ => 5,
        }
    }

    fn command(self, exe: &Path) -> String {
        let cmd = format!(
            "'{}' hook {}",
            exe.display().to_string().replace('\'', r"'\''"),
            self.name()
        );
        // Copilot denies the tool call when a preToolUse command fails, as
        // it would if agentally were removed and the hooks left behind.
        if self == Agent::Copilot {
            format!("{cmd} || true")
        } else {
            cmd
        }
    }

    fn is_ours_command(self, c: &str) -> bool {
        let c = c.strip_suffix(" || true").unwrap_or(c);
        // Also the entries written before 0.3.0, so that an install
        // replaces them.
        c.ends_with(&format!(" hook {}", self.name()))
            && (c.contains("agentally") || c.contains("vibekey"))
    }

    fn is_ours(self, entry: &Value) -> bool {
        let ours = |h: &Value| {
            h.get("command")
                .and_then(Value::as_str)
                .is_some_and(|c| self.is_ours_command(c))
        };
        match self.layout() {
            Layout::Handlers => ours(entry),
            _ => entry
                .get("hooks")
                .and_then(Value::as_array)
                .is_some_and(|hs| hs.iter().any(ours)),
        }
    }

    fn entry(self, event: &str, exe: &Path) -> Value {
        let command = self.command(exe);
        if let Layout::Handlers = self.layout() {
            return json!({ "type": "command", "command": command, "timeoutSec": self.timeout() });
        }
        let mut e = Map::new();
        match self {
            Agent::Claude | Agent::Qwen if CLAUDE_TOOL_EVENTS.contains(&event) => {
                e.insert("matcher".into(), json!("*"));
            }
            Agent::Gemini if GEMINI_TOOL_EVENTS.contains(&event) => {
                e.insert("matcher".into(), json!(".*"));
            }
            _ => {}
        }
        e.insert(
            "hooks".into(),
            json!([{ "type": "command", "command": command, "timeout": self.timeout() }]),
        );
        Value::Object(e)
    }

    /// The event map in the settings file, created if missing.
    fn events_map(self, root: &mut Map<String, Value>) -> Result<&mut Map<String, Value>, String> {
        match self.layout() {
            Layout::TopGroups => Ok(root),
            _ => root
                .entry("hooks")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .ok_or_else(|| "\"hooks\" is not an object".into()),
        }
    }
}

/// The `hooks` object our install adds, for printing.
/// Each agent found on this computer with whether it has our hooks:
/// "installed", "outdated" (a plugin from another version), "missing" or
/// "unreadable", and its settings file.
pub fn states() -> Vec<(Agent, &'static str, PathBuf)> {
    let exe = std::env::current_exe().ok();
    let mut out = vec![];
    for agent in AGENTS {
        let path = agent.settings_path();
        if !agent.home_dir().is_dir() {
            continue;
        }
        // Its folder alone (Orca makes one) is not opencode.
        if agent == Agent::Opencode
            && !plugin_installed(agent, &path)
            && opencode_version().is_none()
        {
            continue;
        }
        let state = match std::fs::read_to_string(&path) {
            _ if agent.plugin() => {
                if exe
                    .as_deref()
                    .is_some_and(|e| plugin_outdated(agent, &path, e))
                {
                    "outdated"
                } else if plugin_installed(agent, &path) {
                    "installed"
                } else {
                    "missing"
                }
            }
            Err(_) => "missing",
            Ok(t) => match serde_json::from_str(&t) {
                Ok(v) if installed(agent, &v) => "installed",
                Ok(_) => "missing",
                Err(_) => "unreadable",
            },
        };
        out.push((agent, state, path));
    }
    out
}

pub fn snippet(agent: Agent, exe: &Path) -> Value {
    let mut v = json!({});
    let _ = install(agent, &mut v, exe);
    v
}

/// Add our entry to every event. An entry of ours already there is replaced
/// where it stands, so the others keep their places: Codex keys its trust
/// to each hook's position in the list.
pub fn install(agent: Agent, settings: &mut Value, exe: &Path) -> Result<usize, String> {
    let root = settings
        .as_object_mut()
        .ok_or("the settings file is not a JSON object")?;
    if let Layout::Handlers = agent.layout() {
        root.insert("version".into(), json!(1));
    }
    let hooks = agent.events_map(root)?;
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
    let map = match agent.layout() {
        Layout::TopGroups => settings,
        _ => &settings["hooks"],
    };
    agent.events().iter().all(|ev| {
        map[*ev]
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
    let mut removed = 0;
    let mut prune = |hooks: &mut Map<String, Value>| {
        hooks.retain(|_, list| {
            if let Some(arr) = list.as_array_mut() {
                let before = arr.len();
                arr.retain(|e| !agent.is_ours(e));
                removed += before - arr.len();
                !(arr.is_empty() && before > 0)
            } else {
                true
            }
        })
    };
    if let Layout::TopGroups = agent.layout() {
        prune(root);
        return removed;
    }
    let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) else {
        return 0;
    };
    prune(hooks);
    if hooks.is_empty() {
        root.remove("hooks");
    }
    removed
}

/// Whether nothing but our own bookkeeping is left: Copilot's file of ours
/// after an uninstall.
pub fn left_empty(agent: Agent, settings: &Value) -> bool {
    matches!(agent.layout(), Layout::Handlers)
        && settings
            .as_object()
            .is_some_and(|m| m.keys().all(|k| k == "version"))
}

/// The pi extension: passes pi's events to `agentally hook pi`, one short
/// process each, never waiting for it except at shutdown.
pub fn pi_extension(exe: &Path) -> String {
    let exe = serde_json::to_string(&exe.display().to_string()).unwrap_or_default();
    format!(
        r#"{PI_MARKER}; `agentally hooks uninstall pi` removes it.
// Reports this pi session's state to agentallyd for the AU05 keypad's LEDs.
// Rewritten by every install: edit the daemon's [hooks.pi] table instead.
import {{ spawn }} from "node:child_process";

const AGENTALLY = {exe};

export default function (pi: any) {{
  let lastStop: string | undefined;
  // One at a time, in order: each send is its own process, and the end of
  // a session must not overtake its last turn.
  let queue: Promise<void> = Promise.resolve();
  const send = (ctx: any, event: string, detail?: string): Promise<void> =>
    (queue = queue.then(() => sendNow(ctx, event, detail)));
  // Resolves when agentally has the event, or after 500 ms.
  const sendNow = (ctx: any, event: string, detail?: string): Promise<void> =>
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

/// The opencode plugin: passes opencode's session events to `agentally hook
/// opencode`, as the events in [`OPENCODE_EVENTS`].
pub fn opencode_plugin(exe: &Path) -> String {
    let exe = serde_json::to_string(&exe.display().to_string()).unwrap_or_default();
    include_str!("opencode.js").replace("\"__AGENTALLY__\"", &exe)
}

/// The oldest opencode that loads our plugin: older ones call every export
/// as a function and fail to start on the object opencode 2 needs.
pub const OPENCODE_MIN: (u32, u32, u32) = (1, 18, 29);

/// `opencode --version` (from PATH, else its installer's ~/.opencode/bin),
/// if it runs.
pub fn opencode_version() -> Option<(u32, u32, u32)> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let local = home.join(".opencode").join("bin").join("opencode");
    let out = [PathBuf::from("opencode"), local]
        .into_iter()
        .find_map(|exe| {
            std::process::Command::new(exe)
                .arg("--version")
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success())
        })?;
    parse_version(&String::from_utf8_lossy(&out.stdout))
}

/// The first `X.Y.Z` in `text` ("1.19.6", "opencode v2.5.1").
fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find_map(|w| {
            let mut n = w.split('.').map(|p| p.parse::<u32>().ok());
            match (n.next()??, n.next()??, n.next()??) {
                v if n.next().is_none() => Some(v),
                _ => None,
            }
        })
}

/// The plugin file we write for `agent` (pi or opencode).
pub fn plugin_text(agent: Agent, exe: &Path) -> String {
    match agent {
        Agent::Opencode => opencode_plugin(exe),
        _ => pi_extension(exe),
    }
}

fn plugin_marker(agent: Agent) -> &'static str {
    match agent {
        Agent::Opencode => OPENCODE_MARKER,
        _ => PI_MARKER,
    }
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

/// Write the plugin (pi's extension, opencode's plugin); `false` if it was
/// already the same.
pub fn install_plugin(agent: Agent, path: &Path, exe: &Path) -> Result<bool, String> {
    let removed_old = agent == Agent::Pi && remove_old_pi(path);
    let text = plugin_text(agent, exe);
    match fs::read_to_string(path) {
        Ok(old) if old == text => return Ok(removed_old),
        Ok(old) if !old.starts_with(plugin_marker(agent)) => {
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
    // Rename into place: the agent may be loading plugins right now. The
    // temporary name has an extension neither loads.
    let tmp = path.with_extension("agentally-tmp");
    fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(true)
}

/// Remove the plugin if it is ours; `false` if there was none.
pub fn uninstall_plugin(agent: Agent, path: &Path) -> Result<bool, String> {
    let removed_old = agent == Agent::Pi && remove_old_pi(path);
    match fs::read_to_string(path) {
        Ok(t) if t.starts_with(plugin_marker(agent)) => {
            fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(true)
        }
        Ok(_) => Err(format!("{} is not agentally's; left alone", path.display())),
        Err(_) => Ok(removed_old),
    }
}

/// Whether the plugin is ours (for `agentally check`).
pub fn plugin_installed(agent: Agent, path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|t| t.starts_with(plugin_marker(agent)))
}

/// Ours, but not what this agentally writes: from another version, or
/// calling another copy of agentally.
pub fn plugin_outdated(agent: Agent, path: &Path, exe: &Path) -> bool {
    fs::read_to_string(path)
        .is_ok_and(|t| t.starts_with(plugin_marker(agent)) && t != plugin_text(agent, exe))
}

/// At the start of a pi or opencode session (from `agentally hook`):
/// rewrite our plugin if it is outdated, so an update reaches it without
/// `agentally hooks install`. The agent loads it at its next start. True
/// when it was rewritten.
pub fn refresh_plugin(agent: Agent, exe: &Path) -> bool {
    let path = agent.settings_path();
    agent.plugin()
        && plugin_outdated(agent, &path, exe)
        && install_plugin(agent, &path, exe).is_ok()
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
        assert!(install_plugin(Agent::Pi, &path, exe).unwrap());
        assert!(!ext.join("vibekey.ts").exists());
        // Someone else's file of that name stays.
        fs::write(ext.join("vibekey.ts"), "// mine\n").unwrap();
        assert!(!install_plugin(Agent::Pi, &path, exe).unwrap());
        assert!(ext.join("vibekey.ts").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_plugin_from_another_version_is_outdated_until_rewritten() {
        let dir =
            std::env::temp_dir().join(format!("agentally-pi-outdated-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agentally.ts");
        let exe = Path::new("/usr/bin/agentally");
        assert!(!plugin_outdated(Agent::Pi, &path, exe));
        install_plugin(Agent::Pi, &path, exe).unwrap();
        assert!(!plugin_outdated(Agent::Pi, &path, exe));
        // An older agentally's text, or one calling another copy.
        let old = fs::read_to_string(&path).unwrap().replace("queue", "q");
        fs::write(&path, old).unwrap();
        assert!(plugin_outdated(Agent::Pi, &path, exe));
        assert!(plugin_outdated(
            Agent::Pi,
            &path,
            Path::new("/opt/agentally")
        ));
        install_plugin(Agent::Pi, &path, exe).unwrap();
        assert!(!plugin_outdated(Agent::Pi, &path, exe));
        // Someone else's file is never ours to rewrite.
        fs::write(&path, "// mine\n").unwrap();
        assert!(!plugin_outdated(Agent::Pi, &path, exe));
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
        assert!(install_plugin(Agent::Pi, &path, exe).unwrap());
        assert!(
            !install_plugin(Agent::Pi, &path, exe).unwrap(),
            "same text: not written again"
        );
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(r#"const AGENTALLY = "/opt/it's \"odd\"/agentally";"#));
        for ev in PI_EVENTS {
            assert!(text.contains(&format!("\"{ev}\"")), "{ev}");
        }
        assert!(plugin_installed(Agent::Pi, &path));
        assert!(uninstall_plugin(Agent::Pi, &path).unwrap());
        assert!(!plugin_installed(Agent::Pi, &path));
        // Someone else's file of that name is left alone.
        fs::write(&path, "export default function () {}").unwrap();
        assert!(install_plugin(Agent::Pi, &path, exe).is_err());
        assert!(uninstall_plugin(Agent::Pi, &path).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn every_event_we_register_is_in_the_default_table() {
        let toml = agentally_config::DEFAULT_TOML;
        for agent in AGENTS {
            let head = format!("[hooks.{}]\n", agent.name());
            let table = toml
                .split_once(&head)
                .map(|(_, t)| t.split("\n[").next().unwrap_or(t))
                .unwrap_or_else(|| panic!("no {head}"));
            let keys: Vec<&str> = table
                .lines()
                .filter_map(|l| l.split_once(" = "))
                .map(|(k, _)| k.trim_matches('"'))
                .map(|k| k.split(':').next().unwrap_or(k))
                .collect();
            for ev in agent.events() {
                // Copilot's notification arrives named Notification.
                let ev = if *ev == "notification" {
                    "Notification"
                } else {
                    ev
                };
                assert!(keys.contains(&ev), "{head}{ev}");
            }
        }
    }

    #[test]
    fn droid_hooks_sit_at_the_top_of_its_file() {
        let exe = Path::new("/usr/bin/agentally");
        let theirs = json!({ "hooks": [{ "type": "command", "command": "notify-send hi" }] });
        let original = json!({ "Stop": [theirs.clone()], "hooksDisabled": false });
        let mut s = original.clone();
        install(Agent::Droid, &mut s, exe).unwrap();
        assert!(s.get("hooks").is_none());
        assert_eq!(s["Stop"][0], theirs);
        assert_eq!(
            s["Stop"][1]["hooks"][0]["command"],
            "'/usr/bin/agentally' hook droid"
        );
        assert_eq!(s["Stop"][1]["hooks"][0]["timeout"], 5);
        assert!(s["PreToolUse"][0].get("matcher").is_none());
        assert!(installed(Agent::Droid, &s));
        assert_eq!(uninstall(Agent::Droid, &mut s), DROID_EVENTS.len());
        assert_eq!(s, original);
    }

    #[test]
    fn gemini_timeouts_are_milliseconds_and_matchers_regexes() {
        let mut s = json!({});
        install(Agent::Gemini, &mut s, Path::new("/usr/bin/agentally")).unwrap();
        assert_eq!(s["hooks"]["AfterAgent"][0]["hooks"][0]["timeout"], 5000);
        assert_eq!(s["hooks"]["BeforeTool"][0]["matcher"], ".*");
        assert!(s["hooks"]["AfterAgent"][0].get("matcher").is_none());
        let mut q = json!({});
        install(Agent::Qwen, &mut q, Path::new("/usr/bin/agentally")).unwrap();
        assert_eq!(q["hooks"]["PreToolUse"][0]["matcher"], "*");
        assert_eq!(q["hooks"]["Stop"][0]["hooks"][0]["timeout"], 5);
    }

    #[test]
    fn copilot_gets_a_file_of_ours_that_never_blocks_a_tool() {
        let exe = Path::new("/usr/bin/agentally");
        let mut s = json!({});
        install(Agent::Copilot, &mut s, exe).unwrap();
        assert_eq!(s["version"], 1);
        let pre = &s["hooks"]["PreToolUse"][0];
        assert_eq!(pre["command"], "'/usr/bin/agentally' hook copilot || true");
        assert_eq!(pre["timeoutSec"], 5);
        assert!(pre.get("hooks").is_none());
        assert!(installed(Agent::Copilot, &s));
        let again = s.clone();
        install(Agent::Copilot, &mut s, exe).unwrap();
        assert_eq!(s, again);
        assert!(!left_empty(Agent::Copilot, &s));
        assert_eq!(uninstall(Agent::Copilot, &mut s), COPILOT_EVENTS.len());
        assert!(left_empty(Agent::Copilot, &s));
        assert!(!left_empty(Agent::Claude, &json!({})));
    }

    #[test]
    fn opencode_versions_parse() {
        assert_eq!(parse_version("1.19.6\n"), Some((1, 19, 6)));
        assert_eq!(parse_version("opencode v2.5.1"), Some((2, 5, 1)));
        assert_eq!(parse_version("0.0.0-dev-202611170722"), Some((0, 0, 0)));
        assert_eq!(parse_version("no version"), None);
        assert!(parse_version("1.18.28").unwrap() < OPENCODE_MIN);
        assert!(parse_version("2.5.1").unwrap() >= OPENCODE_MIN);
    }

    #[test]
    fn opencode_plugin_is_ours_and_sends_its_events() {
        let dir = std::env::temp_dir().join(format!("agentally-oc-test-{}", std::process::id()));
        let path = dir.join("plugins").join("agentally.js");
        let exe = Path::new("/opt/it's \"odd\"/agentally");
        assert!(install_plugin(Agent::Opencode, &path, exe).unwrap());
        assert!(!install_plugin(Agent::Opencode, &path, exe).unwrap());
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(r#"const AGENTALLY = "/opt/it's \"odd\"/agentally";"#));
        assert!(!text.contains("__AGENTALLY__"));
        for ev in OPENCODE_EVENTS {
            assert!(text.contains(&format!("\"{ev}\"")), "{ev}");
        }
        assert!(plugin_installed(Agent::Opencode, &path));
        assert!(!plugin_installed(Agent::Pi, &path));
        assert!(uninstall_plugin(Agent::Opencode, &path).unwrap());
        fs::write(&path, "export default {}").unwrap();
        assert!(install_plugin(Agent::Opencode, &path, exe).is_err());
        assert!(uninstall_plugin(Agent::Opencode, &path).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
