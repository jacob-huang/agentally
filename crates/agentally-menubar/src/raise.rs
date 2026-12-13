//! Bringing an agent that is not in Orca to the front from the tray: the
//! window of the nearest of its processes (its terminal, editor...), as the
//! GNOME extension does. Of several windows of one process (a terminal that
//! runs all its windows from one process), the one whose title has the
//! agent's folder, else the one used last.
//!
//! - KDE Plasma (Wayland or X11): a KWin script, loaded over D-Bus. Wayland
//!   lets no other program raise windows, and KWin trusts its scripts.
//! - Sway and Hyprland: their own IPC, through `swaymsg` and `hyprctl`.
//! - Other X11 desktops (Cinnamon, XFCE, MATE...): the EWMH window list and
//!   an `_NET_ACTIVE_WINDOW` request marked as coming from a pager, which
//!   window managers honour.
//! - Other Wayland desktops: not done; the click opens the menu.

use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    KWin,
    Sway,
    Hyprland,
    X11,
}

/// How windows can be raised on this desktop, if at all.
pub fn way() -> Option<Way> {
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    if var("XDG_CURRENT_DESKTOP").split(':').any(|d| d == "KDE") {
        return Some(Way::KWin);
    }
    // Set by the compositor for everything it starts.
    if !var("SWAYSOCK").is_empty() {
        return Some(Way::Sway);
    }
    if !var("HYPRLAND_INSTANCE_SIGNATURE").is_empty() {
        return Some(Way::Hyprland);
    }
    // XDG_SESSION_TYPE can also be "tty" or unset (a program started from a
    // terminal or over SSH), so a Wayland display decides too.
    let wayland = var("XDG_SESSION_TYPE") == "wayland" || !var("WAYLAND_DISPLAY").is_empty();
    (!wayland && !var("DISPLAY").is_empty()).then_some(Way::X11)
}

/// Raise the window of `pids` (nearest first) in the background.
pub fn raise(pids: Vec<u32>, place: String) {
    std::thread::spawn(move || {
        if let Err(e) = raise_now(&pids, &place) {
            eprintln!("agentally-tray: cannot bring the agent's window to the front: {e}");
        }
    });
}

/// Raise the window of `pids` (nearest first) and wait for it. Says what
/// was done.
pub fn raise_now(pids: &[u32], place: &str) -> Result<String, String> {
    match way().ok_or("no way to raise windows on this desktop (this Wayland compositor)")? {
        Way::KWin => kwin(pids, place),
        Way::Sway => sway(pids, place),
        Way::Hyprland => hyprland(pids, place),
        Way::X11 => x11(pids, place),
    }
}

/// A window as far as choosing one goes.
#[derive(Debug, Clone, PartialEq)]
pub struct Win<T> {
    pub id: T,
    pub pid: u32,
    pub title: String,
    /// Higher: used more recently.
    pub recent: u32,
}

/// The window to raise: the nearest process that has one; of several, the
/// one whose title names the folder, else the most recent.
pub fn pick<'a, T>(wins: &'a [Win<T>], pids: &[u32], place: &str) -> Option<&'a Win<T>> {
    for &pid in pids {
        let mine: Vec<&Win<T>> = wins.iter().filter(|w| w.pid == pid).collect();
        if mine.len() == 1 {
            return Some(mine[0]);
        }
        if mine.len() > 1 {
            return mine
                .iter()
                .find(|w| !place.is_empty() && w.title.contains(place))
                .or_else(|| mine.iter().max_by_key(|w| w.recent))
                .copied();
        }
    }
    None
}

/// The KWin script: the same choice as [`pick`], in KWin's JavaScript (the
/// Plasma 6 API, with Plasma 5's names as a fallback). Stacking order stands
/// in for "used last".
pub fn kwin_script(pids: &[u32], place: &str) -> String {
    let pids = serde_json::to_string(pids).expect("numbers");
    // A JSON string is a JavaScript string literal, but for two line
    // separators older engines refuse inside one.
    let place = serde_json::to_string(place)
        .expect("a string")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    format!(
        r#"(function () {{
    const pids = {pids};
    const place = {place};
    const all = workspace.windowList ? workspace.windowList() : workspace.clientList();
    const order = workspace.stackingOrder || [];
    const wins = all.filter(w => w.normalWindow && !w.skipTaskbar);
    for (const pid of pids) {{
        const mine = wins.filter(w => w.pid === pid);
        if (!mine.length)
            continue;
        const w = (mine.length > 1 && place && mine.find(w => (w.caption || "").includes(place))) ||
            mine.sort((a, b) => order.indexOf(b) - order.indexOf(a))[0];
        if (w.minimized)
            w.minimized = false;
        if (workspace.windowList)
            workspace.activeWindow = w;
        else
            workspace.activeClient = w;
        return;
    }}
}})();
"#
    )
}

fn kwin(pids: &[u32], place: &str) -> Result<String, String> {
    const NAME: &str = "agentally-raise";
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let path = dir.join(format!("{NAME}.js"));
    std::fs::write(&path, kwin_script(pids, place))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let bus = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    // A script loaded under this name before (a click a moment ago).
    let _ = bus.call_method(
        Some("org.kde.KWin"),
        "/Scripting",
        Some("org.kde.kwin.Scripting"),
        "unloadScript",
        &(NAME,),
    );
    let id: i32 = bus
        .call_method(
            Some("org.kde.KWin"),
            "/Scripting",
            Some("org.kde.kwin.Scripting"),
            "loadScript",
            &(path.to_string_lossy().as_ref(), NAME),
        )
        .and_then(|m| m.body().deserialize())
        .map_err(|e| format!("KWin loadScript: {e}"))?;
    if id < 0 {
        return Err("KWin refused the script".into());
    }
    bus.call_method(
        Some("org.kde.KWin"),
        format!("/Scripting/Script{id}").as_str(),
        Some("org.kde.kwin.Script"),
        "run",
        &(),
    )
    .map_err(|e| format!("KWin run: {e}"))?;
    std::thread::sleep(Duration::from_millis(500));
    let _ = bus.call_method(
        Some("org.kde.KWin"),
        "/Scripting",
        Some("org.kde.kwin.Scripting"),
        "unloadScript",
        &(NAME,),
    );
    let _ = std::fs::remove_file(&path);
    Ok("asked KWin to raise it".into())
}

/// Runs a compositor's command-line tool; its standard output.
fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{cmd} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Sway's windows, from `swaymsg -t get_tree`: every node with a process,
/// tiled, floating or in the scratchpad.
pub fn sway_windows(tree: &serde_json::Value) -> Vec<Win<u64>> {
    fn walk(n: &serde_json::Value, out: &mut Vec<Win<u64>>) {
        if let (Some(id), Some(pid)) = (n["id"].as_u64(), n["pid"].as_u64()) {
            out.push(Win {
                id,
                pid: pid as u32,
                title: n["name"].as_str().unwrap_or_default().into(),
                recent: 0,
            });
        }
        for key in ["nodes", "floating_nodes"] {
            for c in n[key].as_array().into_iter().flatten() {
                walk(c, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(tree, &mut out);
    out
}

fn sway(pids: &[u32], place: &str) -> Result<String, String> {
    let tree: serde_json::Value = serde_json::from_str(&run("swaymsg", &["-r", "-t", "get_tree"])?)
        .map_err(|e| format!("swaymsg: {e}"))?;
    let wins = sway_windows(&tree);
    let w = pick(&wins, pids, place).ok_or("no window of the agent's processes")?;
    // Brings it out of the scratchpad, and to its workspace, too.
    run("swaymsg", &[&format!("[con_id={}] focus", w.id)])?;
    Ok(format!(
        "asked Sway to focus window {}, \"{}\" (process {})",
        w.id, w.title, w.pid
    ))
}

/// Hyprland's windows, from `hyprctl clients -j`; `focusHistoryID` 0 is the
/// one used last.
pub fn hyprland_windows(clients: &serde_json::Value) -> Vec<Win<String>> {
    clients
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["mapped"].as_bool() != Some(false))
        .filter_map(|c| {
            Some(Win {
                id: c["address"].as_str()?.into(),
                pid: u32::try_from(c["pid"].as_i64()?).ok()?,
                title: c["title"].as_str().unwrap_or_default().into(),
                recent: u32::MAX
                    - c["focusHistoryID"].as_i64().unwrap_or(0).clamp(0, 1 << 20) as u32,
            })
        })
        .collect()
}

fn hyprland(pids: &[u32], place: &str) -> Result<String, String> {
    let clients: serde_json::Value = serde_json::from_str(&run("hyprctl", &["clients", "-j"])?)
        .map_err(|e| format!("hyprctl: {e}"))?;
    let wins = hyprland_windows(&clients);
    let w = pick(&wins, pids, place).ok_or("no window of the agent's processes")?;
    run(
        "hyprctl",
        &["dispatch", "focuswindow", &format!("address:{}", w.id)],
    )?;
    Ok(format!(
        "asked Hyprland to focus window {}, \"{}\" (process {})",
        w.id, w.title, w.pid
    ))
}

fn x11(pids: &[u32], place: &str) -> Result<String, String> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, Window,
    };
    let e = |e: &dyn std::fmt::Display| e.to_string();
    let (conn, screen) = x11rb::connect(None).map_err(|x| e(&x))?;
    let root = conn.setup().roots[screen].root;
    let atom = |name: &str| -> Result<u32, String> {
        Ok(conn
            .intern_atom(false, name.as_bytes())
            .map_err(|x| e(&x))?
            .reply()
            .map_err(|x| e(&x))?
            .atom)
    };
    let (list, wm_pid, wm_name, utf8, user_time, state, skip, active) = (
        atom("_NET_CLIENT_LIST")?,
        atom("_NET_WM_PID")?,
        atom("_NET_WM_NAME")?,
        atom("UTF8_STRING")?,
        atom("_NET_WM_USER_TIME")?,
        atom("_NET_WM_STATE")?,
        atom("_NET_WM_STATE_SKIP_TASKBAR")?,
        atom("_NET_ACTIVE_WINDOW")?,
    );
    let prop = |w: Window, p: u32, ty: u32, len: u32| {
        conn.get_property(false, w, p, ty, 0, len)
            .ok()
            .and_then(|c| c.reply().ok())
    };
    let windows: Vec<Window> = prop(root, list, AtomEnum::WINDOW.into(), u32::MAX)
        .and_then(|r| r.value32().map(|v| v.collect()))
        .ok_or("no _NET_CLIENT_LIST: the window manager does not follow EWMH")?;
    let wins: Vec<Win<Window>> = windows
        .into_iter()
        .filter(|&w| {
            !prop(w, state, AtomEnum::ATOM.into(), 64)
                .and_then(|r| r.value32().map(|mut v| v.any(|a| a == skip)))
                .unwrap_or(false)
        })
        .filter_map(|w| {
            let pid = prop(w, wm_pid, AtomEnum::CARDINAL.into(), 1)?
                .value32()?
                .next()?;
            let title = prop(w, wm_name, utf8, 1024)
                .map(|r| String::from_utf8_lossy(&r.value).into_owned())
                .unwrap_or_default();
            let recent = prop(w, user_time, AtomEnum::CARDINAL.into(), 1)
                .and_then(|r| r.value32().and_then(|mut v| v.next()))
                .unwrap_or(0);
            Some(Win {
                id: w,
                pid,
                title,
                recent,
            })
        })
        .collect();
    let Some(w) = pick(&wins, pids, place) else {
        return Err("no window of the agent's processes".into());
    };
    // Source 2: a pager, which window managers obey without second-guessing
    // focus stealing. They also switch desktops and unminimize for it.
    let event = ClientMessageEvent::new(32, w.id, active, [2, 0, 0, 0, 0]);
    conn.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )
    .map_err(|x| e(&x))?;
    conn.flush().map_err(|x| e(&x))?;
    Ok(format!(
        "asked the window manager to raise {:#x}, \"{}\" (process {})",
        w.id, w.title, w.pid
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(id: u32, pid: u32, title: &str, recent: u32) -> Win<u32> {
        Win {
            id,
            pid,
            title: title.into(),
            recent,
        }
    }

    #[test]
    fn nearest_process_with_a_window_wins() {
        // pids: the agent, its shell, the terminal.
        let wins = [win(1, 30, "editor", 9), win(2, 20, "bash", 1)];
        assert_eq!(
            pick(&wins, &[10, 20, 30], "web-shop").map(|w| w.id),
            Some(2)
        );
        assert_eq!(pick(&wins, &[10, 11], "web-shop"), None);
    }

    #[test]
    fn of_one_process_s_windows_the_folder_then_the_latest() {
        let wins = [
            win(1, 7, "api-server: bash", 5),
            win(2, 7, "web-shop: claude", 1),
            win(3, 7, "notes", 9),
        ];
        assert_eq!(pick(&wins, &[7], "web-shop").map(|w| w.id), Some(2));
        assert_eq!(pick(&wins, &[7], "elsewhere").map(|w| w.id), Some(3));
        assert_eq!(pick(&wins, &[7], "").map(|w| w.id), Some(3));
    }

    #[test]
    fn sway_tree_gives_tiled_floating_and_scratchpad_windows() {
        let tree = serde_json::json!({
            "id": 1, "type": "root", "nodes": [
                {"id": 2, "type": "output", "nodes": [
                    {"id": 3, "type": "workspace", "nodes": [
                        {"id": 10, "pid": 500, "name": "web-shop - foot", "nodes": []}
                    ], "floating_nodes": [
                        {"id": 11, "pid": 501, "name": "float", "nodes": []}
                    ]}
                ]},
                {"id": 4, "type": "output", "name": "__i3", "nodes": [
                    {"id": 5, "type": "workspace", "name": "__i3_scratch", "nodes": [],
                     "floating_nodes": [{"id": 12, "pid": 502, "name": "hidden", "nodes": []}]}
                ]}
            ]
        });
        let wins = sway_windows(&tree);
        let ids: Vec<u64> = wins.iter().map(|w| w.id).collect();
        assert_eq!(ids, [10, 11, 12]);
        assert_eq!(pick(&wins, &[502], "").map(|w| w.id), Some(12));
    }

    #[test]
    fn hyprland_clients_rank_by_focus_history() {
        let clients = serde_json::json!([
            {"address": "0xa", "pid": 7, "title": "notes", "mapped": true, "focusHistoryID": 2},
            {"address": "0xb", "pid": 7, "title": "other", "mapped": true, "focusHistoryID": 0},
            {"address": "0xc", "pid": 7, "title": "gone", "mapped": false, "focusHistoryID": 1}
        ]);
        let wins = hyprland_windows(&clients);
        assert_eq!(wins.len(), 2);
        assert_eq!(pick(&wins, &[7], "").map(|w| w.id.as_str()), Some("0xb"));
        assert_eq!(
            pick(&wins, &[7], "notes").map(|w| w.id.as_str()),
            Some("0xa")
        );
    }

    #[test]
    fn kwin_script_carries_pids_and_an_escaped_folder() {
        let s = kwin_script(&[42, 7], "it's \"x\"\u{2028}");
        assert!(s.contains("const pids = [42,7];"));
        assert!(s.contains(r#"const place = "it's \"x\"\u2028";"#));
    }
}
