//! Seam 3: the engine (spec §4.1, §4.3, §4.4). Commands in, messages out,
//! with spacenavd and the bridge faked and time driven by a manual clock.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use omarchy_3dmouse::engine::{Bridge, Clock, Daemon, DaemonError, DaemonEvent, Engine, Snapshot};
use omarchy_3dmouse::protocol::{
    BridgeStatus, Command, DaemonStatus, Message, Motion, Onshape, State,
};

// ---------------------------------------------------------------- fakes ----

#[derive(Clone, Debug, PartialEq)]
enum Op {
    Connect,
    Read,
    DeviceName,
    SetOverall(f32),
    SetAxes([f32; 6]),
    Save,
    Restore,
    Get,
    Post(f64),
}

struct World {
    // spacenavd
    running: bool,
    installed: bool,
    connected: bool,
    overall: f32,
    axes: [f32; 6],
    swap_yz: bool,
    device: Option<String>,
    refuse_save: bool,
    events: Vec<DaemonEvent>,
    // bridge
    onshape: Onshape,
    post_times: Vec<Instant>,
    now: Option<Rc<Cell<Instant>>>,
    // everything both sides were asked to do, in order
    ops: Vec<Op>,
}

impl World {
    fn new() -> Rc<RefCell<World>> {
        Rc::new(RefCell::new(World {
            running: true,
            installed: true,
            connected: false,
            overall: 1.0,
            axes: [0.45, 0.45, 1.0, 1.33, 3.0, 1.33],
            swap_yz: false,
            device: Some("3Dconnexion SpaceNavigator".into()),
            refuse_save: false,
            events: Vec::new(),
            onshape: Onshape {
                bridge: BridgeStatus::Ok,
                value: Some(0.1),
            },
            post_times: Vec::new(),
            now: None,
            ops: Vec::new(),
        }))
    }
}

struct FakeDaemon(Rc<RefCell<World>>);

impl FakeDaemon {
    fn live(&self) -> Result<std::cell::RefMut<'_, World>, DaemonError> {
        let w = self.0.borrow_mut();
        if !w.connected || !w.running {
            return Err(DaemonError::Lost("gone".into()));
        }
        Ok(w)
    }
}

impl Daemon for FakeDaemon {
    fn connect(&mut self) -> Result<(), DaemonStatus> {
        let mut w = self.0.borrow_mut();
        w.ops.push(Op::Connect);
        if !w.installed {
            return Err(DaemonStatus::NotInstalled);
        }
        if !w.running {
            return Err(DaemonStatus::NotRunning);
        }
        w.connected = true;
        Ok(())
    }
    fn disconnect(&mut self) {
        self.0.borrow_mut().connected = false;
    }
    fn read(&mut self) -> Result<Snapshot, DaemonError> {
        let mut w = self.live()?;
        w.ops.push(Op::Read);
        Ok(Snapshot {
            overall: w.overall,
            axes: w.axes,
            swap_yz: w.swap_yz,
        })
    }
    fn device_name(&mut self) -> Result<Option<String>, DaemonError> {
        let mut w = self.live()?;
        w.ops.push(Op::DeviceName);
        Ok(w.device.clone())
    }
    fn set_overall(&mut self, v: f32) -> Result<(), DaemonError> {
        let mut w = self.live()?;
        w.ops.push(Op::SetOverall(v));
        w.overall = v;
        Ok(())
    }
    fn set_axes(&mut self, axes: [f32; 6]) -> Result<(), DaemonError> {
        let mut w = self.live()?;
        w.ops.push(Op::SetAxes(axes));
        w.axes = axes;
        Ok(())
    }
    fn save(&mut self) -> Result<(), DaemonError> {
        let mut w = self.live()?;
        w.ops.push(Op::Save);
        if w.refuse_save {
            return Err(DaemonError::Refused("save refused".into()));
        }
        Ok(())
    }
    fn restore(&mut self) -> Result<(), DaemonError> {
        let mut w = self.live()?;
        w.ops.push(Op::Restore);
        Ok(())
    }
    fn events(&mut self) -> Result<Vec<DaemonEvent>, DaemonError> {
        let mut w = self.live()?;
        Ok(std::mem::take(&mut w.events))
    }
}

struct FakeBridge(Rc<RefCell<World>>);

impl Bridge for FakeBridge {
    fn read(&mut self) -> Onshape {
        let mut w = self.0.borrow_mut();
        w.ops.push(Op::Get);
        w.onshape
    }
    fn write(&mut self, value: f64) -> Onshape {
        let mut w = self.0.borrow_mut();
        w.ops.push(Op::Post(value));
        let t = w.now.as_ref().unwrap().get();
        w.post_times.push(t);
        if w.onshape.bridge == BridgeStatus::Ok {
            w.onshape.value = Some(value);
        }
        w.onshape
    }
}

#[derive(Clone)]
struct ManualClock(Rc<Cell<Instant>>);

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        self.0.get()
    }
}

// --------------------------------------------------------------- harness ----

struct Harness {
    world: Rc<RefCell<World>>,
    clock: ManualClock,
    t0: Instant,
    engine: Engine<FakeDaemon, FakeBridge, ManualClock>,
    out: Vec<Message>,
}

impl Harness {
    fn with(setup: impl FnOnce(&mut World)) -> Harness {
        let world = World::new();
        setup(&mut world.borrow_mut());
        let t0 = Instant::now();
        let clock = ManualClock(Rc::new(Cell::new(t0)));
        world.borrow_mut().now = Some(clock.0.clone());
        let engine = Engine::new(
            FakeDaemon(world.clone()),
            FakeBridge(world.clone()),
            clock.clone(),
        );
        let mut h = Harness {
            world,
            clock,
            t0,
            engine,
            out: Vec::new(),
        };
        h.engine.start();
        h.collect();
        h
    }

    fn new() -> Harness {
        Harness::with(|_| {})
    }

    fn collect(&mut self) {
        self.out.extend(self.engine.take_messages());
    }

    /// Runs every deadline up to `ms` after start, in order, like the main
    /// loop would, then leaves the clock at `ms`.
    fn at(&mut self, ms: u64) {
        let target = self.t0 + Duration::from_millis(ms);
        while let Some(due) = self.engine.next_deadline() {
            if due > target {
                break;
            }
            self.clock.0.set(due.max(self.clock.0.get()));
            self.engine.tick();
            self.collect();
        }
        self.clock.0.set(target);
        self.engine.tick();
        self.collect();
    }

    fn send(&mut self, cmd: Command) {
        self.engine.handle(cmd);
        self.collect();
    }

    fn set(&mut self, motion: Motion, value: f64) {
        self.send(Command::Set { motion, value });
    }

    /// Takes the messages so far.
    fn drain(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.out)
    }

    /// Takes the recorded operations so far.
    fn ops(&mut self) -> Vec<Op> {
        std::mem::take(&mut self.world.borrow_mut().ops)
    }

    fn states(msgs: &[Message]) -> Vec<State> {
        msgs.iter()
            .filter_map(|m| {
                if let Message::State(s) = m {
                    Some(s.clone())
                } else {
                    None
                }
            })
            .collect()
    }
}

fn count(ops: &[Op], pred: impl Fn(&Op) -> bool) -> usize {
    ops.iter().filter(|o| pred(o)).count()
}

// ----------------------------------------------------------------- tests ----

#[test]
fn starts_with_hello_then_a_full_state() {
    let mut h = Harness::new();
    let out = h.drain();
    assert!(
        matches!(out[0], Message::Hello { protocol: 1, .. }),
        "{out:?}"
    );
    let Message::State(state) = &out[1] else {
        panic!("{out:?}")
    };
    assert_eq!(state.daemon, DaemonStatus::Ok);
    assert_eq!(state.device.as_deref(), Some("3Dconnexion SpaceNavigator"));
    assert!(!state.swap_yz);
    let v = state.values.unwrap();
    assert_eq!(
        (v.twist, v.pan_lr, v.zoom, v.overall),
        (3.0, 0.45, 1.0, 1.0)
    );
    assert_eq!(
        state.onshape,
        Onshape {
            bridge: BridgeStatus::Ok,
            value: Some(0.1)
        }
    );
    assert_eq!(out.len(), 2);
}

#[test]
fn reports_why_spacenavd_is_unavailable() {
    let mut h = Harness::with(|w| w.running = false);
    let s = Harness::states(&h.drain());
    assert_eq!(s[0].daemon, DaemonStatus::NotRunning);
    assert_eq!((s[0].values, s[0].device.clone()), (None, None));

    let mut h = Harness::with(|w| {
        w.running = false;
        w.installed = false;
    });
    assert_eq!(
        Harness::states(&h.drain())[0].daemon,
        DaemonStatus::NotInstalled
    );
}

#[test]
fn without_a_device_values_are_still_reported() {
    let mut h = Harness::with(|w| w.device = None);
    let s = &Harness::states(&h.drain())[0];
    assert_eq!(s.daemon, DaemonStatus::NoDevice);
    assert_eq!(s.device, None);
    assert!(s.values.is_some());
}

// ---- write coalescing, clamping, nudge (spec §4.3, §4.4) ----

fn set_axes(ops: &[Op]) -> Vec<[f32; 6]> {
    ops.iter()
        .filter_map(|o| {
            if let Op::SetAxes(a) = o {
                Some(*a)
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn a_drag_of_30_sets_in_500_ms_costs_at_most_6_axis_writes() {
    let mut h = Harness::new();
    h.ops();
    h.drain();
    for i in 0..30u64 {
        h.at(i * 17);
        h.set(Motion::Twist, 3.0 - 0.5 * (i as f64 + 1.0) / 30.0);
    }
    h.at(800);
    let ops = h.ops();
    let writes = set_axes(&ops);
    assert!(
        (1..=6).contains(&writes.len()),
        "{} writes: {ops:?}",
        writes.len()
    );
    assert_eq!(writes.last().unwrap()[4], 2.5, "twist is RY (slot 4)");
    assert_eq!(count(&ops, |o| matches!(o, Op::SetOverall(_))), 0);
    // Each flush is read back and reported.
    let states = Harness::states(&h.drain());
    assert_eq!(states.len(), writes.len());
    assert_eq!(states.last().unwrap().values.unwrap().twist, 2.5);
}

#[test]
fn a_set_is_applied_100_ms_after_it_arrives() {
    let mut h = Harness::new();
    h.ops();
    h.set(Motion::PanLR, 0.8);
    h.at(99);
    assert!(set_axes(&h.ops()).is_empty());
    h.at(100);
    assert_eq!(set_axes(&h.ops()).len(), 1);
}

#[test]
fn overall_is_one_global_write_and_never_nudged() {
    let mut h = Harness::new();
    h.ops();
    h.set(Motion::Overall, 1.0);
    h.at(200);
    let ops = h.ops();
    assert!(ops.contains(&Op::SetOverall(1.0)), "{ops:?}");
    assert!(set_axes(&ops).is_empty(), "{ops:?}");
}

#[test]
fn per_axis_values_of_exactly_one_are_sent_as_1_0001() {
    let mut h = Harness::new();
    h.ops();
    h.set(Motion::Twist, 2.0);
    h.at(200);
    // zoom (TZ, slot 2) is 1.0 in spacenavd already: it is nudged too.
    assert_eq!(
        set_axes(&h.ops()),
        vec![[0.45, 0.45, 1.0001, 1.33, 2.0, 1.33]]
    );
    h.set(Motion::PanLR, 1.0);
    h.at(400);
    assert_eq!(
        set_axes(&h.ops()),
        vec![[1.0001, 0.45, 1.0001, 1.33, 2.0, 1.33]]
    );
}

#[test]
fn every_value_sent_is_clamped_to_its_range() {
    let mut h = Harness::with(|w| w.axes = [6.0, 0.45, 1.5, 1.33, 3.0, 0.01]);
    h.ops();
    h.set(Motion::Twist, 9.0);
    h.set(Motion::Overall, 0.0);
    h.at(200);
    let ops = h.ops();
    assert!(ops.contains(&Op::SetOverall(0.1)), "{ops:?}");
    assert_eq!(set_axes(&ops), vec![[4.0, 0.45, 1.5, 1.33, 4.0, 0.1]]);
}

#[test]
fn a_stale_cache_is_re_read_before_writing_all_six() {
    let mut h = Harness::new();
    h.at(3000);
    h.world.borrow_mut().axes[0] = 0.8; // another client changed pan
    h.ops();
    h.set(Motion::Twist, 2.0);
    h.at(3200);
    let ops = h.ops();
    assert_eq!(ops[0], Op::Read, "{ops:?}");
    assert_eq!(set_axes(&ops)[0][0], 0.8);
}

// ---- save and reset (spec §4.3, §4.4) ----

fn saves(ops: &[Op]) -> usize {
    count(ops, |o| *o == Op::Save)
}

fn saved(msgs: &[Message]) -> usize {
    msgs.iter().filter(|m| **m == Message::Saved).count()
}

#[test]
fn commit_saves_once_a_second_later_then_reports_saved() {
    let mut h = Harness::new();
    h.set(Motion::Twist, 2.5);
    h.send(Command::Commit);
    h.ops();
    h.drain();
    h.at(999);
    assert_eq!(saves(&h.ops()), 0);
    assert_eq!(saved(&h.drain()), 0);
    h.at(1000);
    let ops = h.ops();
    let save = ops.iter().position(|o| *o == Op::Save).expect("saved");
    assert_eq!(
        ops[save + 1],
        Op::Restore,
        "CFG_RESTORE right after CFG_SAVE: {ops:?}"
    );
    assert_eq!(saves(&ops), 1);
    let out = h.drain();
    assert_eq!(saved(&out), 1);
    assert_eq!(out.last(), Some(&Message::Saved));
}

#[test]
fn a_second_commit_re_arms_the_save_timer() {
    let mut h = Harness::new();
    h.set(Motion::Twist, 2.5);
    h.send(Command::Commit);
    h.at(600);
    h.set(Motion::Twist, 2.0);
    h.send(Command::Commit);
    h.ops();
    h.at(1599);
    assert_eq!(saves(&h.ops()), 0);
    h.at(1600);
    assert_eq!(saves(&h.ops()), 1);
}

#[test]
fn a_save_flushes_pending_writes_first() {
    let mut h = Harness::new();
    h.ops();
    h.send(Command::Commit);
    h.at(950);
    h.set(Motion::Zoom, 2.0); // its flush would be at 1050
    h.at(1000);
    let ops = h.ops();
    let write = ops
        .iter()
        .position(|o| matches!(o, Op::SetAxes(_)))
        .expect("flushed");
    let save = ops.iter().position(|o| *o == Op::Save).expect("saved");
    assert!(write < save, "{ops:?}");
}

#[test]
fn a_refused_save_reports_an_error_and_no_saved() {
    let mut h = Harness::with(|w| w.refuse_save = true);
    h.set(Motion::Twist, 2.5);
    h.send(Command::Commit);
    h.drain();
    h.at(1100);
    let out = h.drain();
    assert_eq!(saved(&out), 0);
    assert!(
        out.iter().any(|m| matches!(m, Message::Error { .. })),
        "{out:?}"
    );
    assert!(!h.ops().contains(&Op::Restore));
}

#[test]
fn reset_sets_speeds_to_one_and_saves_without_cfg_reset() {
    let mut h = Harness::new();
    h.set(Motion::Twist, 2.5); // pending: cancelled by reset
    h.send(Command::Commit); // pending save: cancelled too
    h.ops();
    h.drain();
    h.send(Command::Reset);
    assert_eq!(
        h.ops(),
        vec![
            Op::SetOverall(1.0),
            Op::SetAxes([1.0001; 6]),
            Op::Save,
            Op::Restore,
            Op::Read,
        ]
    );
    let out = h.drain();
    assert!(matches!(out[0], Message::State(_)), "{out:?}");
    assert_eq!(out[1], Message::Saved);
    assert_eq!(out.len(), 2);
    h.at(2000);
    let later = h.ops();
    assert!(
        set_axes(&later).is_empty() && saves(&later) == 0,
        "{later:?}"
    );
}

#[test]
fn reset_leaves_onshape_alone() {
    let mut h = Harness::new();
    h.ops();
    h.send(Command::Reset);
    assert!(!h.ops().iter().any(|o| matches!(o, Op::Post(_))));
}

// ---- polling, events, get, ping (spec §4.3, §3.3) ----

fn reads(ops: &[Op]) -> usize {
    count(ops, |o| *o == Op::Read)
}

fn gets(ops: &[Op]) -> usize {
    count(ops, |o| *o == Op::Get)
}

#[test]
fn nothing_is_requested_while_the_panel_is_closed() {
    let mut h = Harness::new();
    h.ops();
    h.at(20_000);
    assert_eq!(h.ops(), vec![]);
}

#[test]
fn watching_re_reads_at_once_then_every_2_s() {
    let mut h = Harness::new();
    h.ops();
    h.drain();
    h.send(Command::Watch { on: true });
    let ops = h.ops();
    assert_eq!((reads(&ops), gets(&ops)), (1, 1), "{ops:?}");
    assert_eq!(Harness::states(&h.drain()).len(), 1);
    h.at(1999);
    assert_eq!(h.ops(), vec![]);
    h.at(2000);
    let ops = h.ops();
    assert_eq!((reads(&ops), gets(&ops)), (1, 1), "{ops:?}");
    h.at(6000);
    assert_eq!(reads(&h.ops()), 2);
    // Nothing changed, so polling sent no state.
    assert!(Harness::states(&h.drain()).is_empty());
    h.send(Command::Watch { on: false });
    h.ops();
    h.at(20_000);
    assert_eq!(h.ops(), vec![]);
}

#[test]
fn a_poll_that_finds_a_change_sends_state() {
    let mut h = Harness::new();
    h.send(Command::Watch { on: true });
    h.drain();
    h.world.borrow_mut().axes[0] = 0.8; // omarchy-3dmouse set panLR 0.8
    h.world.borrow_mut().onshape.value = Some(0.3); // the overlay moved
    h.at(2000);
    let s = Harness::states(&h.drain());
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].values.unwrap().pan_lr, 0.8);
    assert_eq!(s[0].onshape.value, Some(0.3));
}

#[test]
fn polling_skips_while_a_write_or_save_is_pending() {
    let mut h = Harness::new();
    h.send(Command::Watch { on: true });
    h.at(1950);
    h.set(Motion::Twist, 2.0); // flush at 2050
    h.send(Command::Commit); // save at 2950
    h.ops();
    h.at(2949);
    assert_eq!(gets(&h.ops()), 0, "no poll mid-drag");
    h.at(3000);
    h.ops();
    h.at(4000);
    assert_eq!(gets(&h.ops()), 1, "polling resumes");
}

#[test]
fn a_config_event_re_reads_even_with_the_panel_closed() {
    let mut h = Harness::new();
    h.drain();
    h.ops();
    {
        let mut w = h.world.borrow_mut();
        w.overall = 1.5; // the device's own sensitivity button
        w.events.push(DaemonEvent::Config);
    }
    h.at(300);
    assert_eq!(reads(&h.ops()), 1);
    assert_eq!(Harness::states(&h.drain())[0].values.unwrap().overall, 1.5);
}

#[test]
fn device_events_re_query_the_device_name() {
    let mut h = Harness::new();
    h.drain();
    {
        let mut w = h.world.borrow_mut();
        w.device = None;
        w.events.push(DaemonEvent::Device);
    }
    h.at(300);
    let s = Harness::states(&h.drain());
    assert_eq!(s[0].daemon, DaemonStatus::NoDevice);
    {
        let mut w = h.world.borrow_mut();
        w.device = Some("3Dconnexion SpaceNavigator".into());
        w.events.push(DaemonEvent::Device);
    }
    h.at(600);
    assert_eq!(Harness::states(&h.drain())[0].daemon, DaemonStatus::Ok);
}

#[test]
fn get_re_reads_everything_and_always_answers_with_state() {
    let mut h = Harness::new();
    h.ops();
    h.drain();
    h.send(Command::Get);
    let ops = h.ops();
    assert_eq!((reads(&ops), gets(&ops)), (1, 1), "{ops:?}");
    assert!(ops.contains(&Op::DeviceName));
    assert_eq!(Harness::states(&h.drain()).len(), 1);
}

#[test]
fn ping_is_answered_with_pong() {
    let mut h = Harness::new();
    h.drain();
    h.send(Command::Ping { id: 17 });
    assert_eq!(h.drain(), vec![Message::Pong { id: 17 }]);
}

// ---- reconnect (spec §4.3) ----

fn connects(ops: &[Op]) -> usize {
    count(ops, |o| *o == Op::Connect)
}

#[test]
fn a_spacenavd_stop_shows_within_a_second() {
    let mut h = Harness::new();
    h.drain();
    h.world.borrow_mut().running = false;
    h.at(1000);
    let s = Harness::states(&h.drain());
    assert_eq!(s.len(), 1, "{s:?}");
    assert_eq!(s[0].daemon, DaemonStatus::NotRunning);
    assert_eq!(s[0].values, None);
}

#[test]
fn reconnects_back_off_from_2_s_by_1_5_up_to_10_s() {
    let mut h = Harness::new();
    h.world.borrow_mut().running = false; // lost at the 250 ms event check
    let mut total = 0;
    let mut connects_by = |h: &mut Harness, ms| {
        h.at(ms);
        total += connects(&h.ops());
        total
    };
    connects_by(&mut h, 0); // start's own connect
    let base = connects_by(&mut h, 2249);
    assert_eq!(connects_by(&mut h, 2250) - base, 1);
    assert_eq!(connects_by(&mut h, 5249) - base, 1);
    assert_eq!(connects_by(&mut h, 5250) - base, 2); // +3 s
    assert_eq!(connects_by(&mut h, 9750) - base, 3); // +4.5 s
    assert_eq!(connects_by(&mut h, 16_500) - base, 4); // +6.75 s
    assert_eq!(connects_by(&mut h, 26_499) - base, 4);
    assert_eq!(connects_by(&mut h, 26_500) - base, 5); // +10 s, capped
    assert_eq!(connects_by(&mut h, 36_500) - base, 6); // +10 s
}

#[test]
fn a_restarted_spacenavd_is_picked_up_and_re_read() {
    let mut h = Harness::new();
    h.world.borrow_mut().running = false;
    h.at(1000);
    {
        let mut w = h.world.borrow_mut();
        w.running = true;
        w.axes[4] = 2.0; // /etc/spnavrc reloaded
    }
    h.drain();
    h.at(2250);
    let s = Harness::states(&h.drain());
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].daemon, DaemonStatus::Ok);
    assert_eq!(s[0].values.unwrap().twist, 2.0);
}

#[test]
fn an_uninstalled_spacenavd_is_reported_on_the_next_retry() {
    let mut h = Harness::with(|w| w.running = false);
    h.drain();
    h.world.borrow_mut().installed = false;
    h.at(2000);
    let s = Harness::states(&h.drain());
    assert_eq!(s.last().unwrap().daemon, DaemonStatus::NotInstalled);
    h.at(20_000);
    assert!(Harness::states(&h.drain()).is_empty(), "no news, no state");
}

// ---- Onshape calibration (spec §4.3, §4.5) ----

fn posts(ops: &[Op]) -> Vec<f64> {
    ops.iter()
        .filter_map(|o| if let Op::Post(v) = o { Some(*v) } else { None })
        .collect()
}

#[test]
fn onshape_posts_are_at_least_120_ms_apart_and_end_on_the_latest_value() {
    let mut h = Harness::new();
    h.ops();
    for i in 0..40u64 {
        h.at(i * 16);
        h.set(Motion::Onshape, 0.1 + i as f64 * 0.01);
    }
    h.at(1000);
    let ops = h.ops();
    let sent = posts(&ops);
    assert_eq!(*sent.last().unwrap(), 0.1 + 39.0 * 0.01, "{sent:?}");
    assert!(sent.len() <= 7, "{} posts for a 640 ms drag", sent.len());
    let times = h.world.borrow().post_times.clone();
    for pair in times.windows(2) {
        assert!(pair[1] - pair[0] >= Duration::from_millis(120), "{times:?}");
    }
    // spacenavd is not touched, and the panel hears the new value.
    assert!(set_axes(&ops).is_empty() && saves(&ops) == 0, "{ops:?}");
    let last = Harness::states(&h.drain()).pop().unwrap();
    assert_eq!(last.onshape.value, Some(0.1 + 39.0 * 0.01));
}

#[test]
fn the_first_onshape_value_is_posted_at_once() {
    let mut h = Harness::new();
    h.ops();
    h.set(Motion::Onshape, 0.5);
    assert_eq!(posts(&h.ops()), vec![0.5]);
}

#[test]
fn onshape_values_are_clamped_to_0_05_through_3() {
    let mut h = Harness::new();
    h.ops();
    h.set(Motion::Onshape, 9.0);
    h.at(200);
    h.set(Motion::Onshape, 0.0);
    assert_eq!(posts(&h.ops()), vec![3.0, 0.05]);
}

#[test]
fn commit_after_an_onshape_only_drag_still_says_saved() {
    let mut h = Harness::new();
    h.set(Motion::Onshape, 0.4);
    h.at(50);
    h.set(Motion::Onshape, 0.5); // pending until 120 ms
    h.send(Command::Commit);
    h.drain();
    h.ops();
    h.at(1100);
    let ops = h.ops();
    assert_eq!(posts(&ops), vec![0.5]);
    assert_eq!(saves(&ops), 0, "no CFG_SAVE for Onshape: {ops:?}");
    assert_eq!(saved(&h.drain()), 1);
}

// ---- shutdown and one-shot use (spec §4.1, §4.7) ----

#[test]
fn shutdown_flushes_pending_writes_and_runs_a_pending_save() {
    let mut h = Harness::new();
    h.set(Motion::Twist, 2.5);
    h.send(Command::Commit);
    h.at(50);
    h.set(Motion::Onshape, 0.7);
    h.at(60);
    h.set(Motion::Onshape, 0.8); // still inside the 120 ms gap
    h.ops();
    h.engine.shutdown();
    let ops = h.ops();
    assert_eq!(set_axes(&ops).last().unwrap()[4], 2.5, "{ops:?}");
    assert_eq!(posts(&ops), vec![0.8]);
    let save = ops.iter().position(|o| *o == Op::Save).expect("saved");
    assert_eq!(ops[save + 1], Op::Restore);
}

#[test]
fn shutdown_without_a_commit_flushes_but_does_not_save() {
    let mut h = Harness::new();
    h.set(Motion::Twist, 2.5);
    h.ops();
    h.engine.shutdown();
    let ops = h.ops();
    assert_eq!(set_axes(&ops).len(), 1);
    assert_eq!(saves(&ops), 0);
}

#[test]
fn shutdown_with_nothing_pending_sends_nothing() {
    let mut h = Harness::new();
    h.ops();
    h.engine.shutdown();
    assert_eq!(h.ops(), vec![]);
}

#[test]
fn apply_now_writes_and_saves_without_waiting() {
    let mut h = Harness::new();
    h.set(Motion::PanLR, 0.8);
    h.ops();
    h.drain();
    h.engine.apply_now();
    h.collect();
    let ops = h.ops();
    assert_eq!(set_axes(&ops).len(), 1);
    assert_eq!(saves(&ops), 1);
    assert_eq!(h.drain().last(), Some(&Message::Saved));
}
