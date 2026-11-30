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

/// The 1-based line of each non-whitespace character of `text`, and those characters, so a
/// call that rustfmt splits over lines (`state` / `.hub` / `.close(id)`) still matches.
fn squeezed(text: &str) -> (String, Vec<usize>) {
    let mut chars = String::new();
    let mut lines = Vec::new();
    for (n, line) in text.lines().enumerate() {
        for c in line.chars().filter(|c| !c.is_whitespace()) {
            chars.push(c);
            lines.push(n + 1);
        }
    }
    (chars, lines)
}

/// The lines in `text` where a forbidden call starts.
fn direct_calls(text: &str) -> Vec<usize> {
    let (chars, lines) = squeezed(text);
    let mut found: Vec<usize> = FORBIDDEN
        .iter()
        .flat_map(|call| chars.match_indices(call).map(|(at, _)| at))
        .map(|at| lines[chars[..at].chars().count()])
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

#[test]
fn a_call_split_over_lines_is_found() {
    assert_eq!(direct_calls("state\n    .hub\n    .close(&id);\n"), vec![2]);
    assert_eq!(
        direct_calls("state.hub.apply(changes);\n"),
        Vec::<usize>::new()
    );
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
        let rel = file.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap();
        for line in direct_calls(&text) {
            offenders.push(format!("{}:{line}", rel.display()));
        }
    }
    assert!(
        offenders.is_empty(),
        "direct hub calls outside src/hub.rs; build a hub::Changes and call Hub::apply instead:\n{}",
        offenders.join("\n")
    );
}
