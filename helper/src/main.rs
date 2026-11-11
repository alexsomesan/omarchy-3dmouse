//! omarchy-3dmouse: `serve` for the SpaceMouse plugin, plus a one-shot CLI
//! for debugging and scripting (spec §4.7).

use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use omarchy_3dmouse::bridge::HttpsBridge;
use omarchy_3dmouse::daemon::SpnavDaemon;
use omarchy_3dmouse::engine::{Engine, SystemClock};
use omarchy_3dmouse::protocol::{BridgeStatus, Command, DaemonStatus, Message, Motion};
use omarchy_3dmouse::stdin::{self, Input};

const USAGE: &str = "usage: omarchy-3dmouse serve | get | set <motion> <value> | reset | --version
motions: overall twist tiltFB tiltLR panLR panUD zoom onshape";

/// The longest wait between main-loop wake-ups, so a SIGTERM (which only
/// sets a flag) is acted on promptly.
const MAX_WAIT: Duration = Duration::from_millis(250);
/// Flushing and saving on the way out may take at most this long.
const EXIT_BUDGET: Duration = Duration::from_secs(1);

type SystemEngine = Engine<SpnavDaemon, HttpsBridge, SystemClock>;

fn engine() -> SystemEngine {
    Engine::new(SpnavDaemon::system(), HttpsBridge::system(), SystemClock)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["serve"] => serve(),
        ["get"] => one_shot(None),
        ["set", motion, value] => {
            let Some(motion) = Motion::from_name(motion) else {
                return usage();
            };
            let Some(value) = value.parse::<f64>().ok().filter(|v| v.is_finite()) else {
                return usage();
            };
            one_shot(Some(Command::Set { motion, value }))
        }
        ["reset"] => one_shot(Some(Command::Reset)),
        ["--version"] => {
            println!("omarchy-3dmouse {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(1)
}

/// Writes messages as JSON lines; false once stdout is gone (EPIPE: Rust
/// ignores SIGPIPE, so a closed pipe is an error here, not a signal).
fn write(messages: Vec<Message>) -> bool {
    let mut out = std::io::stdout().lock();
    for msg in messages {
        if writeln!(out, "{}", msg.to_line()).is_err() {
            return false;
        }
    }
    out.flush().is_ok()
}

/// The long-running mode the plugin service starts: JSON lines on
/// stdin/stdout until stdin closes or SIGTERM arrives.
fn serve() -> ExitCode {
    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        // A second signal while flushing exits at once.
        signal_hook::flag::register_conditional_shutdown(sig, 1, stop.clone()).ok();
        signal_hook::flag::register(sig, stop.clone()).ok();
    }

    let (tx, rx) = channel();
    stdin::spawn(tx);
    let mut engine = engine();
    engine.start();
    let mut running = write(engine.take_messages());

    while running && !stop.load(Ordering::Relaxed) {
        let wait = engine
            .next_deadline()
            .map_or(MAX_WAIT, |due| {
                due.saturating_duration_since(Instant::now())
            })
            .min(MAX_WAIT);
        let mut errors = Vec::new();
        match rx.recv_timeout(wait) {
            Ok(Input::Command(cmd)) => engine.handle(cmd),
            Ok(Input::Bad(msg)) => errors.push(Message::error(&msg)),
            Ok(Input::Eof) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        engine.tick();
        running = write(errors) && write(engine.take_messages());
    }

    // Never hang the shell's shutdown: whatever happens, gone in 1 s.
    std::thread::spawn(|| {
        std::thread::sleep(EXIT_BUDGET);
        std::process::exit(0);
    });
    engine.shutdown();
    write(engine.take_messages());
    ExitCode::SUCCESS
}

/// `get`, `set` and `reset`: same engine, applied and saved at once, then
/// one `state` on stdout. Exit 2: spacenavd unavailable; 3: bridge
/// unavailable (for `set onshape`).
fn one_shot(cmd: Option<Command>) -> ExitCode {
    let mut engine = engine();
    engine.start();
    let mut messages = engine.take_messages();
    let state = |msgs: &[Message]| {
        msgs.iter().rev().find_map(|m| {
            if let Message::State(s) = m {
                Some(s.clone())
            } else {
                None
            }
        })
    };
    let first = state(&messages).expect("start sends a state");
    let daemon_down = matches!(
        first.daemon,
        DaemonStatus::NotRunning | DaemonStatus::NotInstalled
    );
    let mut code = ExitCode::SUCCESS;
    match cmd {
        Some(Command::Set {
            motion: Motion::Onshape,
            value,
        }) => {
            if first.onshape.bridge != BridgeStatus::Ok {
                code = ExitCode::from(3);
            } else {
                engine.handle(Command::Set {
                    motion: Motion::Onshape,
                    value,
                });
                engine.apply_now();
            }
        }
        Some(_) if daemon_down => code = ExitCode::from(2),
        Some(cmd) => {
            engine.handle(cmd);
            engine.apply_now();
        }
        None if daemon_down => code = ExitCode::from(2),
        None => {}
    }
    messages.extend(engine.take_messages());
    for m in &messages {
        if let Message::Error { message } = m {
            eprintln!("omarchy-3dmouse: {message}");
            code = ExitCode::from(2);
        }
    }
    let last = state(&messages).unwrap_or(first);
    println!("{}", Message::State(last).to_line());
    code
}
