use anyhow::Result;
use cycler_core::device::{Charger, Device, Limits, Sample};
use cycler_core::{
    ChargeConfig, Discharger, Pack, Plan, Runner, Snapshot, charge, cycle, discharge, logging,
};
use std::time::{Duration, Instant};

struct Battery;

fn reading() -> Snapshot {
    Snapshot {
        cells_mv: vec![3300, 2900, 3400],
        pack_v: 9.6,
        temp_c: 20.0,
        soc: 60,
        ..Default::default()
    }
}

impl Pack for Battery {
    fn name(&self) -> String {
        "simulated".into()
    }
    fn read(&mut self) -> Result<Snapshot> {
        Ok(reading())
    }
}

struct Rig;

impl Device for Rig {
    fn name(&self) -> String {
        "simulated".into()
    }
    fn limits(&self) -> Limits {
        Limits {
            max_volts: 60.0,
            max_amps: 10.0,
            max_watts: 300.0,
        }
    }
    fn measure(&mut self) -> Result<Sample> {
        Ok(Sample {
            volts: 9.6,
            amps: 0.0,
        })
    }
    fn stop(&mut self) -> Result<()> {
        Ok(())
    }
}

impl Charger for Rig {
    fn set(&mut self, _volts: f64, _amps: f64) -> Result<()> {
        Ok(())
    }
    fn start(&mut self) -> Result<()> {
        Ok(())
    }
}

impl Discharger for Rig {
    fn set_current(&mut self, _amps: f64) -> Result<()> {
        Ok(())
    }
    fn start(&mut self) -> Result<()> {
        Ok(())
    }
    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

fn charge_to_half() -> ChargeConfig {
    ChargeConfig {
        stop_at_soc: Some(50),
        interval: Duration::ZERO,
        ..Default::default()
    }
}

fn find<'a>(text: &'a str, parts: &[&str]) -> &'a str {
    text.lines()
        .find(|l| parts.iter().all(|p| l.contains(p)))
        .unwrap_or_else(|| panic!("no line with {parts:?} in\n{text}"))
}

#[test]
fn a_run_leaves_its_steps_and_a_panic_in_the_log() {
    let dir = std::env::temp_dir().join(format!("cycler-steps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    unsafe { std::env::set_var(logging::DIR_ENV, &dir) };
    let log = logging::init("test").unwrap();

    let plan = Plan::capacity(
        charge_to_half(),
        discharge::Config::default(),
        Duration::ZERO,
        1,
    );
    cycle::run(
        &mut Battery,
        Some(&mut Rig),
        Some(&mut Rig),
        plan,
        Duration::ZERO,
        |_, _, _| {},
    )
    .unwrap();
    charge::run(&mut Battery, &mut Rig, charge_to_half(), |_, _| {}).unwrap();
    let mut left = Runner::new(Plan::discharge(discharge::Config {
        cell_floor_mv: 2000,
        pack_floor_v: 1.0,
        ..Default::default()
    }));
    left.step_sample(&reading(), None, Instant::now());
    drop(left);
    let _ = std::thread::spawn(|| panic!("canary panic")).join();
    log::debug!("before the level change");
    logging::set_level("debug").unwrap();
    let asked = Instant::now();
    while !log::log_enabled!(target: "cycler_core", log::Level::Debug) {
        assert!(
            asked.elapsed() < Duration::from_secs(10),
            "level not applied"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    log::debug!(target: "cycler_core", "after the level change");
    log.flush();

    let text = std::fs::read_to_string(logging::log_file().unwrap()).unwrap();
    find(&text, &["cycler test ("]);
    find(&text, &["step start: cycle 1 step 1 charge"]);
    find(
        &text,
        &[
            "step end: cycle 1 step 1 charge",
            "SocTarget",
            "highest cell 2 at 3400 mV",
        ],
    );
    find(&text, &["step end: cycle 1 step 2 rest", " s: Rested"]);
    find(
        &text,
        &[
            "step end: cycle 1 step 3 discharge",
            "CellFloor",
            "lowest cell 1 at 2900 mV",
            "Ah",
        ],
    );
    find(&text, &["step end: cycle 1 step 4 rest"]);
    find(&text, &["step end: charge Standard", "SocTarget"]);
    find(&text, &["step end: cycle 1 step 1 discharge", "abandoned"]);
    find(&text, &["canary panic"]);
    find(&text, &["after the level change"]);
    assert!(!text.contains("before the level change"));
    std::fs::remove_dir_all(&dir).unwrap();
}
