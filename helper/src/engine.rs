//! The main loop's brain (spec §4.1, §4.3, §4.4): the pending-write table,
//! the deadlines, polling and reconnects. All I/O sits behind the `Daemon`
//! and `Bridge` traits and time comes from a `Clock`, so the timing rules are
//! tested with fakes and a manual clock instead of real sleeps.

use std::time::{Duration, Instant};

use crate::mapping;
use crate::protocol::{self, Command, DaemonStatus, Message, Motion, Onshape, State};

/// A `set` waits this long for more before spacenavd is written (spec §4.3).
const FLUSH_DELAY: Duration = Duration::from_millis(100);
/// The cache is re-read before a flush when older than this (spec §4.4).
const STALE_AFTER: Duration = Duration::from_secs(2);
/// Sent instead of a per-axis 1.0, which `CFG_SAVE` handles wrongly (§4.4).
const NUDGED_ONE: f32 = 1.0001;
/// `commit` saves after this long without another commit (spec §4.3).
const SAVE_DELAY: Duration = Duration::from_secs(1);
/// While the panel is open, spacenavd and the bridge are re-read this often.
const POLL_EVERY: Duration = Duration::from_secs(2);
/// How often the spacenavd socket is drained for `CFG`/`DEV` events and EOF.
/// It costs no requests: spacenavd logs nothing for it. (Two threads and no
/// async runtime means the main loop has to look; spec §4.1.)
const EVENTS_EVERY: Duration = Duration::from_millis(250);
/// Reconnect backoff while spacenavd is unreachable: 2 s, ×1.5, up to 10 s.
const RECONNECT_FIRST: Duration = Duration::from_secs(2);
const RECONNECT_MAX: Duration = Duration::from_secs(10);
/// Onshape POSTs are at least this far apart (spec §4.3, like the overlay).
const POST_GAP: Duration = Duration::from_millis(120);

/// Where "now" comes from.
pub trait Clock {
    fn now(&self) -> Instant;
}

/// The real clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// Why a spacenavd request failed.
#[derive(Debug, Clone, PartialEq)]
pub enum DaemonError {
    /// The connection is gone (EOF, I/O error, timeout): reconnect.
    Lost(String),
    /// spacenavd answered with status −1.
    Refused(String),
}

/// spacenavd's speed settings, as read back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snapshot {
    pub overall: f32,
    pub axes: [f32; 6],
    pub swap_yz: bool,
}

/// Something spacenavd announced on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonEvent {
    /// A `CFG` event (the device's own sensitivity buttons).
    Config,
    /// A `DEV` add/remove event.
    Device,
}

/// One spacenavd session. `connect` builds a fresh one; any `Lost` error
/// means the engine drops it and reconnects later.
pub trait Daemon {
    /// Connects and handshakes; on failure, says whether spacenavd is
    /// `NotRunning` or `NotInstalled`.
    fn connect(&mut self) -> Result<(), DaemonStatus>;
    fn disconnect(&mut self);
    /// `GCFG_SENS`, `GCFG_SENS_AXIS`, `GCFG_SWAPYZ`.
    fn read(&mut self) -> Result<Snapshot, DaemonError>;
    /// `DEV_NAME`; `None` when spacenavd has no device.
    fn device_name(&mut self) -> Result<Option<String>, DaemonError>;
    /// `SCFG_SENS`.
    fn set_overall(&mut self, value: f32) -> Result<(), DaemonError>;
    /// `SCFG_SENS_AXIS`, all six.
    fn set_axes(&mut self, axes: [f32; 6]) -> Result<(), DaemonError>;
    /// `CFG_SAVE`.
    fn save(&mut self) -> Result<(), DaemonError>;
    /// `CFG_RESTORE`.
    fn restore(&mut self) -> Result<(), DaemonError>;
    /// Drains events that arrived since the last call, without blocking.
    fn events(&mut self) -> Result<Vec<DaemonEvent>, DaemonError>;
}

/// The Onshape bridge (unofficial interface, see `bridge.rs`).
pub trait Bridge {
    /// GET, falling back to the unit check to tell why it failed.
    fn read(&mut self) -> Onshape;
    /// POST a value; the result is the bridge's state afterwards.
    fn write(&mut self, value: f64) -> Onshape;
}

/// The connection to spacenavd, as the engine sees it.
enum Link {
    Up {
        snapshot: Snapshot,
        device: Option<String>,
    },
    Down(DaemonStatus),
}

pub struct Engine<D: Daemon, B: Bridge, C: Clock> {
    daemon: D,
    bridge: B,
    clock: C,
    link: Link,
    /// When the cache in `link` was last read from spacenavd.
    last_read: Instant,
    onshape: Onshape,
    /// Latest unsent value per control, already clamped.
    pending_overall: Option<f64>,
    pending_axes: Vec<(Motion, f64)>,
    flush_at: Option<Instant>,
    save_at: Option<Instant>,
    /// spacenavd has live changes that `CFG_SAVE` hasn't written yet.
    daemon_dirty: bool,
    poll_at: Option<Instant>,
    events_at: Option<Instant>,
    last_sent: Option<State>,
    reconnect_at: Option<Instant>,
    backoff: Duration,
    pending_onshape: Option<f64>,
    last_post: Option<Instant>,
    /// Onshape was POSTed since the last `saved` (the bridge saves itself).
    onshape_dirty: bool,
    out: Vec<Message>,
}

impl<D: Daemon, B: Bridge, C: Clock> Engine<D, B, C> {
    pub fn new(daemon: D, bridge: B, clock: C) -> Self {
        let now = clock.now();
        Engine {
            daemon,
            bridge,
            clock,
            link: Link::Down(DaemonStatus::NotRunning),
            last_read: now,
            onshape: Onshape {
                bridge: crate::protocol::BridgeStatus::Absent,
                value: None,
            },
            pending_overall: None,
            pending_axes: Vec::new(),
            flush_at: None,
            save_at: None,
            daemon_dirty: false,
            poll_at: None,
            events_at: None,
            last_sent: None,
            reconnect_at: None,
            backoff: RECONNECT_FIRST,
            pending_onshape: None,
            last_post: None,
            onshape_dirty: false,
            out: Vec::new(),
        }
    }

    /// `hello`, then connect, read everything and send the first `state`.
    pub fn start(&mut self) {
        self.out.push(Message::hello());
        self.connect();
        self.onshape = self.bridge.read();
        self.send_state();
    }

    pub fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::Set { motion, value } => self.set(motion, value),
            Command::Commit => self.save_at = Some(self.clock.now() + SAVE_DELAY),
            Command::Reset => self.reset(),
            Command::Watch { on } => self.watch(on),
            Command::Get => self.get(),
            Command::Ping { id } => self.out.push(Message::Pong { id }),
        }
    }

    /// Runs whatever deadlines are due.
    pub fn tick(&mut self) {
        let now = self.clock.now();
        if self.flush_at.is_some_and(|t| t <= now) {
            self.flush();
        }
        if self.post_at().is_some_and(|t| t <= now) {
            self.post_onshape();
        }
        if self.save_at.is_some_and(|t| t <= now) {
            self.save();
        }
        if self.events_at.is_some_and(|t| t <= now) {
            self.check_events();
        }
        if self.poll_at.is_some_and(|t| t <= now) {
            self.poll();
        }
        if self.reconnect_at.is_some_and(|t| t <= now) {
            self.reconnect_at = None;
            self.connect();
            self.send_state_if_changed();
        }
    }

    /// When `tick` next has something to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        [
            self.flush_at,
            self.post_at(),
            self.save_at,
            self.events_at,
            self.poll_at,
            self.reconnect_at,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn watch(&mut self, on: bool) {
        if !on {
            self.poll_at = None;
            return;
        }
        self.poll_at = Some(self.clock.now() + POLL_EVERY);
        if self.is_up() {
            let result = self.refresh_snapshot();
            self.after_request(result);
        }
        self.onshape = self.bridge.read();
        self.send_state();
    }

    fn get(&mut self) {
        if self.is_up() {
            let result = self.read_all().map(|link| self.link = link);
            self.after_request(result);
        }
        self.onshape = self.bridge.read();
        self.send_state();
    }

    /// The 2 s poll while the panel is open; quiet unless something changed,
    /// and skipped while a write or save is pending so sliders don't jump.
    fn poll(&mut self) {
        self.poll_at = Some(self.clock.now() + POLL_EVERY);
        if self.flush_at.is_some() || self.save_at.is_some() || self.pending_onshape.is_some() {
            return;
        }
        if self.is_up() {
            let result = self.refresh_snapshot();
            self.after_request(result);
        }
        self.onshape = self.bridge.read();
        self.send_state_if_changed();
    }

    /// Drains `CFG`/`DEV` events (and notices EOF) without any request.
    fn check_events(&mut self) {
        self.events_at = Some(self.clock.now() + EVENTS_EVERY);
        let result = (|| {
            let events = self.daemon.events()?;
            if events.contains(&DaemonEvent::Device) {
                let link = self.read_all()?;
                self.link = link;
            } else if events.contains(&DaemonEvent::Config) {
                self.refresh_snapshot()?;
            }
            Ok(())
        })();
        self.after_request(result);
        self.send_state_if_changed();
    }

    fn is_up(&self) -> bool {
        matches!(self.link, Link::Up { .. })
    }

    fn set(&mut self, motion: Motion, value: f64) {
        let value = protocol::clamp(motion, value);
        match motion {
            Motion::Onshape => {
                self.pending_onshape = Some(value);
                if self.post_at().is_some_and(|t| t <= self.clock.now()) {
                    self.post_onshape();
                }
                return;
            }
            Motion::Overall => self.pending_overall = Some(value),
            _ => {
                self.pending_axes.retain(|(m, _)| *m != motion);
                self.pending_axes.push((motion, value));
            }
        }
        if self.flush_at.is_none() {
            self.flush_at = Some(self.clock.now() + FLUSH_DELAY);
        }
    }

    /// When the pending Onshape value may be POSTed.
    fn post_at(&self) -> Option<Instant> {
        self.pending_onshape?;
        Some(
            self.last_post
                .map_or_else(|| self.clock.now(), |t| t + POST_GAP),
        )
    }

    fn post_onshape(&mut self) {
        let Some(value) = self.pending_onshape.take() else {
            return;
        };
        self.last_post = Some(self.clock.now());
        self.onshape = self.bridge.write(value);
        self.onshape_dirty = true;
        self.send_state_if_changed();
    }

    /// Writes the pending table to spacenavd: at most one `SCFG_SENS` and one
    /// `SCFG_SENS_AXIS`, then one read-back and a `state`.
    fn flush(&mut self) {
        self.flush_at = None;
        let overall = self.pending_overall.take();
        let axes = std::mem::take(&mut self.pending_axes);
        if overall.is_none() && axes.is_empty() {
            return;
        }
        if !matches!(self.link, Link::Up { .. }) {
            return;
        }
        let result = self.write(overall, &axes);
        self.after_request(result);
    }

    fn write(&mut self, overall: Option<f64>, axes: &[(Motion, f64)]) -> Result<(), DaemonError> {
        if self.clock.now().duration_since(self.last_read) > STALE_AFTER {
            self.refresh_snapshot()?;
        }
        if let Some(v) = overall {
            self.daemon.set_overall(v as f32)?;
        }
        if !axes.is_empty() {
            let Link::Up { snapshot, .. } = &self.link else {
                unreachable!()
            };
            let mut all = snapshot.axes;
            for (motion, v) in axes {
                let slot = mapping::slot(*motion, snapshot.swap_yz).expect("axis motion");
                all[slot] = *v as f32;
            }
            let [lo, hi] = protocol::MOTION_RANGE;
            let all = all.map(|v| {
                let v = v.clamp(lo as f32, hi as f32);
                if v == 1.0 { NUDGED_ONE } else { v }
            });
            self.daemon.set_axes(all)?;
        }
        self.daemon_dirty = true;
        self.refresh_snapshot()?;
        self.send_state();
        Ok(())
    }

    /// The debounced save: pending writes first, then `CFG_SAVE` +
    /// `CFG_RESTORE`, then `saved`.
    fn save(&mut self) {
        if let Some(post_at) = self.post_at() {
            // The last Onshape value goes out first; `saved` waits for it.
            self.save_at = Some(post_at);
            return;
        }
        self.save_at = None;
        self.flush();
        let result = if self.daemon_dirty && self.is_up() {
            Some(self.save_daemon())
        } else {
            None
        };
        let ok = result.as_ref().is_none_or(Result::is_ok);
        if ok && (result.is_some() || self.onshape_dirty) {
            self.onshape_dirty = false;
            self.out.push(Message::Saved);
        }
        if let Some(result) = result {
            self.after_request(result);
        }
    }

    /// `CFG_SAVE`, then at once `CFG_RESTORE`, so spacenavd re-reads the file
    /// it wrote (avoids its stale-line and line-buffer bugs, spec §4.4).
    fn save_daemon(&mut self) -> Result<(), DaemonError> {
        self.daemon.save()?;
        self.daemon_dirty = false;
        self.daemon.restore()?;
        self.refresh_snapshot()?;
        self.send_state();
        Ok(())
    }

    /// Speeds back to 1.0 with SCFG requests and an immediate save. Never
    /// `CFG_RESET`: that resets everything, not just speed (spec §4.2).
    fn reset(&mut self) {
        self.pending_overall = None;
        self.pending_axes.clear();
        self.flush_at = None;
        self.save_at = None;
        if !matches!(self.link, Link::Up { .. }) {
            return;
        }
        let result = (|| {
            self.daemon.set_overall(1.0)?;
            self.daemon.set_axes([NUDGED_ONE; 6])?;
            self.daemon_dirty = true;
            self.save_daemon()
        })();
        if result.is_ok() {
            self.out.push(Message::Saved);
        }
        self.after_request(result);
    }

    fn refresh_snapshot(&mut self) -> Result<(), DaemonError> {
        let fresh = self.daemon.read()?;
        self.last_read = self.clock.now();
        if let Link::Up { snapshot, .. } = &mut self.link {
            *snapshot = fresh;
        }
        Ok(())
    }

    /// Lost connections go down (and reconnect later); refusals are reported.
    fn after_request(&mut self, result: Result<(), DaemonError>) {
        match result {
            Ok(()) => {}
            Err(DaemonError::Refused(msg)) => self.out.push(Message::error(&msg)),
            Err(DaemonError::Lost(msg)) => {
                eprintln!("spacenavd connection lost: {msg}");
                self.daemon.disconnect();
                self.go_down(DaemonStatus::NotRunning);
                self.send_state();
            }
        }
    }

    /// Before exiting (stdin EOF, SIGTERM): send pending writes, the last
    /// Onshape value, and run a pending save. The caller caps this at 1 s.
    pub fn shutdown(&mut self) {
        self.flush();
        self.post_onshape();
        if self.save_at.is_some() {
            self.save();
        }
    }

    /// The CLI's `set`: apply what is pending and save, without waiting.
    pub fn apply_now(&mut self) {
        self.flush();
        self.post_onshape();
        self.save();
    }

    /// Messages produced since the last call, oldest first.
    pub fn take_messages(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.out)
    }

    /// Connects, handshakes and reads everything; on failure, schedules the
    /// next attempt.
    fn connect(&mut self) {
        match self.daemon.connect() {
            Err(status) => self.go_down(status),
            Ok(()) => match self.read_all() {
                Ok(link) => {
                    self.link = link;
                    self.backoff = RECONNECT_FIRST;
                    self.reconnect_at = None;
                    self.events_at = Some(self.clock.now() + EVENTS_EVERY);
                }
                Err(err) => {
                    eprintln!("spacenavd: first read failed: {err:?}");
                    self.daemon.disconnect();
                    self.go_down(DaemonStatus::NotRunning);
                }
            },
        }
    }

    fn go_down(&mut self, status: DaemonStatus) {
        self.link = Link::Down(status);
        self.events_at = None;
        self.reconnect_at = Some(self.clock.now() + self.backoff);
        self.backoff = self.backoff.mul_f64(1.5).min(RECONNECT_MAX);
    }

    fn read_all(&mut self) -> Result<Link, DaemonError> {
        let snapshot = self.daemon.read()?;
        self.last_read = self.clock.now();
        let device = self.daemon.device_name()?;
        Ok(Link::Up { snapshot, device })
    }

    fn state(&self) -> State {
        let (daemon, device, swap_yz, values) = match &self.link {
            Link::Down(status) => (*status, None, false, None),
            Link::Up {
                snapshot: s,
                device,
            } => (
                if device.is_some() {
                    DaemonStatus::Ok
                } else {
                    DaemonStatus::NoDevice
                },
                device.clone(),
                s.swap_yz,
                Some(mapping::values(s.overall, s.axes, s.swap_yz)),
            ),
        };
        State {
            daemon,
            device,
            swap_yz,
            values,
            onshape: self.onshape,
        }
    }

    fn send_state(&mut self) {
        let state = self.state();
        self.last_sent = Some(state.clone());
        self.out.push(Message::State(state));
    }

    fn send_state_if_changed(&mut self) {
        if self.last_sent.as_ref() != Some(&self.state()) {
            self.send_state();
        }
    }
}
