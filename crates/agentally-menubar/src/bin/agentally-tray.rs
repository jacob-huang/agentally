//! agentally-tray: tray icons for agentallyd on Linux desktops other than
//! GNOME (KDE Plasma, Cinnamon, XFCE, Waybar...): one per agent session, up
//! to six, then "+N". See the library's `tray` module.

fn main() {
    #[cfg(target_os = "linux")]
    std::process::exit(agentally_menubar::tray::main());
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("agentally-tray is for Linux; on macOS, agentally-menubar shows the same");
        std::process::exit(2);
    }
}
