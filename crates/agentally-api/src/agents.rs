//! The coding agents that "Configure with …" in the menus (`agentally config
//! agent`) can open, and which one the user chose. Shared by the CLI and the
//! menus so both list and pick the same.

use std::path::{Path, PathBuf};

/// How an agent's command takes the first message of an interactive session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptArg {
    /// `agent "message"`.
    Positional,
    /// `agent <flag> "message"`.
    Flag(&'static str),
}

#[derive(Debug, PartialEq, Eq)]
pub struct CodingAgent {
    /// As in agent sessions (`claude`, `codex`…) and `agentally config agent NAME`.
    pub id: &'static str,
    /// For people: `Claude Code`.
    pub name: &'static str,
    pub command: &'static str,
    pub prompt: PromptArg,
    /// The option that lets commands run without asking first, if the agent
    /// has one: the read-only ones a workflow starts with.
    pub allow: Option<&'static str>,
}

impl CodingAgent {
    /// The command line, after the program, that opens an interactive
    /// session with `message` as its first message; `allowed` are Claude
    /// Code permission rules (`Bash(agentally check)`), for agents that take
    /// them; `model` goes to `--model`, which all of them take.
    pub fn args(&self, message: &str, allowed: &[&str], model: Option<&str>) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(m) = model {
            v.extend(["--model".to_owned(), m.to_owned()]);
        }
        if let PromptArg::Flag(f) = self.prompt {
            v.push(f.to_owned());
        }
        v.push(message.to_owned());
        if let (Some(flag), false) = (self.allow, allowed.is_empty()) {
            v.push(flag.to_owned());
            v.extend(allowed.iter().map(|s| (*s).to_owned()));
        }
        v
    }
}

/// In order of preference when the user chose none and no session says
/// which they use.
pub const AGENTS: &[CodingAgent] = &[
    CodingAgent {
        id: "claude",
        name: "Claude Code",
        command: "claude",
        prompt: PromptArg::Positional,
        allow: Some("--allowedTools"),
    },
    CodingAgent {
        id: "codex",
        name: "Codex",
        command: "codex",
        prompt: PromptArg::Positional,
        allow: None,
    },
    CodingAgent {
        id: "pi",
        name: "pi",
        command: "pi",
        prompt: PromptArg::Positional,
        allow: None,
    },
    CodingAgent {
        id: "gemini",
        name: "Gemini CLI",
        command: "gemini",
        prompt: PromptArg::Flag("--prompt-interactive"),
        allow: None,
    },
    CodingAgent {
        id: "qwen",
        name: "Qwen Code",
        command: "qwen",
        prompt: PromptArg::Flag("--prompt-interactive"),
        allow: None,
    },
];

pub fn by_id(id: &str) -> Option<&'static CodingAgent> {
    AGENTS.iter().find(|a| a.id == id)
}

/// An agent's name for people, from its id in sessions and hooks; agents
/// with hooks but no "Configure with" included.
pub fn display_name(id: &str) -> String {
    match id {
        "droid" => "Factory Droid".into(),
        "copilot" => "Copilot CLI".into(),
        _ => by_id(id).map_or_else(|| id.to_owned(), |a| a.name.to_owned()),
    }
}

/// Where agents' installers put their commands; a menu started at login
/// often has none of them on its PATH.
fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for d in [
            ".local/bin",
            ".npm-global/bin",
            ".bun/bin",
            ".volta/bin",
            ".cargo/bin",
            ".local/share/pnpm",
        ] {
            dirs.push(home.join(d));
        }
        // nvm: every installed Node version's bin.
        if let Ok(rd) = std::fs::read_dir(home.join(".nvm/versions/node")) {
            dirs.extend(rd.flatten().map(|e| e.path().join("bin")));
        }
    }
    dirs.extend(
        [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/home/linuxbrew/.linuxbrew/bin",
            "/usr/bin",
        ]
        .map(PathBuf::from),
    );
    dirs
}

/// The agent's command, if it is installed.
pub fn find(agent: &CodingAgent) -> Option<PathBuf> {
    search_dirs()
        .into_iter()
        .map(|d| d.join(agent.command))
        .find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The installed agents, in [`AGENTS`] order.
pub fn installed() -> Vec<(&'static CodingAgent, PathBuf)> {
    AGENTS
        .iter()
        .filter_map(|a| find(a).map(|p| (a, p)))
        .collect()
}

/// The file that keeps the user's choice: state, not settings, so the
/// config file stays the user's own.
pub fn choice_path() -> Option<PathBuf> {
    Some(state_dir()?.join("config-agent"))
}

/// Where agentally keeps what it notes between runs (the chosen agent, the
/// hooks' last reports): `$XDG_STATE_HOME/agentally`, on macOS
/// `~/Library/Application Support/agentally`.
pub fn state_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    Some(if cfg!(target_os = "macos") {
        home?.join("Library/Application Support/agentally")
    } else {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| home.map(|h| h.join(".local/state")))?
            .join("agentally")
    })
}

/// The agent the user chose, if they did.
pub fn chosen() -> Option<&'static CodingAgent> {
    let text = std::fs::read_to_string(choice_path()?).ok()?;
    by_id(text.trim())
}

pub fn set_chosen(agent: &CodingAgent) -> std::io::Result<()> {
    let path = choice_path().ok_or_else(|| std::io::Error::other("HOME is not set"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, format!("{}\n", agent.id))
}

/// Which installed agent "Configure with …" opens: the one the user chose,
/// else the one with the most recent session (`recent`: agent ids, most
/// recent first), else the first installed.
pub fn pick<'a>(
    installed: &[&'a CodingAgent],
    chosen: Option<&CodingAgent>,
    recent: &[&str],
) -> Option<&'a CodingAgent> {
    let have = |id: &str| installed.iter().copied().find(|a| a.id == id);
    chosen
        .and_then(|c| have(c.id))
        .or_else(|| recent.iter().find_map(|id| have(id)))
        .or_else(|| installed.first().copied())
}

/// Agent ids of `sessions`, most recently updated first.
pub fn recent(sessions: &[crate::SessionInfo]) -> Vec<&str> {
    let mut s: Vec<&crate::SessionInfo> = sessions.iter().collect();
    s.sort_by_key(|s| s.updated_ms_ago);
    s.iter()
        .map(|s| {
            if s.agent.is_empty() {
                s.source.as_str()
            } else {
                s.agent.as_str()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_wins_then_recent_use_then_order() {
        let [claude, codex, pi] = ["claude", "codex", "pi"].map(|id| by_id(id).unwrap());
        let all = [claude, codex, pi];
        assert_eq!(pick(&all, Some(pi), &["codex"]), Some(pi));
        assert_eq!(pick(&all, None, &["gemini", "codex"]), Some(codex));
        assert_eq!(pick(&all, None, &[]), Some(claude));
        // A choice that is no longer installed is passed over.
        assert_eq!(pick(&[codex], Some(claude), &[]), Some(codex));
        assert_eq!(pick(&[], Some(claude), &["claude"]), None);
    }

    #[test]
    fn the_message_goes_where_each_agent_reads_it() {
        let claude = by_id("claude").unwrap();
        assert_eq!(
            claude.args(
                "hi",
                &["Bash(agentally config:*)", "Bash(agentally check)"],
                Some("opus")
            ),
            [
                "--model",
                "opus",
                "hi",
                "--allowedTools",
                "Bash(agentally config:*)",
                "Bash(agentally check)"
            ]
        );
        assert_eq!(claude.args("hi", &[], None), ["hi"]);
        assert_eq!(by_id("codex").unwrap().args("hi", &["Read"], None), ["hi"]);
        assert_eq!(
            by_id("gemini")
                .unwrap()
                .args("hi", &[], Some("gemini-3-pro")),
            ["--model", "gemini-3-pro", "--prompt-interactive", "hi"]
        );
        assert_eq!(display_name("droid"), "Factory Droid");
        assert_eq!(display_name("qwen"), "Qwen Code");
        assert_eq!(display_name("opencode"), "opencode");
    }
}
