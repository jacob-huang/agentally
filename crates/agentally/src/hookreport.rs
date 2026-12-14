//! Whether agents' hooks report: `agentally hook` notes each run (when,
//! which event, whether agentallyd took it) in a small file per agent, read
//! by `agentally hooks status` and `agentally check`. Installed hooks that
//! never run are the usual reason an agent's state does not show.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use agentally_api::Problem;
use serde_json::{json, Value};

use crate::hooks::{self, Agent};

/// An agent's last hook run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Unix time, seconds.
    pub at: u64,
    pub event: String,
    /// agentallyd answered it.
    pub delivered: bool,
}

impl Report {
    pub fn seconds_ago(&self) -> u64 {
        now().saturating_sub(self.at)
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `<state dir>/hooks/<agent>`; `None` for a name that is not one word.
fn path(agent: &str) -> Option<PathBuf> {
    let word = !agent.is_empty()
        && agent
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    word.then(agentally_api::agents::state_dir)
        .flatten()
        .map(|d| d.join("hooks").join(agent))
}

/// Note one hook run. Best effort and quick: it runs inside the agent's
/// hook.
pub fn record(agent: &str, event: &str, delivered: bool) {
    let Some(path) = path(agent) else {
        return;
    };
    let Some(dir) = path.parent() else {
        return;
    };
    let event = event.split_whitespace().next().unwrap_or("?");
    let tmp = dir.join(format!(".{agent}.{}", std::process::id()));
    let text = format!("{} {} {event}\n", now(), u8::from(delivered));
    let written = std::fs::write(&tmp, &text).or_else(|_| {
        std::fs::create_dir_all(dir)?;
        std::fs::write(&tmp, &text)
    });
    if written.is_ok() && std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn parse(text: &str) -> Option<Report> {
    let mut w = text.split_whitespace();
    let at = w.next()?.parse().ok()?;
    let delivered = w.next()? == "1";
    let event = w.next()?.to_owned();
    Some(Report {
        at,
        event,
        delivered,
    })
}

/// The agent's last hook run, if one was noted.
pub fn last(agent: &str) -> Option<Report> {
    parse(&std::fs::read_to_string(path(agent)?).ok()?)
}

/// "last report 2 min ago (Stop)", "no report yet".
fn words(r: Option<&Report>) -> String {
    match r {
        None => "no report yet".into(),
        Some(r) => format!(
            "last report {} ({}{})",
            agentally_api::ago(r.seconds_ago() * 1000),
            r.event,
            if r.delivered {
                ""
            } else {
                ", agentallyd not running"
            }
        ),
    }
}

/// `agentally hooks status`: one line per agent found.
pub fn status(json_out: bool) {
    let states = hooks::states();
    if json_out {
        let v: Vec<Value> = states
            .iter()
            .map(|(agent, state, file)| {
                let r = last(agent.name());
                json!({
                    "agent": agent.name(),
                    "state": state,
                    "file": file,
                    "last_report": r.map(|r| json!({
                        "seconds_ago": r.seconds_ago(),
                        "event": r.event,
                        "delivered": r.delivered,
                    })),
                })
            })
            .collect();
        println!("{}", Value::Array(v));
        return;
    }
    if states.is_empty() {
        println!("no supported agent found");
    }
    for (agent, state, file) in states {
        println!(
            "{:<9}{:<12}{:<44} {}",
            agent.name(),
            state,
            words(last(agent.name()).as_ref()),
            file.display()
        );
    }
}

/// One `agentally check` line: `ok`, `--` (a note) or `FAIL`.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Ok(String),
    Note(String),
    Fail(String),
}

/// The hook checks of `agentally check`, from what is installed, the last
/// reports, and the hook problems agentallyd sees (`problems`).
pub fn check(
    states: &[(Agent, &'static str, PathBuf)],
    last: &dyn Fn(&str) -> Option<Report>,
    problems: &[Problem],
) -> Vec<Line> {
    let mut out = Vec::new();
    if states.is_empty() {
        out.push(Line::Note(
            "no supported agent found for this user (Claude Code, Codex, pi, Gemini CLI, \
             Qwen Code, Factory Droid, Copilot CLI, opencode)"
                .into(),
        ));
    }
    for (agent, state, file) in states {
        let name = agent.name();
        let r = last(name);
        out.push(match (*state, &r) {
            ("installed", Some(r)) if r.delivered => Line::Ok(format!(
                "{name} hooks in {}, {}",
                file.display(),
                words(Some(r))
            )),
            ("installed", Some(r)) => Line::Note(format!(
                "{name} hooks in {}: the last report ({}) found agentallyd not running",
                file.display(),
                agentally_api::ago(r.seconds_ago() * 1000)
            )),
            ("installed", None) => Line::Note(format!(
                "{name} hooks in {}, no report yet: they report when {name} next works (a \
                 session started before the install may need restarting)",
                file.display()
            )),
            ("outdated", _) => Line::Note(format!(
                "{name} plugin in {} is from another agentally version: it updates itself \
                 when {name} next starts a session, or now with agentally hooks install {name}",
                file.display()
            )),
            ("missing", _) => Line::Note(format!(
                "{name} hooks not installed: agentally hooks install {name} (agents in Orca \
                 still show, up to 5 s late)"
            )),
            _ => Line::Fail(format!("{name}: cannot read {}", file.display())),
        });
        if *agent == Agent::Codex && *state == "installed" && r.is_none() {
            out.push(Line::Note(
                "Codex runs new hooks only once trusted: type /hooks in Codex".into(),
            ));
        }
    }
    for p in problems.iter().filter(|p| p.kind == "hooks") {
        out.push(Line::Fail(p.text.clone()));
    }
    out
}

/// `agentally hooks status --check`, for `agentally check`: its lines, and
/// how many failed (the exit status).
pub fn check_print(problems: &[Problem]) -> u8 {
    let lines = check(&hooks::states(), &last, problems);
    let mut fails = 0u8;
    for l in &lines {
        match l {
            Line::Ok(t) => println!("  ok    {t}"),
            Line::Note(t) => println!("  --    {t}"),
            Line::Fail(t) => {
                println!("  FAIL  {t}");
                fails = fails.saturating_add(1);
            }
        }
    }
    fails
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_round_trip_and_read_as_words() {
        let r = parse("1700000000 1 PostToolUse\n").unwrap();
        assert_eq!(
            r,
            Report {
                at: 1_700_000_000,
                event: "PostToolUse".into(),
                delivered: true
            }
        );
        assert_eq!(parse("garbage"), None);
        let now = Report {
            at: now(),
            event: "Stop".into(),
            delivered: false,
        };
        assert_eq!(
            words(Some(&now)),
            "last report just now (Stop, agentallyd not running)"
        );
        assert_eq!(words(None), "no report yet");
        assert_eq!(path("../x"), None);
        assert_eq!(path(""), None);
    }

    #[test]
    fn check_lines_say_what_to_do() {
        let states = vec![
            (
                Agent::Claude,
                "installed",
                PathBuf::from("/h/.claude/settings.json"),
            ),
            (
                Agent::Codex,
                "installed",
                PathBuf::from("/h/.codex/hooks.json"),
            ),
            (Agent::Pi, "missing", PathBuf::from("/h/.pi/x.ts")),
            (
                Agent::Opencode,
                "outdated",
                PathBuf::from("/h/.config/opencode/plugins/agentally.ts"),
            ),
        ];
        let last = |a: &str| {
            (a == "claude").then(|| Report {
                at: now() - 120,
                event: "Stop".into(),
                delivered: true,
            })
        };
        let problems = [Problem {
            kind: "hooks".into(),
            text: "Codex hooks are not reporting (Orca saw it work in web-shop)".into(),
        }];
        let lines = check(&states, &last, &problems);
        assert_eq!(
            lines[0],
            Line::Ok(
                "claude hooks in /h/.claude/settings.json, last report 2 min ago (Stop)".into()
            )
        );
        assert!(matches!(&lines[1], Line::Note(t) if t.contains("no report yet")));
        assert!(matches!(&lines[2], Line::Note(t) if t.contains("/hooks")));
        assert!(matches!(&lines[3], Line::Note(t) if t.contains("hooks install pi")));
        assert!(matches!(&lines[4], Line::Note(t)
            if t.contains("updates itself") && t.contains("hooks install opencode")));
        assert_eq!(lines[5], Line::Fail(problems[0].text.clone()));
    }
}
