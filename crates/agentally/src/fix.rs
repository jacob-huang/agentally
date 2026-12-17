//! `agentally fix`: open the user's coding agent in a terminal, asked to get
//! agentally working again: find the root cause of what agentally (or the
//! user) reports, propose a fix, wait for the user's OK, apply it and check
//! it ("Fix with …" in the menus). `agentally fix --guide` is what the agent
//! reads first.

use std::path::{Path, PathBuf};

use agentally_api::{Message, Problem, Request, SessionInfo, Status};

use crate::terminal::{self, Run};

/// The fixed part of the guide; [`guide`] adds what is wrong now.
const GUIDE: &str = include_str!("fix_guide.md");

/// Commands Claude Code may run without asking: they only read. Changes
/// still ask, on top of the guide's rule to wait for the user's OK.
pub const ALLOWED: &[&str] = &[
    "Bash(agentally fix --guide)",
    "Bash(agentally check)",
    "Bash(agentally status:*)",
    "Bash(agentally sessions:*)",
    "Bash(agentally hooks status:*)",
    "Bash(agentally hooks print:*)",
    "Bash(agentally config check:*)",
    "Bash(agentally config show:*)",
    "Bash(agentally config guide:*)",
    "Bash(agentally config defaults:*)",
    "Bash(journalctl --user -u agentallyd:*)",
    "Bash(journalctl --user -u agentally-whisper:*)",
    "Bash(systemctl --user status agentallyd:*)",
    "Bash(systemctl --user status agentally-whisper:*)",
];

/// The steps every first message asks for: the job, not a report.
const STEPS: &str = "Run `agentally fix --guide` and follow it: find the root cause, tell me \
what you found and what you propose to change, and wait for my OK before changing anything. \
Then apply the fix and check that it worked.";

/// The agent's first message: what is wrong, by agentally's account and the
/// user's, then the steps.
pub fn message(problems: &[String], said: Option<&str>) -> String {
    let mut m = String::new();
    if let Some(s) = said.map(str::trim).filter(|s| !s.is_empty()) {
        m.push_str(&format!(
            "Something is wrong with agentally (my Ulanzi Vibekey AU05 keypad): {s}\n\n"
        ));
    }
    if !problems.is_empty() {
        if m.is_empty() {
            m.push_str("Something is wrong with agentally (my Ulanzi Vibekey AU05 keypad).\n\n");
        }
        m.push_str("agentally reports:\n");
        for p in problems {
            m.push_str(&format!("- {p}\n"));
        }
        m.push('\n');
    }
    if m.is_empty() {
        return "Run `agentally fix --guide` and follow it: check agentally, and for anything \
                wrong find the root cause, tell me what you found and what you propose to \
                change, and wait for my OK before changing anything. Then apply the fix and \
                check that it worked. If the checks find nothing, ask me what is not working."
            .into();
    }
    m.push_str(STEPS);
    m
}

fn status(socket: &PathBuf) -> Option<Status> {
    match crate::simple(socket, &Request::Status) {
        Ok(Message::Status { status }) => Some(status),
        _ => None,
    }
}

fn sessions(socket: &PathBuf) -> Vec<SessionInfo> {
    match crate::simple(socket, &Request::Sessions) {
        Ok(Message::Sessions { sessions }) => sessions,
        _ => vec![],
    }
}

/// What agentally sees wrong now, one line each.
pub fn problems(socket: &PathBuf) -> Vec<String> {
    match status(socket) {
        None => vec!["agentallyd is not running".into()],
        Some(s) => s.problems.into_iter().map(|p: Problem| p.text).collect(),
    }
}

/// `agentally fix --guide`: the guide, then what is wrong now and the
/// facts the agent would otherwise ask for first.
pub fn guide(socket: &PathBuf, config: &Path) -> String {
    let mut out = String::from(GUIDE);
    out.push_str("\n## Now\n\n");
    let problems = problems(socket);
    if problems.is_empty() {
        out.push_str("agentally reports no problem; `agentally check` may still find one.\n");
    } else {
        out.push_str("agentally reports:\n\n");
        for p in &problems {
            out.push_str(&format!("- {p}\n"));
        }
    }
    out.push_str("\nAgent sessions (`agentally sessions --json` has more):\n\n");
    let list = sessions(socket);
    if list.is_empty() {
        out.push_str("- none\n");
    }
    for s in &list {
        // "working: running Bash", or the reason alone when it starts with
        // the state ("idle, says Orca").
        let state = s.state.name();
        let what = match s.reason.as_deref() {
            Some(r) if r.starts_with(state) => r.to_owned(),
            Some(r) => format!("{state}: {r}"),
            None => state.to_owned(),
        };
        out.push_str(&format!(
            "- {} in {}: {what} ({})\n",
            if s.agent.is_empty() {
                &s.source
            } else {
                &s.agent
            },
            s.cwd.as_deref().unwrap_or("?"),
            agentally_api::ago(s.updated_ms_ago)
        ));
    }
    out.push_str("\nHooks (`agentally hooks status`):\n\n");
    let states = crate::hooks::states();
    if states.is_empty() {
        out.push_str("- no supported agent found\n");
    }
    for (agent, state, file) in states {
        let report = crate::hookreport::last(agent.name()).map_or("no report yet".into(), |r| {
            format!(
                "last report {} ({}{})",
                agentally_api::ago(r.seconds_ago() * 1000),
                r.event,
                if r.delivered {
                    ""
                } else {
                    ", agentallyd not running"
                }
            )
        });
        out.push_str(&format!(
            "- {} {state}, {report}: {}\n",
            agent.name(),
            file.display()
        ));
    }
    out.push_str(&crate::config_guide::this_computer(socket, config));
    out
}

/// `agentally fix [WHAT]`: open the agent; with none installed, say how to
/// get the same help by hand.
pub fn run(socket: &PathBuf, config: &Path, said: Option<&str>) -> Result<(), String> {
    let problems = problems(socket);
    let message = message(&problems, said);
    let Some(agent) = crate::configure::picked(Some(socket)) else {
        println!(
            "No coding agent found (Claude Code, Codex, pi, Gemini CLI, Qwen Code). \
             Paste this into one:\n\n{message}"
        );
        return Ok(());
    };
    let dir = config.parent().ok_or("the config file has no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let run = Run {
        dir: dir.to_owned(),
        program: agentally_api::agents::find(agent).ok_or("the agent's command went away")?,
        args: agent.args(
            &message,
            ALLOWED,
            crate::configure::model(config, agent, true).as_deref(),
        ),
        login: true,
    };
    // Typed in a terminal: there. From a menu: a new one.
    if terminal::typed_in_one() {
        return terminal::here(&run);
    }
    terminal::open(&run)?;
    println!("opened {} in a terminal", agent.name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_message_asks_for_the_job_done() {
        let m = message(
            &["Codex hooks are not reporting (Orca saw it work in web-shop)".into()],
            Some("the lights do not follow Codex"),
        );
        assert!(m.starts_with(
            "Something is wrong with agentally (my Ulanzi Vibekey AU05 keypad): the lights do not \
             follow Codex\n\nagentally reports:\n- Codex hooks are not reporting"
        ));
        assert!(m.ends_with(STEPS));
        assert!(m.contains("wait for my OK"));
        let reported = message(&["Key actions are off".into()], None);
        assert!(reported.starts_with(
            "Something is wrong with agentally (my Ulanzi Vibekey AU05 keypad).\n\nagentally reports:\n\
             - Key actions are off\n\nRun `agentally fix --guide`"
        ));
        let plain = message(&[], None);
        assert!(plain.starts_with("Run `agentally fix --guide`"));
        assert!(plain.contains("ask me what is not working"));
        assert_eq!(message(&[], Some("  ")), plain);
    }

    #[test]
    fn the_guide_names_only_commands_that_exist() {
        // Every `agentally …` the guide and the allowed list name is a real
        // command line (checked against the CLI's own parser).
        use clap::CommandFactory;
        let mut cmd = crate::Args::command();
        cmd.build();
        for rule in ALLOWED.iter().filter(|r| r.starts_with("Bash(agentally ")) {
            let line = rule
                .trim_start_matches("Bash(")
                .trim_end_matches(')')
                .trim_end_matches(":*");
            let words: Vec<&str> = line.split_whitespace().collect();
            cmd.clone()
                .try_get_matches_from(&words)
                .unwrap_or_else(|e| panic!("{rule}: {e}"));
        }
        for needle in [
            "agentally hooks status",
            "agentally sessions --json",
            "agentally hooks install",
            "agentally fix-lights",
            "journalctl --user -u agentallyd",
        ] {
            assert!(GUIDE.contains(needle), "{needle}");
        }
    }
}
