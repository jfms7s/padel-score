//! Pins the web's `replay-*.json` fixtures to what `replay_json` really returns.
//! Regenerate: `UPDATE_FIXTURES=1 cargo test -p padel-scoring-wasm --test fixtures`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use padel_scoring_wasm::replay_json;
use serde_json::Value;

const SETS: &str = r#"{"sets":{"deuce":"advantage","sets":"one","deciding":"full_set"}}"#;
const START: &str = r#"{"first_server":{"team":"a","index":0},"other_first_server":0}"#;

/// Compares the pretty-printed `output` with the committed fixture, or writes it
/// first when `UPDATE_FIXTURES` is set.
fn check(name: &str, output: &str) {
    let value: Value = serde_json::from_str(output).expect("replay_json returns JSON");
    let generated = format!("{}\n", serde_json::to_string_pretty(&value).unwrap());
    let path = format!(
        "{}{name}",
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/src/lib/fixtures/")
    );
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        std::fs::write(&path, &generated).expect("write fixture");
    }
    let committed = std::fs::read_to_string(&path).expect("read fixture");
    assert!(
        committed == generated,
        "fixture {name} is out of date; rerun `UPDATE_FIXTURES=1 cargo test -p padel-scoring-wasm --test fixtures`\n--- committed ---\n{committed}\n--- generated ---\n{generated}"
    );
}

#[test]
fn replay_ok_three_points() {
    let events = r#"[{"point":"a"},{"point":"a"},{"point":"a"}]"#;
    check(
        "replay-ok-three-points.json",
        &replay_json(SETS, START, events),
    );
}

#[test]
fn replay_err_bad_json() {
    check(
        "replay-err-bad-json.json",
        &replay_json(r#"{"sets":{}}"#, START, "[]"),
    );
}

#[test]
fn replay_err_invalid_rules() {
    let bad = r#"{"sets":{"deuce":"advantage","sets":"one","deciding":"super_tie_break"}}"#;
    check(
        "replay-err-invalid-rules.json",
        &replay_json(bad, START, "[]"),
    );
}

#[test]
fn replay_err_not_timed() {
    check(
        "replay-err-not-timed.json",
        &replay_json(SETS, START, r#"[{"point":"a"},"time_up"]"#),
    );
}
