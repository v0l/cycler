use std::fs;

fn workflow_files() -> Vec<(String, String)> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.github/workflows");
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("yml" | "yaml")
            )
        })
        .map(|path| {
            let text = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
            (path.display().to_string(), text)
        })
        .collect()
}

#[test]
fn no_checkout_ref_is_fed_from_the_tag_input() {
    let mut offenders = Vec::new();
    for (name, text) in workflow_files() {
        for (number, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.starts_with("ref:") && line.contains("inputs.tag") {
                offenders.push(format!("{name}:{}: {line}", number + 1));
            }
        }
    }
    assert!(offenders.is_empty(), "{offenders:#?}");
}
