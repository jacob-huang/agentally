use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use agentally_config::Config as UserConfig;
use agentallyd::{device, engine::Config, hub::Hub, log, server};
use clap::Parser;

/// The agentally daemon: drives the Ulanzi Vibekey AU05 keypad for your AI agents.
/// Holds the receiver in vendor mode, shows the agents' state on the LEDs,
/// turns key presses into actions, records dictation, and publishes key,
/// knob, battery and device events on a local socket. Runs as a user service
/// (`agentally setup` enables it); `agentally` is its command-line client.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Hand the keys back to the firmware after this many seconds without
    /// input, so the key unit can sleep. 0 = never. Overrides
    /// `device.idle_handoff_s` in the config.
    #[arg(long, value_name = "SECONDS")]
    idle_handoff: Option<u64>,
    /// Config file (default: $XDG_CONFIG_HOME/agentally/config.toml).
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
    /// Heartbeat interval in milliseconds.
    #[arg(long, value_name = "MS", default_value_t = 800)]
    heartbeat_ms: u64,
    /// Socket path (default: $XDG_RUNTIME_DIR/agentally/agentallyd.sock).
    #[arg(long, value_name = "PATH")]
    socket: Option<PathBuf>,
    /// Exit with 0 if macOS allows this program to post key events.
    #[cfg(target_os = "macos")]
    #[arg(long, hide = true)]
    check_access: bool,
}

fn main() -> ExitCode {
    let args = Args::parse();
    #[cfg(target_os = "macos")]
    if args.check_access {
        return if agentallyd::keyboard::allowed() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    for line in agentally_config::migrate_from_vibekey() {
        log!("{line}");
    }
    let path = args.socket.unwrap_or_else(agentally_api::socket_path);
    let listener = match server::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            log!("cannot listen on {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    log!("listening on {}", path.display());
    // Started again after a quit: the menus show again.
    let _ = std::fs::remove_file(agentally_api::quit_marker(&path));

    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        if let Err(e) = signal_hook::flag::register(sig, stop.clone()) {
            log!("cannot install signal handler: {e}");
            return ExitCode::FAILURE;
        }
    }

    let config_path = args.config.or_else(agentally_config::default_path);
    let user_config = match config_path.as_deref().map(UserConfig::load) {
        Some(Ok(c)) => c,
        Some(Err(e)) => {
            // Start anyway so the device keeps working; status shows the error.
            log!("config not applied, using built-in defaults: {e}");
            UserConfig::builtin()
        }
        None => UserConfig::builtin(),
    };
    if let Some(p) = &config_path {
        if p.exists() {
            log!("config loaded from {}", p.display());
        }
    }
    let hub = Arc::new(Hub::new(user_config));
    {
        let hub = hub.clone();
        thread::spawn(move || server::serve(listener, hub));
    }
    agentallyd::orca::spawn(hub.clone());
    agentallyd::updates::spawn(hub.clone());
    #[cfg(target_os = "macos")]
    agentallyd::focus_macos::spawn(hub.clone());

    let cfg = Config {
        heartbeat_interval: Duration::from_millis(args.heartbeat_ms.max(100)),
        ..Config::default()
    };
    let settings = device::Settings {
        config_path,
        idle_handoff_override: args
            .idle_handoff
            .map(|s| (s > 0).then(|| Duration::from_secs(s))),
    };
    #[cfg(target_os = "macos")]
    for line in agentallyd::hidutil::clear_leftovers(agentallyd::hidutil::run) {
        log!("{line}");
    }
    device::run(cfg, hub, stop, settings);

    let _ = std::fs::remove_file(&path);
    log!("stopped");
    // launchd starts the daemon again only after a failure.
    #[cfg(target_os = "macos")]
    if agentallyd::keyboard::RESTART.load(std::sync::atomic::Ordering::Relaxed) {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
