//! Agent session registry: one record per (source, id), reduced to the most
//! urgent state for the lights. Pure logic; the caller supplies the clock.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use vibekey_api::{AgentState, OrcaTerminal, SessionInfo};

#[derive(Debug, Clone)]
pub struct Timeouts {
    /// `working` with no update for this long is treated as `idle` (agent
    /// crashed or was killed without a Stop hook).
    pub working_stale: Duration,
    /// `done` decays to `idle` after this long even if never acknowledged.
    pub done_decay: Duration,
    /// Sessions with no update for this long are forgotten.
    pub forget: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            working_stale: Duration::from_secs(30 * 60),
            done_decay: Duration::from_secs(10 * 60),
            forget: Duration::from_secs(12 * 60 * 60),
        }
    }
}

#[derive(Debug, Clone)]
struct Session {
    state: AgentState,
    cwd: Option<String>,
    orca: Option<OrcaTerminal>,
    updated: Instant,
}

#[derive(Debug, Default)]
pub struct Registry {
    sessions: HashMap<(String, String), Session>,
    timeouts: Timeouts,
}

impl Registry {
    pub fn new(timeouts: Timeouts) -> Registry {
        Registry { sessions: HashMap::new(), timeouts }
    }

    /// Returns the previous state (`None` for a new session).
    pub fn set_timeouts(&mut self, t: Timeouts) {
        self.timeouts = t;
    }

    pub fn update(&mut self, source: &str, id: &str, state: AgentState, cwd: Option<String>, now: Instant) -> Option<AgentState> {
        let prev = self.sessions.get(&(source.to_owned(), id.to_owned())).map(|s| s.state);
        let entry = self
            .sessions
            .entry((source.to_owned(), id.to_owned()))
            .or_insert(Session { state, cwd: None, orca: None, updated: now });
        entry.state = state;
        entry.updated = now;
        if cwd.is_some() {
            entry.cwd = cwd;
        }
        prev
    }

    /// Remember the Orca terminal a session runs in.
    pub fn set_orca(&mut self, source: &str, id: &str, orca: OrcaTerminal) {
        if let Some(s) = self.sessions.get_mut(&(source.to_owned(), id.to_owned())) {
            s.orca = Some(orca);
        }
    }

    /// Where Orca voice delivery goes: among sessions in an Orca terminal,
    /// one that waits for the user (waiting, error) first, otherwise the most
    /// recently updated.
    pub fn orca_target(&self) -> Option<OrcaTerminal> {
        self.sessions
            .values()
            .filter(|s| s.orca.is_some())
            .min_by_key(|s| {
                let needs_user = matches!(s.state, AgentState::Waiting | AgentState::Error);
                (!needs_user, std::cmp::Reverse(s.updated))
            })
            .and_then(|s| s.orca.clone())
    }

    pub fn end(&mut self, source: &str, id: &str) -> bool {
        self.sessions.remove(&(source.to_owned(), id.to_owned())).is_some()
    }

    /// Apply timeouts. Returns true if anything changed.
    pub fn expire(&mut self, now: Instant) -> bool {
        let t = self.timeouts.clone();
        let before = self.sessions.len();
        self.sessions.retain(|_, s| now.duration_since(s.updated) < t.forget);
        let mut changed = self.sessions.len() != before;
        for s in self.sessions.values_mut() {
            let age = now.duration_since(s.updated);
            let decay = match s.state {
                AgentState::Working => age >= t.working_stale,
                AgentState::Done => age >= t.done_decay,
                _ => false,
            };
            if decay {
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
        self.sessions.values().map(|s| s.state).min().unwrap_or(AgentState::Idle)
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    pub fn list(&self, now: Instant) -> Vec<SessionInfo> {
        let mut v: Vec<SessionInfo> = self
            .sessions
            .iter()
            .map(|((source, id), s)| SessionInfo {
                source: source.clone(),
                id: id.clone(),
                state: s.state,
                cwd: s.cwd.clone(),
                orca: s.orca.as_ref().map(|o| o.handle.clone()),
                updated_ms_ago: now.duration_since(s.updated).as_millis() as u64,
            })
            .collect();
        v.sort_by(|a, b| a.state.cmp(&b.state).then(a.updated_ms_ago.cmp(&b.updated_ms_ago)));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AgentState::*;

    #[test]
    fn orca_target_prefers_waiting_then_recent() {
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        let term = |h: &str| OrcaTerminal { handle: h.into(), cli: None };
        let mut r = Registry::default();
        assert_eq!(r.orca_target(), None);
        r.update("claude", "a", Done, None, s(1));
        r.set_orca("claude", "a", term("ta"));
        r.update("claude", "b", Working, None, s(2));
        r.set_orca("claude", "b", term("tb"));
        r.update("claude", "c", Waiting, None, s(3));
        // Most recent without an Orca terminal is never chosen.
        assert_eq!(r.orca_target().unwrap().handle, "tb");
        r.set_orca("claude", "c", term("tc"));
        r.update("claude", "b", Working, None, s(4));
        assert_eq!(r.orca_target().unwrap().handle, "tc");
        r.update("claude", "c", Working, None, s(3));
        assert_eq!(r.orca_target().unwrap().handle, "tb");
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
