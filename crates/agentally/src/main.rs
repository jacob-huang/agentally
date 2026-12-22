//! `agentally`: command-line client for `agentallyd`.

mod config_guide;
mod config_summary;
mod configure;
mod device;
mod fix;
mod fix_lights;
mod hookreport;
mod hooks;
mod lifecycle;
#[cfg(target_os = "linux")]
mod pair_linux;
mod presstest;
mod remove_device;
mod setup_device;
mod terminal;
mod update;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use agentally_api::{AgentState, Event, Message, Mode, Request, Status, TESTED_FIRMWARE};
use clap::{Parser, Subcommand};

/// Agentally: your AI coding agents on a keypad.
/// Talks to agentallyd, the daemon that drives the Ulanzi Vibekey AU05 keypad: agent
/// state on its LEDs, the knob to the agent that needs you, voice dictation.
/// `agentally <command> --help` shows a command's options.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Socket path (default: $XDG_RUNTIME_DIR/agentally/agentallyd.sock).
    #[arg(
        long,
        global = true,
        value_name = "PATH",
        help_heading = "Global options"
    )]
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
    /// For `agentally setup`: wait for one press on the keypad (exit 0), none in
    /// time (1), or skipped (2).
    #[command(hide = true)]
    PressTest {
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
    /// Print events until interrupted.
    Monitor {
        /// Print the raw JSON lines.
        #[arg(long)]
        json: bool,
    },
    /// Report an agent hook event; the agents' hooks call this.
    /// Reads the hook's JSON from stdin and reports the session state to
    /// agentallyd. Prints nothing and always exits 0 within about 100 ms.
    Hook {
        /// Agent name; selects the `[hooks.<agent>]` table in the config.
        agent: String,
        /// Event name, if the agent does not put `hook_event_name` in the JSON.
        #[arg(long)]
        event: Option<String>,
    },
    /// Set a session's state by hand, for testing the lights.
    Session {
        /// waiting, error, listening, working, done or idle; or `end`.
        state: String,
        /// Who reports it, as shown by `agentally sessions`.
        #[arg(long, default_value = "manual")]
        source: String,
        /// Session id; the same id updates the same session.
        #[arg(long, default_value = "manual")]
        id: String,
    },
    /// List agent sessions: state, why (the hook event in words) and how
    /// long ago.
    Sessions {
        /// As JSON, every field (ids, the hook event, processes).
        #[arg(long)]
        json: bool,
    },
    /// Show the key table stored on the keypad: what each control types when
    /// agentallyd is not driving the keys. Read-only; agentallyd never
    /// writes it.
    Keys {
        /// Read it from the device again first (e.g. after Ulanzi Studio
        /// changed it on another computer).
        #[arg(long)]
        refresh: bool,
    },
    /// Tell agentallyd which application has the focus, for `[profiles]`.
    /// The GNOME Shell extension and macOS do this by themselves; use this on
    /// other desktops (from a window-manager hook) or to try a profile. No
    /// argument: no application (the base bindings).
    Focus {
        /// Application id or window class, e.g. `firefox`.
        app: Option<String>,
        /// More names to match profiles against.
        #[arg(long = "name")]
        names: Vec<String>,
    },
    /// Change voice input settings until agentallyd restarts.
    Voice {
        #[command(subcommand)]
        action: VoiceAction,
    },
    /// Add, check or remove the agent hooks, which report agent state to
    /// agentallyd: entries in Claude Code's ~/.claude/settings.json and
    /// Codex's ~/.codex/hooks.json, and an extension in pi's
    /// ~/.pi/agent/extensions.
    Hooks {
        #[command(subcommand)]
        action: HooksAction,
    },
    /// Set agentally up for your user; safe to run again.
    /// Starts the daemon at login, adds the agent hooks (Claude Code, Codex,
    /// pi) where those agents are installed, turns on the GNOME extension,
    /// downloads a speech model and starts local speech-to-text, then runs
    /// the checks.
    Setup {
        /// Skip local speech-to-text.
        #[arg(long)]
        no_voice: bool,
        /// Skip the agent hooks.
        #[arg(long)]
        no_hooks: bool,
        /// Skip the GNOME extension.
        #[arg(long)]
        no_gnome: bool,
        /// Whisper model to download and use, e.g. base.en or large-v3-turbo
        /// [default: the one set up before, else small.en].
        #[arg(long, value_name = "NAME")]
        model: Option<String>,
    },
    /// Check an installed agentally: services, keypad, hooks, voice.
    Check,
    /// Get agentally working again with your coding agent: opens it in a
    /// terminal, asked to find the root cause of what agentally reports (and
    /// what you describe), propose a fix, wait for your OK, apply it and
    /// check it. "Fix with …" in the menus does the same.
    Fix {
        /// What is wrong, in your words (optional).
        what: Vec<String>,
        /// Print the guide the agent follows, with what is wrong now.
        #[arg(long, conflicts_with = "what")]
        guide: bool,
    },
    /// Quit agentally until the next login, as "Quit agentally" in the
    /// menus does: stops agentallyd and the speech-to-text server and closes
    /// the menus. The keypad keeps working with its own keys.
    Stop,
    /// Start agentally again after a quit without logging in again; also
    /// brings back tray icons hidden until the next login. On Linux the
    /// "Agentally" entry in the app list does the same.
    Start,
    /// Remove agentally from this computer: its hooks in Claude Code, Codex
    /// and pi (other hooks stay, each file backed up), the GNOME extension,
    /// the services, on macOS the app with its login agents, signing keychain
    /// and permissions, and on Linux the package (asks for your password).
    Uninstall {
        /// Also delete your settings, logs and speech models.
        #[arg(long)]
        all: bool,
        /// Do not ask first.
        #[arg(long, short)]
        yes: bool,
    },
    /// For lights that stay dark although the keypad works: tries the known
    /// software fixes one at a time, asking after each whether the lights
    /// are back, and saves what the keypad reported. Run this before
    /// turning the keypad off and on (with its charging cable unplugged).
    FixLights,
    /// Show or change the settings stored on the keypad: noise reduction,
    /// standby and sleep delays, lights mode and brightness. They go with
    /// the keypad to other computers.
    /// No arguments: show them.
    Device {
        /// Print the raw JSON reply.
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        action: Option<DeviceAction>,
    },
    /// Install the latest release, after asking.
    Update {
        /// Only say whether there is a newer release.
        #[arg(long)]
        check: bool,
        /// With --check: print JSON.
        #[arg(long, requires = "check")]
        json: bool,
        /// Do not ask.
        #[arg(long, short)]
        yes: bool,
        /// Report the result as a desktop notification.
        #[arg(long, hide = true)]
        notify: bool,
    },
    /// Show, create or check the config file: bindings, gestures, LED
    /// patterns, hook mapping and timings. agentallyd reloads it within a
    /// second of saving.
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
}

#[derive(Subcommand)]
enum DeviceAction {
    /// List the devices agentally knows, and which one it drives.
    List {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Drive this device (au05, siri_remote, picokey), or `auto`: whichever present
    /// device was used last.
    Use { device: String },
    /// Set up a device: pair it if it needs it (the Siri Remote), make it
    /// the active one, and wait for its first press. au05 runs
    /// `agentally setup`.
    Setup {
        device: String,
        /// Run it in a new terminal window (from the menus).
        #[arg(long)]
        window: bool,
        /// Wait for Enter before exiting (in its own window).
        #[arg(long, hide = true)]
        pause: bool,
    },
    /// Take a set-up device off this computer (au05, siri_remote, picokey), so it
    /// can be set up on another one: unpair it (on macOS through Bluetooth
    /// settings) and switch to another device if it was active.
    Remove {
        device: String,
        /// Do not ask.
        #[arg(long, short)]
        yes: bool,
        /// Run it in a new terminal window (from the menus).
        #[arg(long)]
        window: bool,
        /// Wait for Enter before exiting (in its own window).
        #[arg(long, hide = true)]
        pause: bool,
    },
    /// Change one setting on the keypad, then read it back.
    /// A value it already has is not written again.
    Set {
        #[arg(value_enum)]
        setting: device::Setting,
        /// on or off; a duration such as 300, 5m, 2h or never; active, on or
        /// off; or 0 to 20, matching the setting.
        value: String,
    },
}

#[derive(Subcommand)]
enum ConfigAction {
    /// Print the config file location.
    Path,
    /// Write the commented default config to the config location.
    Init {
        /// Overwrite an existing file (a backup is kept).
        #[arg(long)]
        force: bool,
    },
    /// Print the effective config: built-in defaults plus your file.
    Show,
    /// Validate your file without touching the daemon.
    Check {
        /// Print the result as JSON (for scripts and coding agents), with
        /// whether the running agentallyd applied the file. Exits 1 if the
        /// file is invalid.
        #[arg(long)]
        json: bool,
    },
    /// Print the commented built-in defaults.
    Defaults,
    /// How to configure agentally, written for coding agents, with this
    /// computer's current setup. Start with: "Run `agentally config guide`
    /// and help me set up my Ulanzi Vibekey AU05 keypad."
    Guide,
    /// Open the config file in the desktop's text editor, creating it (with
    /// no settings, only comments) if there is none.
    Edit,
    /// The settings in effect, in words: what each key and knob gesture
    /// does, per-application profiles, lights, voice and timing; your own
    /// settings are marked "(yours)".
    Summary {
        /// Open it in a new terminal window ("Show settings…" in the menus).
        #[arg(long)]
        window: bool,
        /// Wait for Enter before exiting (in its own window).
        #[arg(long, hide = true)]
        pause: bool,
        /// Show this device's layout (au05, siri_remote, picokey); default: the
        /// active one.
        #[arg(long)]
        device: Option<String>,
    },
    /// Open your coding agent in a terminal, asked to help you configure
    /// agentally ("Configure with …" in the menus): the one you chose, else
    /// the one you used last, else the first installed.
    Agent {
        /// Open this agent (claude, codex, pi, gemini, qwen) and remember it.
        name: Option<String>,
        /// Remember this agent for next time, without opening it.
        #[arg(long, value_name = "NAME", conflicts_with_all = ["name", "list", "fix"])]
        choose: Option<String>,
        /// List the agents installed here; * marks the one it opens.
        #[arg(long)]
        list: bool,
        /// With --list: as JSON.
        #[arg(long, requires = "list")]
        json: bool,
        /// Ask it to fix the error that keeps your config file from applying.
        #[arg(long)]
        fix: bool,
    },
}

#[derive(Subcommand)]
enum VoiceAction {
    /// Show or switch where dictation goes.
    /// Lasts until agentallyd restarts. Bindings with their own `deliver`
    /// are not affected.
    Deliver {
        /// type, orca, command, or default (back to voice.deliver in the
        /// config). No value: show the current one.
        mode: Option<String>,
    },
}

#[derive(Subcommand)]
enum HooksAction {
    /// Print the hook entries an install would add.
    Print {
        /// Which agent's hooks.
        #[arg(value_enum, default_value = "claude")]
        agent: hooks::Agent,
    },
    /// Add or refresh our hooks; other hooks stay.
    /// The agent's settings file is backed up first.
    Install {
        /// Which agent's hooks.
        #[arg(value_enum, default_value = "claude")]
        agent: hooks::Agent,
    },
    /// Show whether each agent on this computer has our hooks, and when
    /// they last reported: one line per agent found.
    Status {
        /// As JSON.
        #[arg(long)]
        json: bool,
        /// As `agentally check` lines; exits with the number of failures.
        #[arg(long, hide = true, conflicts_with = "json")]
        check: bool,
    },
    /// Remove our hooks; other hooks stay.
    /// The agent's settings file is backed up first.
    Uninstall {
        /// Which agent's hooks.
        #[arg(value_enum, default_value = "claude")]
        agent: hooks::Agent,
    },
}

fn main() -> ExitCode {
    let args = Args::parse();
    let path = args.socket.unwrap_or_else(agentally_api::socket_path);
    if let Cmd::Hook { agent, event } = &args.cmd {
        run_hook(&path, agent, event.as_deref());
        return ExitCode::SUCCESS;
    }
    for line in agentally_config::migrate_from_vibekey() {
        eprintln!("agentally: {line}");
    }
    match run(&path, args.cmd) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("agentally: {e}");
            ExitCode::FAILURE
        }
    }
}

pub(crate) fn connect(
    path: &PathBuf,
    req: &Request,
) -> Result<(UnixStream, BufReader<UnixStream>), String> {
    let mut s = UnixStream::connect(path)
        .map_err(|e| format!("agentallyd is not running ({}: {e})", path.display()))?;
    let mut line = serde_json::to_string(req).unwrap();
    line.push('\n');
    s.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    let r = BufReader::new(s.try_clone().map_err(|e| e.to_string())?);
    Ok((s, r))
}

pub(crate) fn read_msg(r: &mut BufReader<UnixStream>) -> Result<(String, Message), String> {
    let mut line = String::new();
    if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
        return Err("daemon closed the connection".into());
    }
    let msg = serde_json::from_str(line.trim_end()).map_err(|e| format!("bad reply: {e}"))?;
    Ok((line.trim_end().to_owned(), msg))
}

/// Best effort, silent, bounded: never slow down or fail the agent.
/// The daemon maps the event to a state with its `[hooks.<agent>]` table.
fn run_hook(path: &PathBuf, agent: &str, event: Option<&str>) {
    let mut input = String::new();
    let _ = std::io::stdin().take(1 << 20).read_to_string(&mut input);
    let payload: serde_json::Value = serde_json::from_str(&input).unwrap_or_default();
    let field = |k: &str| payload.get(k).and_then(|v| v.as_str()).map(str::to_owned);
    let Some(event) = event
        .map(str::to_owned)
        .or_else(|| field("hook_event_name"))
    else {
        return;
    };
    let noted = match &field("notification_type") {
        Some(d) => format!("{event}:{d}"),
        None => event.clone(),
    };
    let req = Request::Hook {
        agent: agent.to_owned(),
        event,
        // Copilot's notification payload is camelCase.
        session_id: field("session_id")
            .or_else(|| field("sessionId"))
            .unwrap_or_else(|| "default".into()),
        cwd: field("cwd"),
        // Claude Code's and most others' tool_name; Copilot's toolName.
        tool: field("tool_name").or_else(|| field("toolName")),
        // Claude Code's notification_type; the plugins' detail; whether
        // Copilot's ErrorOccurred is one it recovers from.
        detail: field("notification_type")
            .or_else(|| field("detail"))
            .or_else(|| {
                payload
                    .get("recoverable")
                    .and_then(serde_json::Value::as_bool)
                    .map(|r| if r { "recoverable" } else { "fatal" }.to_owned())
            }),
        orca: std::env::var("ORCA_TERMINAL_HANDLE")
            .ok()
            .filter(|h| !h.is_empty())
            .map(|handle| agentally_api::OrcaTerminal {
                handle,
                cli: std::env::var("ORCA_CLI_COMMAND")
                    .ok()
                    .filter(|c| !c.is_empty()),
            }),
    };
    let mut delivered = false;
    if let Ok(mut s) = UnixStream::connect(path) {
        let _ = s.set_write_timeout(Some(Duration::from_millis(100)));
        let _ = s.set_read_timeout(Some(Duration::from_millis(100)));
        let mut line = serde_json::to_string(&req).unwrap_or_default();
        line.push('\n');
        if s.write_all(line.as_bytes()).is_ok() {
            delivered = true;
            // Wait briefly for the ack so the daemon has the update before we exit.
            let mut buf = [0u8; 64];
            let _ = s.read(&mut buf);
        }
    }
    // For `agentally hooks status`: installed hooks that never run are
    // invisible otherwise.
    hookreport::record(agent, &noted, delivered);
    // An update reaches pi's and opencode's plugin files this way.
    if noted == "session_start" {
        if let (Ok(a), Ok(exe)) = (
            <hooks::Agent as clap::ValueEnum>::from_str(agent, true),
            std::env::current_exe(),
        ) {
            hooks::refresh_plugin(a, &exe);
        }
    }
}

pub(crate) fn simple(path: &PathBuf, req: &Request) -> Result<Message, String> {
    let (s, mut r) = connect(path, req)?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok();
    Ok(read_msg(&mut r)?.1)
}

fn run(path: &PathBuf, cmd: Cmd) -> Result<(), String> {
    match cmd {
        Cmd::Hook { .. } => unreachable!("handled in main"),
        Cmd::Config { action } => config_cmd(path, action)?,
        Cmd::Keys { refresh } => keys_cmd(path, refresh)?,
        Cmd::Focus { app, names } => {
            match simple(
                path,
                &Request::Focus {
                    app: app.unwrap_or_default(),
                    names,
                },
            )? {
                Message::Ok => {}
                Message::Error { message } => return Err(message),
                other => return Err(format!("unexpected reply {other:?}")),
            }
            if let Message::Status { status } = simple(path, &Request::Status)? {
                println!("{}", profile_line(&status));
            }
        }
        Cmd::Voice {
            action: VoiceAction::Deliver { mode },
        } => {
            if let Some(mode) = mode {
                match simple(path, &Request::VoiceDeliver { mode })? {
                    Message::Ok => {}
                    Message::Error { message } => return Err(message),
                    other => return Err(format!("unexpected reply {other:?}")),
                }
            }
            match simple(path, &Request::Status)? {
                Message::Status { status } => println!(
                    "dictation delivery: {}{}",
                    status.voice_deliver.as_deref().unwrap_or("?"),
                    if status.voice_deliver_switched {
                        " (switched at runtime; `default` returns to the config)"
                    } else {
                        " (from the config)"
                    }
                ),
                other => return Err(format!("unexpected reply {other:?}")),
            }
        }
        Cmd::Session { state, source, id } => {
            let req = if state == "end" {
                Request::SessionEnd { source, id }
            } else {
                let state = AgentState::parse(&state)
                    .ok_or_else(|| format!("unknown state {state:?} (waiting, error, listening, working, done, idle, end)"))?;
                Request::SessionUpdate {
                    source,
                    id,
                    state,
                    cwd: None,
                    event: None,
                }
            };
            match simple(path, &req)? {
                Message::Ok => {}
                other => return Err(format!("unexpected reply {other:?}")),
            }
        }
        Cmd::Sessions { json: true } => match simple(path, &Request::Sessions)? {
            Message::Sessions { sessions } => {
                println!("{}", serde_json::to_string_pretty(&sessions).unwrap());
            }
            other => return Err(format!("unexpected reply {other:?}")),
        },
        Cmd::Sessions { json: false } => match simple(path, &Request::Sessions)? {
            Message::Sessions { sessions } => {
                if sessions.is_empty() {
                    println!("no sessions");
                }
                let mut sessions = sessions;
                // By number, as in the top bar; agentally's own (0) last.
                sessions.sort_by_key(|s| (s.n == 0, s.n));
                for s in sessions {
                    // The one character shown in the top bar, as reported
                    // or worked out for an older daemon.
                    let n = match (s.mark.is_empty(), agentally_api::session_mark(s.n)) {
                        (false, _) => s.mark.clone(),
                        (true, Some(c)) => c.to_string(),
                        (true, None) => "-".into(),
                    };
                    // The kind, and the source when they differ (Orca's view).
                    let who = if s.agent.is_empty() || s.agent == s.source {
                        s.source.clone()
                    } else {
                        format!("{}/{}", s.agent, s.source)
                    };
                    // Columns 1-3 stay single words, for scripts (check.sh).
                    println!(
                        "{n:>1}  {:<9} {:<12} {:<11} {:<30} {}{}",
                        s.state.name(),
                        who,
                        agentally_api::ago(s.updated_ms_ago),
                        s.reason.as_deref().unwrap_or("-"),
                        s.cwd.unwrap_or_default(),
                        s.orca.map(|h| format!("  [orca {h}]")).unwrap_or_default()
                    );
                }
            }
            other => return Err(format!("unexpected reply {other:?}")),
        },
        Cmd::Hooks { action } => {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            match action {
                HooksAction::Print { agent } if agent.plugin() => {
                    print!("{}", hooks::plugin_text(agent, &exe));
                }
                HooksAction::Print { agent } => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&hooks::snippet(agent, &exe)).unwrap()
                    );
                }
                HooksAction::Install { agent } if agent.plugin() => {
                    if agent == hooks::Agent::Opencode {
                        match hooks::opencode_version() {
                            // Dev builds say 0.0.0.
                            Some(v) if v < hooks::OPENCODE_MIN && v != (0, 0, 0) => {
                                let (a, b, c) = hooks::OPENCODE_MIN;
                                return Err(format!(
                                    "opencode {}.{}.{} would not start with agentally's plugin; update it to {a}.{b}.{c} or later (opencode upgrade) and run this again",
                                    v.0, v.1, v.2
                                ));
                            }
                            Some(_) => {}
                            None => {
                                return Err(
                                    "cannot run opencode --version: the plugin is written only for an opencode that loads it (1.18.29 or later)".into(),
                                )
                            }
                        }
                    }
                    let path = agent.settings_path();
                    let wrote = hooks::install_plugin(agent, &path, &exe)?;
                    println!(
                        "{} {}",
                        if wrote {
                            "wrote"
                        } else {
                            "already up to date:"
                        },
                        path.display()
                    );
                    if wrote {
                        println!(
                            "{}",
                            match agent {
                                hooks::Agent::Pi => "pi loads it at its next start, or type /reload in a running pi.",
                                _ => "opencode loads it at its next start.",
                            }
                        );
                    }
                }
                HooksAction::Install { agent } => {
                    let settings = agent.settings_path();
                    let (n, backup) =
                        hooks::edit_settings(&settings, |v| hooks::install(agent, v, &exe))?;
                    println!("installed {n} hook entries in {}", settings.display());
                    if let Some(b) = backup {
                        println!("backup: {}", b.display());
                    }
                    if agent == hooks::Agent::Codex {
                        println!("Codex runs new hooks only once trusted: in Codex, type /hooks and trust the agentally ones (once).");
                    }
                }
                HooksAction::Status { json, check: false } => hookreport::status(json),
                HooksAction::Status { check: true, .. } => {
                    let problems = match simple(path, &Request::Status) {
                        Ok(Message::Status { status }) => status.problems,
                        _ => vec![],
                    };
                    let fails = hookreport::check_print(&problems);
                    std::process::exit(i32::from(fails));
                }
                HooksAction::Uninstall { agent } if agent.plugin() => {
                    let path = agent.settings_path();
                    if hooks::uninstall_plugin(agent, &path)? {
                        println!("removed {}", path.display());
                    } else {
                        println!("no agentally plugin at {}", path.display());
                    }
                }
                HooksAction::Uninstall { agent } => {
                    let settings = agent.settings_path();
                    let mut empty = false;
                    let (n, backup) = hooks::edit_settings(&settings, |v| {
                        let n = hooks::uninstall(agent, v);
                        empty = hooks::left_empty(agent, v);
                        Ok(n)
                    })?;
                    if empty {
                        // A file of ours with nothing left in it, and its backup.
                        let _ = std::fs::remove_file(&settings);
                        if let Some(b) = &backup {
                            let _ = std::fs::remove_file(b);
                        }
                        println!("removed {}", settings.display());
                    } else {
                        println!("removed {n} hook entries from {}", settings.display());
                        if let Some(b) = backup {
                            println!("backup: {}", b.display());
                        }
                    }
                }
            }
        }
        Cmd::Setup {
            no_voice,
            no_hooks,
            no_gnome,
            model,
        } => {
            let mut args: Vec<String> = model
                .into_iter()
                .flat_map(|m| ["--model".into(), m])
                .collect();
            for (on, flag) in [
                (no_voice, "--no-voice"),
                (no_hooks, "--no-hooks"),
                (no_gnome, "--no-gnome"),
            ] {
                if on {
                    args.push(flag.into());
                }
            }
            return update::script("setup.sh", &args);
        }
        Cmd::Check => return update::script("check.sh", &[]),
        Cmd::PressTest { timeout } => {
            std::process::exit(presstest::run(path, timeout)?.into());
        }
        Cmd::Fix { what, guide } => {
            let config = agentally_config::default_path()
                .ok_or("cannot work out the config location (no HOME)")?;
            if guide {
                print!("{}", fix::guide(path, &config));
            } else {
                let said = what.join(" ");
                fix::run(path, &config, Some(&said))?;
            }
        }
        Cmd::Stop => return lifecycle::stop(path),
        Cmd::Start => return lifecycle::start(path),
        Cmd::Uninstall { all, yes } => {
            let args: Vec<String> = [(all, "--all"), (yes, "--yes")]
                .into_iter()
                .filter(|(on, _)| *on)
                .map(|(_, flag)| flag.into())
                .collect();
            return update::script("uninstall.sh", &args);
        }
        Cmd::FixLights => return fix_lights::run(path),
        Cmd::Device { json, action } => {
            return match action {
                Some(DeviceAction::List { json }) => device::list(path, json),
                Some(DeviceAction::Use { device }) => device::use_device(path, &device),
                Some(DeviceAction::Setup {
                    device,
                    window: true,
                    ..
                }) => setup_device::window(path, &device),
                Some(DeviceAction::Setup { device, pause, .. }) => {
                    setup_device::run(path, &device, pause)
                }
                Some(DeviceAction::Remove {
                    device,
                    window: true,
                    ..
                }) => remove_device::window(path, &device),
                Some(DeviceAction::Remove {
                    device, yes, pause, ..
                }) => remove_device::run(path, &device, yes, pause),
                Some(DeviceAction::Set { setting, value }) => {
                    device::run(path, Some((setting, value)), json)
                }
                None => device::run(path, None, json),
            };
        }
        Cmd::Update {
            check: true, json, ..
        } => return update::check(json),
        Cmd::Update { yes, notify, .. } => return update::update(yes, notify),
        Cmd::Ping => {
            let (s, mut r) = connect(path, &Request::Ping)?;
            s.set_read_timeout(Some(Duration::from_secs(2))).ok();
            match read_msg(&mut r)?.1 {
                Message::Pong {
                    protocol, daemon, ..
                } => {
                    println!("agentallyd {daemon} (API {protocol})")
                }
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
                Message::Subscribed { .. } => {}
                other => return Err(format!("unexpected reply {other:?}")),
            }
            if !json {
                eprintln!("monitoring; press Ctrl-C to stop");
            }
            let t0 = Instant::now();
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
                    return Err("daemon closed the connection".into());
                }
                let line = line.trim_end();
                if json {
                    println!("{line}");
                // An event this version does not know (a newer daemon) is
                // skipped.
                } else if let Ok(Message::Event { event, .. }) = serde_json::from_str(line) {
                    if shown_in_monitor(&event) {
                        println!("{:9.3}  {}", t0.elapsed().as_secs_f64(), describe(&event));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Whether `agentally monitor` (without `--json`) prints an event. The
/// AU05's `control*` events repeat its `button`, `knob` and `gesture` ones.
fn shown_in_monitor(e: &Event) -> bool {
    match e {
        Event::Control { device, .. }
        | Event::ControlTurn { device, .. }
        | Event::ControlGesture { device, .. } => device != agentally_api::devices::AU05.id,
        _ => true,
    }
}

fn describe(e: &Event) -> String {
    match e {
        Event::Button { button, pressed } => {
            let name = serde_json::to_value(button).unwrap();
            format!(
                "{:<5} {}",
                name.as_str().unwrap_or("?"),
                if *pressed { "down" } else { "up" }
            )
        }
        Event::Knob { delta } => format!("knob  {delta:+}"),
        Event::Agent { state } => format!("agent state → {}", state.name()),
        Event::Gesture { control, gesture } => {
            format!("gesture {} {}", control.name(), gesture.name())
        }
        Event::VoiceDeliver { mode } => format!("voice delivery → {mode}"),
        Event::Profile { name, app } => format!(
            "bindings → {} (focus: {})",
            name.as_deref()
                .map_or("base".to_owned(), |p| format!("profile {p}")),
            app.as_deref().unwrap_or("none")
        ),
        Event::Voice { state, detail } => match detail {
            Some(d) => format!("voice {}: {d}", state.name()),
            None => format!("voice {}", state.name()),
        },
        Event::Battery { battery } => format!("battery {}", battery_text(battery)),
        Event::Sessions { count } => format!("sessions changed ({count})"),
        Event::Control {
            device,
            control,
            pressed,
        } => format!(
            "{device} {control} {}",
            if *pressed { "down" } else { "up" }
        ),
        Event::ControlTurn {
            device,
            control,
            delta,
        } => format!("{device} {control} {delta:+}"),
        Event::ControlGesture {
            device,
            control,
            gesture,
        } => format!("gesture {device} {control} {}", gesture.name()),
        Event::ActiveDevice { device } => {
            format!("active device → {}", device.as_deref().unwrap_or("none"))
        }
        Event::Config { error: None } => "config applied".into(),
        Event::Config { error: Some(e) } => {
            format!("config not applied, previous config in effect: {e}")
        }
        Event::Device {
            connected,
            key_unit_online,
            mode,
        } => {
            if !connected {
                "receiver disconnected".into()
            } else {
                format!(
                    "receiver connected, key unit {}, {}",
                    online(*key_unit_online),
                    mode_name(*mode)
                )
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
    if let Some(d) = &s.device {
        println!(
            "device: {} ({})",
            d.name,
            if d.automatic { "automatic" } else { "chosen" }
        );
    }
    if let Some(v) = &s.update {
        println!("update            {v} is available; install it with `agentally update`");
    }
    if s.device
        .as_ref()
        .is_some_and(|d| d.id != agentally_api::devices::AU05.id)
    {
        // The receiver lines below describe the AU05.
        for line in device_lines(s) {
            println!("{line}");
        }
    } else if s.connected {
        print_device(s);
    } else {
        match &s.conflict {
            Some(c) => println!("receiver          not used: {c}"),
            None => println!("receiver          not connected"),
        }
    }
    if let Some(a) = s.agent_state {
        println!("agent state       {} ({} sessions)", a.name(), s.sessions);
    }
    match (&s.config_path, &s.config_error) {
        (_, Some(e)) => println!("config            ERROR, previous config in effect: {e}"),
        (Some(p), None) if std::path::Path::new(p).exists() => println!("config            {p}"),
        _ => println!("config            built-in defaults"),
    }
    if let Some(e) = &s.injection_error {
        println!("key actions       {e}");
    }
    if let Some(d) = &s.voice_deliver {
        println!(
            "voice delivery    {d}{}",
            if s.voice_deliver_switched {
                " (switched at runtime)"
            } else {
                ""
            }
        );
    }
    if s.focus_app.is_some() || s.profile.is_some() {
        println!("{}", profile_line(s));
    }
    if let Some(e) = &s.voice_error {
        println!("voice input       last attempt failed: {e}");
    }
    println!("subscribers       {}", s.subscribers);
}

/// The status lines of an active device other than the AU05: connection,
/// battery, and why it gives no input.
fn device_lines(s: &Status) -> Vec<String> {
    let mut v = vec![format!(
        "connection        {}",
        if s.connected {
            "connected"
        } else {
            "not connected"
        }
    )];
    if let Some(b) = &s.battery {
        v.push(format!("battery           {}", battery_text(b)));
    }
    if let Some(e) = &s.device_error {
        v.push(format!("device error      {e}"));
    }
    v
}

fn print_device(s: &Status) {
    let or = |v: &Option<String>| v.clone().unwrap_or_else(|| "?".into());
    println!(
        "receiver          connected, serial {}, firmware {}",
        or(&s.serial),
        or(&s.receiver_firmware)
    );
    let untested = match s.key_unit_firmware.as_deref() {
        Some(v) if !TESTED_FIRMWARE.contains(&v) => {
            " (untested; LEDs driven only with device.untested_firmware = true)"
        }
        _ => "",
    };
    println!(
        "key unit          {}, firmware {}{untested}",
        online(s.key_unit_online),
        or(&s.key_unit_firmware)
    );
    println!("mode              {}", mode_name(s.mode));
    if let Some(b) = s.battery {
        println!("battery           {}", battery_text(&b));
    }
    println!("heartbeats sent   {}", s.heartbeats_sent);
    if let Some(ms) = s.last_echo_ms_ago {
        println!("last echo         {ms} ms ago");
    }
    if let Some(ms) = s.last_input_ms_ago {
        println!("last input        {:.1} s ago", ms as f64 / 1000.0);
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
    match (&s.input_grab_error, s.input_grabbed) {
        (_, true) => println!("input devices     held (wake presses do not reach the desktop)"),
        (Some(e), false) => println!("input devices     not held: {e}"),
        _ => {}
    }
}

fn config_cmd(socket: &PathBuf, action: ConfigAction) -> Result<(), String> {
    use agentally_config::{default_path, Config, DEFAULT_TOML};
    let path = default_path().ok_or("cannot work out the config location (no HOME)")?;
    let read = || match std::fs::read_to_string(&path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    };
    match action {
        ConfigAction::Path => println!("{}", path.display()),
        ConfigAction::Defaults => print!("{DEFAULT_TOML}"),
        ConfigAction::Init { force } => {
            if path.exists() {
                if !force {
                    return Err(format!(
                        "{} exists; use --force to overwrite (a backup is kept)",
                        path.display()
                    ));
                }
                let backup = path.with_extension("toml.bak");
                std::fs::copy(&path, &backup).map_err(|e| e.to_string())?;
                println!("backup: {}", backup.display());
            }
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, DEFAULT_TOML).map_err(|e| e.to_string())?;
            println!(
                "wrote {}; edit it and agentallyd applies changes within a second",
                path.display()
            );
        }
        ConfigAction::Show => print!("{}", Config::effective_toml(read()?.as_deref())?),
        ConfigAction::Check { json: false } => match read()? {
            None => println!("no file at {}: built-in defaults apply", path.display()),
            Some(text) => {
                Config::parse(Some(&text)).map_err(|e| format!("{}: {e}", path.display()))?;
                println!("{}: OK", path.display());
            }
        },
        ConfigAction::Check { json: true } => {
            let report = config_guide::check(socket, &path);
            println!(
                "{}",
                serde_json::to_string_pretty(&report).unwrap_or_default()
            );
            if report["ok"] != serde_json::Value::Bool(true) {
                std::process::exit(1);
            }
        }
        ConfigAction::Guide => print!("{}", config_guide::guide(socket, &path)),
        ConfigAction::Edit => {
            if agentally_config::create_starter(&path)
                .map_err(|e| format!("{}: {e}", path.display()))?
            {
                println!("created {}", path.display());
            }
            config_guide::open_in_editor(&path)?;
            println!("opened {}", path.display());
        }
        ConfigAction::Summary {
            window: true,
            device,
            ..
        } => configure::summary_window(&path, device.as_deref())?,
        ConfigAction::Summary { pause, device, .. } => {
            config_summary::run(socket, &path, pause, device.as_deref())?
        }
        ConfigAction::Agent {
            name,
            choose,
            list,
            json,
            fix,
        } => configure::run(
            socket,
            &path,
            configure::Args {
                name,
                choose,
                list,
                json,
                fix,
            },
        )?,
    }
    Ok(())
}

fn profile_line(s: &Status) -> String {
    format!(
        "bindings          {} (focus: {})",
        s.profile
            .as_deref()
            .map_or("base".to_owned(), |p| format!("profile {p}")),
        s.focus_app.as_deref().unwrap_or("none")
    )
}

fn keys_cmd(path: &std::path::PathBuf, refresh: bool) -> Result<(), String> {
    let status = |p: &std::path::PathBuf| match simple(p, &Request::Status)? {
        Message::Status { status } => Ok(status),
        other => Err(format!("unexpected reply {other:?}")),
    };
    if refresh {
        match simple(path, &Request::KeysRefresh)? {
            Message::Ok => {}
            Message::Error { message } => return Err(message),
            other => return Err(format!("unexpected reply {other:?}")),
        }
        // The daemon publishes a new snapshot every 0.5 s; wait for a fresh read.
        std::thread::sleep(std::time::Duration::from_millis(600));
    }
    let mut s = status(path)?;
    for _ in 0..10 {
        if !s.key_table.is_empty() && (!refresh || s.key_table_age_ms.is_some_and(|a| a < 5_000)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        s = status(path)?;
    }
    if s.key_table.is_empty() {
        return Err("key table not read yet (the key unit must be online)".into());
    }
    println!("Key table on the device: what the firmware types when agentallyd is not driving");
    println!("the keys (daemon stopped, before it connects, and after an idle handoff).");
    if let Some(a) = s.key_table_age_ms {
        println!("Read {} s ago.", a / 1000);
    }
    println!();
    for k in &s.key_table {
        let name = match k.control.as_str() {
            "key1" => "top key",
            "key2" => "middle key",
            "key3" => "bottom key",
            "knob" => "knob press",
            "knob_right" => "knob right",
            "knob_left" => "knob left",
            c => c,
        };
        println!(
            "  {name:<11} {}{}",
            k.binding,
            if k.wake || k.control.starts_with("knob_") {
                ""
            } else {
                "   (wake press only wakes)"
            }
        );
    }
    println!();
    println!(
        "After an idle handoff, a press on a control whose binding is unique counts as\n\
         a gesture; controls bound alike can only wake the unit. {}",
        if s.input_grabbed {
            "The press does not reach the desktop (input devices held)."
        } else {
            "The press also reaches the desktop: input devices not held."
        }
    );
    Ok(())
}

/// A battery reading in words, without the "battery " in front.
/// A device that reports no voltage (the Siri Remote: a percentage only)
/// shows no "0 mV" and no "charging unknown"; the AU05's line is as before.
fn battery_text(b: &agentally_api::Battery) -> String {
    let percent = b.percent.map_or("?".into(), |p| p.to_string());
    let charging = match b.charging {
        Some(true) => ", charging",
        Some(false) => "",
        None if b.millivolts == 0 => "",
        None => ", charging unknown",
    };
    match b.millivolts {
        0 => format!("{percent}%{charging}"),
        mv => format!("{percent}% {mv} mV{charging}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentally_api::{Battery, Button, Gesture};

    #[test]
    fn battery_without_a_voltage_shows_only_what_is_known() {
        let b = |millivolts, charging| Battery {
            millivolts,
            percent: Some(80),
            charging,
        };
        // The AU05's lines stay as they were.
        assert_eq!(battery_text(&b(3791, Some(true))), "80% 3791 mV, charging");
        assert_eq!(battery_text(&b(3791, Some(false))), "80% 3791 mV");
        assert_eq!(
            battery_text(&b(3791, None)),
            "80% 3791 mV, charging unknown"
        );
        // A Siri Remote reports a percentage only.
        assert_eq!(battery_text(&b(0, None)), "80%");
        assert_eq!(battery_text(&b(0, Some(true))), "80%, charging");
        assert_eq!(
            battery_text(&Battery {
                millivolts: 0,
                percent: None,
                charging: None
            }),
            "?%"
        );
    }

    #[test]
    fn status_of_another_device_shows_connection_battery_and_error() {
        let mut s = Status {
            connected: true,
            battery: Some(Battery {
                millivolts: 0,
                percent: Some(80),
                charging: None,
            }),
            ..Status::default()
        };
        assert_eq!(
            device_lines(&s),
            ["connection        connected", "battery           80%"]
        );
        s.connected = false;
        s.battery = None;
        s.device_error = Some("cannot enable the Apple TV Siri Remote: no access".into());
        assert_eq!(
            device_lines(&s),
            [
                "connection        not connected",
                "device error      cannot enable the Apple TV Siri Remote: no access"
            ]
        );
    }

    #[test]
    fn monitor_shows_au05_inputs_once() {
        let control = |device: &str| Event::Control {
            device: device.into(),
            control: "key1".into(),
            pressed: true,
        };
        // The AU05 already has `button`, `knob` and `gesture` lines.
        assert!(!shown_in_monitor(&control("au05")));
        assert!(!shown_in_monitor(&Event::ControlTurn {
            device: "au05".into(),
            control: "knob".into(),
            delta: 1,
        }));
        assert!(!shown_in_monitor(&Event::ControlGesture {
            device: "au05".into(),
            control: "key1".into(),
            gesture: Gesture::Tap,
        }));
        assert!(shown_in_monitor(&control("siri_remote")));
        assert!(shown_in_monitor(&Event::ControlGesture {
            device: "siri_remote".into(),
            control: "select".into(),
            gesture: Gesture::Tap,
        }));
        assert!(shown_in_monitor(&Event::Button {
            button: Button::Key1,
            pressed: true,
        }));
        assert!(shown_in_monitor(&Event::Gesture {
            control: Button::Key1,
            gesture: Gesture::Tap,
        }));
        assert!(shown_in_monitor(&Event::Knob { delta: -1 }));
    }
}
