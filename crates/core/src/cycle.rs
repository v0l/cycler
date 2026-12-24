use crate::charge;
use crate::device::{LoadMode, LoadState};
use crate::discharge;
use crate::gauge::Anchor;
use crate::logging::{Deciding, StepLog};
use crate::pack::Snapshot;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum Step {
    Charge(charge::Config),
    Rest(Duration),
    Discharge(discharge::Config),
}

impl Step {
    pub fn label(&self) -> String {
        match self {
            Step::Charge(c) => format!("charge {:?}", c.mode),
            Step::Rest(d) => format!("rest {}", minutes(*d)),
            Step::Discharge(d) => {
                format!(
                    "discharge {} {:.2} {}",
                    d.mode.label(),
                    d.setpoint,
                    d.mode.unit()
                )
            }
        }
    }

    /// The step named in as few words as a rail segment can hold.
    pub fn short_label(&self) -> String {
        match self {
            Step::Charge(_) => "charge".into(),
            Step::Rest(d) => format!("rest {}", minutes(*d)),
            Step::Discharge(_) => "discharge".into(),
        }
    }
}

fn minutes(d: Duration) -> String {
    let m = d.as_secs_f64() / 60.0;
    if m >= 90.0 {
        format!("{:.1} h", m / 60.0)
    } else {
        format!("{m:.0} m")
    }
}

/// A test to run: the steps in order, repeated. One `repeat` is one cycle.
#[derive(Debug, Clone)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub repeat: usize,
}

impl Plan {
    /// A single charge, which is what the Start button does.
    pub fn charge(cfg: charge::Config) -> Self {
        Self {
            steps: vec![Step::Charge(cfg)],
            repeat: 1,
        }
    }

    /// A single discharge, for emptying a pack by hand while still stopping on
    /// the first cell to reach its floor.
    pub fn discharge(cfg: discharge::Config) -> Self {
        Self {
            steps: vec![Step::Discharge(cfg)],
            repeat: 1,
        }
    }

    /// The capacity test: fill, let it settle, empty it counting amp-hours,
    /// settle again. Repeat to see whether capacity moves between cycles.
    ///
    /// The charge always runs the standard stages. A bulk-only charge leaves
    /// the pack short of full and a balance hold adds hours of held voltage
    /// that no amp-hour figure counts, so either one makes the cycles it is
    /// measuring incomparable.
    pub fn capacity(
        charge: charge::Config,
        discharge: discharge::Config,
        rest: Duration,
        repeat: usize,
    ) -> Self {
        let charge = charge::Config {
            mode: charge::Mode::Standard,
            ..charge
        };
        Self {
            steps: vec![
                Step::Charge(charge),
                Step::Rest(rest),
                Step::Discharge(discharge),
                Step::Rest(rest),
            ],
            repeat,
        }
    }

    pub fn total_steps(&self) -> usize {
        self.steps.len() * self.repeat
    }
}

#[derive(Debug, Clone)]
pub struct StepResult {
    pub cycle: usize,
    pub step: usize,
    pub label: String,
    pub outcome: String,
    /// Amp-hours moved, for the steps that move any.
    pub amp_hours: Option<f64>,
    pub duration: Duration,
}

/// What the runner wants the hardware to do right now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Demand {
    pub charger_on: bool,
    pub charger_v: f64,
    pub charger_a: f64,
    pub load_on: bool,
    pub load_mode: LoadMode,
    pub load_value: f64,
    /// The floor the load itself should cut off at, matching the one the
    /// controller watches.
    pub load_cutoff_v: f64,
}

impl Default for Demand {
    fn default() -> Self {
        Self {
            charger_on: false,
            charger_v: 0.0,
            charger_a: 0.0,
            load_on: false,
            load_mode: LoadMode::Cc,
            load_value: 0.0,
            load_cutoff_v: 0.0,
        }
    }
}

enum Active {
    Charge(charge::Controller),
    Rest { until: Instant },
    Discharge(discharge::Controller),
}

pub struct Runner {
    plan: Plan,
    manual_load: bool,
    cycle: usize,
    step: usize,
    active: Option<Active>,
    step_started: Option<Instant>,
    step_log: Option<StepLog>,
    pub results: Vec<StepResult>,
    pub note: String,
    done: bool,
    anchors: Vec<Anchor>,
    full: bool,
}

impl Runner {
    pub fn new(plan: Plan) -> Self {
        log::info!("plan: {plan:?}");
        Self {
            plan,
            manual_load: false,
            cycle: 0,
            step: 0,
            active: None,
            step_started: None,
            step_log: None,
            results: Vec::new(),
            note: "starting".into(),
            done: false,
            anchors: Vec::new(),
            full: false,
        }
    }

    /// Tell the runner the load cannot be switched from here.
    pub fn set_manual_load(&mut self, manual: bool) {
        self.manual_load = manual;
    }

    pub fn done(&self) -> bool {
        self.done
    }

    pub fn cycle(&self) -> usize {
        self.cycle
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Index of the running step within the plan, for progress display.
    pub fn step_index(&self) -> usize {
        self.step
    }

    /// What the plan will do, in order, short enough to sit in a rail.
    pub fn step_labels(&self) -> Vec<String> {
        self.plan.steps.iter().map(|s| s.short_label()).collect()
    }

    /// The stage a running charge is in, and how it was configured, so the
    /// UI can show the sequence rather than the word "charging".
    pub fn charge_stage(&self) -> Option<(charge::Mode, charge::Phase)> {
        match self.active.as_ref() {
            Some(Active::Charge(c)) => Some((c.cfg.mode, c.phase)),
            _ => None,
        }
    }

    pub fn current_label(&self) -> String {
        self.plan
            .steps
            .get(self.step)
            .map(|s| s.label())
            .unwrap_or_else(|| "done".into())
    }

    /// Amp-hours taken by the most recent discharge, which is the capacity
    /// number the whole exercise exists to produce.
    pub fn measured_ah(&self) -> Option<f64> {
        self.results
            .iter()
            .rev()
            .find(|r| r.label.starts_with("discharge"))
            .and_then(|r| r.amp_hours)
    }

    pub fn take_anchors(&mut self) -> Vec<Anchor> {
        std::mem::take(&mut self.anchors)
    }

    fn reached_full(&mut self) {
        if !self.full {
            self.full = true;
            self.anchors.push(Anchor::Full);
        }
    }

    /// Retune the running charge and every charge still to come, so a change
    /// made during cycle two is still there in cycle three.
    pub fn abort(&mut self, why: &str) {
        if let Some(mut l) = self.step_log.take() {
            l.end(why, None, Instant::now());
        }
    }

    pub fn retune_charge(&mut self, t: &charge::Tuning) {
        log::info!("retune: {t:?}");
        for step in self.plan.steps.iter_mut() {
            if let Step::Charge(c) = step {
                t.apply(c);
            }
        }
        if let Some(Active::Charge(c)) = self.active.as_mut() {
            c.retune(t);
        }
    }

    /// The same for a discharge: the step that is running and every one still
    /// to come, so a change made during cycle two survives into cycle three.
    pub fn retune_discharge(&mut self, t: &discharge::Tuning) {
        log::info!("retune: {t:?}");
        for step in self.plan.steps.iter_mut() {
            if let Step::Discharge(d) = step {
                t.apply(d);
            }
        }
        if let Some(Active::Discharge(d)) = self.active.as_mut() {
            d.retune(t);
        }
    }

    pub fn step_sample(&mut self, s: &Snapshot, load: Option<LoadState>, now: Instant) -> Demand {
        if self.done {
            return Demand::default();
        }
        let Some(step) = self.plan.steps.get(self.step).cloned() else {
            self.finish();
            return Demand::default();
        };
        if self.active.is_none() {
            self.step_started = Some(now);
            self.step_log = Some(StepLog::start(
                format!(
                    "cycle {} step {} {}",
                    self.cycle + 1,
                    self.step + 1,
                    step.label()
                ),
                match step {
                    Step::Charge(_) => Deciding::Highest,
                    Step::Rest(_) => Deciding::Both,
                    Step::Discharge(_) => Deciding::Lowest,
                },
                now,
            ));
            self.active = Some(match &step {
                Step::Charge(c) => Active::Charge(charge::Controller::new(c.clone())),
                Step::Rest(d) => Active::Rest { until: now + *d },
                Step::Discharge(d) => {
                    let mut c = discharge::Controller::new(d.clone());
                    c.manual = self.manual_load;
                    Active::Discharge(c)
                }
            });
        }

        let mut demand = Demand::default();
        let mut finished: Option<(String, Option<f64>)> = None;
        match self.active.as_mut().expect("active step") {
            Active::Charge(c) => {
                c.step(s, now);
                demand.charger_on = c.output_on;
                demand.charger_v = c.set_v;
                demand.charger_a = c.set_a;
                self.note = c.note.clone();
                let floating = c.phase == charge::Phase::Float;
                let ended = c.finished();
                if floating {
                    self.reached_full();
                }
                if let Some(r) = ended {
                    if r.full() {
                        self.reached_full();
                    } else {
                        self.full = false;
                    }
                    finished = Some((format!("{r:?}"), None));
                }
            }
            Active::Rest { until } => {
                let left = until.saturating_duration_since(now);
                self.note = format!("resting, {} left", minutes(left));
                if left.is_zero() {
                    finished = Some(("Rested".into(), None));
                }
            }
            Active::Discharge(d) => {
                d.step(s, load, now);
                demand.load_on = d.load_on;
                demand.load_mode = d.cfg.mode;
                demand.load_value = d.cfg.setpoint;
                demand.load_cutoff_v = d.cfg.pack_floor_v;
                self.note = d.note.clone();
                if let Some(r) = d.finished() {
                    if r.empty() {
                        self.anchors.push(Anchor::Empty {
                            measured_ah: self.full.then_some(d.amp_hours),
                        });
                    }
                    self.full = false;
                    finished = Some((format!("{r:?}"), Some(d.amp_hours)));
                }
            }
        }

        if let Some(l) = self.step_log.as_mut() {
            l.observe(s);
        }
        log::debug!(
            "{:.3} V {:+.2} A, cells {}-{} mV, {}",
            s.pack_v,
            s.current_a,
            s.low_mv(),
            s.high_mv(),
            self.note
        );

        if let Some((outcome, amp_hours)) = finished {
            if let Some(mut l) = self.step_log.take() {
                l.end(&format!("{outcome} ({})", self.note), amp_hours, now);
            }
            self.results.push(StepResult {
                cycle: self.cycle + 1,
                step: self.step + 1,
                label: step.label(),
                outcome,
                amp_hours,
                duration: self
                    .step_started
                    .map(|t| now.saturating_duration_since(t))
                    .unwrap_or_default(),
            });
            self.active = None;
            self.step += 1;
            if self.step >= self.plan.steps.len() {
                self.step = 0;
                self.cycle += 1;
                if self.cycle >= self.plan.repeat {
                    self.finish();
                }
            }
            return Demand::default();
        }
        demand
    }

    fn finish(&mut self) {
        self.done = true;
        self.active = None;
        self.note = match self.measured_ah() {
            Some(ah) => format!("plan complete, last discharge {ah:.3} Ah"),
            None => "plan complete".into(),
        };
    }
}

/// Drive a plan against real hardware until it finishes. The UI has its own
/// loop so it can stay responsive; this is the batch version.
pub fn run(
    pack: &mut dyn crate::pack::Pack,
    charger: Option<&mut dyn crate::device::Charger>,
    load: Option<&mut dyn crate::device::Discharger>,
    plan: Plan,
    interval: Duration,
    mut on_sample: impl FnMut(&Snapshot, &Runner, Demand),
) -> anyhow::Result<Vec<StepResult>> {
    let mut runner = Runner::new(plan);
    let mut charger = charger;
    let mut load = load;
    runner.set_manual_load(load.as_ref().map(|l| !l.controllable()).unwrap_or(false));
    let mut have = Demand::default();
    let mut fails = 0u32;

    let stop_all = |charger: &mut Option<&mut dyn crate::device::Charger>,
                    load: &mut Option<&mut dyn crate::device::Discharger>| {
        if let Some(c) = charger.as_mut() {
            let _ = c.stop();
        }
        if let Some(l) = load.as_mut() {
            let _ = l.stop();
        }
    };

    // A blind pack has no opinion about itself, so whatever instrument is
    // connected to it becomes its voltmeter and ammeter.
    let blind = pack.blind();
    loop {
        if crate::interrupt::requested() {
            stop_all(&mut charger, &mut load);
            log::warn!("interrupted: output off");
            runner.abort("interrupted");
            return Ok(runner.results);
        }
        if blind {
            let from_load = load
                .as_mut()
                .and_then(|l| l.state().ok())
                .map(|l| (l.volts, l.amps, l.on));
            let from_charger = charger.as_mut().and_then(|c| {
                let on = c.output_on().ok().flatten().unwrap_or(false);
                c.measure().ok().map(|s| (s.volts, s.amps, on))
            });
            match crate::pack::blind_reading(from_charger, from_load) {
                Some((v, a)) => pack.observe(v, a),
                None => pack.lost(),
            }
        }
        let snapshot = match pack.read() {
            Ok(s) => {
                fails = 0;
                s
            }
            Err(e) => {
                fails += 1;
                log::error!("BMS read failed ({fails}): {e:#}");
                if fails >= 2 {
                    stop_all(&mut charger, &mut load);
                    runner.abort("lost BMS telemetry");
                    anyhow::bail!("lost BMS telemetry");
                }
                std::thread::sleep(interval);
                continue;
            }
        };
        let load_state = load.as_mut().and_then(|l| l.state().ok());
        let want = runner.step_sample(&snapshot, load_state, Instant::now());
        for a in runner.take_anchors() {
            if let Some(g) = pack.gauge() {
                g.anchor(a);
            }
        }

        if let Some(c) = charger.as_mut() {
            if want.charger_on
                && (want.charger_a != have.charger_a || want.charger_v != have.charger_v)
            {
                c.set(want.charger_v, want.charger_a)?;
            }
            if want.charger_on != have.charger_on {
                if want.charger_on {
                    c.start()?;
                } else {
                    c.stop()?;
                }
            }
        }
        if let Some(l) = load.as_mut()
            && l.controllable()
        {
            if want.load_on
                && (want.load_value != have.load_value || want.load_mode != have.load_mode)
            {
                l.set_mode(want.load_mode, want.load_value)?;
            }
            if want.load_on && want.load_cutoff_v != have.load_cutoff_v {
                l.set_cutoff_volts(want.load_cutoff_v)?;
            }
            if want.load_on != have.load_on {
                if want.load_on {
                    l.start()?;
                } else {
                    l.stop()?;
                }
            }
        }
        have = want;
        on_sample(&snapshot, &runner, want);

        if runner.done() {
            stop_all(&mut charger, &mut load);
            return Ok(runner.results);
        }
        std::thread::sleep(interval);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(cells: &[u16]) -> Snapshot {
        Snapshot {
            pack_v: cells.iter().map(|c| *c as f64).sum::<f64>() / 1000.0,
            cells_mv: cells.to_vec(),
            temp_c: 25.0,
            ..Default::default()
        }
    }

    fn plan() -> Plan {
        Plan {
            steps: vec![
                Step::Charge(charge::Config {
                    mode: charge::Mode::BulkOnly,
                    cell_ceiling_mv: 3500,
                    ..Default::default()
                }),
                Step::Rest(Duration::from_secs(60)),
                Step::Discharge(discharge::Config {
                    cell_floor_mv: 3000,
                    pack_floor_v: 1.0,
                    ..Default::default()
                }),
                Step::Rest(Duration::from_secs(60)),
            ],
            repeat: 2,
        }
    }

    #[test]
    fn walks_charge_rest_discharge_rest_and_repeats() {
        let mut r = Runner::new(plan());
        let t = Instant::now();

        // Charge ends the moment a cell touches the ceiling.
        r.step_sample(&snap(&[3300]), None, t);
        assert!(r.current_label().starts_with("charge"));
        r.step_sample(&snap(&[3500]), None, t);
        assert!(r.current_label().starts_with("rest"));

        // Rest runs on the clock.
        r.step_sample(&snap(&[3400]), None, t);
        r.step_sample(&snap(&[3400]), None, t + Duration::from_secs(61));
        assert!(r.current_label().starts_with("discharge"));

        // Discharge ends on the cell floor and records what it took.
        let load = |ah: f64| {
            Some(LoadState {
                amp_hours: ah,
                ..Default::default()
            })
        };
        r.step_sample(&snap(&[3400]), load(0.0), t);
        let d = r.step_sample(&snap(&[3400]), load(9.5), t);
        assert!(d.load_on);
        r.step_sample(&snap(&[2999]), load(9.5), t);
        assert_eq!(r.measured_ah(), Some(9.5));

        // Second cycle starts after the trailing rest.
        r.step_sample(&snap(&[3200]), None, t);
        r.step_sample(&snap(&[3200]), None, t + Duration::from_secs(61));
        assert_eq!(r.cycle(), 1);
        assert!(r.current_label().starts_with("charge"));
        assert!(!r.done());
    }

    #[test]
    fn finishes_after_the_last_repeat() {
        let mut r = Runner::new(Plan {
            steps: vec![Step::Rest(Duration::ZERO)],
            repeat: 2,
        });
        let t = Instant::now();
        r.step_sample(&snap(&[3300]), None, t);
        assert!(!r.done());
        r.step_sample(&snap(&[3300]), None, t);
        assert!(r.done());
        assert_eq!(r.results.len(), 2);
        assert_eq!(r.results[1].cycle, 2);
    }

    #[test]
    fn a_capacity_test_charges_the_standard_way() {
        let p = Plan::capacity(
            charge::Config {
                mode: charge::Mode::BulkOnly,
                ..Default::default()
            },
            discharge::Config::default(),
            Duration::from_secs(60),
            1,
        );
        let Step::Charge(c) = &p.steps[0] else {
            panic!("first step is the charge");
        };
        assert_eq!(c.mode, charge::Mode::Standard);
    }

    #[test]
    fn a_single_charge_is_just_a_one_step_plan() {
        let p = Plan::charge(charge::Config::default());
        assert_eq!(p.total_steps(), 1);
    }

    fn full_plan() -> Plan {
        Plan {
            steps: vec![
                Step::Charge(charge::Config {
                    v_absorb: 14.4,
                    v_precharge: 11.0,
                    i_max: 2.0,
                    i_term: 0.5,
                    stall_timeout: Duration::ZERO,
                    ..Default::default()
                }),
                Step::Discharge(discharge::Config {
                    pack_floor_v: 10.5,
                    stall_timeout: Duration::ZERO,
                    ..Default::default()
                }),
            ],
            repeat: 1,
        }
    }

    fn blind(volts: f64, amps: f64) -> Snapshot {
        Snapshot {
            pack_v: volts,
            current_a: amps,
            temp_c: 25.0,
            ..Default::default()
        }
    }

    fn discharge_load(ah: f64, on: bool) -> LoadState {
        LoadState {
            amp_hours: ah,
            on,
            volts: 12.0,
            ..Default::default()
        }
    }

    #[test]
    fn a_full_charge_then_an_empty_discharge_anchors_both_ends() {
        let mut r = Runner::new(full_plan());
        let mut t = Instant::now();
        while r.current_label().starts_with("charge") {
            t += Duration::from_secs(30);
            r.step_sample(&blind(14.4, 0.3), None, t);
        }
        assert_eq!(r.take_anchors(), vec![Anchor::Full]);
        while !r.current_label().starts_with("discharge") {
            t += Duration::from_secs(30);
            r.step_sample(&blind(12.0, 0.0), None, t);
        }
        let mut ah = 0.0;
        while r
            .step_sample(&blind(12.0, -2.0), Some(discharge_load(ah, true)), t)
            .load_on
            && ah < 46.0
        {
            t += Duration::from_secs(30);
            ah += 1.0;
        }
        t += Duration::from_secs(30);
        r.step_sample(&blind(10.4, 0.0), Some(discharge_load(46.0, false)), t);
        assert_eq!(
            r.take_anchors(),
            vec![Anchor::Empty {
                measured_ah: Some(46.0)
            }]
        );
    }

    #[test]
    fn a_charge_that_ends_at_the_ceiling_leaves_the_pack_unanchored() {
        let mut r = Runner::new(plan());
        let t = Instant::now();
        r.step_sample(&snap(&[3300]), None, t);
        r.step_sample(&snap(&[3500]), None, t);
        assert!(r.take_anchors().is_empty());
    }
}
