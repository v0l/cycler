const REQUIRED: &[&str] = &[
    "dbus",
    "fontconfig",
    "glibc",
    "libgcc",
    "libglvnd",
    "libx11",
    "libxcb",
    "libxcursor",
    "libxi",
    "libxkbcommon",
    "libxkbcommon-x11",
    "systemd-libs",
    "vulkan-icd-loader",
    "wayland",
];

fn declared_depends() -> Vec<String> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/aur/PKGBUILD.in");
    let text = std::fs::read_to_string(path).unwrap();
    let line = text.lines().find(|l| l.starts_with("depends=(")).unwrap();
    line.trim_start_matches("depends=(")
        .trim_end_matches(')')
        .split_whitespace()
        .map(|w| w.trim_matches('\'').to_string())
        .collect()
}

#[test]
fn aur_depends_lists_every_runtime_loaded_library_package() {
    let declared = declared_depends();
    let missing: Vec<_> = REQUIRED
        .iter()
        .filter(|r| !declared.iter().any(|d| d == *r))
        .collect();
    assert!(missing.is_empty(), "depends lacks {missing:?}");
}
