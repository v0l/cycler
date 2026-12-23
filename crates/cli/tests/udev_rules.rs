use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn is_hex4(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn parse_rules(rules: &str) -> Vec<(String, String)> {
    let mut ids = Vec::new();
    for line in rules.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let mut vendor = None;
        let mut product = None;
        for part in line.split(',').map(str::trim) {
            let Some((key, value)) = part.split_once("==") else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or_else(|| panic!("bad value in {line}"));
            match key {
                "ATTR{idVendor}" | "ATTRS{idVendor}" => {
                    assert!(is_hex4(value), "bad vendor id in {line}");
                    vendor = Some(value.to_string());
                }
                "ATTR{idProduct}" | "ATTRS{idProduct}" => {
                    assert!(is_hex4(value), "bad product id in {line}");
                    product = Some(value.to_string());
                }
                _ => {}
            }
        }
        assert_eq!(vendor.is_some(), product.is_some(), "half an id in {line}");
        if let (Some(v), Some(p)) = (vendor, product) {
            ids.push((v, p));
        }
    }
    ids.sort();
    ids.dedup();
    ids
}

fn udevadm_verifies(rules: &Path) -> Option<bool> {
    let help = Command::new("udevadm")
        .args(["verify", "--help"])
        .output()
        .ok()?;
    if !help.status.success() {
        return None;
    }
    let out = Command::new("udevadm")
        .args(["verify", "--no-style"])
        .arg(rules)
        .output()
        .ok()?;
    if !out.status.success() {
        eprintln!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Some(out.status.success())
}

#[test]
fn udev_rules_verify_and_match_the_supported_devices() {
    let base = root();
    let rules_path = base.join("packaging/linux/60-cycler.rules");
    match udevadm_verifies(&rules_path) {
        Some(ok) => assert!(ok, "udevadm verify failed"),
        None => eprintln!("udevadm verify unavailable"),
    }
    let rules = read(&rules_path);
    let ids = parse_rules(&rules);
    assert_eq!(
        ids,
        vec![
            ("0483".into(), "5750".into()),
            ("1a86".into(), "7523".into()),
        ]
    );
    assert!(rules.contains("TAG+=\"uaccess\""), "rules lack uaccess");

    let dl24 = read(&base.join("crates/core/src/device/dl24.rs"));
    assert!(dl24.contains("VID: u16 = 0x0483"), "dl24 VID changed");
    assert!(dl24.contains("PID: u16 = 0x5750"), "dl24 PID changed");
    let registry = read(&base.join("crates/core/src/device/mod.rs"));
    assert!(
        registry.contains("usb: Some((0x1a86, 0x7523))"),
        "serial adapter id changed"
    );
    for (vid, pid) in &ids {
        let known = dl24.to_lowercase().contains(&format!("0x{vid}"))
            && dl24.to_lowercase().contains(&format!("0x{pid}"))
            || registry
                .to_lowercase()
                .contains(&format!("0x{vid}, 0x{pid}"));
        assert!(
            known,
            "{vid}:{pid} is in the rules but in no supported device"
        );
    }
    for line in rules.lines() {
        if line.contains("SUBSYSTEM==\"tty\"") && line.contains("SUBSYSTEMS==\"usb\"") {
            assert!(
                line.contains("TAG+=\"uaccess\""),
                "generic tty rule lacks uaccess"
            );
            break;
        }
    }
    assert!(
        rules
            .lines()
            .any(|l| l.contains("SUBSYSTEM==\"tty\"") && l.contains("SUBSYSTEMS==\"usb\"")),
        "no generic USB tty rule"
    );
}

#[test]
fn packages_and_docs_carry_the_rules() {
    let base = root();
    let deb = read(&base.join("crates/cli/Cargo.toml"));
    assert!(
        deb.contains(
            "[\"../../packaging/linux/60-cycler.rules\", \"usr/lib/udev/rules.d/\", \"644\"]"
        ),
        "deb assets miss the rules"
    );
    let release = read(&base.join(".github/workflows/release.yml"));
    assert!(
        release.contains("cp packaging/linux/60-cycler.rules"),
        "tarball misses the rules"
    );
    let aur = read(&base.join("packaging/aur/PKGBUILD.in"));
    assert!(
        aur.contains("usr/lib/udev/rules.d/"),
        "AUR package misses the rules"
    );
    let readme = read(&base.join("README.md"));
    assert!(
        readme.contains("packaging/linux/60-cycler.rules"),
        "README misses the rules"
    );
    assert!(readme.contains("### Linux"), "README lacks a Linux section");
}
