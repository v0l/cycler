use std::process::{Command, Output};

fn cycler(dir: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cycler"))
        .args(args)
        .env("CYCLER_DATA_DIR", dir)
        .env_remove("CYCLER_LOG_LEVEL")
        .output()
        .unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn a_failed_command_is_readable_with_the_log_command() {
    let dir = std::env::temp_dir().join(format!("cycler-logcmd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let failed = cycler(&dir, &["probe", "nothing:"]);
    assert!(!failed.status.success());
    assert!(stdout(&failed).is_empty(), "diagnostics went to stdout");

    let tail = cycler(&dir, &["log", "-n", "1"]);
    let text = stdout(&tail);
    assert!(tail.status.success());
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains("ERROR"), "{text}");
    assert!(text.contains("unknown discharger \"nothing\""), "{text}");

    let path = stdout(&cycler(&dir, &["log", "--path"]));
    assert!(
        std::path::Path::new(path.trim()).starts_with(&dir),
        "{path}"
    );

    assert!(cycler(&dir, &["log", "--level", "off"]).status.success());
    let before = std::fs::read(path.trim()).unwrap();
    cycler(&dir, &["probe", "nothing:"]);
    assert_eq!(std::fs::read(path.trim()).unwrap(), before);
    assert!(!cycler(&dir, &["log", "--level", "=="]).status.success());

    std::fs::remove_dir_all(&dir).unwrap();
}
