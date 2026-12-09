//! `vibekey`: command-line client for `vibekeyd`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use vibekey_api::{Event, Message, Mode, Request, Status};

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
}

fn main() -> ExitCode {
    let args = Args::parse();
    let path = args.socket.unwrap_or_else(vibekey_api::socket_path);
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

fn run(path: &PathBuf, cmd: Cmd) -> Result<(), String> {
    match cmd {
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
    println!("subscribers       {}", s.subscribers);
}
