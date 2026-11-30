//! Keeps direct hub notifications out of `src/`: only `hub.rs` may call them.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::fs;
use std::path::Path;

const FORBIDDEN: [&str; 4] = [
    "hub.publish(",
    "hub.close(",
    "hub.notify_user(",
    "hub.notify_event(",
];

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn only_the_hub_sends_notifications_directly() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    files.sort();
    let mut offenders = Vec::new();
    for file in files.iter().filter(|f| **f != src.join("hub.rs")) {
        let text = fs::read_to_string(file).unwrap();
        for (n, line) in text.lines().enumerate() {
            if FORBIDDEN.iter().any(|call| line.contains(call)) {
                let rel = file.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap();
                offenders.push(format!("{}:{}", rel.display(), n + 1));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "direct hub calls outside src/hub.rs; build a hub::Changes and call Hub::apply instead:\n{}",
        offenders.join("\n")
    );
}
