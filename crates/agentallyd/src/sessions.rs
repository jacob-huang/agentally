//! Agent session registry: one record per (source, id), reduced to the most
//! urgent state for the lights. Pure logic; the caller supplies the clock.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use agentally_api::{AgentState, OrcaTerminal, SessionInfo};

#[derive(Debug, Clone)]
pub struct Timeouts {
    /// `working` with no update for this long is treated as `idle` (agent
    /// crashed or was killed without a Stop hook).
    pub working_stale: Duration,
    /// `done` decays to `idle` after this long even if never acknowledged.
    pub done_decay: Duration,
    /// Sessions with no update for this long are forgotten.
    pub forget: Duration,
    /// An agent picked with `next_target` stays the Orca target this long.
    pub select: Duration,
}

/// An agent picked by `next_target`.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub terminal: OrcaTerminal,
    pub label: String,
    pub state: AgentState,
    /// Position in the list, from 1, and its length.
    pub index: usize,
    pub of: usize,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            working_stale: Duration::from_secs(30 * 60),
            done_decay: Duration::from_secs(10 * 60),
            forget: Duration::from_secs(12 * 60 * 60),
            select: Duration::from_secs(5 * 60),
        }
    }
}

/// Source of agentally's own sessions (voice input): they get no number.
pub const OWN_SOURCE: &str = "agentally";

/// Orca saw an agent start a turn and its hooks have not reported for this
/// long: they would have at the prompt.
pub const HOOKS_GRACE: Duration = Duration::from_secs(90);

/// A hook state this soon after its session ended is a late arrival (each
/// hook is its own process, and two can overtake each other), not a new
/// session.
pub const ENDED_GRACE: Duration = Duration::from_secs(5);

/// Why a hook event put a session in `state`, in words for the menus.
/// Agents name their events differently; unknown ones get the state's words.
pub fn reason(state: AgentState, event: &str, detail: Option<&str>, tool: Option<&str>) -> String {
    let e = event.to_ascii_lowercase();
    let d = detail.unwrap_or("");
    let tool = tool.map(str::trim).filter(|t| !t.is_empty());
    let s = match state {
        AgentState::Waiting => {
            if e.contains("permission") || d == "permission_prompt" {
                return tool.map_or("asks for permission".into(), |t| format!("asks to run {t}"));
            }
            if e == "elicitation" || d == "elicitation_dialog" || e == "ui_prompt_start" {
                "asks you a question"
            } else {
                "waiting for you"
            }
        }
        AgentState::Working => {
            if matches!(
                e.as_str(),
                "pretooluse" | "beforetool" | "tool_execution_start"
            ) {
                return tool.map_or("running a tool".into(), |t| format!("running {t}"));
            }
            match e.as_str() {
                "userpromptsubmit" | "beforeagent" | "agent_start" | "turn_start" => {
                    "working on your prompt"
                }
                "elicitationresult" | "ui_prompt_end" | "answer" => "working on your answer",
                _ if e.contains("compact") || e.contains("compress") => "compacting its context",
                _ => "working",
            }
        }
        AgentState::Done => "finished its turn",
        AgentState::Error => {
            if e == "stopfailure" {
                "its turn failed"
            } else {
                "hit an error"
            }
        }
        AgentState::Idle => {
            if e == "sessionstart" || e == "session_start" {
                "started"
            } else if e == "interrupt" || d == "aborted" {
                "stopped by you"
            } else {
                "idle"
            }
        }
        AgentState::Listening => "listening",
    };
    s.to_owned()
}

/// The reason of a session seen only through Orca, which says no more than
/// the state.
pub fn orca_reason(state: AgentState) -> String {
    let s = match state {
        AgentState::Waiting => "waiting for you",
        AgentState::Working => "working",
        AgentState::Done => "finished its turn",
        AgentState::Error => "hit an error",
        AgentState::Idle => "idle",
        AgentState::Listening => "listening",
    };
    format!("{s}, says Orca")
}

/// An agent whose hooks did not report while Orca saw it work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SilentHooks {
    /// The agent kind: claude, codex…
    pub agent: String,
    /// Where Orca saw it: the last part of its folder.
    pub place: String,
}

#[derive(Debug, Clone)]
struct Session {
    /// See [`SessionInfo::n`].
    n: u32,
    /// See [`SessionInfo::agent`]; the source unless told otherwise.
    agent: Option<String>,
    state: AgentState,
    cwd: Option<String>,
    orca: Option<OrcaTerminal>,
    /// The reporting process and those above it (window lookup).
    process: Option<crate::procinfo::Process>,
    /// Last state report: ranks sessions and times decay.
    updated: Instant,
    /// Last sign of life (a report, or the agent still listed by Orca):
    /// times `forget` only.
    alive: Instant,
    /// What set the state ([`SessionInfo::event`]) and why, in words.
    event: Option<String>,
    reason: Option<String>,
    /// For a session seen only through Orca: when Orca saw it start working
    /// (a change, not its first sight); its hooks should have reported then.
    working_seen: Option<Instant>,
}

#[derive(Debug, Default)]
pub struct Registry {
    sessions: HashMap<(String, String), Session>,
    timeouts: Timeouts,
    /// Terminal handle picked with `next_target`, and when.
    selected: Option<(String, Instant)>,
    /// The most urgent terminal at that pick; a different one on top at the
    /// next tap has turned up since.
    top_at_pick: Option<String>,
    /// Terminals already shown in this round of taps; the list reorders as
    /// agents work, so stepping by position could skip one forever.
    visited: Vec<String>,
    /// Agent kinds whose hooks stayed silent while Orca saw them work, and
    /// where; until one of their hooks reports.
    silent: BTreeMap<String, String>,
    /// Sessions ended in the last `ENDED_GRACE`, and when.
    ended: HashMap<(String, String), Instant>,
}

impl Registry {
    pub fn new(timeouts: Timeouts) -> Registry {
        Registry {
            sessions: HashMap::new(),
            timeouts,
            selected: None,
            top_at_pick: None,
            visited: Vec::new(),
            silent: BTreeMap::new(),
            ended: HashMap::new(),
        }
    }

    /// Returns the previous state (`None` for a new session).
    pub fn set_timeouts(&mut self, t: Timeouts) {
        self.timeouts = t;
    }

    pub fn update(
        &mut self,
        source: &str,
        id: &str,
        state: AgentState,
        cwd: Option<String>,
        now: Instant,
    ) -> Option<AgentState> {
        let prev = self
            .sessions
            .get(&(source.to_owned(), id.to_owned()))
            .map(|s| s.state);
        let n = if prev.is_none() && source != OWN_SOURCE {
            self.free_number()
        } else {
            0
        };
        let entry = self
            .sessions
            .entry((source.to_owned(), id.to_owned()))
            .or_insert(Session {
                n,
                agent: None,
                state,
                cwd: None,
                orca: None,
                process: None,
                updated: now,
                alive: now,
                event: None,
                reason: None,
                working_seen: None,
            });
        entry.state = state;
        entry.updated = now;
        entry.alive = entry.alive.max(now);
        // Until the caller says why ([`Registry::explain`]).
        entry.event = None;
        entry.reason = None;
        if cwd.is_some() {
            entry.cwd = cwd;
        }
        prev
    }

    /// The lowest number no current session has.
    fn free_number(&self) -> u32 {
        let used: HashSet<u32> = self.sessions.values().map(|s| s.n).collect();
        (1..).find(|n| !used.contains(n)).unwrap_or(1)
    }

    /// Record what set a session's state and why, in words.
    pub fn explain(&mut self, source: &str, id: &str, event: String, reason: String) {
        if let Some(s) = self.sessions.get_mut(&(source.to_owned(), id.to_owned())) {
            s.event = Some(event);
            s.reason = Some(reason);
        }
    }

    /// Orca saw a session start working (`Some`), or stop (`None`).
    pub fn set_working_seen(&mut self, source: &str, id: &str, at: Option<Instant>) {
        if let Some(s) = self.sessions.get_mut(&(source.to_owned(), id.to_owned())) {
            s.working_seen = at;
        }
    }

    /// A hook of this agent kind reported: its hooks work. Sessions Orca saw
    /// working before then need a new turn to count against them again.
    pub fn heard_hook(&mut self, agent: &str) -> bool {
        for ((source, _), s) in self.sessions.iter_mut() {
            if source == crate::orca::SOURCE && s.agent.as_deref() == Some(agent) {
                s.working_seen = None;
            }
        }
        self.silent.remove(agent).is_some()
    }

    /// Note agents whose hooks stayed silent for [`HOOKS_GRACE`] after Orca
    /// saw them start working in a terminal; `hooked` says which kinds have
    /// hooks. Returns true if the list changed.
    pub fn find_silent_hooks(&mut self, now: Instant, hooked: &dyn Fn(&str) -> bool) -> bool {
        let mut changed = false;
        for ((source, id), s) in &self.sessions {
            let Some(agent) = s.agent.as_deref() else {
                continue;
            };
            let late = s
                .working_seen
                .is_some_and(|t| now.duration_since(t) >= HOOKS_GRACE);
            if source != crate::orca::SOURCE || s.orca.is_none() || !late || !hooked(agent) {
                continue;
            }
            let place = s
                .cwd
                .as_deref()
                .and_then(|c| c.trim_end_matches('/').rsplit('/').next())
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| id.chars().take(8).collect());
            if self.silent.get(agent) != Some(&place) {
                self.silent.insert(agent.to_owned(), place);
                changed = true;
            }
        }
        changed
    }

    /// Agents whose hooks did not report while Orca saw them work.
    pub fn silent_hooks(&self) -> Vec<SilentHooks> {
        self.silent
            .iter()
            .map(|(agent, place)| SilentHooks {
                agent: agent.clone(),
                place: place.clone(),
            })
            .collect()
    }

    /// Whether the reporting process of a session is still to be recorded.
    pub fn needs_process(&self, source: &str, id: &str) -> bool {
        self.sessions
            .get(&(source.to_owned(), id.to_owned()))
            .is_some_and(|s| s.process.is_none())
    }

    /// The session's state, if it is known.
    pub fn state(&self, source: &str, id: &str) -> Option<AgentState> {
        self.sessions
            .get(&(source.to_owned(), id.to_owned()))
            .map(|s| s.state)
    }

    pub fn set_process(&mut self, source: &str, id: &str, p: crate::procinfo::Process) {
        if let Some(s) = self.sessions.get_mut(&(source.to_owned(), id.to_owned())) {
            s.process = Some(p);
        }
    }

    /// Remember what kind of agent a session is, when the source does not
    /// say (Orca's listing covers several kinds).
    pub fn set_agent(&mut self, source: &str, id: &str, agent: &str) {
        if let Some(s) = self.sessions.get_mut(&(source.to_owned(), id.to_owned())) {
            s.agent = Some(agent.to_owned());
        }
    }

    /// Remember the Orca terminal a session runs in. When another session is
    /// already known in that terminal (Orca's view of the same agent, before
    /// its hooks reported), this one takes over the lower number, so the
    /// agent keeps the number it was first shown with.
    pub fn set_orca(&mut self, source: &str, id: &str, orca: OrcaTerminal) {
        let key = (source.to_owned(), id.to_owned());
        let other = self
            .sessions
            .iter()
            .filter(|(k, s)| {
                // Only from Orca's view to the agent's own hooks, never back.
                source != crate::orca::SOURCE
                    && k.0 == crate::orca::SOURCE
                    && s.n > 0
                    && s.orca.as_ref().is_some_and(|o| o.handle == orca.handle)
            })
            .map(|(k, s)| (k.clone(), s.n))
            .min_by_key(|(_, n)| *n);
        let Some(mine) = self.sessions.get(&key).map(|s| s.n) else {
            return;
        };
        if let Some((k, theirs)) = other.filter(|(_, theirs)| mine > 0 && *theirs < mine) {
            if let Some(s) = self.sessions.get_mut(&k) {
                s.n = mine;
            }
            if let Some(s) = self.sessions.get_mut(&key) {
                s.n = theirs;
            }
        }
        if let Some(s) = self.sessions.get_mut(&key) {
            s.orca = Some(orca);
        }
    }

    /// Keep a session from being forgotten, without changing its state or
    /// its rank.
    pub fn touch(&mut self, source: &str, id: &str, now: Instant) {
        if let Some(s) = self.sessions.get_mut(&(source.to_owned(), id.to_owned())) {
            s.alive = now;
        }
    }

    /// Ids of the sessions from one source.
    pub fn ids(&self, source: &str) -> Vec<String> {
        self.sessions
            .keys()
            .filter(|(s, _)| s == source)
            .map(|(_, id)| id.clone())
            .collect()
    }

    /// Orca terminals that a session from another source already reports
    /// on (hooks win over polling Orca).
    pub fn handles_except(&self, source: &str) -> HashSet<String> {
        self.sessions
            .iter()
            .filter(|((s, _), _)| s != source)
            .filter_map(|(_, v)| v.orca.as_ref().map(|o| o.handle.clone()))
            .collect()
    }

    /// An Orca CLI path some hook reported.
    pub fn orca_cli(&self) -> Option<String> {
        self.sessions
            .values()
            .find_map(|s| s.orca.as_ref()?.cli.clone())
    }

    /// Where Orca voice delivery goes: the agent picked with `next_target`
    /// within `select`, else among sessions in an Orca terminal one that
    /// waits for the user (waiting, error), else the most recently updated.
    pub fn orca_target(&self, now: Instant) -> Option<OrcaTerminal> {
        if let Some((h, at)) = &self.selected {
            if now.duration_since(*at) < self.timeouts.select {
                if let Some(t) = self
                    .sessions
                    .values()
                    .find_map(|s| s.orca.as_ref().filter(|o| &o.handle == h))
                {
                    return Some(t.clone());
                }
            }
        }
        self.sessions
            .values()
            .filter(|s| s.orca.is_some())
            .min_by_key(|s| {
                let needs_user = matches!(s.state, AgentState::Waiting | AgentState::Error);
                (!needs_user, std::cmp::Reverse(s.updated))
            })
            .and_then(|s| s.orca.clone())
    }

    /// Agents in Orca terminals, most urgent first (then most recent), one
    /// per terminal.
    fn targets(&self) -> Vec<(&Session, String)> {
        let mut v: Vec<(&(String, String), &Session, String)> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.orca.is_some())
            .map(|(key, s)| {
                let (source, id) = key;
                let label = s
                    .cwd
                    .as_deref()
                    .and_then(|c| c.trim_end_matches('/').rsplit('/').next())
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        format!("{source}/{}", id.chars().take(8).collect::<String>())
                    });
                (key, s, label)
            })
            .collect();
        // Ties go to hook sessions (not polled from Orca), then by id, so the
        // order is stable.
        v.sort_by_key(|(k, s, _)| {
            (
                s.state,
                std::cmp::Reverse(s.updated),
                k.0 == "orca",
                k.1.clone(),
            )
        });
        let mut seen = HashSet::new();
        v.retain(|(_, s, _)| seen.insert(s.orca.as_ref().unwrap().handle.clone()));
        v.into_iter().map(|(_, s, l)| (s, l)).collect()
    }

    /// `orca_next`: the most urgent agent; while the last pick is current
    /// (`select`), the one after it, unless a more urgent agent has turned
    /// up since. The pick becomes the Orca dictation target.
    pub fn next_target(&mut self, now: Instant) -> Option<Target> {
        let list = self.targets();
        let current = match &self.selected {
            Some((h, at)) if now.duration_since(*at) < self.timeouts.select => list
                .iter()
                .position(|(s, _)| &s.orca.as_ref().unwrap().handle == h),
            _ => None,
        };
        let handle = |i: usize| list[i].0.orca.as_ref().unwrap().handle.clone();
        let new_top = list.first().map(|_| handle(0)) != self.top_at_pick;
        let mut new_round = false;
        let i = match current {
            // Something new needs you more than the agent you are on.
            Some(p) if p > 0 && new_top && list[0].0.state < list[p].0.state => {
                new_round = true;
                0
            }
            // The most urgent agent not yet shown this round; once all have
            // been, start a new round (skipping the one in front).
            Some(p) => match (0..list.len()).find(|&i| !self.visited.contains(&handle(i))) {
                Some(i) => i,
                None => {
                    new_round = true;
                    usize::from(p == 0 && list.len() > 1)
                }
            },
            None => {
                new_round = true;
                0
            }
        };
        let (s, label) = list.get(i)?;
        let t = Target {
            terminal: s.orca.clone().unwrap(),
            label: label.clone(),
            state: s.state,
            index: i + 1,
            of: list.len(),
        };
        let top = handle(0);
        if new_round {
            self.visited.clear();
        }
        self.top_at_pick = Some(top);
        self.visited.push(t.terminal.handle.clone());
        self.selected = Some((t.terminal.handle.clone(), now));
        Some(t)
    }

    pub fn end(&mut self, source: &str, id: &str) -> bool {
        self.end_at(source, id, Instant::now())
    }

    pub fn end_at(&mut self, source: &str, id: &str, now: Instant) -> bool {
        let key = (source.to_owned(), id.to_owned());
        self.ended
            .retain(|_, at| now.duration_since(*at) < ENDED_GRACE);
        self.ended.insert(key.clone(), now);
        self.sessions.remove(&key).is_some()
    }

    /// The session ended moments ago: a hook state for it now arrived late.
    pub fn ended_lately(&self, source: &str, id: &str, now: Instant) -> bool {
        self.ended
            .get(&(source.to_owned(), id.to_owned()))
            .is_some_and(|at| now.duration_since(*at) < ENDED_GRACE)
    }

    /// Apply timeouts. Returns true if anything changed.
    pub fn expire(&mut self, now: Instant) -> bool {
        let t = self.timeouts.clone();
        let before = self.sessions.len();
        self.sessions
            .retain(|_, s| now.duration_since(s.alive) < t.forget);
        let mut changed = self.sessions.len() != before;
        for s in self.sessions.values_mut() {
            let decay = match s.state {
                // Working counts as alive while reports (or Orca's listing)
                // keep coming; a finished turn fades from when it finished.
                AgentState::Working => now.duration_since(s.alive) >= t.working_stale,
                AgentState::Done => now.duration_since(s.updated) >= t.done_decay,
                _ => false,
            };
            if decay {
                if s.state == AgentState::Working {
                    // A Stop that never came: killed, crashed, or a hook lost.
                    s.event = Some("timeout".into());
                    s.reason = Some("went quiet while working".into());
                }
                s.state = AgentState::Idle;
                changed = true;
            }
        }
        changed
    }

    /// The user touched the device: finished turns count as seen.
    pub fn acknowledge(&mut self) -> bool {
        let mut changed = false;
        for s in self.sessions.values_mut() {
            if s.state == AgentState::Done {
                s.state = AgentState::Idle;
                changed = true;
            }
        }
        changed
    }

    /// Most urgent state across sessions; `Idle` when there are none.
    pub fn aggregate(&self) -> AgentState {
        self.sessions
            .values()
            .map(|s| s.state)
            .min()
            .unwrap_or(AgentState::Idle)
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// Changes whenever what [`Registry::list`] shows changes, apart from
    /// the times: for a `sessions` event.
    pub fn signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut v: Vec<_> = self
            .sessions
            .iter()
            .map(|(k, s)| {
                (
                    k,
                    s.n,
                    &s.agent,
                    s.state.name(),
                    &s.cwd,
                    s.orca.as_ref().map(|o| &o.handle),
                    // Why it waits or stopped; not every tool call of a
                    // working agent (the menus refresh their times anyway).
                    (s.state != AgentState::Working).then_some(&s.reason),
                )
            })
            .collect();
        v.sort();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        v.hash(&mut h);
        h.finish()
    }

    pub fn list(&self, now: Instant) -> Vec<SessionInfo> {
        let mut v: Vec<SessionInfo> = self
            .sessions
            .iter()
            .map(|((source, id), s)| SessionInfo {
                n: s.n,
                mark: agentally_api::session_mark(s.n)
                    .map(String::from)
                    .unwrap_or_default(),
                agent: s.agent.clone().unwrap_or_else(|| source.clone()),
                source: source.clone(),
                id: id.clone(),
                state: s.state,
                cwd: s.cwd.clone(),
                orca: s.orca.as_ref().map(|o| o.handle.clone()),
                pids: s
                    .process
                    .as_ref()
                    .map(|p| p.pids.clone())
                    .unwrap_or_default(),
                tty: s.process.as_ref().and_then(|p| p.tty.clone()),
                updated_ms_ago: now.duration_since(s.updated).as_millis() as u64,
                reason: s.reason.clone(),
                event: s.event.clone(),
            })
            .collect();
        v.sort_by(|a, b| {
            a.state
                .cmp(&b.state)
                .then(a.updated_ms_ago.cmp(&b.updated_ms_ago))
        });
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AgentState::*;

    #[test]
    fn reasons_in_words() {
        assert_eq!(
            reason(Waiting, "PermissionRequest", None, Some("Bash")),
            "asks to run Bash"
        );
        assert_eq!(
            reason(Waiting, "Notification", Some("permission_prompt"), None),
            "asks for permission"
        );
        assert_eq!(
            reason(Waiting, "Notification", Some("elicitation_dialog"), None),
            "asks you a question"
        );
        assert_eq!(reason(Waiting, "ask", None, None), "waiting for you");
        assert_eq!(
            reason(Working, "PreToolUse", None, Some("Read")),
            "running Read"
        );
        assert_eq!(reason(Working, "BeforeTool", None, None), "running a tool");
        assert_eq!(
            reason(Working, "UserPromptSubmit", None, None),
            "working on your prompt"
        );
        assert_eq!(
            reason(Working, "PreCompress", None, None),
            "compacting its context"
        );
        assert_eq!(
            reason(Working, "PostToolUse", None, Some("Bash")),
            "working"
        );
        assert_eq!(reason(Done, "Stop", None, None), "finished its turn");
        assert_eq!(reason(Error, "StopFailure", None, None), "its turn failed");
        assert_eq!(
            reason(Idle, "agent_settled", Some("aborted"), None),
            "stopped by you"
        );
        assert_eq!(reason(Idle, "SessionStart", None, None), "started");
    }

    #[test]
    fn a_state_just_after_the_end_is_late_not_new() {
        let t0 = Instant::now();
        let mut r = Registry::default();
        r.update("pi", "s", Working, None, t0);
        assert!(r.end_at("pi", "s", t0));
        assert!(r.ended_lately("pi", "s", t0 + Duration::from_secs(1)));
        assert!(!r.ended_lately("pi", "other", t0 + Duration::from_secs(1)));
        assert!(!r.ended_lately("pi", "s", t0 + ENDED_GRACE));
        // Ending an unknown session still guards against a late state.
        assert!(!r.end_at("pi", "t", t0));
        assert!(r.ended_lately("pi", "t", t0));
    }

    #[test]
    fn a_working_agent_that_goes_quiet_says_so() {
        let t0 = Instant::now();
        let mut r = Registry::default();
        r.update("claude", "a", Working, None, t0);
        r.explain("claude", "a", "PreToolUse".into(), "running Bash".into());
        assert_eq!(r.list(t0)[0].reason.as_deref(), Some("running Bash"));
        let sig = r.signature();
        r.explain("claude", "a", "PreToolUse".into(), "running Read".into());
        assert_eq!(
            r.signature(),
            sig,
            "tool calls of a working agent: no event"
        );
        r.expire(t0 + Timeouts::default().working_stale);
        let s = &r.list(t0)[0];
        assert_eq!(
            (s.state, s.reason.as_deref(), s.event.as_deref()),
            (Idle, Some("went quiet while working"), Some("timeout"))
        );
        assert_ne!(r.signature(), sig);
        // A new report replaces the reason.
        r.update("claude", "a", Waiting, None, t0);
        assert_eq!(r.list(t0)[0].reason, None);
    }

    fn numbers(r: &Registry, t: Instant) -> Vec<(String, u32, String)> {
        let mut v: Vec<_> = r
            .list(t)
            .into_iter()
            .map(|s| (s.id, s.n, s.agent))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn signature_follows_what_the_list_shows() {
        let t = Instant::now();
        let mut r = Registry::default();
        let empty = r.signature();
        r.update("claude", "a", Working, Some("/p".into()), t);
        let one = r.signature();
        assert_ne!(empty, one);
        // A repeated report changes only the time.
        r.update(
            "claude",
            "a",
            Working,
            Some("/p".into()),
            t + Duration::from_secs(1),
        );
        assert_eq!(r.signature(), one);
        r.update(
            "claude",
            "a",
            Done,
            Some("/p".into()),
            t + Duration::from_secs(2),
        );
        assert_ne!(r.signature(), one);
    }

    #[test]
    fn sessions_get_the_lowest_free_number_and_keep_it() {
        let t = Instant::now();
        let mut r = Registry::default();
        r.update("claude", "a", Working, None, t);
        r.update("codex", "b", Working, None, t);
        r.update("agentally", "voice-1", Listening, None, t);
        r.update("claude", "a", Done, None, t); // an update keeps the number
        assert_eq!(
            numbers(&r, t),
            vec![
                ("a".into(), 1, "claude".into()),
                ("b".into(), 2, "codex".into()),
                ("voice-1".into(), 0, "agentally".into()),
            ]
        );
        r.end("claude", "a");
        r.update("pi", "c", Working, None, t);
        r.update("pi", "d", Working, None, t);
        assert_eq!(r.list(t).iter().find(|s| s.id == "c").unwrap().n, 1);
        assert_eq!(r.list(t).iter().find(|s| s.id == "d").unwrap().n, 3);
    }

    #[test]
    fn hooks_take_over_the_number_orca_showed_first() {
        let t = Instant::now();
        let term = || OrcaTerminal {
            handle: "term_1".into(),
            cli: None,
        };
        let mut r = Registry::default();
        r.update("pi", "other", Working, None, t);
        r.update(crate::orca::SOURCE, "o1", Working, None, t);
        r.set_orca(crate::orca::SOURCE, "o1", term());
        r.set_agent(crate::orca::SOURCE, "o1", "codex");
        assert_eq!(numbers(&r, t)[0], ("o1".into(), 2, "codex".into()));
        // The agent's own hook reports from the same terminal.
        r.update("codex", "h1", Working, None, t);
        r.set_orca("codex", "h1", term());
        // Orca's next poll must not take it back.
        r.set_orca(crate::orca::SOURCE, "o1", term());
        r.end(crate::orca::SOURCE, "o1");
        assert_eq!(
            numbers(&r, t),
            vec![
                ("h1".into(), 2, "codex".into()),
                ("other".into(), 1, "pi".into()),
            ]
        );
    }

    #[test]
    fn orca_target_prefers_waiting_then_recent() {
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        let term = |h: &str| OrcaTerminal {
            handle: h.into(),
            cli: None,
        };
        let mut r = Registry::default();
        assert_eq!(r.orca_target(s(9)), None);
        r.update("claude", "a", Done, None, s(1));
        r.set_orca("claude", "a", term("ta"));
        r.update("claude", "b", Working, None, s(2));
        r.set_orca("claude", "b", term("tb"));
        r.update("claude", "c", Waiting, None, s(3));
        // Most recent without an Orca terminal is never chosen.
        assert_eq!(r.orca_target(s(9)).unwrap().handle, "tb");
        r.set_orca("claude", "c", term("tc"));
        r.update("claude", "b", Working, None, s(4));
        assert_eq!(r.orca_target(s(9)).unwrap().handle, "tc");
        r.update("claude", "c", Working, None, s(3));
        assert_eq!(r.orca_target(s(9)).unwrap().handle, "tb");
    }

    #[test]
    fn next_target_cycles_most_urgent_first_and_sets_dictation() {
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        let term = |h: &str| OrcaTerminal {
            handle: h.into(),
            cli: None,
        };
        let mut r = Registry::default();
        assert_eq!(r.next_target(s(0)), None);
        r.update("claude", "a", Done, Some("/p/alpha".into()), s(1));
        r.set_orca("claude", "a", term("ta"));
        r.update("orca", "b", Waiting, Some("/p/beta/".into()), s(2));
        r.set_orca("orca", "b", term("tb"));
        r.update("claude", "c", Working, None, s(3));
        r.set_orca("claude", "c", term("tc"));
        // Same terminal reported twice counts once.
        r.update("orca", "dup", Done, None, s(1));
        r.set_orca("orca", "dup", term("ta"));
        r.update("claude", "x", Waiting, None, s(4)); // no terminal: never picked

        let pick = |r: &mut Registry, n| {
            r.next_target(s(n))
                .map(|t| (t.terminal.handle, t.label, t.index, t.of))
        };
        assert_eq!(pick(&mut r, 100), Some(("tb".into(), "beta".into(), 1, 3)));
        // Taps far apart (reading the popup in between) still step on.
        assert_eq!(
            pick(&mut r, 130),
            Some(("tc".into(), "claude/c".into(), 2, 3))
        );
        assert_eq!(pick(&mut r, 190), Some(("ta".into(), "alpha".into(), 3, 3)));
        // Dictation follows the pick even though b is waiting.
        assert_eq!(r.orca_target(s(191)).unwrap().handle, "ta");
        assert_eq!(pick(&mut r, 200), Some(("tb".into(), "beta".into(), 1, 3)));
        assert_eq!(pick(&mut r, 210).unwrap().0, "tc");
        // A more urgent agent turns up: the next tap goes there first.
        r.update("claude", "a", Waiting, Some("/p/alpha".into()), s(215));
        assert_eq!(pick(&mut r, 220).unwrap().0, "ta");
        // Reordering between taps (an agent runs a tool) does not skip anyone.
        r.update("claude", "c", Working, None, s(221)); // c is now the newest working agent
        assert_eq!(pick(&mut r, 222).unwrap().0, "tb");
        r.update("orca", "b", Waiting, Some("/p/beta/".into()), s(223)); // b moves up again
        assert_eq!(pick(&mut r, 224).unwrap().0, "tc");
        // After `select` without a tap, start over at the most urgent.
        r.set_timeouts(Timeouts {
            select: Duration::from_secs(60),
            ..Timeouts::default()
        });
        assert_eq!(pick(&mut r, 300).unwrap().0, "tb"); // b waiting, newest
        r.update("orca", "b", Done, Some("/p/beta/".into()), s(301));
        // The pick stays the dictation target while current, even once done...
        assert_eq!(r.orca_target(s(359)).unwrap().handle, "tb");
        // ...and after `select` the usual rule (waiting first) applies again.
        assert_eq!(r.orca_target(s(361)).unwrap().handle, "ta");
    }

    #[test]
    fn keep_alive_does_not_change_rank_or_fade() {
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        let term = |h: &str| OrcaTerminal {
            handle: h.into(),
            cli: None,
        };
        let mut r = Registry::default();
        r.update("claude", "hook", Done, None, s(10));
        r.set_orca("claude", "hook", term("ta"));
        r.update("orca", "polled", Done, None, s(1));
        r.set_orca("orca", "polled", term("tb"));
        // Polled every few seconds afterwards: still ranks by its report.
        r.touch("orca", "polled", s(20));
        assert_eq!(r.orca_target(s(21)).unwrap().handle, "ta");
        // Listed by Orca for 13 h: not forgotten.
        for h in 1..=13 {
            r.touch("orca", "polled", s(h * 3600));
        }
        r.expire(s(13 * 3600 + 1));
        assert!(r.ids("orca").contains(&"polled".to_owned()));
        assert!(
            r.ids("claude").is_empty(),
            "the silent hook session is forgotten"
        );
        // Done still fades from when it finished.
        assert_eq!(r.list(s(13 * 3600 + 1))[0].state, Idle);
        // Working stays working while listed.
        r.update("orca", "w", Working, None, s(0));
        r.touch("orca", "w", s(3000));
        r.expire(s(3001));
        assert_eq!(
            r.list(s(3001)).iter().find(|x| x.id == "w").unwrap().state,
            Working
        );
    }

    #[test]
    fn most_urgent_session_wins() {
        let t0 = Instant::now();
        let mut r = Registry::default();
        assert_eq!(r.aggregate(), Idle);
        r.update("claude", "a", Working, Some("/x".into()), t0);
        r.update("claude", "b", Done, None, t0);
        assert_eq!(r.aggregate(), Working);
        r.update("claude", "b", Waiting, None, t0);
        assert_eq!(r.aggregate(), Waiting);
        assert!(r.end("claude", "b"));
        assert_eq!(r.aggregate(), Working);
        assert_eq!(r.list(t0)[0].cwd.as_deref(), Some("/x"));
    }

    #[test]
    fn timeouts_and_acknowledge() {
        let t0 = Instant::now();
        let mut r = Registry::default();
        r.update("claude", "a", Working, None, t0);
        r.update("claude", "b", Done, None, t0);
        r.update("claude", "c", Waiting, None, t0);
        assert!(r.acknowledge());
        assert_eq!(r.list(t0).iter().find(|s| s.id == "b").unwrap().state, Idle);
        // Waiting never decays: the user may simply be away.
        assert!(r.expire(t0 + Duration::from_secs(31 * 60)));
        assert_eq!(r.list(t0).iter().find(|s| s.id == "a").unwrap().state, Idle);
        assert_eq!(r.aggregate(), Waiting);
        r.expire(t0 + Duration::from_secs(13 * 60 * 60));
        assert!(r.is_empty());
    }
}
