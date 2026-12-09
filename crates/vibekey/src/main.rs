//! `vibekey`: command-line client for `vibekeyd`.

mod hooks;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use vibekey_api::{AgentState, Event, Message, Mode, Request, Status};

#[derive(Parser)]
#[command(version, about = "Client for the vibekeyd Vibe Key daemon")]
struct Args {
    /// Socket path (default: $XDG_RUNTIME_DIR/vibekey/vibekeyd.sock).
    #[arg(long, global = true)]
    socket: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Check that the daemon answers.
    Ping,
    /// Show receiver, key unit and battery state.
    Status {
        /// Print the raw JSON reply.
        #[arg(long)]
        json: bool,
    },
    /// Print events until interrupted.
    Monitor {
        /// Print the raw JSON lines.
        #[arg(long)]
        json: bool,
    },
    /// Hook entry point: reads the hook's JSON from stdin and reports the
    /// session state. Prints nothing and always exits 0 within ~100 ms.
    Hook {
        /// Agent that runs the hook (only `claude` so far).
        agent: String,
    },
    /// Set a session's state by hand (testing).
    Session {
        /// waiting, error, listening, working, done or idle; or `end`.
        state: String,
        #[arg(long, default_value = "manual")]
        source: String,
        #[arg(long, default_value = "manual")]
        id: String,
    },
    /// List agent sessions.
    Sessions,
    /// Manage the Claude Code hook entries in ~/.claude/settings.json.
    Hooks {
        #[command(subcommand)]
        action: HooksAction,
    },
}

#[derive(Subcommand)]
enum HooksAction {
    /// Print the JSON this tool would add.
    Print,
    /// Add (or refresh) the entries; other hooks are kept. Backs up the file.
    Install,
    /// Remove our entries. Backs up the file.
    Uninstall,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let path = args.socket.unwrap_or_else(vibekey_api::socket_path);
    if let Cmd::Hook { agent } = &args.cmd {
        run_hook(&path, agent);
        return ExitCode::SUCCESS;
    }
    match run(&path, args.cmd) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("vibekey: {e}");
            ExitCode::FAILURE
        }
    }
}

fn connect(path: &PathBuf, req: &Request) -> Result<(UnixStream, BufReader<UnixStream>), String> {
    let mut s = UnixStream::connect(path)
        .map_err(|e| format!("vibekeyd is not running ({}: {e})", path.display()))?;
    let mut line = serde_json::to_string(req).unwrap();
    line.push('\n');
    s.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    let r = BufReader::new(s.try_clone().map_err(|e| e.to_string())?);
    Ok((s, r))
}

fn read_msg(r: &mut BufReader<UnixStream>) -> Result<(String, Message), String> {
    let mut line = String::new();
    if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
        return Err("daemon closed the connection".into());
    }
    let msg = serde_json::from_str(line.trim_end()).map_err(|e| format!("bad reply: {e}"))?;
    Ok((line.trim_end().to_owned(), msg))
}

/// Best effort, silent, bounded: never slow down or fail the agent.
fn run_hook(path: &PathBuf, agent: &str) {
    let mut input = String::new();
    let _ = std::io::stdin().take(1 << 20).read_to_string(&mut input);
    let payload: serde_json::Value = serde_json::from_str(&input).unwrap_or_default();
    if agent != "claude" {
        return;
    }
    let event = payload.get("hook_event_name").and_then(|v| v.as_str()).unwrap_or("");
    let id = payload.get("session_id").and_then(|v| v.as_str()).unwrap_or("default").to_owned();
    let source = "claude".to_owned();
    let req = match hooks::claude_action(event, &payload) {
        hooks::HookAction::Update(state) => Request::SessionUpdate {
            source,
            id,
            state,
            cwd: payload.get("cwd").and_then(|v| v.as_str()).map(str::to_owned),
            event: Some(event.to_owned()),
        },
        hooks::HookAction::End => Request::SessionEnd { source, id },
        hooks::HookAction::Ignore => return,
    };
    if let Ok(mut s) = UnixStream::connect(path) {
        let _ = s.set_write_timeout(Some(Duration::from_millis(100)));
        let _ = s.set_read_timeout(Some(Duration::from_millis(100)));
        let mut line = serde_json::to_string(&req).unwrap_or_default();
        line.push('\n');
        if s.write_all(line.as_bytes()).is_ok() {
            // Wait briefly for the ack so the daemon has the update before we exit.
            let mut buf = [0u8; 64];
            let _ = s.read(&mut buf);
        }
    }
}

fn simple(path: &PathBuf, req: &Request) -> Result<Message, String> {
    let (s, mut r) = connect(path, req)?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok();
    Ok(read_msg(&mut r)?.1)
}

fn run(path: &PathBuf, cmd: Cmd) -> Result<(), String> {
    match cmd {
        Cmd::Hook { .. } => unreachable!("handled in main"),
        Cmd::Session { state, source, id } => {
            let req = if state == "end" {
                Request::SessionEnd { source, id }
            } else {
                let state = AgentState::parse(&state)
                    .ok_or_else(|| format!("unknown state {state:?} (waiting, error, listening, working, done, idle, end)"))?;
                Request::SessionUpdate { source, id, state, cwd: None, event: None }
            };
            match simple(path, &req)? {
                Message::Ok => {}
                other => return Err(format!("unexpected reply {other:?}")),
            }
        }
        Cmd::Sessions => match simple(path, &Request::Sessions)? {
            Message::Sessions { sessions } => {
                if sessions.is_empty() {
                    println!("no sessions");
                }
                for s in sessions {
                    println!(
                        "{:<9} {:<8} {:<38} {:>6.0}s ago  {}",
                        s.state.name(),
                        s.source,
                        s.id,
                        s.updated_ms_ago as f64 / 1000.0,
                        s.cwd.unwrap_or_default()
                    );
                }
            }
            other => return Err(format!("unexpected reply {other:?}")),
        },
        Cmd::Hooks { action } => {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let settings = hooks::settings_path();
            match action {
                HooksAction::Print => {
                    println!("{}", serde_json::to_string_pretty(&hooks::snippet(&exe)).unwrap());
                }
                HooksAction::Install => {
                    let (n, backup) = hooks::edit_settings(&settings, |v| hooks::install(v, &exe))?;
                    println!("installed {n} hook entries in {}", settings.display());
                    if let Some(b) = backup {
                        println!("backup: {}", b.display());
                    }
                }
                HooksAction::Uninstall => {
                    let (n, backup) = hooks::edit_settings(&settings, |v| Ok(hooks::uninstall(v)))?;
                    println!("removed {n} hook entries from {}", settings.display());
                    if let Some(b) = backup {
                        println!("backup: {}", b.display());
                    }
                }
            }
        }
        Cmd::Ping => {
            let (s, mut r) = connect(path, &Request::Ping)?;
            s.set_read_timeout(Some(Duration::from_secs(2))).ok();
            match read_msg(&mut r)?.1 {
                Message::Pong { protocol, daemon } => println!("vibekeyd {daemon} (protocol {protocol})"),
                other => return Err(format!("unexpected reply {other:?}")),
            }
        }
        Cmd::Status { json } => {
            let (s, mut r) = connect(path, &Request::Status)?;
            s.set_read_timeout(Some(Duration::from_secs(2))).ok();
            match read_msg(&mut r)? {
                (line, _) if json => println!("{line}"),
                (_, Message::Status { status }) => print_status(&status),
                (_, other) => return Err(format!("unexpected reply {other:?}")),
            }
        }
        Cmd::Monitor { json } => {
            let (_s, mut r) = connect(path, &Request::Subscribe)?;
            match read_msg(&mut r)?.1 {
                Message::Subscribed => {}
                other => return Err(format!("unexpected reply {other:?}")),
            }
            if !json {
                eprintln!("monitoring; press Ctrl-C to stop");
            }
            let t0 = Instant::now();
            loop {
                let (line, msg) = read_msg(&mut r)?;
                if json {
                    println!("{line}");
                } else if let Message::Event { event, .. } = msg {
                    println!("{:9.3}  {}", t0.elapsed().as_secs_f64(), describe(&event));
                }
            }
        }
    }
    Ok(())
}

fn describe(e: &Event) -> String {
    match e {
        Event::Button { button, pressed } => {
            let name = serde_json::to_value(button).unwrap();
            format!("{:<5} {}", name.as_str().unwrap_or("?"), if *pressed { "down" } else { "up" })
        }
        Event::Knob { delta } => format!("knob  {delta:+}"),
        Event::Agent { state } => format!("agent state → {}", state.name()),
        Event::Battery { battery } => format!(
            "battery {}% {} mV{}",
            battery.percent.map_or("?".into(), |p| p.to_string()),
            battery.millivolts,
            match battery.charging {
                Some(true) => ", charging",
                Some(false) => "",
                None => ", charging unknown",
            }
        ),
        Event::Device { connected, key_unit_online, mode } => {
            if !connected {
                "receiver disconnected".into()
            } else {
                format!("receiver connected, key unit {}, {}", online(*key_unit_online), mode_name(*mode))
            }
        }
    }
}

fn online(o: Option<bool>) -> &'static str {
    match o {
        Some(true) => "online",
        Some(false) => "offline",
        None => "unknown",
    }
}

fn mode_name(m: Option<Mode>) -> &'static str {
    match m {
        Some(Mode::Vendor) => "vendor mode",
        Some(Mode::Native) => "handed back to firmware",
        None => "no mode",
    }
}

fn print_status(s: &Status) {
    println!("daemon            {}", s.daemon);
    if !s.connected {
        println!("receiver          not connected");
        return;
    }
    let or = |v: &Option<String>| v.clone().unwrap_or_else(|| "?".into());
    println!("receiver          connected, serial {}, firmware {}", or(&s.serial), or(&s.receiver_firmware));
    println!("key unit          {}, firmware {}", online(s.key_unit_online), or(&s.key_unit_firmware));
    println!("mode              {}", mode_name(s.mode));
    if let Some(b) = s.battery {
        println!("battery           {}", describe(&Event::Battery { battery: b }).trim_start_matches("battery "));
    }
    println!("heartbeats sent   {}", s.heartbeats_sent);
    if let Some(ms) = s.last_echo_ms_ago {
        println!("last echo         {ms} ms ago");
    }
    if let Some(ms) = s.last_input_ms_ago {
        println!("last input        {:.1} s ago", ms as f64 / 1000.0);
    }
    if let Some(a) = s.agent_state {
        println!("agent state       {} ({} sessions)", a.name(), s.sessions);
    }
    if let Some(l) = s.lights {
        let name = |k: u8| match k {
            0 => "off",
            1 => "solid",
            2 => "breathe",
            _ => "?",
        };
        println!(
            "lights            key1 {}, key2 {}, key3 {}, knob {}{}",
            name(l[0]),
            name(l[1]),
            name(l[2]),
            name(l[3]),
            match s.lighting_mode {
                Some(2) | None => "",
                Some(0) => "  (mode Always Off: not driven)",
                Some(_) => "  (mode Always On: not driven)",
            }
        );
    }
    println!("subscribers       {}", s.subscribers);
}
