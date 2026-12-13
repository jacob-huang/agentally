//! agentally-tray: StatusNotifierItem tray icons for Linux desktops other
//! than GNOME (which has the top-bar extension). Trays squeeze each icon into
//! a square, so every agent gets its own icon (up to six, then one "+N"
//! icon); with no agents, one overall mark. Plasma orders tray icons by
//! title, so the titles carry the IDs ("Agentally 1", "Agentally 2"...).
//! XFCE orders them by its list of items seen, newest first; the tray sorts
//! its own entries in that list (see [`xfce_order`]).
//!
//! Left click on an agent in Orca brings its terminal to the front; on the
//! others, and on the overall and "+N" icons, it opens the menu. The menu is
//! the same on every icon: the keypad's battery, every agent, the legend.

use std::collections::HashMap;
use std::sync::{mpsc, Arc};

use ab_glyph::FontVec;
use agentally_api::Request;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::StandardItem;
use ksni::MenuItem;

use crate::view::{self, Mark, View};
use crate::{client, draw};

/// Icon sizes offered; the host picks one.
const SIZES: [u32; 4] = [22, 32, 44, 64];
/// Menu item marks (hosts scale them to the menu's icon size).
const MENU_MARK: u32 = 32;
const LEGEND: &str = "●  Claude Code     ■  Codex     ▲  pi     ◆  other";

/// What one tray icon shows.
#[derive(Debug, Clone, PartialEq)]
enum Face {
    Mark(Mark),
    /// The sessions past the sixth.
    More(usize),
}

/// One tray icon as wanted for a view.
#[derive(Debug, Clone, PartialEq)]
struct Want {
    /// Its place in the title, which orders the icons: the session's ID,
    /// "~" plus a number for sessions without one, "~~" for "+N", "" for the
    /// overall mark.
    key: String,
    face: Face,
    tip: String,
    /// Orca terminal to bring to the front on a left click; `None`: the
    /// click opens the menu.
    orca: Option<String>,
}

fn wants(v: &View) -> Vec<Want> {
    if !v.per_agent {
        return vec![Want {
            key: String::new(),
            face: Face::Mark(v.marks[0].clone()),
            tip: v.accessible.clone(),
            orca: None,
        }];
    }
    let mut out: Vec<Want> = v
        .marks
        .iter()
        .zip(&v.items)
        .enumerate()
        .map(|(i, (mark, item))| Want {
            key: if mark.text.is_empty() {
                format!("~{i}")
            } else {
                mark.text.clone()
            },
            face: Face::Mark(mark.clone()),
            tip: item.title.clone(),
            orca: item.orca.clone(),
        })
        .collect();
    if v.more > 0 {
        out.push(Want {
            key: "~~".into(),
            face: Face::More(v.more),
            tip: format!("{} more agents", v.more),
            orca: None,
        });
    }
    out
}

/// Labels: a single `_` marks a keyboard accelerator, so a folder such as
/// `my_project` needs its underscores doubled.
fn label(s: &str) -> String {
    s.replace('_', "__")
}

fn show_orca(handle: String) {
    std::thread::spawn(move || {
        let _ = client::request(&Request::OrcaShow { handle });
    });
}

/// The menu every icon shares.
fn menu<T: 'static>(v: &View, font: Option<&FontVec>) -> Vec<MenuItem<T>> {
    let text = |s: &str| -> MenuItem<T> {
        StandardItem {
            label: label(s),
            enabled: false,
            ..Default::default()
        }
        .into()
    };
    let mut m = vec![text(&v.header)];
    if let Some(s) = &v.summary {
        m.push(text(s));
    }
    if !v.items.is_empty() {
        m.push(MenuItem::Separator);
        for item in &v.items {
            let orca = item.orca.clone();
            m.push(
                StandardItem {
                    label: label(&item.title),
                    // Enabled even with nothing to bring to the front: trays
                    // fade a disabled item's icon, and the mark's colour is
                    // the agent's state (macOS and GNOME dim only the text).
                    enabled: true,
                    icon_data: draw::png(&draw::mark(&item.mark, MENU_MARK, font)),
                    activate: Box::new(move |_: &mut T| {
                        if let Some(h) = orca.clone() {
                            show_orca(h);
                        }
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
    }
    if v.legend {
        m.push(MenuItem::Separator);
        m.push(text(LEGEND));
    }
    m.push(MenuItem::Separator);
    m.push(
        StandardItem {
            label: "Hide until next login".into(),
            activate: Box::new(|_: &mut T| std::process::exit(0)),
            ..Default::default()
        }
        .into(),
    );
    m
}

/// One tray icon. `MENU`: a left click opens the menu (nothing to bring to
/// the front); it is fixed per icon, so an icon is replaced when it changes.
struct Icon<const MENU: bool> {
    want: Want,
    view: Arc<View>,
    font: Arc<Option<FontVec>>,
}

impl<const MENU: bool> ksni::Tray for Icon<MENU> {
    const MENU_ON_ACTIVATE: bool = MENU;

    fn id(&self) -> String {
        format!("agentally{}", self.want.key)
    }
    fn title(&self) -> String {
        format!("Agentally {}", self.want.key).trim_end().into()
    }
    fn category(&self) -> ksni::Category {
        ksni::Category::ApplicationStatus
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let font = self.font.as_ref().as_ref();
        SIZES
            .iter()
            .map(|&s| {
                let p = match &self.want.face {
                    Face::Mark(m) => draw::mark(m, s, font),
                    Face::More(n) => draw::more(*n, s, font),
                };
                ksni::Icon {
                    width: s as i32,
                    height: s as i32,
                    data: draw::argb(&p),
                }
            })
            .collect()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.want.tip.clone(),
            description: self.view.header.clone(),
            ..Default::default()
        }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        if let Some(h) = self.want.orca.clone() {
            show_orca(h);
        }
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        menu(&self.view, self.font.as_ref().as_ref())
    }
}

enum Live {
    Click(Handle<Icon<false>>),
    Menu(Handle<Icon<true>>),
}

impl Live {
    fn spawn(want: Want, view: Arc<View>, font: Arc<Option<FontVec>>) -> Result<Live, String> {
        Ok(if want.orca.is_some() {
            Live::Click(
                Icon { want, view, font }
                    .spawn()
                    .map_err(|e| e.to_string())?,
            )
        } else {
            Live::Menu(
                Icon { want, view, font }
                    .spawn()
                    .map_err(|e| e.to_string())?,
            )
        })
    }
    fn click(&self) -> bool {
        matches!(self, Live::Click(_))
    }
    fn set(&self, want: Want, view: Arc<View>) {
        match self {
            Live::Click(h) => h.update(|i| (i.want, i.view) = (want, view)),
            Live::Menu(h) => h.update(|i| (i.want, i.view) = (want, view)),
        };
    }
    fn close(self) {
        match self {
            Live::Click(h) => h.shutdown().wait(),
            Live::Menu(h) => h.shutdown().wait(),
        }
    }
}

/// The icons on the panel, keyed by [`Want::key`].
#[derive(Default)]
struct Icons(HashMap<String, Live>);

impl Icons {
    fn apply(&mut self, v: &Arc<View>, font: &Arc<Option<FontVec>>) {
        let wanted = wants(v);
        let keep: Vec<&str> = wanted.iter().map(|w| w.key.as_str()).collect();
        let gone: Vec<String> = self
            .0
            .keys()
            .filter(|k| !keep.contains(&k.as_str()))
            .cloned()
            .collect();
        for k in gone {
            if let Some(l) = self.0.remove(&k) {
                l.close();
            }
        }
        let mut added = false;
        for w in wanted {
            match self.0.remove(&w.key) {
                Some(l) if l.click() == w.orca.is_some() => {
                    l.set(w.clone(), v.clone());
                    self.0.insert(w.key, l);
                }
                old => {
                    if let Some(l) = old {
                        l.close();
                    }
                    let key = w.key.clone();
                    match Live::spawn(w, v.clone(), font.clone()) {
                        Ok(l) => {
                            self.0.insert(key, l);
                            added = true;
                        }
                        Err(e) => eprintln!("agentally-tray: cannot show an icon: {e}"),
                    }
                }
            }
        }
        if added && on_xfce() {
            // The panel lists a new item a moment after it appears.
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(1));
                xfce_order();
            });
        }
    }
}

fn on_xfce() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| d == "XFCE"))
}

/// The XFCE panel's tray lays its items out in the order of its
/// `known-items` setting, where each item it has not seen before goes to
/// the front, for good: agents would line up in reverse order of first
/// appearance. Sort this program's entries (IDs "agentally...") within the
/// places they already hold; everything else stays where the user has it.
/// The panel applies the change at once.
fn xfce_order() {
    let xfconf = |args: &[&str]| {
        std::process::Command::new("xfconf-query")
            .args(["-c", "xfce4-panel"])
            .args(args)
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    };
    let Some(props) = xfconf(&["-l"]) else {
        return;
    };
    for prop in props.lines().filter(|p| p.ends_with("/known-items")) {
        // "Value is an array with N items:", a blank line, then one per line.
        let Some(value) = xfconf(&["-p", prop]) else {
            continue;
        };
        let items: Vec<String> = value
            .lines()
            .skip(1)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect();
        let Some(sorted) = sort_ours(&items) else {
            continue;
        };
        let mut args = vec!["-p", prop, "-a"];
        for item in &sorted {
            args.extend(["-t", "string", "-s", item]);
        }
        if xfconf(&args).is_none() {
            eprintln!("agentally-tray: could not reorder the XFCE tray ({prop})");
        }
    }
}

/// `items` with this program's entries sorted among the places they hold,
/// or None when they already are. String order is the marks' order: the
/// overall "agentally" first, then 1-9, A-Z, a-z, then "~" (no ID, and
/// "+N").
fn sort_ours(items: &[String]) -> Option<Vec<String>> {
    let ours = |i: &String| i.starts_with("agentally");
    let mut mine: Vec<&String> = items.iter().filter(|i| ours(i)).collect();
    mine.sort();
    let mut mine = mine.into_iter();
    let out: Vec<String> = items
        .iter()
        .map(|i| {
            if ours(i) {
                mine.next().expect("same count").clone()
            } else {
                i.clone()
            }
        })
        .collect();
    (out != items).then_some(out)
}

/// One tray per user: a second would show every icon twice. An abstract
/// socket (Linux) named after the user is held while this process runs and
/// let go by the kernel when it ends, however it ends.
fn single_instance() -> Option<std::os::unix::net::UnixListener> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::fs::MetadataExt;
    let uid = std::fs::metadata("/proc/self")
        .map(|m| m.uid())
        .unwrap_or(0);
    let addr =
        std::os::unix::net::SocketAddr::from_abstract_name(format!("agentally-tray-{uid}")).ok()?;
    std::os::unix::net::UnixListener::bind_addr(&addr).ok()
}

pub fn main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("-h" | "--help") => {
            println!(
                "agentally-tray: tray icons for agentallyd on Linux desktops other than GNOME.\n\
                 One per agent (shape = which agent, colour = its state, ID inside), up to\n\
                 six, then \"+N\". Started at login (XDG autostart). `--demo` shows made-up\n\
                 agents instead of the daemon's."
            );
            return 0;
        }
        Some("-V" | "--version") => {
            println!("agentally-tray {}", env!("CARGO_PKG_VERSION"));
            return 0;
        }
        _ => {}
    }
    let demo = args.first().map(String::as_str) == Some("--demo");
    // Kept for the life of the process.
    let _instance = if demo {
        None
    } else {
        match single_instance() {
            Some(l) => Some(l),
            None => {
                eprintln!("agentally-tray is already running");
                return 0;
            }
        }
    };
    let font = Arc::new(draw::system_font());
    if font.is_none() {
        eprintln!("agentally-tray: no font from fc-match; the marks show no IDs");
    }
    let (tx, rx) = mpsc::channel();
    if demo {
        tx.send(view::demo()).expect("receiver is here");
    } else {
        std::thread::spawn(move || client::watch(tx));
    }
    let mut icons = Icons::default();
    let mut last: Option<View> = None;
    // The demo sends one snapshot and is done; the icons stay up.
    while let Ok(snap) = rx.recv() {
        let v = view::view(&snap);
        if last.as_ref() == Some(&v) {
            continue;
        }
        icons.apply(&Arc::new(v.clone()), &font);
        last = Some(v);
    }
    loop {
        std::thread::park();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn xfce_list_gets_our_entries_sorted_in_their_places() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let items = s(&[
            "agentally~~",
            "nm-applet",
            "agentally3",
            "agentally1",
            "x",
            "agentally",
        ]);
        assert_eq!(
            super::sort_ours(&items),
            Some(s(&[
                "agentally",
                "nm-applet",
                "agentally1",
                "agentally3",
                "x",
                "agentally~~"
            ]))
        );
        assert_eq!(
            super::sort_ours(&s(&["a", "agentally1", "b", "agentally2"])),
            None
        );
        // IDs past 9, and a session without one.
        let mut mixed = s(&["agentally~0", "agentallya", "agentallyA", "agentally9"]);
        mixed = super::sort_ours(&mixed).unwrap();
        assert_eq!(
            mixed,
            s(&["agentally9", "agentallyA", "agentallya", "agentally~0"])
        );
    }

    use super::*;
    use agentally_api::{AgentState, SessionInfo, Status};

    fn session(n: u32, agent: &str, orca: bool) -> SessionInfo {
        SessionInfo {
            n,
            mark: String::new(),
            agent: agent.into(),
            source: agent.into(),
            id: format!("s{n}"),
            state: AgentState::Working,
            cwd: Some(format!("/p/my_proj{n}")),
            orca: orca.then(|| format!("term-{n}")),
            pids: vec![],
            tty: None,
            updated_ms_ago: 0,
        }
    }

    fn online(sessions: Vec<SessionInfo>) -> view::Snapshot {
        view::Snapshot {
            running: true,
            status: Some(Status {
                connected: true,
                key_unit_online: Some(true),
                ..Status::default()
            }),
            sessions,
        }
    }

    #[test]
    fn an_icon_per_agent_keyed_by_id_then_more() {
        let v = view::view(&online(
            (1..=8).map(|n| session(n, "claude", n == 2)).collect(),
        ));
        let w = wants(&v);
        let keys: Vec<&str> = w.iter().map(|w| w.key.as_str()).collect();
        assert_eq!(keys, ["1", "2", "3", "4", "5", "6", "~~"]);
        assert_eq!(w[1].orca.as_deref(), Some("term-2"));
        assert_eq!(w[0].orca, None);
        assert_eq!(w[6].face, Face::More(2));
        assert_eq!(w[0].tip, "claude   my_proj1   working");
    }

    #[test]
    fn one_overall_icon_without_agents() {
        let w = wants(&view::view(&online(vec![])));
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].key, "");
        let w = wants(&view::view(&view::Snapshot::default()));
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn menu_labels_keep_underscores_and_list_every_agent() {
        assert_eq!(
            label("claude   my_proj   working"),
            "claude   my__proj   working"
        );
        let v = view::view(&online(vec![
            session(1, "claude", true),
            session(2, "pi", false),
        ]));
        let m: Vec<MenuItem<()>> = menu(&v, None);
        let labels: Vec<String> = m
            .iter()
            .filter_map(|i| match i {
                MenuItem::Standard(s) => Some(s.label.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(labels[0], "Keypad: connected");
        assert!(labels.contains(&"claude   my__proj1   working".to_string()));
        assert_eq!(labels.last().unwrap(), "Hide until next login");
    }
}
