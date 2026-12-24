use crate::pack::Snapshot;
use anyhow::{Context, Result};
use flexi_logger::{
    Cleanup, Criterion, Duplicate, FileSpec, LogSpecification, Logger, LoggerHandle, Naming,
    detailed_format,
};
use std::path::PathBuf;
use std::time::Instant;

pub const LEVEL_ENV: &str = "CYCLER_LOG_LEVEL";
pub const DIR_ENV: &str = "CYCLER_DATA_DIR";
const ROTATE_BYTES: u64 = 5 * 1024 * 1024;
const KEEP_FILES: usize = 10;
const REVISION: &str =
    git_version::git_version!(args = ["--always", "--dirty"], fallback = "unknown");

pub fn data_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os(DIR_ENV) {
        return Ok(dir.into());
    }
    let base = dirs::data_local_dir().context("no data directory on this system")?;
    Ok(base.join("cycler"))
}

pub fn log_file() -> Result<PathBuf> {
    Ok(data_dir()?.join("cycler_rCURRENT.log"))
}

fn level_file() -> Result<PathBuf> {
    Ok(data_dir()?.join("logspec.toml"))
}

fn spec(level: &str) -> Result<LogSpecification> {
    let text = match level.parse::<log::LevelFilter>() {
        Ok(l) => format!("warn, cycler={l}, cycler_core={l}, cycler_ui={l}"),
        Err(_) => level.to_string(),
    };
    LogSpecification::parse(&text).with_context(|| format!("bad log level {level:?}"))
}

pub fn set_level(level: &str) -> Result<()> {
    let spec = spec(level)?;
    let path = level_file()?;
    std::fs::create_dir_all(data_dir()?)?;
    let mut file = std::fs::File::create(&path).with_context(|| path.display().to_string())?;
    spec.to_toml(&mut file)?;
    Ok(())
}

pub fn init(version: &str) -> Result<LoggerHandle> {
    let dir = data_dir()?;
    let env = std::env::var(LEVEL_ENV).ok();
    let chosen = spec(env.as_deref().unwrap_or("info"));
    let bad = chosen.as_ref().err().map(|e| format!("{LEVEL_ENV}: {e:#}"));
    let logger = Logger::with(chosen.or_else(|_| spec("info"))?)
        .log_to_file(
            FileSpec::default()
                .directory(&dir)
                .basename("cycler")
                .suppress_timestamp(),
        )
        .append()
        .rotate(
            Criterion::Size(ROTATE_BYTES),
            Naming::Numbers,
            Cleanup::KeepLogFiles(KEEP_FILES),
        )
        .duplicate_to_stderr(Duplicate::All)
        .format_for_files(detailed_format);
    let handle = match env {
        Some(_) => logger.start(),
        None => logger.start_with_specfile(level_file()?),
    }
    .with_context(|| format!("starting the log in {}", dir.display()))?;
    log_panics::init();
    if let Some(bad) = bad {
        log::warn!("{bad}");
    }
    log::info!(
        "cycler {version} ({REVISION}) on {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    log::info!(
        "exe {}",
        std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|e| e.to_string())
    );
    log::info!("log {}", log_file()?.display());
    log::info!("args {:?}", std::env::args().skip(1).collect::<Vec<_>>());
    for (key, value) in std::env::vars_os() {
        let key = key.to_string_lossy();
        if ["CYCLER_", "BMS_", "DL24_", "OWON_"]
            .iter()
            .any(|p| key.starts_with(p))
        {
            log::info!("env {key}={}", value.to_string_lossy());
        }
    }
    Ok(handle)
}

#[derive(Debug, Clone, Copy)]
pub enum Deciding {
    Highest,
    Lowest,
    Both,
}

pub struct StepLog {
    what: String,
    deciding: Deciding,
    started: Instant,
    cells: String,
    open: bool,
}

impl StepLog {
    pub fn start(what: String, deciding: Deciding, now: Instant) -> Self {
        log::info!("step start: {what}");
        Self {
            what,
            deciding,
            started: now,
            cells: "no reading".into(),
            open: true,
        }
    }

    pub fn observe(&mut self, s: &Snapshot) {
        let high = || format!("highest cell {} at {} mV", s.high_cell(), s.high_mv());
        let low = || format!("lowest cell {} at {} mV", s.low_cell(), s.low_mv());
        self.cells = if !s.has_cells() {
            format!("pack {:.2} V", s.pack_v)
        } else {
            match self.deciding {
                Deciding::Highest => high(),
                Deciding::Lowest => low(),
                Deciding::Both => format!("{}, {}", high(), low()),
            }
        };
    }

    pub fn end(&mut self, why: &str, amp_hours: Option<f64>, now: Instant) {
        if !std::mem::take(&mut self.open) {
            return;
        }
        let ah = amp_hours
            .map(|ah| format!(", {ah:.3} Ah"))
            .unwrap_or_default();
        log::info!(
            "step end: {} after {:.1} s: {why}, {}{ah}",
            self.what,
            now.saturating_duration_since(self.started).as_secs_f64(),
            self.cells
        );
    }
}

impl Drop for StepLog {
    fn drop(&mut self) {
        self.end("abandoned", None, Instant::now());
    }
}
