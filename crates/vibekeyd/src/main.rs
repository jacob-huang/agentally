use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use clap::Parser;
use vibekeyd::{device, engine::Config, hub::Hub, server};

/// Daemon for the Ulanzi AU05 Vibe Key: holds the receiver in vendor mode and
/// publishes key, knob, battery and device events on a local socket.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Hand control back to the firmware after this many seconds without
    /// input (saves the key unit's battery). 0 = never.
    #[arg(long, default_value_t = 300)]
    idle_handoff: u64,
    /// Heartbeat interval in milliseconds.
    #[arg(long, default_value_t = 800)]
    heartbeat_ms: u64,
    /// Socket path (default: $XDG_RUNTIME_DIR/vibekey/vibekeyd.sock).
    #[arg(long)]
    socket: Option<PathBuf>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let path = args.socket.unwrap_or_else(vibekey_api::socket_path);
    let listener = match server::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    eprintln!("listening on {}", path.display());

    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        if let Err(e) = signal_hook::flag::register(sig, stop.clone()) {
            eprintln!("cannot install signal handler: {e}");
            return ExitCode::FAILURE;
        }
    }

    let hub = Arc::new(Hub::new());
    {
        let hub = hub.clone();
        thread::spawn(move || server::serve(listener, hub));
    }

    let cfg = Config {
        heartbeat_interval: Duration::from_millis(args.heartbeat_ms.max(100)),
        idle_handoff: (args.idle_handoff > 0).then(|| Duration::from_secs(args.idle_handoff)),
        ..Config::default()
    };
    device::run(cfg, hub, stop);

    let _ = std::fs::remove_file(&path);
    eprintln!("stopped");
    ExitCode::SUCCESS
}
