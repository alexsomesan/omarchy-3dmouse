//! Seam 3: the engine (spec §4.1, §4.3, §4.4). Commands in, messages out,
//! with spacenavd and the bridge faked and time driven by a manual clock.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use omarchy_3dmouse::engine::{
    Bridge, Clock, Daemon, DaemonError, DaemonEvent, Engine, Snapshot,
};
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
            onshape: Onshape { bridge: BridgeStatus::Ok, value: Some(0.1) },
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
        Ok(Snapshot { overall: w.overall, axes: w.axes, swap_yz: w.swap_yz })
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
        let engine = Engine::new(
            FakeDaemon(world.clone()),
            FakeBridge(world.clone()),
            clock.clone(),
        );
        let mut h = Harness { world, clock, t0, engine, out: Vec::new() };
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
            .filter_map(|m| if let Message::State(s) = m { Some(s.clone()) } else { None })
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
    assert!(matches!(out[0], Message::Hello { protocol: 1, .. }), "{out:?}");
    let Message::State(state) = &out[1] else { panic!("{out:?}") };
    assert_eq!(state.daemon, DaemonStatus::Ok);
    assert_eq!(state.device.as_deref(), Some("3Dconnexion SpaceNavigator"));
    assert!(!state.swap_yz);
    let v = state.values.unwrap();
    assert_eq!((v.twist, v.pan_lr, v.zoom, v.overall), (3.0, 0.45, 1.0, 1.0));
    assert_eq!(state.onshape, Onshape { bridge: BridgeStatus::Ok, value: Some(0.1) });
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
    assert_eq!(Harness::states(&h.drain())[0].daemon, DaemonStatus::NotInstalled);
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
    ops.iter().filter_map(|o| if let Op::SetAxes(a) = o { Some(*a) } else { None }).collect()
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
    assert!((1..=6).contains(&writes.len()), "{} writes: {ops:?}", writes.len());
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
    assert_eq!(set_axes(&h.ops()), vec![[0.45, 0.45, 1.0001, 1.33, 2.0, 1.33]]);
    h.set(Motion::PanLR, 1.0);
    h.at(400);
    assert_eq!(set_axes(&h.ops()), vec![[1.0001, 0.45, 1.0001, 1.33, 2.0, 1.33]]);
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
