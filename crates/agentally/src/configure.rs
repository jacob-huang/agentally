//! `agentally config agent`: open the user's coding agent in a terminal,
//! asked to help configure agentally ("Configure with …" in the menus), and
//! which agent that is.

use std::path::{Path, PathBuf};

use agentally_api::agents::{self, CodingAgent};
use agentally_api::{Message, Request};
use serde_json::json;

use crate::terminal::{self, Run};

/// The first message: the guide's rules keep the agent to what the user
/// asks for; the overview shows what there is to ask for.
pub const MESSAGE: &str =
    "Run `agentally config guide`, then help me configure my Ulanzi Vibekey AU05 \
keypad. Start with a short list of what I can change (keys and knob gestures, lights, voice \
input, per-application profiles, timings) and what I have set now, then ask me what I would like.";

/// The model `[coding_agents]` sets for `agent` (`fixing`: for `agentally
/// fix`), if any. Only that table is read, so a mistake elsewhere in the file
/// (often the reason for a fix) does not cost the choice.
pub(crate) fn model(config: &Path, agent: &CodingAgent, fixing: bool) -> Option<String> {
    let text = std::fs::read_to_string(config).ok()?;
    let table: toml::Table = text.parse().ok()?;
    let mut only = toml::Table::new();
    only.insert("coding_agents".into(), table.get("coding_agents")?.clone());
    let c = agentally_config::Config::parse(Some(&only.to_string())).ok()?;
    c.coding_agents.model(agent.id, fixing).map(str::to_owned)
}

/// Commands Claude Code may run without asking: the guide's first step,
/// and checking its edits.
const ALLOWED: &[&str] = &["Bash(agentally config:*)"];

/// The agent "Configure with …" opens; `socket` to prefer the agent of the
/// most recent session.
pub fn picked(socket: Option<&PathBuf>) -> Option<&'static CodingAgent> {
    let installed: Vec<&CodingAgent> = agents::installed().into_iter().map(|(a, _)| a).collect();
    let sessions = match socket.map(|s| crate::simple(s, &Request::Sessions)) {
        Some(Ok(Message::Sessions { sessions })) => sessions,
        _ => vec![],
    };
    agents::pick(&installed, agents::chosen(), &agents::recent(&sessions))
}

/// An agent by id or name, if it is installed.
fn resolve(name: &str) -> Result<&'static CodingAgent, String> {
    let agent = agents::AGENTS
        .iter()
        .find(|a| a.id.eq_ignore_ascii_case(name) || a.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            let ids: Vec<&str> = agents::AGENTS.iter().map(|a| a.id).collect();
            format!("unknown agent {name:?}; one of: {}", ids.join(", "))
        })?;
    if agents::find(agent).is_none() {
        return Err(format!(
            "{} is not installed here (no `{}` found)",
            agent.name, agent.command
        ));
    }
    Ok(agent)
}

fn remember(agent: &CodingAgent) -> Result<(), String> {
    agents::set_chosen(agent).map_err(|e| format!("cannot remember the choice: {e}"))
}

pub struct Args {
    pub name: Option<String>,
    pub choose: Option<String>,
    pub list: bool,
    pub json: bool,
    pub fix: bool,
}

pub fn run(socket: &PathBuf, path: &Path, a: Args) -> Result<(), String> {
    if a.list {
        let picked = picked(Some(socket));
        let installed = agents::installed();
        if a.json {
            let v: Vec<_> = installed
                .iter()
                .map(|(ag, _)| json!({"id": ag.id, "name": ag.name, "picked": Some(*ag) == picked}))
                .collect();
            println!("{}", serde_json::Value::Array(v));
        } else if installed.is_empty() {
            println!(
                "no supported coding agent found (Claude Code, Codex, pi, Gemini CLI, Qwen Code)"
            );
        } else {
            for (ag, p) in &installed {
                let mark = if Some(*ag) == picked { "*" } else { " " };
                println!("{mark} {:<8} {:<12} {}", ag.id, ag.name, p.display());
            }
        }
        return Ok(());
    }
    if let Some(name) = &a.choose {
        let agent = resolve(name)?;
        remember(agent)?;
        println!("\"Configure with …\" now opens {}.", agent.name);
        return Ok(());
    }
    let agent = match &a.name {
        Some(name) => {
            let agent = resolve(name)?;
            remember(agent)?;
            Some(agent)
        }
        None => picked(Some(socket)),
    };
    // `config agent --fix` (0.3.17): the config error is one of the
    // problems `agentally fix` hands over.
    if a.fix {
        return crate::fix::run(socket, path, None);
    }
    let dir = path.parent().ok_or("the config file has no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let run = match agent {
        Some(agent) => Run {
            dir: dir.to_owned(),
            program: agents::find(agent).ok_or("the agent's command went away")?,
            args: agent.args(MESSAGE, ALLOWED, model(path, agent, false).as_deref()),
            login: true,
        },
        // No agent here: the settings in words, which end with how to change
        // them.
        None => Run {
            dir: dir.to_owned(),
            program: std::env::current_exe().map_err(|e| e.to_string())?,
            args: ["config", "summary", "--pause"].map(String::from).to_vec(),
            login: false,
        },
    };
    // Typed in a terminal: the agent runs there. From a menu: a new one.
    if agent.is_some() && terminal::typed_in_one() {
        return terminal::here(&run);
    }
    terminal::open(&run)?;
    match agent {
        Some(agent) => println!("opened {} in a terminal", agent.name),
        None => println!("no coding agent found; opened the settings in a terminal"),
    }
    Ok(())
}

/// `config summary --window`: the settings in their own terminal window.
pub fn summary_window(path: &Path, device: Option<&str>) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|d| d.is_dir())
        .map(Path::to_owned)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .ok_or("no folder to open the terminal in")?;
    terminal::open(&Run {
        dir,
        program: std::env::current_exe().map_err(|e| e.to_string())?,
        args: summary_args(device),
        login: false,
    })
}

/// The arguments of the summary window's own `agentally`: it shows
/// `device` if given.
fn summary_args(device: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = ["config", "summary", "--pause"].map(String::from).to_vec();
    if let Some(d) = device {
        args.extend(["--device".into(), d.into()]);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_window_keeps_the_device() {
        assert_eq!(summary_args(None), ["config", "summary", "--pause"]);
        assert_eq!(
            summary_args(Some("siri_remote")),
            ["config", "summary", "--pause", "--device", "siri_remote"]
        );
    }

    #[test]
    fn the_message_starts_with_the_guide() {
        assert!(MESSAGE.starts_with("Run `agentally config guide`"));
    }
}
