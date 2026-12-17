//! What the menu bar shows for a snapshot of agentallyd: the same marks and
//! menu as the GNOME top-bar extension (`packaging/gnome-shell`). No AppKit
//! here, so it is tested on any platform.

use agentally_api::agents::{self, CodingAgent};
use agentally_api::{devices, session_mark, AgentState, SessionInfo, Status};

/// More sessions than this show as "+N" after the last mark.
pub const MAX_MARKS: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Circle,
    /// No daemon, or no receiver.
    Ring,
    Square,
    Triangle,
    Diamond,
}

/// The shape for a kind of agent: circle Claude Code, square Codex,
/// triangle pi, diamond anything else.
pub fn shape_of(agent: &str) -> Shape {
    match agent {
        "claude" => Shape::Circle,
        "codex" => Shape::Square,
        "pi" => Shape::Triangle,
        _ => Shape::Diamond,
    }
}

/// sRGB colour of a state, as in the extension's stylesheet; `noreceiver`
/// and `offline` for the ring.
pub fn color(state: &str) -> (u8, u8, u8) {
    match state {
        "listening" => (0xc0, 0x61, 0xcb),
        "waiting" => (0xf6, 0xa0, 0x0a),
        "error" => (0xe0, 0x1b, 0x24),
        "working" => (0x35, 0x84, 0xe4),
        "done" => (0x33, 0xd1, 0x7a),
        "offline" => (0x5e, 0x5c, 0x64),
        _ => (0x9a, 0x99, 0x96), // idle, noreceiver
    }
}

/// How a state reads in the menu.
pub fn words(state: AgentState) -> &'static str {
    match state {
        AgentState::Listening => "listening",
        AgentState::Waiting => "waiting for you",
        AgentState::Error => "error",
        AgentState::Working => "working",
        AgentState::Done => "done",
        AgentState::Idle => "idle",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub shape: Shape,
    pub color: (u8, u8, u8),
    /// The session's one-character ID, cut out of the shape; empty for the
    /// overall mark.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub mark: Mark,
    pub title: String,
    /// Orca terminal handle: clicking brings it to the front.
    pub orca: Option<String>,
    /// Otherwise the window of one of these processes (nearest first), and
    /// in Terminal or iTerm2 the tab on this terminal.
    pub pids: Vec<u32>,
    pub tty: Option<String>,
    /// The last part of its folder: of several windows of one process, the
    /// one whose title has it.
    pub place: String,
}

/// agentallyd as last read.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// The daemon answered.
    pub running: bool,
    pub status: Option<Status>,
    pub sessions: Vec<SessionInfo>,
    /// Coding agents installed here, for "Configure with …".
    pub coding: Vec<&'static CodingAgent>,
    /// The one the user chose, if any.
    pub chosen: Option<&'static CodingAgent>,
}

/// A coding agent in the menu.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentChoice {
    pub id: &'static str,
    pub name: &'static str,
    /// The one "Configure with …" opens.
    pub picked: bool,
}

/// Where dictation goes, for the "Dictation" submenu.
#[derive(Debug, Clone, PartialEq)]
pub struct Dictation {
    /// "Dictation: types at the cursor".
    pub title: String,
    /// The choices: label, and the mode `agentally voice deliver` takes.
    pub options: Vec<(&'static str, &'static str)>,
    /// The one in effect, if it is among them.
    pub selected: Option<usize>,
    /// Switched in the menu, by the knob or by `agentally voice deliver`
    /// (until agentallyd restarts): offer "Back to the config's choice".
    pub switched: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct View {
    /// One mark per agent (up to [`MAX_MARKS`]); otherwise a single overall
    /// mark (no agents, no receiver, no daemon).
    pub per_agent: bool,
    pub marks: Vec<Mark>,
    /// Sessions beyond [`MAX_MARKS`].
    pub more: usize,
    pub header: String,
    /// `None` while the daemon is not running.
    pub summary: Option<String>,
    pub items: Vec<Item>,
    pub legend: bool,
    /// What agentallyd sees wrong, a line each (cut to fit), with "Fix
    /// with …" below them.
    pub problems: Vec<String>,
    /// For VoiceOver and the tooltip.
    pub accessible: String,
    /// `agentally 0.3.17`, and whether this menu is older than agentallyd.
    pub version: String,
    /// A newer release, if agentallyd found one.
    pub update: Option<String>,
    /// Installed coding agents; empty: none.
    pub agents: Vec<AgentChoice>,
    /// `None` while the daemon is not running.
    pub dictation: Option<Dictation>,
    /// The "Device" submenu: only when a device other than the active one
    /// is set up (and the daemon is running).
    pub devices: Option<DeviceMenu>,
}

/// The "Device" submenu: "Automatic" first, then the devices set up.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceMenu {
    /// The active device was chosen automatically: "Automatic" is marked.
    pub automatic: bool,
    pub items: Vec<DeviceItem>,
    /// "Set up …" for each device this daemon can drive and that is not set
    /// up yet; after a separator, below `items`.
    pub setup: Vec<SetupItem>,
    /// "Remove …" for each device this daemon can drive and that is set up;
    /// after a separator, below `setup`.
    pub remove: Vec<SetupItem>,
}

/// "Set up Apple TV Siri Remote…": runs `agentally device setup <id> --window`
/// (and "Remove …": `agentally device remove <id> --window`).
#[derive(Debug, Clone, PartialEq)]
pub struct SetupItem {
    pub id: String,
    pub label: String,
}

/// One choice in the "Device" submenu.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceItem {
    /// What `agentally device use` takes: `auto`, `au05`, `siri_remote`.
    pub id: String,
    /// "Apple TV Siri Remote", "Ulanzi Vibekey AU05 (not connected)", "Automatic".
    pub label: String,
    /// Marked: the active device, or "Automatic" while it is automatic.
    pub active: bool,
    /// Kept for menus that want to grey out absent devices.
    pub present: bool,
}

/// Goes back to the config's delivery, in the "Dictation" submenu.
pub const DICTATION_DEFAULT: &str = "Back to the config's choice";

/// Where dictation goes, in words, from `status.voice_deliver`.
pub fn dictation_words(mode: &str) -> &str {
    match mode {
        "type" => "types at the cursor",
        "orca" => "goes to the waiting agent in Orca",
        "command" => "goes to your command",
        other => other,
    }
}

fn dictation(snap: &Snapshot) -> Option<Dictation> {
    let st = snap.status.as_ref().filter(|_| snap.running)?;
    let mode = st.voice_deliver.as_deref()?;
    let mut options = vec![
        ("Type at the cursor", "type"),
        ("Send to the waiting agent in Orca", "orca"),
    ];
    // Only for those who set up a command (it needs voice.deliver_command).
    if mode == "command" {
        options.push(("Run my command", "command"));
    }
    Some(Dictation {
        title: format!("Dictation: {}", dictation_words(mode)),
        selected: options.iter().position(|(_, m)| *m == mode),
        options,
        switched: st.voice_deliver_switched,
    })
}

/// Opens the settings, in words, in a terminal.
pub const SHOW_SETTINGS: &str = "Show settings…";
/// The submenu that picks the coding agent.
pub const CODING_AGENT: &str = "Coding agent";
/// Removes the icons, agentally keeps running.
pub const HIDE: &str = "Hide until next login";
/// Stops agentally (`agentally stop`) until the next login.
pub const QUIT: &str = "Quit agentally";

/// Longest problem line in the menu, in characters.
const PROBLEM_MAX: usize = 90;

/// A problem's line, cut to fit.
fn problem_line(text: &str) -> String {
    let t = text.lines().next().unwrap_or("");
    if t.chars().count() > PROBLEM_MAX {
        t.chars().take(PROBLEM_MAX - 1).chain(['…']).collect()
    } else {
        t.to_owned()
    }
}

/// An agent's line: kind, folder, why it is in its state (or the state)
/// and how long ago that was.
fn title(s: &SessionInfo) -> String {
    format!(
        "{}   {}   {} · {}",
        agent(s),
        place(s),
        s.reason.as_deref().unwrap_or(words(s.state)),
        agentally_api::ago(s.updated_ms_ago)
    )
}

fn mark_text(s: &SessionInfo) -> String {
    if !s.mark.is_empty() {
        return s.mark.clone();
    }
    session_mark(s.n).map(String::from).unwrap_or_default()
}

fn agent(s: &SessionInfo) -> &str {
    if s.agent.is_empty() {
        &s.source
    } else {
        &s.agent
    }
}

/// The last part of a path, or the start of the session id.
fn place(s: &SessionInfo) -> String {
    s.cwd
        .as_deref()
        .map(|c| c.trim_end_matches('/'))
        .and_then(|c| c.rsplit('/').next())
        .filter(|c| !c.is_empty())
        .map(String::from)
        .unwrap_or_else(|| s.id.chars().take(8).collect())
}

fn header(snap: &Snapshot) -> String {
    let Some(st) = snap.status.as_ref().filter(|_| snap.running) else {
        return "agentallyd is not running".into();
    };
    // An older agentallyd names no device: it drives the AU05.
    let au05 = st.device.as_ref().is_none_or(|d| d.id == devices::AU05.id);
    let name = match &st.device {
        Some(d) => d.name.as_str(),
        None => devices::AU05.name,
    };
    if !st.connected {
        return match &st.conflict {
            Some(c) => format!("{name}: {c}"),
            None if au05 => format!("{name}: receiver not connected"),
            None => format!("{name}: not connected"),
        };
    }
    if st.key_unit_online == Some(false) {
        return format!("{name}: off or asleep");
    }
    match st
        .battery
        .as_ref()
        .and_then(|b| b.percent.map(|p| (p, b.charging)))
    {
        Some((p, Some(true))) => format!("{name}: battery {p}%, charging"),
        Some((p, _)) => format!("{name}: battery {p}%"),
        None => format!("{name}: connected"),
    }
}

/// Picks "Automatic" in the "Device" submenu.
pub const DEVICE_AUTOMATIC: &str = "Automatic";
/// The submenu that picks the active device.
pub const DEVICE: &str = "Device";

fn device_menu(snap: &Snapshot) -> Option<DeviceMenu> {
    let st = snap.status.as_ref().filter(|_| snap.running)?;
    // Only with a choice: a device other than the active one is set up, or
    // one the daemon can drive is waiting to be set up.
    let setup: Vec<SetupItem> = st
        .devices
        .iter()
        .filter(|d| d.supported && !d.set_up)
        .map(|d| SetupItem {
            id: d.id.clone(),
            label: format!("Set up {}…", d.name),
        })
        .collect();
    // As the daemon's check: the AU05 is not removable while it is the only
    // supported device set up.
    let other_set_up = |id: &str| {
        st.devices
            .iter()
            .any(|o| o.supported && o.set_up && o.id != id)
    };
    let remove: Vec<SetupItem> = st
        .devices
        .iter()
        .filter(|d| d.supported && d.set_up && (d.id != devices::AU05.id || other_set_up(&d.id)))
        .map(|d| SetupItem {
            id: d.id.clone(),
            label: format!("Remove {}…", d.name),
        })
        .collect();
    if setup.is_empty() && remove.is_empty() && !st.devices.iter().any(|d| d.set_up && !d.active) {
        return None;
    }
    let automatic = st.device.as_ref().is_some_and(|d| d.automatic);
    let mut items = vec![DeviceItem {
        id: "auto".into(),
        label: DEVICE_AUTOMATIC.into(),
        active: automatic,
        present: true,
    }];
    items.extend(
        st.devices
            .iter()
            .filter(|d| d.set_up || d.active)
            .map(|d| DeviceItem {
                id: d.id.clone(),
                label: if d.present {
                    d.name.clone()
                } else {
                    format!("{} (not connected)", d.name)
                },
                active: d.active,
                present: d.present,
            }),
    );
    Some(DeviceMenu {
        automatic,
        items,
        setup,
        remove,
    })
}

pub fn view(snap: &Snapshot) -> View {
    let connected = snap.running && snap.status.as_ref().is_some_and(|s| s.connected);
    let state = if !snap.running {
        "offline"
    } else if !connected {
        "noreceiver"
    } else {
        snap.status
            .as_ref()
            .and_then(|s| s.agent_state)
            .unwrap_or(AgentState::Idle)
            .name()
    };
    // By ID, as they were numbered; agentally's own (no ID) last.
    let mut list: Vec<&SessionInfo> = if snap.running {
        snap.sessions.iter().collect()
    } else {
        vec![]
    };
    list.sort_by(|a, b| (a.n == 0, a.n, &a.id).cmp(&(b.n == 0, b.n, &b.id)));

    let shown: &[&SessionInfo] = if connected { &list } else { &[] };
    let marks = if shown.is_empty() {
        let hollow = state == "offline" || state == "noreceiver";
        vec![Mark {
            shape: if hollow { Shape::Ring } else { Shape::Circle },
            color: color(state),
            text: String::new(),
        }]
    } else {
        shown
            .iter()
            .take(MAX_MARKS)
            .map(|s| Mark {
                shape: shape_of(agent(s)),
                color: color(s.state.name()),
                text: mark_text(s),
            })
            .collect()
    };
    let problems: &[agentally_api::Problem] = match snap.status.as_ref() {
        Some(s) if snap.running => &s.problems,
        _ => &[],
    };
    let urgent = list.iter().map(|s| s.state).min();
    let urgent_words = urgent.map(words).unwrap_or(match state {
        "offline" => "agentallyd is not running",
        "noreceiver" => "no receiver",
        _ => "idle",
    });
    View {
        per_agent: !shown.is_empty(),
        more: shown.len().saturating_sub(MAX_MARKS),
        marks,
        header: header(snap),
        summary: snap.running.then(|| {
            if list.is_empty() {
                "No agent sessions".into()
            } else {
                let s = snap.status.as_ref().and_then(|s| s.agent_state);
                format!("Agents: {}", words(s.unwrap_or(AgentState::Idle)))
            }
        }),
        items: list
            .iter()
            .map(|s| Item {
                mark: Mark {
                    shape: shape_of(agent(s)),
                    color: color(s.state.name()),
                    text: mark_text(s),
                },
                title: title(s),
                orca: s.orca.clone(),
                pids: s.pids.clone(),
                tty: s.tty.clone(),
                place: place(s),
            })
            .collect(),
        legend: !list.is_empty(),
        problems: problems.iter().map(|p| problem_line(&p.text)).collect(),
        accessible: format!(
            "Agentally: {} agents, {urgent_words}{}",
            list.len(),
            match problems.len() {
                0 => String::new(),
                1 => format!("; {}", problems[0].text),
                n => format!("; {n} problems"),
            }
        ),
        version: version_line(snap),
        update: snap
            .status
            .as_ref()
            .filter(|_| snap.running)
            .and_then(|s| s.update.as_ref())
            .map(|u| format!("Update available: {u} (agentally update)")),
        agents: agent_choices(snap),
        dictation: dictation(snap),
        devices: device_menu(snap),
    }
}

/// "Configure with Claude Code…"; with no agent installed, the settings.
pub fn configure_label(v: &View) -> String {
    match v.agents.iter().find(|a| a.picked) {
        Some(a) => format!("Configure with {}…", a.name),
        None => SHOW_SETTINGS.into(),
    }
}

/// The problems' action: "Fix with Claude Code…".
pub fn fix_label(v: &View) -> Option<String> {
    v.agents
        .iter()
        .find(|a| a.picked)
        .map(|a| format!("Fix with {}…", a.name))
}

/// The version line: agentallyd's, and this menu's if it differs (a menu
/// started before an update, until the next login).
fn version_line(snap: &Snapshot) -> String {
    let menu = env!("CARGO_PKG_VERSION");
    match snap.status.as_ref().filter(|_| snap.running) {
        Some(s) if !s.daemon.is_empty() && s.daemon != menu => {
            format!(
                "agentally {} (this menu {menu}: log in again to update it)",
                s.daemon
            )
        }
        Some(s) if !s.daemon.is_empty() => format!("agentally {}", s.daemon),
        _ => format!("agentally {menu}"),
    }
}

fn agent_choices(snap: &Snapshot) -> Vec<AgentChoice> {
    let picked = agents::pick(&snap.coding, snap.chosen, &agents::recent(&snap.sessions));
    snap.coding
        .iter()
        .map(|a| AgentChoice {
            id: a.id,
            name: a.name,
            picked: Some(*a) == picked,
        })
        .collect()
}

/// Example sessions for `--render … demo` (README picture): nothing from
/// this machine.
pub fn demo() -> Snapshot {
    let s = |n: u32, agent: &str, state, cwd: &str, orca: bool| SessionInfo {
        n,
        mark: String::new(),
        agent: agent.into(),
        source: agent.into(),
        id: format!("demo-{n}"),
        state,
        cwd: Some(cwd.into()),
        orca: orca.then(|| format!("term-{n}")),
        pids: vec![],
        tty: None,
        updated_ms_ago: u64::from(n) * 50_000,
        reason: Some(
            match state {
                AgentState::Waiting => "asks to run Bash",
                AgentState::Working => "running Bash",
                AgentState::Done => "finished its turn",
                _ => "idle",
            }
            .into(),
        ),
        event: None,
    };
    Snapshot {
        running: true,
        status: Some(Status {
            connected: true,
            key_unit_online: Some(true),
            agent_state: Some(AgentState::Waiting),
            battery: Some(agentally_api::Battery {
                millivolts: 4000,
                percent: Some(80),
                charging: Some(false),
            }),
            ..Status::default()
        }),
        sessions: vec![
            s(1, "claude", AgentState::Waiting, "/p/web-shop", true),
            s(2, "codex", AgentState::Working, "/p/api-server", true),
            s(3, "claude", AgentState::Done, "/p/docs-site", false),
            s(4, "pi", AgentState::Working, "/p/data-pipeline", true),
        ],
        ..Snapshot::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentally_api::{DeviceInfo, KnownDevice};

    fn session(n: u32, agent: &str, state: AgentState) -> SessionInfo {
        SessionInfo {
            n,
            mark: String::new(),
            agent: agent.into(),
            source: agent.into(),
            id: format!("id-{n}"),
            state,
            cwd: Some(format!("/home/u/proj{n}/")),
            orca: None,
            pids: vec![],
            tty: None,
            updated_ms_ago: 0,
            reason: None,
            event: None,
        }
    }

    fn online(sessions: Vec<SessionInfo>) -> Snapshot {
        Snapshot {
            running: true,
            status: Some(Status {
                connected: true,
                agent_state: sessions.iter().map(|s| s.state).min(),
                ..Status::default()
            }),
            sessions,
            ..Snapshot::default()
        }
    }

    #[test]
    fn version_update_and_the_coding_agent() {
        let menu = env!("CARGO_PKG_VERSION");
        let [claude, codex] = ["claude", "codex"].map(|id| agents::by_id(id).unwrap());
        let mut snap = online(vec![]);
        snap.coding = vec![claude, codex];
        snap.chosen = Some(codex);
        let st = snap.status.as_mut().unwrap();
        st.daemon = menu.into();
        st.update = Some("9.9.9".into());
        let v = view(&snap);
        assert_eq!(v.version, format!("agentally {menu}"));
        assert_eq!(
            v.update.as_deref(),
            Some("Update available: 9.9.9 (agentally update)")
        );
        assert_eq!(configure_label(&v), "Configure with Codex…");
        assert_eq!(fix_label(&v).as_deref(), Some("Fix with Codex…"));

        // A menu older than the daemon says so.
        snap.status.as_mut().unwrap().daemon = "0.0.1".into();
        assert_eq!(
            view(&snap).version,
            format!("agentally 0.0.1 (this menu {menu}: log in again to update it)")
        );
        // No agent installed: the item shows the settings instead.
        snap.coding.clear();
        let v = view(&snap);
        assert_eq!(configure_label(&v), SHOW_SETTINGS);
        assert_eq!(fix_label(&v), None);
    }

    #[test]
    fn a_mark_per_session_by_id_with_the_id_inside() {
        let v = view(&online(vec![
            session(2, "codex", AgentState::Working),
            session(11, "gemini", AgentState::Done),
            session(1, "claude", AgentState::Waiting),
            session(0, "agentally", AgentState::Listening),
        ]));
        let got: Vec<_> = v.marks.iter().map(|m| (m.shape, m.text.as_str())).collect();
        assert_eq!(
            got,
            vec![
                (Shape::Circle, "1"),
                (Shape::Square, "2"),
                (Shape::Diamond, "B"),
                (Shape::Diamond, ""),
            ]
        );
        assert!(v.per_agent);
        assert_eq!(v.marks[0].color, color("waiting"));
        assert_eq!(
            v.items[0].title,
            "claude   proj1   waiting for you · just now"
        );
        assert_eq!(v.summary.as_deref(), Some("Agents: listening"));
        assert_eq!(v.accessible, "Agentally: 4 agents, listening");
        assert!(v.legend);
    }

    #[test]
    fn more_than_six_shows_the_rest_as_a_count() {
        let v = view(&online(
            (1..=8)
                .map(|n| session(n, "claude", AgentState::Idle))
                .collect(),
        ));
        assert_eq!((v.marks.len(), v.more, v.items.len()), (6, 2, 8));
    }

    #[test]
    fn one_overall_mark_without_sessions_receiver_or_daemon() {
        let none = view(&online(vec![]));
        assert_eq!(none.marks.len(), 1);
        assert!(!none.per_agent);
        assert_eq!(none.marks[0].shape, Shape::Circle);
        assert_eq!(none.summary.as_deref(), Some("No agent sessions"));
        assert!(!none.legend);

        let mut away = online(vec![session(1, "claude", AgentState::Working)]);
        away.status.as_mut().unwrap().connected = false;
        let v = view(&away);
        assert_eq!(v.marks[0].shape, Shape::Ring);
        assert_eq!(v.header, "Ulanzi Vibekey AU05: receiver not connected");
        assert_eq!(v.items.len(), 1, "the menu still lists the agents");
        assert!(!v.per_agent);

        let off = view(&Snapshot::default());
        assert_eq!(off.marks[0].shape, Shape::Ring);
        assert_eq!(off.marks[0].color, color("offline"));
        assert_eq!(off.header, "agentallyd is not running");
        assert_eq!(off.summary, None);
    }

    #[test]
    fn problems_show_a_line_each_cut_to_fit() {
        let mut s = online(vec![]);
        assert!(view(&s).problems.is_empty());
        let problem = |kind: &str, text: String| agentally_api::Problem {
            kind: kind.into(),
            text,
        };
        s.status.as_mut().unwrap().problems = vec![problem(
            "config",
            "Config not applied: bindings.key2.tap: unknown modifier \"ctlr\"".into(),
        )];
        let v = view(&s);
        assert_eq!(
            v.problems,
            ["Config not applied: bindings.key2.tap: unknown modifier \"ctlr\""]
        );
        assert_eq!(
            v.accessible,
            "Agentally: 0 agents, idle; Config not applied: bindings.key2.tap: unknown modifier \"ctlr\""
        );

        s.status.as_mut().unwrap().problems = vec![
            problem("config", "x".repeat(200)),
            problem("hooks", "Codex hooks are not reporting".into()),
        ];
        let v = view(&s);
        assert!(v.problems[0].ends_with('…'));
        assert_eq!(v.problems[0].chars().count(), PROBLEM_MAX);
        assert_eq!(v.accessible, "Agentally: 0 agents, idle; 2 problems");

        s.running = false;
        assert!(view(&s).problems.is_empty());
    }

    #[test]
    fn an_agent_line_says_why_and_how_long_ago() {
        let mut a = session(1, "claude", AgentState::Waiting);
        a.reason = Some("asks to run Bash".into());
        a.updated_ms_ago = 12_000;
        let mut b = session(2, "codex", AgentState::Idle);
        b.reason = Some("went quiet while working".into());
        b.updated_ms_ago = 31 * 60_000;
        let c = session(3, "pi", AgentState::Done);
        let titles: Vec<String> = view(&online(vec![a, b, c]))
            .items
            .into_iter()
            .map(|i| i.title)
            .collect();
        assert_eq!(
            titles,
            [
                "claude   proj1   asks to run Bash · just now",
                "codex   proj2   went quiet while working · 31 min ago",
                // An older agentallyd gives no reason: the state's words.
                "pi   proj3   done · just now",
            ]
        );
    }

    #[test]
    fn dictation_says_where_it_goes_and_offers_the_rest() {
        let mut s = online(vec![]);
        assert_eq!(view(&s).dictation, None, "no delivery reported");
        let st = s.status.as_mut().unwrap();
        st.voice_deliver = Some("type".into());
        let d = view(&s).dictation.unwrap();
        assert_eq!(d.title, "Dictation: types at the cursor");
        assert_eq!(
            d.options.iter().map(|(_, m)| *m).collect::<Vec<_>>(),
            ["type", "orca"]
        );
        assert_eq!(d.selected, Some(0));
        assert!(!d.switched);

        let st = s.status.as_mut().unwrap();
        st.voice_deliver = Some("orca".into());
        st.voice_deliver_switched = true;
        let d = view(&s).dictation.unwrap();
        assert_eq!(d.title, "Dictation: goes to the waiting agent in Orca");
        assert_eq!(d.selected, Some(1));
        assert!(d.switched, "offers the config's choice back");

        // A command only shows for those who set one up.
        s.status.as_mut().unwrap().voice_deliver = Some("command".into());
        let d = view(&s).dictation.unwrap();
        assert_eq!(d.options[2], ("Run my command", "command"));
        assert_eq!(d.selected, Some(2));

        s.running = false;
        assert_eq!(view(&s).dictation, None);
    }

    #[test]
    fn header_shows_the_battery() {
        let mut s = online(vec![]);
        s.status.as_mut().unwrap().battery = Some(agentally_api::Battery {
            millivolts: 4100,
            percent: Some(80),
            charging: Some(true),
        });
        assert_eq!(
            view(&s).header,
            "Ulanzi Vibekey AU05: battery 80%, charging"
        );
    }

    fn info(kind: &agentally_api::devices::DeviceKind, automatic: bool) -> DeviceInfo {
        DeviceInfo {
            id: kind.id.into(),
            name: kind.name.into(),
            controls: vec![],
            lights: kind.lights,
            battery: kind.battery,
            settings: kind.settings,
            automatic,
        }
    }

    fn known(
        kind: &agentally_api::devices::DeviceKind,
        set_up: bool,
        present: bool,
        active: bool,
    ) -> KnownDevice {
        KnownDevice {
            id: kind.id.into(),
            name: kind.name.into(),
            set_up,
            present,
            active,
            supported: true,
        }
    }

    /// A status from this daemon with the AU05 active and set up, the
    /// Siri Remote known but never set up.
    fn au05_alone() -> Snapshot {
        let mut s = online(vec![]);
        let st = s.status.as_mut().unwrap();
        st.device = Some(info(&devices::AU05, true));
        st.devices = vec![
            known(&devices::AU05, true, true, true),
            // Not supported here (an older daemon, or another platform):
            // no "Set up" item.
            KnownDevice {
                supported: false,
                ..known(&devices::SIRI_REMOTE, false, false, false)
            },
        ];
        s
    }

    #[test]
    fn au05_alone_has_no_device_submenu_and_the_same_header() {
        let mut s = au05_alone();
        let v = view(&s);
        assert_eq!(v.devices, None);
        assert_eq!(v.header, "Ulanzi Vibekey AU05: connected");

        let st = s.status.as_mut().unwrap();
        st.battery = Some(agentally_api::Battery {
            millivolts: 4100,
            percent: Some(80),
            charging: Some(true),
        });
        assert_eq!(
            view(&s).header,
            "Ulanzi Vibekey AU05: battery 80%, charging"
        );
        s.status.as_mut().unwrap().key_unit_online = Some(false);
        assert_eq!(view(&s).header, "Ulanzi Vibekey AU05: off or asleep");
        let st = s.status.as_mut().unwrap();
        st.connected = false;
        st.devices[0].present = false;
        let v = view(&s);
        assert_eq!(v.header, "Ulanzi Vibekey AU05: receiver not connected");
        assert_eq!(v.devices, None);
    }

    #[test]
    fn header_names_the_active_device() {
        let mut s = online(vec![]);
        let st = s.status.as_mut().unwrap();
        st.device = Some(info(&devices::SIRI_REMOTE, false));
        st.battery = Some(agentally_api::Battery {
            millivolts: 0,
            percent: Some(80),
            charging: None,
        });
        assert_eq!(view(&s).header, "Apple TV Siri Remote: battery 80%");
        s.status.as_mut().unwrap().battery = None;
        assert_eq!(view(&s).header, "Apple TV Siri Remote: connected");
        s.status.as_mut().unwrap().connected = false;
        assert_eq!(view(&s).header, "Apple TV Siri Remote: not connected");
    }

    #[test]
    fn device_submenu_lists_automatic_then_set_up_devices_with_the_active_marked() {
        let mut s = au05_alone();
        let st = s.status.as_mut().unwrap();
        st.device = Some(info(&devices::SIRI_REMOTE, false));
        st.devices = vec![
            known(&devices::AU05, true, false, false),
            known(&devices::SIRI_REMOTE, true, true, true),
        ];
        let d = view(&s).devices.expect("a choice of two");
        assert!(!d.automatic);
        let item = |id: &str, label: &str, active, present| DeviceItem {
            id: id.into(),
            label: label.into(),
            active,
            present,
        };
        assert_eq!(
            d.items,
            [
                item("auto", "Automatic", false, true),
                item("au05", "Ulanzi Vibekey AU05 (not connected)", false, false),
                item("siri_remote", "Apple TV Siri Remote", true, true),
            ]
        );

        // Chosen automatically: Automatic is marked too.
        s.status.as_mut().unwrap().device = Some(info(&devices::SIRI_REMOTE, true));
        let d = view(&s).devices.unwrap();
        assert!(d.automatic);
        assert!(d.items[0].active && d.items[2].active);

        // A device never set up is not offered.
        let st = s.status.as_mut().unwrap();
        st.devices[0].set_up = false;
        st.devices[0].supported = false;
        st.devices[1].supported = false;
        assert_eq!(view(&s).devices, None, "nothing else to choose");

        s.running = false;
        assert_eq!(view(&s).devices, None);
    }

    #[test]
    fn setup_item_for_a_supported_device_not_set_up() {
        let mut s = au05_alone();
        s.status.as_mut().unwrap().devices[1].supported = true;
        let d = view(&s).devices.expect("the submenu shows for Set up");
        assert_eq!(
            d.setup,
            [SetupItem {
                id: "siri_remote".into(),
                label: "Set up Apple TV Siri Remote…".into()
            }]
        );
        assert_eq!(d.items[0].id, "auto");
    }

    #[test]
    fn remove_items_for_set_up_supported_devices() {
        let mut s = au05_alone();
        let st = s.status.as_mut().unwrap();
        st.devices[1].supported = true;
        st.devices[1].set_up = true;
        let d = view(&s).devices.expect("the submenu shows");
        let labels: Vec<_> = d.remove.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Remove Ulanzi Vibekey AU05…",
                "Remove Apple TV Siri Remote…"
            ]
        );
        assert_eq!(d.remove[1].id, "siri_remote");
    }

    #[test]
    fn no_remove_item_for_the_only_set_up_au05() {
        let s = au05_alone();
        assert_eq!(view(&s).devices, None);
        let mut s = au05_alone();
        let st = s.status.as_mut().unwrap();
        st.devices[1].supported = true;
        let d = view(&s).devices.expect("Set up shows");
        assert!(d.remove.is_empty());
    }

    #[test]
    fn no_remove_item_from_an_old_daemon() {
        let mut s = au05_alone();
        for k in &mut s.status.as_mut().unwrap().devices {
            k.supported = false;
        }
        assert_eq!(view(&s).devices, None);
        let st = s.status.as_mut().unwrap();
        st.devices[1].set_up = true;
        let d = view(&s).devices.expect("a choice of two");
        assert!(d.remove.is_empty());
    }

    #[test]
    fn no_setup_item_from_an_old_daemon() {
        // `supported` is false (absent in the JSON) everywhere.
        let mut s = au05_alone();
        for k in &mut s.status.as_mut().unwrap().devices {
            k.supported = false;
        }
        assert_eq!(view(&s).devices, None);
    }

    #[test]
    fn no_setup_item_once_set_up() {
        let mut s = au05_alone();
        let st = s.status.as_mut().unwrap();
        st.devices[1].supported = true;
        st.devices[1].set_up = true;
        let d = view(&s).devices.expect("a choice of two");
        assert!(d.setup.is_empty());
        assert_eq!(d.items.len(), 3);
    }

    #[test]
    fn old_daemon_status_reads_as_au05() {
        // agentallyd before devices: no `device` or `devices` fields.
        let json = r#"{"daemon":"0.3.20","connected":true,"serial":null,
            "receiver_firmware":null,"key_unit_firmware":null,"key_unit_online":true,
            "mode":null,"battery":{"millivolts":4000,"percent":70,"charging":false},
            "heartbeats_sent":0,"last_echo_ms_ago":null,"last_input_ms_ago":null,
            "subscribers":1,"agent_state":"idle","sessions":0,"lights":null,
            "lighting_mode":null,"config_path":null,"config_error":null,
            "injection_error":null}"#;
        let st: Status = serde_json::from_str(json).unwrap();
        let snap = Snapshot {
            running: true,
            status: Some(st),
            ..Snapshot::default()
        };
        let v = view(&snap);
        assert_eq!(v.header, "Ulanzi Vibekey AU05: battery 70%");
        assert_eq!(v.devices, None);
    }
}
