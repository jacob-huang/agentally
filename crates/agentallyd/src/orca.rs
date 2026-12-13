//! Orca adapter: polls `orca agent list` so agents that do not report
//! through agentally hooks (Codex, Orca chats) drive the lights too, and
//! shows an agent's terminal for `orca_next`.
//!
//! Orca has no push interface for agent state, so this runs the CLI every
//! `orca.poll_s`. Agents whose terminal a hook session already reports on
//! are skipped: hooks are immediate and carry more detail.

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use agentally_api::{AgentState, OrcaTerminal};
use serde_json::Value;

use crate::hub::{now_ms, Hub};
use crate::sessions::Registry;
use crate::voice::run_timed;

/// Source name of polled sessions in the registry.
pub const SOURCE: &str = "orca";
const TIMEOUT: Duration = Duration::from_secs(10);
/// Wait this long after a failed poll (Orca not running, CLI missing).
const BACKOFF: Duration = Duration::from_secs(30);

/// One entry of `orca agent list --json`.
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub id: String,
    /// Orca's state word: working, blocked, waiting or done.
    pub state: String,
    pub updated_ms: u64,
    /// `tabId:leafId` of a terminal agent; chats have none.
    pub pane: Option<String>,
    /// Worktree path, for the label.
    pub cwd: Option<String>,
    /// Which agent Orca says it is: claude, codex…
    pub agent: Option<String>,
}

pub fn map_state(s: &str) -> Option<AgentState> {
    match s {
        "working" => Some(AgentState::Working),
        // Orca: "blocked and waiting both mean the agent needs a person".
        "blocked" | "waiting" => Some(AgentState::Waiting),
        "done" => Some(AgentState::Done),
        _ => None,
    }
}

fn result(json: &[u8]) -> Result<Value, String> {
    let v: Value = serde_json::from_slice(json).map_err(|e| format!("unreadable reply: {e}"))?;
    if v.get("ok").and_then(Value::as_bool) == Some(false) {
        let why = v
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("error");
        return Err(why.to_owned());
    }
    v.get("result")
        .cloned()
        .ok_or_else(|| "reply without result".into())
}

pub fn parse_agents(json: &[u8]) -> Result<Vec<Agent>, String> {
    let r = result(json)?;
    let list = r
        .get("agents")
        .and_then(Value::as_array)
        .ok_or("reply without agents")?;
    Ok(list
        .iter()
        .filter_map(|a| {
            let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_owned);
            let terminal = s("kind").as_deref() == Some("terminal");
            Some(Agent {
                id: s("orcaSessionId")?,
                state: s("state")?,
                updated_ms: a.get("updatedAt").and_then(Value::as_u64).unwrap_or(0),
                pane: s("paneKey").filter(|_| terminal),
                cwd: s("worktreeId").and_then(|w| w.split_once("::").map(|(_, p)| p.to_owned())),
                agent: s("agent"),
            })
        })
        .collect())
}

/// `tabId:leafId` → terminal handle, from `orca terminal list --json`. A
/// terminal whose tab has not been opened since Orca started has placeholder
/// ids and gives the real key as `recordedPaneKey`.
pub fn parse_terminals(json: &[u8]) -> Result<HashMap<String, String>, String> {
    let r = result(json)?;
    let list = r
        .get("terminals")
        .and_then(Value::as_array)
        .ok_or("reply without terminals")?;
    Ok(list
        .iter()
        .filter_map(|t| {
            let s = |k: &str| t.get(k).and_then(Value::as_str);
            let pane = match s("recordedPaneKey") {
                Some(p) => p.to_owned(),
                None => format!("{}:{}", s("tabId")?, s("leafId")?),
            };
            Some((pane, s("handle")?.to_owned()))
        })
        .collect())
}

/// What the poller last applied per agent: Orca's state word and time.
pub type Seen = HashMap<String, (String, u64)>;

/// Apply one poll to the registry. Returns log lines for state changes.
///
/// - An agent is applied when its state or Orca's timestamp changes, so a
///   finished turn the user acknowledged stays acknowledged.
/// - Unchanged working or waiting agents are kept alive (Orca's timestamp
///   does not move during a long tool run).
/// - A `done` older than `done_decay` when first seen is imported as idle
///   (terminals, for `orca_next`) or not at all (chats).
/// - Agents gone from the list, or now covered by a hook session, end.
#[allow(clippy::too_many_arguments)] // one call site; a struct would only rename them
pub fn sync(
    reg: &mut Registry,
    seen: &mut Seen,
    agents: &[Agent],
    terminals: &HashMap<String, String>,
    cli: Option<&str>,
    done_decay: Duration,
    now_ms: u64,
    now: Instant,
) -> Vec<String> {
    let hooked = reg.handles_except(SOURCE);
    let mut log = Vec::new();
    let mut present = Vec::new();
    for a in agents {
        let Some(state) = map_state(&a.state) else {
            continue;
        };
        let handle = a.pane.as_ref().and_then(|p| terminals.get(p));
        if handle.is_some_and(|h| hooked.contains(h)) {
            continue;
        }
        present.push(a.id.clone());
        // Still listed: not forgotten, and working stays working.
        reg.touch(SOURCE, &a.id, now);
        // A terminal agent whose handle is unknown (terminal list failed)
        // could duplicate a hook session; wait for the next poll.
        if a.pane.is_some() && handle.is_none() {
            continue;
        }
        let key = (a.state.clone(), a.updated_ms);
        if seen.get(&a.id) == Some(&key) {
            continue;
        }
        let first = !seen.contains_key(&a.id);
        seen.insert(a.id.clone(), key);
        let age = Duration::from_millis(now_ms.saturating_sub(a.updated_ms));
        let (state, at) = if first && state == AgentState::Done && age >= done_decay {
            // Finished long ago: a terminal stays reachable with orca_next
            // without lighting anything; a chat is of no use.
            if handle.is_none() {
                continue;
            }
            (AgentState::Idle, now)
        } else if state == AgentState::Done {
            // Date a finished turn from when Orca saw it, so it fades on time.
            (state, now.checked_sub(age).unwrap_or(now))
        } else {
            (state, now)
        };
        let prev = reg.update(SOURCE, &a.id, state, a.cwd.clone(), at);
        reg.touch(SOURCE, &a.id, now);
        reg.explain(
            SOURCE,
            &a.id,
            format!("orca:{}", a.state),
            crate::sessions::orca_reason(state),
        );
        if let Some(agent) = &a.agent {
            reg.set_agent(SOURCE, &a.id, agent);
        }
        // A turn starting while we watch: the agent's hooks, if it has any,
        // report it at once and take over from this session.
        if state != AgentState::Working {
            reg.set_working_seen(SOURCE, &a.id, None);
        } else if !first && prev != Some(AgentState::Working) {
            reg.set_working_seen(SOURCE, &a.id, Some(now));
        }
        if let Some(h) = handle {
            reg.set_orca(
                SOURCE,
                &a.id,
                OrcaTerminal {
                    handle: h.clone(),
                    cli: cli.map(str::to_owned),
                },
            );
        }
        if prev != Some(state) {
            let short: String = a.id.chars().take(8).collect();
            log.push(format!(
                "session orca/{short}: {} → {} (Orca {})",
                prev.map_or("new", |p| p.name()),
                state.name(),
                a.state
            ));
        }
    }
    for id in reg.ids(SOURCE) {
        if !present.contains(&id) {
            reg.end(SOURCE, &id);
            seen.remove(&id);
            let short: String = id.chars().take(8).collect();
            log.push(format!(
                "session orca/{short}: ended (gone from Orca or reported by hooks)"
            ));
        }
    }
    seen.retain(|id, _| present.contains(id));
    log
}

/// The Orca CLI to run: `orca.cli` (or voice.orca_cli), else the path a hook
/// reported (`ORCA_CLI_COMMAND`), else the one the Orca app installs.
/// Never `orca` from PATH: on GNOME desktops that is the Orca screen
/// reader (Debian package `orca`), which `agent list` would start.
pub fn cli(hub: &Hub) -> Option<String> {
    hub.config()
        .orca
        .cli
        .clone()
        .or_else(|| hub.registry.lock().unwrap().orca_cli())
        .or_else(shim)
}

/// The CLI inside the Orca app, if installed.
#[cfg(target_os = "macos")]
fn shim() -> Option<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    ["/Applications".to_owned(), format!("{home}/Applications")]
        .into_iter()
        .map(|dir| format!("{dir}/Orca.app/Contents/Resources/bin/orca"))
        .find(|p| std::path::Path::new(p).is_file())
}

/// `$XDG_CONFIG_HOME/orca/linux-orca-cli-shim/orca`, if present.
#[cfg(not(target_os = "macos"))]
fn shim() -> Option<String> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
        })?;
    let p = base.join("orca/linux-orca-cli-shim/orca");
    p.is_file().then(|| p.display().to_string())
}

fn run(cli: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut c = Command::new(cli);
    c.args(args).stdin(Stdio::null()).stderr(Stdio::piped());
    let out = run_timed(
        c,
        TIMEOUT,
        &format!("orca {}", args[..2].join(" ")),
        "the Orca timeout",
    )?;
    if !out.status.success() && out.stdout.is_empty() {
        return Err(String::from_utf8_lossy(&out.stderr)
            .trim()
            .chars()
            .take(200)
            .collect());
    }
    Ok(out.stdout)
}

pub fn spawn(hub: Arc<Hub>) {
    thread::spawn(move || {
        let mut seen = Seen::new();
        let mut terminals: HashMap<String, String> = HashMap::new();
        let mut last_error: Option<String> = None;
        loop {
            let cfg = hub.config();
            let Some(poll) = cfg.orca.poll else {
                if !seen.is_empty() || !hub.registry.lock().unwrap().ids(SOURCE).is_empty() {
                    let mut r = hub.registry.lock().unwrap();
                    for id in r.ids(SOURCE) {
                        r.end(SOURCE, &id);
                    }
                    seen.clear();
                }
                thread::sleep(Duration::from_secs(5));
                continue;
            };
            let Some(cli) = cli(&hub) else {
                let e = "no Orca CLI known: set orca.cli, or wait for a Claude Code hook in Orca to report it".to_owned();
                if last_error.as_deref() != Some(&e) {
                    log!("orca: {e}");
                    last_error = Some(e);
                }
                thread::sleep(poll);
                continue;
            };
            let step = poll_once(
                &hub,
                &cli,
                &mut seen,
                &mut terminals,
                cfg.sessions.done_decay,
            );
            match step {
                Ok(()) => {
                    if last_error.take().is_some() {
                        log!("orca: polling agent states again");
                    }
                    thread::sleep(poll);
                }
                Err(e) => {
                    if last_error.as_deref() != Some(&e) {
                        log!(
                            "orca: cannot read agent states ({e}); retrying every {} s",
                            BACKOFF.as_secs()
                        );
                        last_error = Some(e);
                    }
                    // Orca quit or broke: its agents' last states are not
                    // news any more (a stale waiting would light the keys
                    // and block the idle handoff for hours). Handles may
                    // change when Orca restarts.
                    let mut r = hub.registry.lock().unwrap();
                    for id in r.ids(SOURCE) {
                        r.end(SOURCE, &id);
                    }
                    drop(r);
                    seen.clear();
                    terminals.clear();
                    thread::sleep(BACKOFF.max(poll));
                }
            }
        }
    });
}

fn poll_once(
    hub: &Hub,
    cli: &str,
    seen: &mut Seen,
    terminals: &mut HashMap<String, String>,
    done_decay: Duration,
) -> Result<(), String> {
    let agents = parse_agents(&run(cli, &["agent", "list", "--json"])?)?;
    // Terminal handles only change when terminals open; refresh the map
    // when an agent sits in a pane it does not know.
    if agents
        .iter()
        .any(|a| a.pane.as_ref().is_some_and(|p| !terminals.contains_key(p)))
    {
        match run(cli, &["terminal", "list", "--json"]).and_then(|j| parse_terminals(&j)) {
            Ok(t) => *terminals = t,
            Err(e) => log!("orca: cannot list terminals ({e})"),
        }
    }
    let now = Instant::now();
    let cfg = hub.config();
    let hooked = |agent: &str| cfg.hook_agents().any(|a| a == agent);
    let (lines, silent, count) = {
        let mut r = hub.registry.lock().unwrap();
        let lines = sync(
            &mut r,
            seen,
            &agents,
            terminals,
            Some(cli),
            done_decay,
            now_ms(),
            now,
        );
        let silent = r.find_silent_hooks(now, &hooked).then(|| r.silent_hooks());
        (lines, silent, r.len())
    };
    for l in lines {
        log!("{l}");
    }
    if let Some(silent) = silent {
        for s in silent {
            log!(
                "hooks: {} hooks did not report while Orca saw it working in {}",
                s.agent,
                s.place
            );
        }
        // The menus show it with the sessions.
        hub.publish(agentally_api::Event::Sessions { count });
    }
    Ok(())
}

/// Ask Orca to show a terminal, in the background.
pub fn switch(cli: String, handle: String) {
    thread::spawn(move || {
        match run(
            &cli,
            &["terminal", "switch", "--terminal", &handle, "--json"],
        ) {
            Ok(out) => {
                if let Err(e) = result(&out) {
                    log!("orca: terminal switch to {handle} failed: {e}");
                }
            }
            Err(e) => log!("orca: terminal switch to {handle} failed: {e}"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGENTS: &str = r#"{"id":"x","ok":true,"result":{"agents":[
      {"orcaSessionId":"chat-old","kind":"chat","agent":"claude","state":"done",
       "worktreeId":"folder:1","paneKey":"structured-agent-session-a:b","updatedAt":1000},
      {"orcaSessionId":"term-a","kind":"terminal","agent":"claude","state":"working",
       "worktreeId":"e7::/home/u/proj","paneKey":"tab1:leaf1","updatedAt":5000000},
      {"orcaSessionId":"term-b","kind":"terminal","agent":"codex","state":"blocked",
       "worktreeId":"e8::/home/u/other","paneKey":"tab2:leaf2","updatedAt":5000000}
    ],"truncated":false}}"#;
    const TERMINALS: &str = r#"{"ok":true,"result":{"terminals":[
      {"handle":"term_1","tabId":"tab1","leafId":"leaf1"},
      {"handle":"term_2","tabId":"tab2","leafId":"leaf2"}]}}"#;

    /// Against the running Orca: `cargo test -p agentallyd live_orca -- --ignored --nocapture`.
    #[test]
    fn unopened_tabs_are_found_by_their_recorded_pane() {
        let t = parse_terminals(
            br#"{"ok":true,"result":{"terminals":[
                {"handle":"term_a","tabId":"t1","leafId":"l1"},
                {"handle":"term_b","orphaned":true,"recordedPaneKey":"t2:l2","tabId":"pty:w::/p@@1","leafId":"pty:w::/p@@1"}
            ]}}"#,
        )
        .unwrap();
        assert_eq!(t.get("t1:l1").map(String::as_str), Some("term_a"));
        assert_eq!(t.get("t2:l2").map(String::as_str), Some("term_b"));
    }

    #[test]
    #[ignore]
    fn live_orca() {
        let cli = std::env::var("ORCA_CLI")
            .expect("set ORCA_CLI to the Orca app's CLI (not the screen reader)");
        let agents = parse_agents(&run(&cli, &["agent", "list", "--json"]).unwrap()).unwrap();
        let terms = parse_terminals(&run(&cli, &["terminal", "list", "--json"]).unwrap()).unwrap();
        let mut r = Registry::default();
        let mut seen = Seen::new();
        let log = sync(
            &mut r,
            &mut seen,
            &agents,
            &terms,
            Some(&cli),
            Duration::from_secs(600),
            now_ms(),
            Instant::now(),
        );
        println!("{} agents, {} terminals", agents.len(), terms.len());
        for l in log {
            println!("{l}");
        }
        for s in r.list(Instant::now()) {
            println!("{:?}", s);
        }
        println!("next: {:?}", r.next_target(Instant::now()));
    }

    #[test]
    fn parses_agents_and_terminals() {
        let a = parse_agents(AGENTS.as_bytes()).unwrap();
        assert_eq!(a.len(), 3);
        assert_eq!(a[0].pane, None, "chats have no terminal");
        assert_eq!(a[1].cwd.as_deref(), Some("/home/u/proj"));
        assert_eq!(a[2].pane.as_deref(), Some("tab2:leaf2"));
        let t = parse_terminals(TERMINALS.as_bytes()).unwrap();
        assert_eq!(t["tab1:leaf1"], "term_1");
        assert!(
            parse_agents(br#"{"ok":false,"error":{"message":"Orca is not running"}}"#)
                .unwrap_err()
                .contains("not running")
        );
    }

    #[test]
    fn sync_imports_skips_hooked_and_ends_gone() {
        let agents = parse_agents(AGENTS.as_bytes()).unwrap();
        let terms = parse_terminals(TERMINALS.as_bytes()).unwrap();
        let decay = Duration::from_secs(600);
        let t0 = Instant::now();
        let now_ms = 5_000_000 + 1_000;
        let mut r = Registry::default();
        let mut seen = Seen::new();

        // A hook session already reports on term_1.
        r.update("claude", "hooked", AgentState::Working, None, t0);
        r.set_orca(
            "claude",
            "hooked",
            OrcaTerminal {
                handle: "term_1".into(),
                cli: None,
            },
        );
        let log = sync(
            &mut r,
            &mut seen,
            &agents,
            &terms,
            Some("orca"),
            decay,
            now_ms,
            t0,
        );
        assert_eq!(log.len(), 1, "{log:?}");
        assert_eq!(
            r.ids(SOURCE),
            vec!["term-b".to_owned()],
            "old done chat and hooked terminal skipped"
        );
        // An old finished terminal comes in idle: reachable, not lit.
        let mut old = agents.clone();
        old.push(Agent {
            id: "term-old".into(),
            state: "done".into(),
            updated_ms: 1000,
            pane: Some("tab9:leaf9".into()),
            cwd: None,
            agent: Some("codex".into()),
        });
        let mut terms9 = terms.clone();
        terms9.insert("tab9:leaf9".into(), "term_9".into());
        let mut r9 = Registry::default();
        sync(
            &mut r9,
            &mut Seen::new(),
            &old,
            &terms9,
            None,
            decay,
            now_ms,
            t0,
        );
        let idle = r9
            .list(t0)
            .into_iter()
            .find(|s| s.id == "term-old")
            .unwrap();
        assert_eq!(
            (idle.state, idle.orca.as_deref()),
            (AgentState::Idle, Some("term_9"))
        );
        r9.expire(t0 + Duration::from_secs(60));
        assert!(
            r9.ids(SOURCE).contains(&"term-old".to_owned()),
            "not forgotten at once"
        );
        assert_eq!(r.aggregate(), AgentState::Waiting);
        assert_eq!(r.orca_target(t0).unwrap().handle, "term_2");

        // Acknowledged done stays acknowledged while Orca repeats it.
        let mut done = agents.clone();
        done[2].state = "done".into();
        done[2].updated_ms = now_ms;
        sync(&mut r, &mut seen, &done, &terms, None, decay, now_ms, t0);
        assert_eq!(r.aggregate(), AgentState::Working, "hooked session working");
        r.end("claude", "hooked");
        assert_eq!(r.aggregate(), AgentState::Done);
        r.acknowledge();
        // term_1 is no longer hooked, so its agent is imported now.
        let log = sync(
            &mut r,
            &mut seen,
            &done,
            &terms,
            None,
            decay,
            now_ms + 5000,
            t0,
        );
        assert_eq!(log.len(), 1, "{log:?}");
        assert_eq!(
            r.list(t0).iter().find(|s| s.id == "term-b").unwrap().state,
            AgentState::Idle
        );

        // Gone from Orca: ended.
        let log = sync(
            &mut r,
            &mut seen,
            &done[..1],
            &terms,
            None,
            decay,
            now_ms,
            t0,
        );
        assert_eq!(log.len(), 2, "{log:?}");
        assert!(r.ids(SOURCE).is_empty());
    }

    /// Orca sees a terminal agent start a turn and its hooks stay silent:
    /// they are not reporting. One hook of that kind clears it.
    #[test]
    fn hooks_that_stay_silent_while_orca_sees_a_turn() {
        let terms: HashMap<String, String> =
            [("tab1:leaf1".to_owned(), "term_1".to_owned())].into();
        let agent = |state: &str, at: u64| Agent {
            id: "a1".into(),
            state: state.into(),
            updated_ms: at,
            pane: Some("tab1:leaf1".into()),
            cwd: Some("/home/u/web-shop".into()),
            agent: Some("codex".into()),
        };
        let decay = Duration::from_secs(600);
        let hooked = |a: &str| a == "codex";
        let t0 = Instant::now();
        let mut r = Registry::default();
        let mut seen = Seen::new();

        // First seen working (a turn from before we watched): no evidence.
        sync(
            &mut r,
            &mut seen,
            &[agent("working", 1)],
            &terms,
            None,
            decay,
            2,
            t0,
        );
        let late = t0 + crate::sessions::HOOKS_GRACE * 2;
        assert!(!r.find_silent_hooks(late, &hooked));
        let info = &r.list(t0)[0];
        assert_eq!(info.reason.as_deref(), Some("working, says Orca"));
        assert_eq!(info.event.as_deref(), Some("orca:working"));

        // Done, then a new turn while we watch.
        sync(
            &mut r,
            &mut seen,
            &[agent("done", 3)],
            &terms,
            None,
            decay,
            4,
            t0,
        );
        let t1 = t0 + Duration::from_secs(10);
        sync(
            &mut r,
            &mut seen,
            &[agent("working", 5)],
            &terms,
            None,
            decay,
            6,
            t1,
        );
        let soon = t1 + crate::sessions::HOOKS_GRACE / 2;
        assert!(!r.find_silent_hooks(soon, &hooked), "hooks get time");
        let later = t1 + crate::sessions::HOOKS_GRACE;
        assert!(
            !r.find_silent_hooks(later, &|_| false),
            "an agent with no hooks"
        );
        assert!(r.find_silent_hooks(later, &hooked));
        assert!(!r.find_silent_hooks(later, &hooked), "reported once");
        assert_eq!(
            r.silent_hooks(),
            vec![crate::sessions::SilentHooks {
                agent: "codex".into(),
                place: "web-shop".into()
            }]
        );

        // A Codex hook from anywhere: they work; this agent needs a new turn
        // to count again.
        assert!(r.heard_hook("codex"));
        assert!(r.silent_hooks().is_empty());
        assert!(!r.find_silent_hooks(later, &hooked));
    }
}
