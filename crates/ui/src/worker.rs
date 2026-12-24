use cycler_core::cycle::{Demand, Plan, Runner, StepResult};
use cycler_core::device::LoadState;
use cycler_core::log::{CsvLog, Row};
use cycler_core::pack::Snapshot;
use cycler_core::{Charger, Discharger, Pack, open_charger, open_discharger, open_pack};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

pub enum Command {
    /// What the battery is, for a pack that cannot say so itself.
    SetProfile(cycler_core::chemistry::PackProfile),
    /// Capacity the last cycle test measured, for a pack that cannot report
    /// one itself. `None` forgets it and puts the panel back to guessing from
    /// voltage.
    SetCapacity(Option<f64>),
    Start(Plan),
    /// Change the currents and clocks of a charge that is already running.
    Tune(cycler_core::charge::Tuning),
    TuneLoad(cycler_core::discharge::Tuning),
    Stop,
    Quit,
}

#[derive(Clone)]
pub struct Update {
    pub at: Instant,
    pub snapshot: Option<Snapshot>,
    pub demand: Demand,
    pub note: String,
    pub running: bool,
    /// How many steps the running plan has. A plain charge is a one-step plan
    /// internally, and should not look like a cycle test in the UI.
    pub plan_steps: usize,
    pub plan_repeat: usize,
    pub cycle: usize,
    pub step_label: String,
    pub step_index: usize,
    /// What the running plan will do, in order.
    pub plan_labels: Vec<String>,
    /// Which stage of a charge is running, and the mode it was started in,
    /// which decides what stages the sequence has at all.
    pub charge_stage: Option<(cycler_core::charge::Mode, cycler_core::charge::Phase)>,
    pub results: Vec<StepResult>,
    pub measured_ah: Option<f64>,
    /// Capacity the pack is being tracked against, once a cycle has measured
    /// one.
    pub learned_ah: Option<f64>,
    pub error: Option<String>,
    pub pack_name: String,
    pub charger_name: String,
    /// Whether a supply is actually open. Without one there is nothing to
    /// charge with, and the controls that pretend otherwise are a lie.
    pub has_charger: bool,
    pub charger: Option<(f64, f64)>,
    /// What the supply says it is doing, not what we asked it to do.
    pub charger_output: Option<bool>,
    pub charger_regulation: Option<cycler_core::device::Regulation>,
    pub load_name: String,
    pub has_load: bool,
    pub load: Option<LoadState>,
    /// A load that cannot be switched from here: a resistor bank, a bulb.
    pub load_manual: bool,
    /// An instrument that does not agree with the battery, or sees no
    /// battery at all while it is switched on.
    pub mismatch: Option<cycler_core::agree::Mismatch>,
    pub load_modes: Vec<cycler_core::device::LoadMode>,
}

pub struct Session {
    pub tx: Sender<Command>,
    pub rx: Receiver<Update>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Session {
    /// Stop the hardware and wait for the worker to let go of the ports. A
    /// reconnect that does not wait races the old session for the same serial
    /// device, and whichever loses comes back as "no battery".
    pub fn close(mut self) {
        let _ = self.tx.send(Command::Quit);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// A session with nothing behind it, for the screenshots in `docs/` and for
/// working on the panel without a pack on the bench. It plays back three
/// hours of a 15S charge and then keeps going in real time.
pub fn demo_update(at: Instant, minute: f64) -> Update {
    use cycler_core::charge::{Mode, Phase};
    use cycler_core::device::{LoadMode, Regulation};
    const N: usize = 15;
    const REST: [i16; N] = [1, 11, 14, -8, -4, -30, 9, -4, -3, -4, 15, -16, 0, 9, 25];
    let taper = (-minute / 55.0).exp();
    let current = 0.20 + 2.80 * taper;
    let climb = 3452.0 - 34.0 * taper;
    let cells: Vec<u16> = REST
        .iter()
        .enumerate()
        .map(|(i, off)| {
            let wobble = ((minute / 7.0) + i as f64).sin() * 1.5;
            (climb + *off as f64 * (1.0 + 0.6 * (1.0 - taper)) + wobble).round() as u16
        })
        .collect();
    let pack_v = cells.iter().map(|c| *c as f64).sum::<f64>() / 1000.0;
    let hi = cells.iter().copied().max().unwrap_or(0);
    let balancing = cells
        .iter()
        .enumerate()
        .filter(|(_, c)| **c >= hi - 18)
        .map(|(i, _)| i)
        .collect();
    Update {
        at,
        snapshot: Some(Snapshot {
            cells_mv: cells,
            balancing,
            pack_v,
            current_a: current,
            temp_c: 23.1 + minute / 240.0,
            soc: 100,
            soc_estimated: false,
            alarms: Vec::new(),
            soh: Some(87.0),
            cycles: Some(1328.0),
            rated_ah: Some(50.0),
        }),
        demand: Demand {
            charger_on: true,
            charger_v: 52.50,
            charger_a: 3.0,
            load_on: false,
            load_mode: LoadMode::Cc,
            load_value: 0.0,
            load_cutoff_v: 45.0,
        },
        note: format!(
            "absorb {:.1} h, 52.50 V, {current:.2} A (term 2.50)",
            minute / 60.0
        ),
        running: true,
        plan_steps: 4,
        plan_repeat: 3,
        cycle: 1,
        step_label: "charge Standard".into(),
        step_index: 0,
        plan_labels: vec![
            "charge".into(),
            "rest 30 m".into(),
            "discharge".into(),
            "rest 30 m".into(),
        ],
        charge_stage: Some((Mode::Standard, Phase::Absorb)),
        results: Vec::new(),
        measured_ah: Some(46.2),
        // A BMS pack reports its own state of charge, so nothing is being
        // counted against a measured capacity here.
        learned_ah: None,
        error: None,
        pack_name: "US2000C K21C022C321C1526".into(),
        charger_name: "OWON,SPE6103,25521912,FV:V5.5.0".into(),
        has_charger: true,
        charger: Some((pack_v + 0.04, current)),
        charger_output: Some(true),
        charger_regulation: Some(Regulation::Cv),
        load_name: "ATORCH DL24 V1.0.9".into(),
        has_load: true,
        load: Some(LoadState {
            setpoint: 3.0,
            volts: pack_v + 0.05,
            temp_c: 24.0,
            ..Default::default()
        }),
        mismatch: None,
        load_manual: false,
        load_modes: vec![LoadMode::Cc, LoadMode::Cp, LoadMode::Cv, LoadMode::Cr],
    }
}

impl Session {
    /// How far back the playback starts, so the caller can line its clock up
    /// with the backlog this session is about to send.
    pub const DEMO_HISTORY: Duration = Duration::from_secs(3 * 3600);

    pub fn demo() -> Self {
        let (tx, cmd_rx) = channel::<Command>();
        let (up_tx, rx) = channel::<Update>();
        let handle = std::thread::spawn(move || {
            let step = Duration::from_secs(30);
            let t0 = Instant::now();
            let start = t0 - Session::DEMO_HISTORY;
            let mut minute = 0.0;
            while start + Duration::from_secs_f64(minute * 60.0) < t0 {
                let at = start + Duration::from_secs_f64(minute * 60.0);
                if up_tx.send(demo_update(at, minute)).is_err() {
                    return;
                }
                minute += step.as_secs_f64() / 60.0;
            }
            loop {
                if matches!(cmd_rx.recv_timeout(step), Ok(Command::Quit)) {
                    return;
                }
                minute += step.as_secs_f64() / 60.0;
                if up_tx.send(demo_update(Instant::now(), minute)).is_err() {
                    return;
                }
            }
        });
        Self {
            tx,
            rx,
            handle: Some(handle),
        }
    }

    pub fn spawn(
        pack_spec: String,
        charger_spec: String,
        load_spec: Option<String>,
        log: Option<PathBuf>,
        poll: Duration,
    ) -> Self {
        let (tx, cmd_rx) = channel::<Command>();
        let (up_tx, rx) = channel::<Update>();
        let handle = std::thread::spawn(move || {
            run(pack_spec, charger_spec, load_spec, log, poll, cmd_rx, up_tx)
        });
        Self {
            tx,
            rx,
            handle: Some(handle),
        }
    }
}

struct Devices {
    pack: Option<Box<dyn Pack>>,
    charger: Option<Box<dyn Charger>>,
    load: Option<Box<dyn Discharger>>,
    pack_name: String,
    charger_name: String,
    load_name: String,
    errors: Vec<String>,
}

fn open(pack_spec: &str, charger_spec: &str, load_spec: Option<&str>) -> Devices {
    let mut d = Devices {
        pack: None,
        charger: None,
        load: None,
        pack_name: String::new(),
        charger_name: String::new(),
        load_name: String::new(),
        errors: Vec::new(),
    };
    match open_pack(pack_spec) {
        Ok(p) => {
            d.pack_name = p.name();
            d.pack = Some(p);
        }
        Err(e) => d.errors.push(format!("battery: {e:#}")),
    }
    match open_charger(charger_spec) {
        Ok(mut c) => {
            // A supply left delivering by a killed process is the one state
            // that must never survive a reconnect.
            let mut on = c.output_on().ok().flatten();
            if on.is_none() {
                std::thread::sleep(Duration::from_millis(300));
                on = c.output_on().ok().flatten();
            }
            if on == Some(true) {
                let _ = c.stop();
                d.errors
                    .push("charger was left on; output forced off".into());
            }
            d.charger_name = c.name();
            d.charger = Some(c);
        }
        Err(e) => d.errors.push(format!("charger: {e:#}")),
    }
    if let Some(spec) = load_spec {
        match open_discharger(spec) {
            Ok(l) => {
                d.load_name = l.name();
                d.load = Some(l);
            }
            Err(e) => d.errors.push(format!("load: {e:#}")),
        }
    }
    d
}

/// Send only what changed: the OWON takes a quarter second per command and
/// the DL24 is polled, so re-sending a setpoint every tick costs samples.
/// How far the load's own voltage reading may differ from the pack's before
/// they are clearly not connected to the same battery.
fn mismatched(pack_v: f64, load_v: f64) -> bool {
    cycler_core::agree::disagrees(pack_v, load_v)
}

fn apply(d: &mut Devices, want: Demand, have: Demand, pack_v: f64) -> Result<(), String> {
    if let Some(c) = d.charger.as_mut() {
        if want.charger_on && (want.charger_a != have.charger_a || want.charger_v != have.charger_v)
        {
            c.set(want.charger_v, want.charger_a)
                .map_err(|e| format!("{e:#}"))?;
        }
        if want.charger_on != have.charger_on {
            let _ = if want.charger_on { c.start() } else { c.stop() };
        }
    }
    if let Some(l) = d.load.as_mut() {
        if !l.controllable() {
            return Ok(());
        }
        if want.load_on && (want.load_value != have.load_value || want.load_mode != have.load_mode)
        {
            let _ = l.set_mode(want.load_mode, want.load_value);
        }
        if want.load_on && want.load_cutoff_v != have.load_cutoff_v {
            let _ = l.set_cutoff_volts(want.load_cutoff_v);
        }
        if want.load_on && !have.load_on {
            // The load measures its own terminals. If that does not match the
            // pack, it is wired to something else, and discharging it would
            // be a test of the wrong battery at best.
            let load_v = l.state().map(|s| s.volts).unwrap_or(0.0);
            if mismatched(pack_v, load_v) {
                return Err(format!(
                    "load sees {load_v:.2} V but the pack is {pack_v:.2} V: \
                     check what the load is connected to"
                ));
            }
        }
        if want.load_on != have.load_on {
            let r = if want.load_on { l.start() } else { l.stop() };
            if let Err(e) = r {
                return Err(format!("{e:#}"));
            }
        }
    }
    Ok(())
}

fn stop_all(d: &mut Devices) {
    if let Some(c) = d.charger.as_mut() {
        let _ = c.stop();
    }
    if let Some(l) = d.load.as_mut() {
        let _ = l.stop();
    }
}

fn abort(runner: &mut Option<Runner>, why: &str) {
    if let Some(mut r) = runner.take() {
        r.abort(why);
    }
}

fn run(
    pack_spec: String,
    charger_spec: String,
    load_spec: Option<String>,
    log_path: Option<PathBuf>,
    poll: Duration,
    cmd_rx: Receiver<Command>,
    up_tx: Sender<Update>,
) {
    let mut dev = open(&pack_spec, &charger_spec, load_spec.as_deref());
    let mut runner: Option<Runner> = None;
    let mut demand = Demand::default();
    let mut fails = 0u32;
    // A supply that has just been switched on, and a load that polls slowly,
    // both read nothing for a moment. Three polls in a row is a fault; one
    // is a device catching up.
    let mut disagreeing = 0u32;
    let mut refused: Option<String> = None;
    let mut log = log_path.and_then(|p| match CsvLog::create(&p) {
        Ok(l) => Some(l),
        Err(e) => {
            dev.errors.push(format!("log: {e:#}"));
            None
        }
    });

    let mut wait = Duration::from_millis(0);
    loop {
        // Drain commands, sleeping out the poll interval here rather than at
        // the end of the loop: a Quit then takes effect immediately instead of
        // up to one poll later, which is what makes reconnects deterministic.
        let deadline = Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let cmd = if left.is_zero() {
                cmd_rx.try_recv().map_err(|e| match e {
                    TryRecvError::Empty => RecvTimeoutError::Timeout,
                    TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                })
            } else {
                cmd_rx.recv_timeout(left)
            };
            match cmd {
                // One run at a time. Two plans over one battery would fight
                // over the same supply and load, and the second would inherit
                // a rig the first left mid-stage.
                Ok(Command::Start(_)) if runner.is_some() => {
                    refused = Some("already running: stop it before starting another".into());
                }
                Ok(Command::Start(plan)) => {
                    stop_all(&mut dev);
                    // Clamp the supply in hardware before anything is asked
                    // of it, while there is still someone to tell.
                    if let Some((v, a)) = plan.steps.iter().find_map(|s| match s {
                        cycler_core::cycle::Step::Charge(c) => Some(c.hardware_limits()),
                        _ => None,
                    }) && let Some(c) = dev.charger.as_mut()
                    {
                        match c.arm(v, a) {
                            Ok(true) => {}
                            Ok(false) => {
                                refused = Some("this supply has no hardware limits to arm".into())
                            }
                            Err(e) => {
                                refused = Some(format!("could not arm the supply: {e:#}"));
                                log::error!("could not arm the supply: {e:#}");
                                continue;
                            }
                        }
                    }
                    demand = Demand::default();
                    let mut r = Runner::new(plan);
                    r.set_manual_load(
                        dev.load
                            .as_ref()
                            .map(|l| !l.controllable())
                            .unwrap_or(false),
                    );
                    runner = Some(r);
                }
                Ok(Command::SetProfile(p)) => {
                    log::info!("battery settings: {p:?}");
                    if let Some(pack) = dev.pack.as_mut() {
                        pack.set_profile(p);
                    }
                }
                Ok(Command::SetCapacity(ah)) => {
                    if let Some(g) = dev.pack.as_mut().and_then(|p| p.gauge()) {
                        match ah {
                            Some(ah) => g.set_capacity(ah),
                            None => g.forget(),
                        }
                    }
                }
                Ok(Command::Tune(t)) => {
                    if let Some(r) = runner.as_mut() {
                        r.retune_charge(&t);
                    }
                }
                Ok(Command::TuneLoad(t)) => {
                    if let Some(r) = runner.as_mut() {
                        r.retune_discharge(&t);
                    }
                }
                Ok(Command::Stop) => {
                    stop_all(&mut dev);
                    demand = Demand::default();
                    abort(&mut runner, "stopped by the user");
                }
                Ok(Command::Quit) | Err(RecvTimeoutError::Disconnected) => {
                    stop_all(&mut dev);
                    abort(&mut runner, "session closed");
                    return;
                }
                Err(RecvTimeoutError::Timeout) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                }
            }
        }
        wait = poll;

        if cycler_core::interrupt::requested() {
            stop_all(&mut dev);
            abort(&mut runner, "interrupted");
            return;
        }
        let load_state = dev.load.as_mut().and_then(|l| l.state().ok());
        let mut update = Update {
            at: Instant::now(),
            snapshot: None,
            demand,
            note: String::new(),
            running: runner.is_some(),
            plan_steps: runner.as_ref().map(|r| r.plan().steps.len()).unwrap_or(0),
            plan_repeat: runner.as_ref().map(|r| r.plan().repeat).unwrap_or(0),
            cycle: 0,
            step_label: String::new(),
            step_index: 0,
            plan_labels: runner.as_ref().map(|r| r.step_labels()).unwrap_or_default(),
            charge_stage: None,
            results: Vec::new(),
            measured_ah: None,
            learned_ah: dev
                .pack
                .as_mut()
                .and_then(|p| p.gauge())
                .and_then(|g| g.capacity_ah()),
            error: refused
                .take()
                .or_else(|| (!dev.errors.is_empty()).then(|| dev.errors.join("; "))),
            pack_name: dev.pack_name.clone(),
            charger_name: dev.charger_name.clone(),
            has_charger: dev.charger.is_some(),
            charger: dev
                .charger
                .as_mut()
                .and_then(|c| c.measure().ok())
                .map(|s| (s.volts, s.amps)),
            charger_output: dev
                .charger
                .as_mut()
                .and_then(|c| c.output_on().ok().flatten()),
            charger_regulation: dev
                .charger
                .as_mut()
                .and_then(|c| c.regulation().ok().flatten()),
            load_name: dev.load_name.clone(),
            has_load: dev.load.is_some(),
            load: load_state,
            mismatch: None,
            load_manual: dev
                .load
                .as_ref()
                .map(|l| !l.controllable())
                .unwrap_or(false),
            load_modes: dev
                .load
                .as_ref()
                .map(|l| l.modes().to_vec())
                .unwrap_or_default(),
        };

        // Nothing is running, so nothing may be delivering. This catches a
        // supply left on by a killed session, or switched on at the panel,
        // every poll rather than only at startup.
        if runner.is_none() {
            if update.charger_output == Some(true) {
                if let Some(c) = dev.charger.as_mut() {
                    let _ = c.stop();
                }
                update.charger_output = Some(false);
                update.note = "charger was on with no plan running: forced off".into();
                update.error = Some(update.note.clone());
            }
            if update.load.map(|l| l.on).unwrap_or(false)
                && dev.load.as_ref().map(|l| l.controllable()).unwrap_or(false)
            {
                if let Some(l) = dev.load.as_mut() {
                    let _ = l.stop();
                }
                update.note = "load was on with no plan running: forced off".into();
                update.error = Some(update.note.clone());
            }
        }

        // Same idea in the UI loop: the charger or load is the blind pack's
        // only instrument.
        if dev.pack.as_ref().map(|p| p.blind()).unwrap_or(false) {
            let from_load = load_state.map(|l| (l.volts, l.amps, l.on));
            let from_charger = update
                .charger
                .map(|(v, a)| (v, a, update.charger_output.unwrap_or(false)));
            if let Some(p) = dev.pack.as_mut() {
                match cycler_core::pack::blind_reading(from_charger, from_load) {
                    Some((v, a)) => p.observe(v, a),
                    None => p.lost(),
                }
            }
        }

        match dev.pack.as_mut().map(|p| p.read()) {
            Some(Ok(s)) => {
                fails = 0;
                // A blind pack is read through these same instruments, so it
                // agrees with them by construction: nothing to cross-check.
                if !dev.pack.as_ref().map(|p| p.blind()).unwrap_or(false) {
                    update.mismatch = cycler_core::agree::check(
                        s.pack_v,
                        &[
                            cycler_core::agree::Instrument {
                                who: "the charger",
                                volts: update.charger.map(|(v, _)| v),
                                live: update.charger_output.unwrap_or(false) || demand.charger_on,
                            },
                            cycler_core::agree::Instrument {
                                who: "the load",
                                volts: load_state.map(|l| l.volts),
                                live: load_state.map(|l| l.on).unwrap_or(false) || demand.load_on,
                            },
                        ],
                    );
                }
                disagreeing = if update.mismatch.is_some() {
                    disagreeing + 1
                } else {
                    0
                };
                if disagreeing < 3 {
                    update.mismatch = None;
                }
                if let Some(m) = update.mismatch.clone() {
                    let message = m.message();
                    if runner.is_some() {
                        stop_all(&mut dev);
                        demand = Demand::default();
                        abort(&mut runner, &message);
                        update.running = false;
                        update.note = format!("stopped: {message}");
                        disagreeing = 0;
                    }
                    update.error = Some(message);
                    update.snapshot = Some(s);
                    let _ = up_tx.send(update);
                    continue;
                }
                if let Some(r) = runner.as_mut() {
                    let want = r.step_sample(&s, load_state, Instant::now());
                    for a in r.take_anchors() {
                        if let Some(g) = dev.pack.as_mut().and_then(|p| p.gauge()) {
                            g.anchor(a);
                        }
                    }
                    if let Err(e) = apply(&mut dev, want, demand, s.pack_v) {
                        stop_all(&mut dev);
                        demand = Demand::default();
                        update.error = Some(e.clone());
                        update.note = format!("stopped: {e}");
                        update.running = false;
                        abort(&mut runner, &e);
                        update.snapshot = Some(s);
                        let _ = up_tx.send(update);
                        continue;
                    }
                    demand = want;
                    update.demand = want;
                    update.note = r.note.clone();
                    update.cycle = r.cycle();
                    update.step_label = r.current_label();
                    update.step_index = r.step_index();
                    update.charge_stage = r.charge_stage();
                    update.results = r.results.clone();
                    update.measured_ah = r.measured_ah();
                    if r.done() {
                        stop_all(&mut dev);
                        demand = Demand::default();
                        update.running = false;
                        runner = None;
                    }
                }
                update.snapshot = Some(s);
            }
            Some(Err(e)) => {
                fails += 1;
                update.error = Some(format!("{e:#}"));
                if fails >= 2 && runner.is_some() {
                    stop_all(&mut dev);
                    demand = Demand::default();
                    abort(&mut runner, "lost BMS telemetry");
                    update.running = false;
                    update.note = "stopped: lost BMS telemetry".into();
                }
            }
            None => update.error = Some("no battery".into()),
        }

        if let (Some(l), Some(s)) = (log.as_mut(), update.snapshot.as_ref())
            && let Err(e) = l.write(
                s,
                &Row {
                    set_a: update.demand.charger_a,
                    output_on: update.demand.charger_on,
                    note: &update.note,
                    load: update.load,
                },
            )
        {
            log::error!("csv log write: {e:#}");
        }

        if up_tx.send(update).is_err() {
            stop_all(&mut dev);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mismatched;

    #[test]
    fn a_load_on_another_battery_is_spotted() {
        // 15 V on the load while the pack is 51 V: different battery.
        assert!(mismatched(51.2, 15.0));
        // Lead drop and meter error on the same battery: fine.
        assert!(!mismatched(51.2, 51.0));
        assert!(!mismatched(12.6, 12.4));
        // Nothing connected yet says nothing either way.
        assert!(!mismatched(51.2, 0.0));
        assert!(!mismatched(0.0, 12.0));
    }
}
