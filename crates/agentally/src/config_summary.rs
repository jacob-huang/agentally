//! `agentally config summary`: the settings in effect, in words, for people
//! ("Show settings…" in the menus opens it in a terminal). What each key and
//! knob gesture does, per-application profiles, lights, voice and timing;
//! settings from the user's file are marked "(yours)".

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agentally_api::{AgentState, Button, Gesture};
use agentally_config::{Action, Config, DeliverMode, StateLights, Step, Stt};

const YOURS: &str = " (yours)";

fn control_name(b: Button) -> &'static str {
    match b {
        Button::Key1 => "Top key",
        Button::Key2 => "Middle key",
        Button::Key3 => "Bottom key",
        Button::Knob => "Knob",
    }
}

fn gesture_name(b: Button, g: Gesture) -> &'static str {
    match (b, g) {
        (Button::Knob, Gesture::Tap) => "press",
        (Button::Knob, Gesture::Double) => "double press",
        (_, Gesture::Tap) => "tap",
        (_, Gesture::Double) => "double tap",
        (_, Gesture::Hold) => "hold",
        (_, Gesture::Release) => "release after hold",
        (_, Gesture::Left) => "turn left",
        (_, Gesture::Right) => "turn right",
        (_, Gesture::PressLeft) => "press and turn left",
        (_, Gesture::PressRight) => "press and turn right",
    }
}

/// The gestures a control has, in the order people think of them.
fn gestures(b: Button) -> &'static [Gesture] {
    match b {
        Button::Knob => &[
            Gesture::Tap,
            Gesture::Double,
            Gesture::Hold,
            Gesture::Release,
            Gesture::Left,
            Gesture::Right,
            Gesture::PressLeft,
            Gesture::PressRight,
        ],
        _ => &[
            Gesture::Tap,
            Gesture::Double,
            Gesture::Hold,
            Gesture::Release,
        ],
    }
}

fn cut(s: &str, max: usize) -> String {
    let one_line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = one_line.chars().collect();
    if chars.len() <= max {
        one_line
    } else {
        format!("{}…", chars[..max - 1].iter().collect::<String>())
    }
}

fn delivery(d: Option<DeliverMode>) -> &'static str {
    match d {
        None => "",
        Some(DeliverMode::Type) => ", typed at the cursor",
        Some(DeliverMode::Orca) => ", sent to the agent's Orca terminal",
        Some(DeliverMode::Command) => ", passed to your command",
    }
}

fn seconds(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms.is_multiple_of(60_000) && ms >= 60_000 {
        let m = ms / 60_000;
        if m.is_multiple_of(60) {
            format!("{} h", m / 60)
        } else {
            format!("{m} min")
        }
    } else {
        format!("{} s", ms as f64 / 1000.0)
    }
}

/// What an action does, in a few words.
pub fn describe(a: &Action) -> String {
    match a {
        Action::None => "nothing".into(),
        Action::Ack => "marks finished agents as seen".into(),
        Action::Keys(combos) => {
            // Runs of the same shortcut as one: "Up 3 times".
            let mut parts: Vec<(String, usize)> = vec![];
            for c in combos {
                let c = c.to_string();
                match parts.last_mut() {
                    Some((last, n)) if *last == c => *n += 1,
                    _ => parts.push((c, 1)),
                }
            }
            let parts: Vec<String> = parts
                .into_iter()
                .map(|(c, n)| if n == 1 { c } else { format!("{c} {n} times") })
                .collect();
            format!("presses {}", parts.join(", then "))
        }
        Action::Text(t) => format!("types “{}”", cut(t, 40)),
        Action::Command(c) => format!("runs `{}`", cut(c, 40)),
        Action::Scroll(n) if *n >= 0 => format!("scrolls up {n}"),
        Action::Scroll(n) => format!("scrolls down {}", -n),
        Action::Hold { combo, listening } => format!(
            "holds {combo} down while held{}",
            if *listening {
                " (lights show listening)"
            } else {
                ""
            }
        ),
        Action::Voice { deliver } => format!("dictation while held{}", delivery(*deliver)),
        Action::VoiceToggle { deliver } => {
            format!(
                "starts dictation; press again to stop{}",
                delivery(*deliver)
            )
        }
        Action::VoiceDeliverToggle => "switches dictation between typing and Orca".into(),
        Action::OrcaNext => "shows the next agent's Orca terminal, most urgent first".into(),
        Action::VoiceSubmit => "sends dictation (or presses Return)".into(),
        Action::Macro(steps) => {
            let parts: Vec<String> = steps
                .iter()
                .map(|s| match s {
                    Step::Keys(c) => c.to_string(),
                    Step::Text(t) => format!("types “{}”", cut(t, 20)),
                    Step::Command(c) => format!("runs `{}`", cut(c, 20)),
                    Step::Wait(d) => format!("waits {}", seconds(*d)),
                })
                .collect();
            cut(&format!("macro: {}", parts.join(", ")), 60)
        }
    }
}

fn lights_text(l: &StateLights) -> String {
    const LEDS: [&str; 4] = ["top key", "middle key", "bottom key", "knob"];
    let lit: Vec<String> = l
        .pattern
        .iter()
        .zip(LEDS)
        .filter(|(e, _)| **e != 0)
        .map(|(e, led)| format!("{led} {}", if *e == 2 { "breathing" } else { "on" }))
        .collect();
    let mut s = if lit.is_empty() {
        "all off".to_owned()
    } else {
        lit.join(", ")
    };
    if let Some(b) = l.brightness {
        let _ = write!(s, "; brightness {b}");
    }
    if let Some(sp) = l.speed {
        let _ = write!(s, ", speed {sp}");
    }
    s
}

fn state_name(s: AgentState) -> &'static str {
    match s {
        AgentState::Listening => "listening",
        AgentState::Waiting => "waiting for you",
        AgentState::Error => "error",
        AgentState::Working => "working",
        AgentState::Done => "done",
        AgentState::Idle => "idle",
    }
}

/// The speech model the local server was set up with (`agentally setup
/// --model`), if it can be read: `MODEL=small.en` in the unit's drop-in, or
/// `ggml-small.en.bin` in the macOS login agent.
fn local_model() -> Option<String> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    if cfg!(target_os = "macos") {
        let text = std::fs::read_to_string(
            home.join("Library/LaunchAgents/io.github.jacob-huang.agentally-whisper.plist"),
        )
        .ok()?;
        let rest = &text[text.find("ggml-")? + 5..];
        Some(rest[..rest.find(".bin")?].to_owned())
    } else {
        let text = std::fs::read_to_string(
            home.join(".config/systemd/user/agentally-whisper.service.d/agentally.conf"),
        )
        .ok()?;
        text.lines()
            .find_map(|l| l.trim().strip_prefix("Environment=MODEL="))
            .map(|m| m.trim().to_owned())
    }
}

/// The summary of `config`; `defaults` marks what differs from them as the
/// user's.
pub fn summary(config: &Config, defaults: &Config) -> String {
    let mut out = String::new();
    let mine = |yes: bool| if yes { YOURS } else { "" };

    out.push_str("KEYS AND KNOB\n");
    for b in Button::ALL {
        let bound: Vec<(Gesture, &Action)> = gestures(b)
            .iter()
            .map(|g| (*g, config.action(b, *g)))
            .filter(|(_, a)| !matches!(a, Action::None))
            .collect();
        let _ = writeln!(out, "  {}", control_name(b));
        if bound.is_empty() {
            let _ = writeln!(out, "    (does nothing)");
        }
        for (g, a) in bound {
            let _ = writeln!(
                out,
                "    {:<22}{}{}",
                gesture_name(b, g),
                describe(a),
                mine(a != defaults.action(b, g))
            );
        }
    }

    let profiles = config.profiles();
    if !profiles.is_empty() {
        out.push_str("\nPER APPLICATION (these replace the gestures they list)\n");
        for p in profiles {
            let _ = writeln!(out, "  {} ({})", p.name, p.apps().join(", "));
            for (b, g, a) in p.bindings() {
                let _ = writeln!(
                    out,
                    "    {:<22}{}",
                    format!("{} {}", control_name(b).to_lowercase(), gesture_name(b, g)),
                    describe(a)
                );
            }
        }
    }

    out.push_str("\nLIGHTS (the most urgent agent's state shows)\n");
    if !config.device.drive_lights {
        let _ = writeln!(out, "  agentally leaves the lights alone{YOURS}");
    } else {
        for s in AgentState::ALL {
            let l = config.lights(s);
            let _ = writeln!(
                out,
                "  {:<17}{}{}",
                state_name(s),
                lights_text(&l),
                mine(l != defaults.lights(s))
            );
        }
    }

    out.push_str("\nVOICE\n");
    let v = &config.voice;
    let d = &defaults.voice;
    let stt = match &v.stt {
        // `agentally setup` records the model whenever it installs the
        // local server, so no model means no server.
        Stt::Http { url, .. } if url.contains("127.0.0.1:8178") => match local_model() {
            Some(m) => format!("speech-to-text on this computer (whisper.cpp, model {m})"),
            None => "speech-to-text on this computer, not set up \
                     (`agentally setup` installs it)"
                .to_owned(),
        },
        Stt::Http { url, model, .. } => format!("speech-to-text service {url} (model {model})"),
        Stt::Command(c) => format!("speech-to-text command `{}`", cut(c, 40)),
    };
    let _ = writeln!(out, "  {stt}{}", mine(v.stt != d.stt));
    let _ = writeln!(
        out,
        "  language: {}{}",
        v.language.as_deref().unwrap_or("detected"),
        mine(v.language != d.language)
    );
    let deliver = match v.deliver_mode {
        DeliverMode::Type => "typed where the cursor is",
        DeliverMode::Orca => "sent to the agent's Orca terminal",
        DeliverMode::Command => "passed to your command",
    };
    let _ = writeln!(
        out,
        "  the text is {deliver}{}{}",
        if v.submit {
            ", then Return is pressed"
        } else {
            ""
        },
        mine(v.deliver_mode != d.deliver_mode || v.submit != d.submit)
    );
    if !v.replace.is_empty() {
        let _ = writeln!(
            out,
            "  {} word fix{}{}",
            v.replace.len(),
            if v.replace.len() == 1 { "" } else { "es" },
            mine(v.replace != d.replace)
        );
    }
    if let Some(c) = v.cancel {
        let _ = writeln!(
            out,
            "  {} cancels a recording{}",
            control_name(c).to_lowercase(),
            mine(v.cancel != d.cancel)
        );
    }
    let _ = writeln!(
        out,
        "  recordings stop after {}{}",
        seconds(v.max_duration),
        mine(v.max_duration != d.max_duration)
    );

    out.push_str("\nTIMING\n");
    let g = &config.gestures;
    let _ = writeln!(
        out,
        "  hold: pressed for {}{}",
        seconds(g.hold),
        mine(g.hold != defaults.gestures.hold)
    );
    let _ = writeln!(
        out,
        "  double tap: second tap within {}{}",
        seconds(g.double_tap),
        mine(g.double_tap != defaults.gestures.double_tap)
    );
    let _ = writeln!(
        out,
        "  a finished agent's light fades after {}{}",
        seconds(config.sessions.done_decay),
        mine(config.sessions.done_decay != defaults.sessions.done_decay)
    );
    let _ = writeln!(
        out,
        "  {}{}",
        match config.device.idle_handoff {
            Some(t) => format!(
                "after {} without input the keys go back to the keypad's own",
                seconds(t)
            ),
            None => "agentally keeps the keys however long they are idle".into(),
        },
        mine(config.device.idle_handoff != defaults.device.idle_handoff)
    );
    // Only when set: by default every agent runs with its own model.
    let models: Vec<String> = agentally_api::agents::AGENTS
        .iter()
        .filter_map(|a| {
            let m = &config.coding_agents;
            let (cfg, fix) = (m.model(a.id, false), m.model(a.id, true));
            let words = match (cfg, fix) {
                (None, None) => return None,
                (Some(c), Some(f)) if c == f => format!("runs with {c}"),
                (c, f) => format!(
                    "configures with {}, fixes with {}",
                    c.unwrap_or("its own default"),
                    f.unwrap_or("its own default")
                ),
            };
            Some(format!("  {} {words}{YOURS}\n", a.name))
        })
        .collect();
    if !models.is_empty() {
        out.push_str("\nCODING AGENTS (when agentally opens them)\n");
        out.extend(models);
    }
    out
}

/// `config summary`: the file's settings over the defaults, with a header
/// and how to change them.
pub fn run(socket: &PathBuf, path: &Path, pause: bool) -> Result<(), String> {
    let defaults = Config::builtin();
    let (config, note) = match std::fs::read_to_string(path) {
        Ok(text) => match Config::parse(Some(&text)) {
            Ok(c) => (c, None),
            Err(e) => (
                defaults.clone(),
                Some(format!(
                    "Your config file has an error, so agentally keeps the settings it had \
                     before; shown here are the built-in ones.\n  {e}\n"
                )),
            ),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (defaults.clone(), None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    println!("agentally {} settings", env!("CARGO_PKG_VERSION"));
    println!("{}\n", path.display());
    if let Some(n) = note {
        println!("{n}");
    }
    print!("{}", summary(&config, &defaults));
    let agent = crate::configure::picked(Some(socket))
        .map_or("your coding agent".to_owned(), |a| a.name.to_owned());
    println!(
        "\nTo change them: \"Configure with {agent}…\" in the agentally menu, or \
         `agentally config agent`."
    );
    if pause && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        print!("\nPress Enter to close.");
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coding_agent_models_show_only_when_set() {
        let d = Config::builtin();
        assert!(!summary(&d, &d).contains("CODING AGENTS"));
        let c = Config::parse(Some(
            "[coding_agents.configure]\nclaude = \"sonnet\"\npi = \"local/qwen\"\n\
             [coding_agents.fix]\nclaude = \"opus\"\ncodex = \"gpt-5-codex\"\n",
        ))
        .unwrap();
        let s = summary(&c, &d);
        assert!(
            s.contains("CODING AGENTS (when agentally opens them)\n"),
            "{s}"
        );
        assert!(
            s.contains("  Claude Code configures with sonnet, fixes with opus (yours)\n"),
            "{s}"
        );
        assert!(
            s.contains("  Codex configures with its own default, fixes with gpt-5-codex (yours)\n"),
            "{s}"
        );
        assert!(s.contains("  pi runs with local/qwen (yours)\n"), "{s}");
    }

    #[test]
    fn the_defaults_read_as_sentences_with_nothing_marked_yours() {
        let d = Config::builtin();
        let s = summary(&d, &d);
        assert!(!s.contains(YOURS), "{s}");
        for want in [
            "  Top key\n",
            "    hold                  dictation while held\n",
            "    tap                   presses Escape\n",
            "    turn left             presses Up\n",
            "  waiting for you",
            "speech-to-text on this computer",
        ] {
            assert!(s.contains(want), "missing {want:?} in\n{s}");
        }
    }

    #[test]
    fn the_users_settings_are_marked() {
        let d = Config::builtin();
        let c = Config::parse(Some(
            "[bindings.key3]\ntap = \"ctrl+c\"\n[gestures]\nhold_ms = 600\n\
             [profiles.browser]\nmatch = [\"firefox\"]\n[profiles.browser.bindings.key2]\ntap = \"ctrl+t\"\n",
        ))
        .unwrap();
        let s = summary(&c, &d);
        assert!(s.contains("presses Ctrl+C (yours)"), "{s}");
        assert!(s.contains("hold: pressed for 600 ms (yours)"), "{s}");
        assert!(
            s.contains("  browser (firefox)\n    middle key tap        presses Ctrl+T"),
            "{s}"
        );
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(seconds(Duration::from_millis(300)), "300 ms");
        assert_eq!(seconds(Duration::from_secs(300)), "5 min");
        assert_eq!(seconds(Duration::from_secs(7200)), "2 h");
        assert_eq!(seconds(Duration::from_millis(1500)), "1.5 s");
    }
}
