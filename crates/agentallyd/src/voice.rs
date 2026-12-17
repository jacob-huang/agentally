//! Voice input: capture from the microphone, speech-to-text, delivery.
//!
//! Two threads, so the device loop never waits: the *recorder* starts and
//! stops the capture process (fast), the *transcriber* checks the level,
//! sends the audio to the speech-to-text backend and delivers the text
//! (slow). The device thread decides when (see `device.rs`).

use std::collections::HashSet;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use agentally_api::{AgentState, Event, VoiceState};
use agentally_config::{keys, Action, Deliver, Stt, Voice as VoiceCfg};

use crate::actions::{Injector, Job};
use crate::hub::Hub;

pub const RATE: u32 = 16_000;
/// Keep capturing this long after the key is released: pw-record's own
/// latency, and people let go as they finish the last word.
const TAIL: Duration = Duration::from_millis(250);
/// How long an error shows on the LEDs.
const ERROR_SHOWN: Duration = Duration::from_secs(4);

enum Cmd {
    /// Begin capturing if not already (idempotent), from the microphone the
    /// config and this device id (`""`: none active) call for.
    Start(VoiceCfg, &'static str),
    /// Stop and transcribe; `id` is the session showing the listening LEDs.
    Stop { id: String, cfg: VoiceCfg },
    /// Stop and throw the audio away.
    Discard,
}

struct Clip {
    pcm: Vec<i16>,
    id: String,
    cfg: VoiceCfg,
}

/// Recordings stopped but not yet typed, and which of them should be
/// submitted (Return) after their text.
#[derive(Default)]
struct Flight {
    pending: HashSet<String>,
    submit: HashSet<String>,
    /// Last dictation sent to Orca without Enter: (when, cli, handle).
    last_orca: Option<(Instant, String, String)>,
}

/// A submit this soon after an unsubmitted Orca delivery goes to that
/// terminal rather than to the focused window.
const ORCA_SUBMIT_WINDOW: Duration = Duration::from_secs(30);

type Flights = Arc<Mutex<Flight>>;

/// Done with a recording (typed, empty or failed): whether to submit it.
fn land(flights: &Flights, id: &str) -> bool {
    let mut f = flights.lock().unwrap();
    f.pending.remove(id);
    f.submit.remove(id)
}

#[derive(Clone)]
pub struct Voice {
    tx: Sender<Cmd>,
    /// Last failure, cleared by the next success.
    pub error: Arc<Mutex<Option<String>>>,
    flights: Flights,
    /// The active device's id; `""` when nothing is active.
    device: Arc<Mutex<&'static str>>,
}

/// Which microphone to capture from.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// `voice.source` names it.
    Named(String),
    /// The AU05's own microphone, found by name.
    Au05,
    /// The system's default input.
    Default,
}

/// `voice.source` if set; else, with `source = "auto"`, the AU05's microphone
/// while the AU05 is the active device and the default input otherwise
/// (`device` is `""` when nothing is active).
pub fn capture_target(source: Option<&str>, device: &str) -> Target {
    match source {
        Some(s) => Target::Named(s.to_owned()),
        None if device == agentally_api::devices::AU05.id => Target::Au05,
        None => Target::Default,
    }
}

impl Voice {
    pub fn spawn(hub: Arc<Hub>, injector: Injector) -> Voice {
        let (tx, rx) = channel();
        let (clip_tx, clip_rx) = channel();
        let error = Arc::new(Mutex::new(None));
        let flights = Flights::default();
        let (h, e, f) = (hub.clone(), error.clone(), flights.clone());
        thread::Builder::new()
            .name("recorder".into())
            .spawn(move || recorder(rx, clip_tx, h, e, f))
            .expect("spawn recorder thread");
        let (e, f) = (error.clone(), flights.clone());
        thread::Builder::new()
            .name("transcriber".into())
            .spawn(move || transcriber(clip_rx, hub, injector, e, f))
            .expect("spawn transcriber thread");
        Voice {
            tx,
            error,
            flights,
            device: Arc::new(Mutex::new("")),
        }
    }

    /// The active device changed (`""`: nothing is active); the next
    /// recording uses the microphone that suits it.
    pub fn set_device(&self, id: &'static str) {
        *self.device.lock().unwrap() = id;
    }

    pub fn start(&self, cfg: &VoiceCfg) {
        let device = *self.device.lock().unwrap();
        let _ = self.tx.send(Cmd::Start(cfg.clone(), device));
    }

    /// Stop and transcribe; `submit` presses Return after the text.
    pub fn stop(&self, id: String, cfg: &VoiceCfg, submit: bool) {
        {
            let mut f = self.flights.lock().unwrap();
            f.pending.insert(id.clone());
            if submit {
                f.submit.insert(id.clone());
            }
        }
        let _ = self.tx.send(Cmd::Stop {
            id,
            cfg: cfg.clone(),
        });
    }

    /// Submit the recordings still being transcribed once their text is
    /// typed. False if there are none.
    pub fn submit_pending(&self) -> bool {
        let mut f = self.flights.lock().unwrap();
        if f.pending.is_empty() {
            return false;
        }
        let ids: Vec<String> = f.pending.iter().cloned().collect();
        f.submit.extend(ids);
        true
    }

    /// Enter in the Orca terminal that got the last dictation, if that was
    /// recent and not submitted. Runs in the background. False if not.
    pub fn submit_recent_orca(&self) -> bool {
        let last = self.flights.lock().unwrap().last_orca.take();
        let Some((_, cli, handle)) = last.filter(|(at, ..)| at.elapsed() < ORCA_SUBMIT_WINDOW)
        else {
            return false;
        };
        thread::spawn(move || {
            match orca_send(&cli, &handle, "\r", false, Duration::from_secs(10)) {
                Ok(()) => log!("voice: submitted in Orca terminal {handle}"),
                Err(e) => log!("voice: {e}"),
            }
        });
        true
    }

    pub fn discard(&self) {
        let _ = self.tx.send(Cmd::Discard);
    }
}

// ---------------------------------------------------------------------------
// Recorder

enum Recording {
    /// `voice.capture`, or pw-record on Linux: raw samples on stdout.
    Process {
        child: Child,
        reader: JoinHandle<Vec<u8>>,
    },
    #[cfg(target_os = "macos")]
    Native(crate::audioqueue::Capture),
}

impl Recording {
    fn start(cfg: &VoiceCfg, device: &str, node: &mut Option<String>) -> Result<Recording, String> {
        let mut cmd = match &cfg.capture {
            Some(c) => {
                let mut cmd = Command::new("sh");
                cmd.arg("-c").arg(c);
                cmd
            }
            #[cfg(target_os = "macos")]
            None => {
                let _ = node;
                let source = match capture_target(cfg.source.as_deref(), device) {
                    Target::Named(s) => Some(s),
                    Target::Au05 => Some("AU05".to_owned()),
                    Target::Default => None,
                };
                return crate::audioqueue::Capture::start(source.as_deref()).map(Recording::Native);
            }
            #[cfg(not(target_os = "macos"))]
            None => {
                let target = match capture_target(cfg.source.as_deref(), device) {
                    Target::Named(s) => Some(s),
                    Target::Au05 => Some(match node {
                        Some(n) => n.clone(),
                        None => node.insert(find_au05_source()?).clone(),
                    }),
                    Target::Default => None,
                };
                let mut cmd = Command::new("pw-record");
                cmd.args([
                    "--raw",
                    "--rate",
                    "16000",
                    "--channels",
                    "1",
                    "--format",
                    "s16",
                ]);
                if let Some(t) = target {
                    cmd.arg("--target").arg(t);
                }
                cmd.args(["-P", "media.name=agentally voice input", "-"]);
                cmd
            }
        };
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                format!("cannot start capture ({e}); is pw-record (pipewire-bin) installed?")
            })?;
        let mut out = child.stdout.take().expect("piped stdout");
        let reader = thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.read_to_end(&mut buf);
            buf
        });
        Ok(Recording::Process { child, reader })
    }

    fn finish(self) -> Vec<i16> {
        let (mut child, reader) = match self {
            Recording::Process { child, reader } => (child, reader),
            #[cfg(target_os = "macos")]
            Recording::Native(c) => return c.finish(),
        };
        let _ = child.kill();
        let _ = child.wait();
        let bytes = reader.join().unwrap_or_default();
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect()
    }
}

/// The AU05's PipeWire source node name, from `pw-dump`.
#[cfg(not(target_os = "macos"))]
fn find_au05_source() -> Result<String, String> {
    let out = Command::new("pw-dump")
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run pw-dump ({e}); set voice.source or voice.capture"))?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("pw-dump output not understood: {e}"))?;
    au05_source_in(&v)
        .ok_or_else(|| "AU05 microphone not found in PipeWire (is the receiver plugged in?)".into())
}

#[cfg(any(test, not(target_os = "macos")))]
fn au05_source_in(dump: &serde_json::Value) -> Option<String> {
    dump.as_array()?.iter().find_map(|o| {
        let p = o.get("info")?.get("props")?;
        let name = p.get("node.name")?.as_str()?;
        let class = p.get("media.class")?.as_str()?;
        (class == "Audio/Source" && name.contains("AU05")).then(|| name.to_owned())
    })
}

fn recorder(
    rx: Receiver<Cmd>,
    clips: Sender<Clip>,
    hub: Arc<Hub>,
    error: Arc<Mutex<Option<String>>>,
    flights: Flights,
) {
    let mut current: Option<(Recording, Instant)> = None;
    let mut node: Option<String> = None;
    for cmd in rx {
        match cmd {
            Cmd::Start(cfg, device) => {
                if current.is_some() {
                    continue;
                }
                match Recording::start(&cfg, device, &mut node) {
                    Ok(r) => current = Some((r, Instant::now())),
                    Err(e) => {
                        log!("voice: {e}");
                        *error.lock().unwrap() = Some(e);
                    }
                }
            }
            Cmd::Stop { id, cfg } => {
                let Some((rec, started)) = current.take() else {
                    land(&flights, &id);
                    fail(&hub, &error, &id, "capture did not start".into());
                    continue;
                };
                hub.publish(Event::Voice {
                    state: VoiceState::Transcribing,
                    detail: None,
                });
                thread::sleep(TAIL);
                let pcm = rec.finish();
                if pcm.is_empty() {
                    // The node may have changed (receiver re-plugged): look again next time.
                    node = None;
                    let held = started.elapsed().as_secs_f32();
                    land(&flights, &id);
                    fail(
                        &hub,
                        &error,
                        &id,
                        format!("no audio captured in {held:.1} s"),
                    );
                    continue;
                }
                let _ = clips.send(Clip { pcm, id, cfg });
            }
            Cmd::Discard => {
                if let Some((rec, _)) = current.take() {
                    rec.finish();
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Transcriber

fn transcriber(
    rx: Receiver<Clip>,
    hub: Arc<Hub>,
    injector: Injector,
    error: Arc<Mutex<Option<String>>>,
    flights: Flights,
) {
    for clip in rx {
        let id = clip.id.clone();
        let result = transcribe_and_deliver(clip, &hub, &injector, &flights);
        // Typed text has landed already; drop empty or failed ones (no Return).
        land(&flights, &id);
        match result {
            Ok(Outcome::Delivered(text)) => {
                *error.lock().unwrap() = None;
                hub.publish(Event::Voice {
                    state: VoiceState::Delivered,
                    detail: Some(text),
                });
                end_session(&hub, &id);
            }
            Ok(Outcome::Empty(why)) => {
                log!("voice: nothing typed: {why}");
                hub.publish(Event::Voice {
                    state: VoiceState::Empty,
                    detail: Some(why),
                });
                end_session(&hub, &id);
            }
            Err(e) => fail(&hub, &error, &id, e),
        }
    }
}

enum Outcome {
    Delivered(String),
    Empty(String),
}

fn transcribe_and_deliver(
    clip: Clip,
    hub: &Hub,
    injector: &Injector,
    flights: &Flights,
) -> Result<Outcome, String> {
    let Clip { mut pcm, cfg, id } = clip;
    let secs = pcm.len() as f32 / RATE as f32;
    if secs < cfg.min_duration.as_secs_f32() {
        return Ok(Outcome::Empty(format!(
            "{secs:.1} s is shorter than voice.min_ms"
        )));
    }
    let level = rms_dbfs(&pcm);
    if level < cfg.silence_dbfs {
        return Ok(Outcome::Empty(format!(
            "{secs:.1} s at {level:.0} dBFS is below voice.silence_dbfs ({:.0})",
            cfg.silence_dbfs
        )));
    }
    let gain = if cfg.normalize {
        normalize(&mut pcm)
    } else {
        0.0
    };
    let wav = wav(&pcm);
    let t = Instant::now();
    let raw = match &cfg.stt {
        Stt::Http {
            url,
            model,
            api_key_env,
        } => http_transcribe(&cfg, url, model, api_key_env.as_deref(), &wav)?,
        Stt::Command(cmd) => command_transcribe(&cfg, cmd, &wav)?,
    };
    let text = replace_words(&clean(&raw), &cfg.replace);
    log!(
        "voice: {secs:.1} s at {level:.0} dBFS (+{gain:.0} dB) → {} characters in {:.1} s",
        text.chars().count(),
        t.elapsed().as_secs_f32()
    );
    if text.is_empty() {
        return Ok(Outcome::Empty("no speech recognised".into()));
    }
    let mut out = text.clone();
    if cfg.trailing_space {
        out.push(' ');
    }
    let orca = match &cfg.deliver {
        Deliver::Orca { cli } => {
            let target = hub.registry.lock().unwrap().orca_target(Instant::now());
            if target.is_none() {
                log!("voice: no agent session in an Orca terminal; typing instead");
            }
            let resolved = target.map(|t| {
                (
                    cli.clone().or(t.cli).or_else(|| crate::orca::cli(hub)),
                    t.handle,
                )
            });
            match resolved {
                Some((Some(cli), handle)) => Some((cli, handle)),
                Some((None, _)) => {
                    log!("voice: no Orca CLI known (set orca.cli); typing instead");
                    None
                }
                None => None,
            }
        }
        _ => None,
    };
    // Decide on Return and queue the text under the flight lock, so a submit
    // request racing with delivery either lands here or finds nothing pending
    // and queues its own Return after this text.
    let mut f = flights.lock().unwrap();
    f.pending.remove(&id);
    let submit = f.submit.remove(&id) || cfg.submit;
    f.last_orca = None;
    match (&cfg.deliver, orca) {
        (Deliver::Command(cmd), _) => {
            drop(f);
            deliver_command(cmd, &out)?;
        }
        (Deliver::Orca { .. }, Some((cli, handle))) => {
            if !submit {
                f.last_orca = Some((Instant::now(), cli.clone(), handle.clone()));
            }
            drop(f);
            // With Enter, Orca bracket-pastes the prompt and submits it; a
            // trailing space would only end up in the prompt.
            orca_send(
                &cli,
                &handle,
                if submit { &text } else { &out },
                submit,
                cfg.timeout,
            )?;
            log!("voice: sent to Orca terminal {handle}");
        }
        _ => {
            injector.send(Job::Type(out));
            if submit {
                let enter = keys::parse_combo("Return").expect("Return is a key");
                injector.send(Job::Run {
                    action: Action::Keys(vec![enter]),
                    control: "key1",
                    gesture: agentally_api::Gesture::Release,
                });
            }
        }
    }
    if submit {
        log!("voice: submitted with Return");
    }
    Ok(Outcome::Delivered(text))
}

fn fail(hub: &Arc<Hub>, error: &Mutex<Option<String>>, id: &str, msg: String) {
    log!("voice: {msg}");
    *error.lock().unwrap() = Some(msg.clone());
    hub.publish(Event::Voice {
        state: VoiceState::Error,
        detail: Some(msg),
    });
    hub.registry
        .lock()
        .unwrap()
        .update("agentally", id, AgentState::Error, None, Instant::now());
    // Show the error briefly, then clear it. Session ids are unique per
    // recording, so this never ends a newer one.
    let (hub, id) = (hub.clone(), id.to_owned());
    thread::spawn(move || {
        thread::sleep(ERROR_SHOWN);
        end_session(&hub, &id);
    });
}

fn end_session(hub: &Hub, id: &str) {
    hub.registry.lock().unwrap().end("agentally", id);
}

// ---------------------------------------------------------------------------
// Audio helpers (pure)

/// RMS level in dBFS (-inf for digital silence, clamped to -120).
pub fn rms_dbfs(pcm: &[i16]) -> f32 {
    if pcm.is_empty() {
        return -120.0;
    }
    let sum: f64 = pcm.iter().map(|&s| (s as f64) * (s as f64)).sum();
    let rms = (sum / pcm.len() as f64).sqrt();
    if rms < 1e-6 {
        return -120.0;
    }
    (20.0 * (rms / 32768.0).log10()).max(-120.0) as f32
}

/// Scale so the peak sits at about -1 dBFS, by at most 30 dB. Returns the
/// gain applied in dB.
pub fn normalize(pcm: &mut [i16]) -> f32 {
    let peak = pcm
        .iter()
        .map(|s| (*s as i32).unsigned_abs())
        .max()
        .unwrap_or(0);
    if peak == 0 {
        return 0.0;
    }
    let target = 32768.0 * 10f32.powf(-1.0 / 20.0);
    let gain = (target / peak as f32).clamp(1.0, 10f32.powf(30.0 / 20.0));
    for s in pcm.iter_mut() {
        *s = (*s as f32 * gain).round().clamp(-32768.0, 32767.0) as i16;
    }
    20.0 * gain.log10()
}

/// 16-bit mono PCM WAV at [`RATE`].
pub fn wav(pcm: &[i16]) -> Vec<u8> {
    let data_len = (pcm.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + data_len as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

/// Tidy a transcript: drop whisper's non-speech tags (`[BLANK_AUDIO]`,
/// `(music)`, `*coughs*`), join lines, collapse spaces.
/// Apply `voice.replace`: each phrase matches whole words, ignoring ASCII
/// letter case; `rules` is longest first, and replaced text is not matched
/// again.
pub fn replace_words(text: &str, rules: &[(String, String)]) -> String {
    if rules.is_empty() {
        return text.to_owned();
    }
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    'scan: while i < text.len() {
        let before = text[..i].chars().next_back();
        if !word(before)
            || !text[i..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        {
            for (from, to) in rules {
                let end = i + from.len();
                if end <= text.len()
                    && text.is_char_boundary(end)
                    && text.as_bytes()[i..end].eq_ignore_ascii_case(from.as_bytes())
                    && !(word(from.chars().next()) && word(before))
                    && !(word(from.chars().next_back()) && word(text[end..].chars().next()))
                {
                    out.push_str(to);
                    i = end;
                    continue 'scan;
                }
            }
        }
        let c = text[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

pub fn clean(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut depth: Option<char> = None;
    for c in raw.chars() {
        match (depth, c) {
            (None, '[') => depth = Some(']'),
            (None, '(') => depth = Some(')'),
            (None, '*') => depth = Some('*'),
            (Some(close), c) if c == close => depth = None,
            (Some(_), _) => {}
            (None, c) => out.push(c),
        }
    }
    // An unclosed tag: keep the text rather than lose it all.
    if depth.is_some() {
        out = raw.to_owned();
    }
    let joined = out.split_whitespace().collect::<Vec<_>>().join(" ");
    // whisper marks a (supposed) speaker change with a leading dash.
    joined
        .trim_start_matches(|c: char| c == '-' || c.is_whitespace())
        .to_owned()
}

// ---------------------------------------------------------------------------
// Backends

const BOUNDARY: &str = "agentally-voice-7MA4YWxkTrZu0gW";

fn multipart(fields: &[(&str, &str)], wav: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(wav.len() + 1024);
    for (name, value) in fields {
        write!(
            b,
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        )
        .unwrap();
    }
    write!(
        b,
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
    )
    .unwrap();
    b.extend_from_slice(wav);
    write!(b, "\r\n--{BOUNDARY}--\r\n").unwrap();
    b
}

fn http_transcribe(
    cfg: &VoiceCfg,
    url: &str,
    model: &str,
    key_env: Option<&str>,
    wav: &[u8],
) -> Result<String, String> {
    let mut fields = vec![
        ("model", model),
        ("response_format", "json"),
        ("temperature", "0"),
    ];
    if let Some(l) = &cfg.language {
        fields.push(("language", l));
    }
    if let Some(p) = &cfg.prompt {
        fields.push(("prompt", p));
    }
    let body = multipart(&fields, wav);
    let agent = ureq::AgentBuilder::new().timeout(cfg.timeout).build();
    let mut req = agent.post(url).set(
        "Content-Type",
        &format!("multipart/form-data; boundary={BOUNDARY}"),
    );
    if let Some(var) = key_env {
        let key = std::env::var(var)
            .map_err(|_| format!("voice.stt.api_key_env: ${var} is not set for agentallyd"))?;
        req = req.set("Authorization", &format!("Bearer {key}"));
    }
    let reply = match req.send_bytes(&body) {
        Ok(r) => r
            .into_string()
            .map_err(|e| format!("{url}: reading reply: {e}"))?,
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            return Err(format!(
                "{url}: HTTP {code}: {}",
                text.chars().take(200).collect::<String>()
            ));
        }
        Err(e) => {
            return Err(format!(
                "{url}: {e} (is the speech-to-text server running? see docs/VOICE.md)"
            ))
        }
    };
    let v: serde_json::Value =
        serde_json::from_str(&reply).map_err(|e| format!("{url}: reply is not JSON ({e})"))?;
    v.get("text")
        .and_then(|t| t.as_str())
        .map(str::to_owned)
        .ok_or_else(|| format!("{url}: reply has no \"text\" field"))
}

fn command_transcribe(cfg: &VoiceCfg, cmd: &str, wav: &[u8]) -> Result<String, String> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let path = dir.join(format!("agentally-voice-{}.wav", std::process::id()));
    std::fs::write(&path, wav).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    let mut c = Command::new("sh");
    c.arg("-c")
        .arg(cmd)
        .env("AGENTALLY_WAV", &path)
        .env("VIBEKEY_WAV", &path) // the name before 0.3.0
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    let language = cfg.language.as_deref().unwrap_or("auto");
    let prompt = cfg.prompt.as_deref().unwrap_or("");
    c.env("AGENTALLY_LANGUAGE", language)
        .env("AGENTALLY_PROMPT", prompt)
        .env("VIBEKEY_LANGUAGE", language)
        .env("VIBEKEY_PROMPT", prompt);
    let result = run_with_timeout(c, cfg.timeout);
    let _ = std::fs::remove_file(&path);
    let out = result?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "voice.stt.command exited with {}: {}",
            out.status,
            err.trim().chars().take(200).collect::<String>()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run_with_timeout(c: Command, timeout: Duration) -> Result<std::process::Output, String> {
    run_timed(c, timeout, "voice.stt.command", "voice.timeout_s")
}

pub(crate) fn run_timed(
    mut c: Command,
    timeout: Duration,
    what: &str,
    limit: &str,
) -> Result<std::process::Output, String> {
    let child = c
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {what}: {e}"))?;
    let pid = child.id();
    let (tx, rx) = channel();
    thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(timeout) {
        Ok(r) => r.map_err(|e| format!("{what}: {e}")),
        Err(_) => {
            // SAFETY: plain kill(2) on the child's pid.
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            Err(format!(
                "{what} took longer than {limit} ({} s)",
                timeout.as_secs()
            ))
        }
    }
}

/// `orca terminal send --terminal <handle> --text <text> [--enter] --json`.
fn orca_send(
    cli: &str,
    handle: &str,
    text: &str,
    enter: bool,
    timeout: Duration,
) -> Result<(), String> {
    let mut c = Command::new(cli);
    c.args([
        "terminal",
        "send",
        "--terminal",
        handle,
        "--text",
        text,
        "--json",
    ]);
    if enter {
        c.arg("--enter");
    }
    c.stdin(Stdio::null()).stderr(Stdio::piped());
    let out = run_timed(c, timeout, "orca terminal send", "voice.timeout_s")?;
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    if out.status.success() && reply.get("ok").and_then(|v| v.as_bool()) != Some(false) {
        return Ok(());
    }
    let why = reply
        .pointer("/error/message")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            String::from_utf8_lossy(&out.stderr)
                .trim()
                .chars()
                .take(200)
                .collect()
        });
    Err(format!("orca terminal send to {handle} failed: {why}"))
}

fn deliver_command(cmd: &str, text: &str) -> Result<(), String> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .env("AGENTALLY_TEXT", text)
        .env("VIBEKEY_TEXT", text) // the name before 0.3.0
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("voice.deliver_command failed to start: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    // Reap in the background; a clipboard tool may stay around.
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_and_normalize() {
        assert_eq!(rms_dbfs(&[]), -120.0);
        assert_eq!(rms_dbfs(&[0; 100]), -120.0);
        let full: Vec<i16> = (0..1600)
            .map(|i| if i % 2 == 0 { 32767 } else { -32767 })
            .collect();
        assert!(rms_dbfs(&full).abs() < 0.01);
        // -40 dBFS square wave: +30 dB max, so it ends at -10 dBFS.
        let mut quiet: Vec<i16> = (0..1600)
            .map(|i| if i % 2 == 0 { 328 } else { -328 })
            .collect();
        let g = normalize(&mut quiet);
        assert!((g - 30.0).abs() < 0.1, "gain {g}");
        assert!((rms_dbfs(&quiet) + 10.0).abs() < 0.2);
        // Already loud: never attenuated.
        let mut loud = full.clone();
        assert_eq!(normalize(&mut loud), 0.0);
    }

    #[test]
    fn wav_header() {
        let w = wav(&[1, -1]);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()), 36 + 4);
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 16000);
        assert_eq!(&w[36..40], b"data");
        assert_eq!(&w[44..], &[1, 0, 0xff, 0xff]);
    }

    #[test]
    fn cleans_transcripts() {
        assert_eq!(clean(" Hello world.\n"), "Hello world.");
        assert_eq!(clean("[BLANK_AUDIO]"), "");
        assert_eq!(clean(" (upbeat music) "), "");
        assert_eq!(
            clean("Run the tests [BLANK_AUDIO] now"),
            "Run the tests now"
        );
        assert_eq!(clean("*coughs* okay"), "okay");
        assert_eq!(clean("line one\nline two"), "line one line two");
        assert_eq!(clean("f(x"), "f(x");
        assert_eq!(clean("-ulanzi, agentally"), "ulanzi, agentally");
    }

    #[test]
    fn replaces_whole_words_any_case_longest_first() {
        let r = |pairs: &[(&str, &str)]| {
            let mut v: Vec<(String, String)> = pairs
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect();
            v.sort_by_key(|(f, _)| std::cmp::Reverse(f.len()));
            v
        };
        let rules = r(&[
            ("agent ally d", "agentallyd"),
            ("agent ally", "Agentally"),
            ("al05", "AU05"),
            ("test1", "test 1"),
        ]);
        assert_eq!(
            replace_words("Run Agent Ally D, then agent ally.", &rules),
            "Run agentallyd, then Agentally."
        );
        assert_eq!(replace_words("AL05 test1", &rules), "AU05 test 1");
        // Not inside other words.
        assert_eq!(
            replace_words("ral05 test12 contest1", &rules),
            "ral05 test12 contest1"
        );
        // Replacements are not matched again.
        assert_eq!(replace_words("a", &r(&[("a", "a a")])), "a a");
        assert_eq!(replace_words("naïve al05", &rules), "naïve AU05");
        assert_eq!(replace_words("unchanged", &[]), "unchanged");
        assert_eq!(clean(" - Hello - world"), "Hello - world");
    }

    #[test]
    fn auto_on_the_au05_finds_its_microphone() {
        assert_eq!(capture_target(None, "au05"), Target::Au05);
    }

    #[test]
    fn auto_on_another_device_uses_the_default_input() {
        assert_eq!(capture_target(None, "siri_remote"), Target::Default);
        assert_eq!(capture_target(None, ""), Target::Default);
    }

    #[test]
    fn an_explicit_source_wins_on_any_device() {
        for d in ["au05", "siri_remote", ""] {
            assert_eq!(
                capture_target(Some("my-mic"), d),
                Target::Named("my-mic".into())
            );
        }
    }

    #[test]
    fn finds_the_au05_node() {
        let dump = serde_json::json!([
            {"info": {"props": {"node.name": "alsa_output.usb-AU05_AU05-00.analog-stereo", "media.class": "Audio/Sink"}}},
            {"info": {"props": {"node.name": "alsa_input.pci-0000.analog-stereo", "media.class": "Audio/Source"}}},
            {"info": {"props": {"node.name": "alsa_input.usb-AU05_AU05_2026-00.analog-stereo", "media.class": "Audio/Source"}}},
            {"info": null}
        ]);
        assert_eq!(
            au05_source_in(&dump).as_deref(),
            Some("alsa_input.usb-AU05_AU05_2026-00.analog-stereo")
        );
        assert_eq!(au05_source_in(&serde_json::json!([])), None);
    }

    #[test]
    fn multipart_body() {
        let b = multipart(&[("model", "whisper-1")], b"RIFF");
        let s = String::from_utf8_lossy(&b);
        assert!(s.contains("name=\"model\"\r\n\r\nwhisper-1\r\n"));
        assert!(s.contains("filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFF\r\n"));
        assert!(s.ends_with(&format!("--{BOUNDARY}--\r\n")));
    }
}
