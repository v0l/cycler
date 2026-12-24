use anyhow::{Context, Result};
use flexi_logger::{
    Cleanup, Criterion, Duplicate, FileSpec, LogSpecification, Logger, LoggerHandle, Naming,
    detailed_format,
};
use std::path::PathBuf;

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
    Ok(handle)
}
