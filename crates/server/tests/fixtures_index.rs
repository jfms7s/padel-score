//! Guard: every file in `web/src/lib/fixtures/` is written by a generator test, and the table below
//! says which. A new fixture needs a generator test and a row here, or this test fails.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Hand-written TypeScript helpers that live beside the fixtures; they are not fixtures.
const HELPERS: &[&str] = &["load.ts", "queue-harness.ts"];

/// Generator source file (relative to the repo root) and the fixtures it writes. Each name must
/// appear in the generator as a plain string literal.
const GENERATORS: &[(&str, &[&str])] = &[
    (
        "crates/server/tests/fixtures_views.rs",
        &[
            "view-advantage.json",
            "view-after-undo.json",
            "view-change-ends.json",
            "view-finished.json",
            "view-golden-point-40-40.json",
            "view-new.json",
            "view-one-point.json",
            "view-spectator.json",
            "view-star-point.json",
            "view-super-tiebreak.json",
            "view-super-tiebreak-finished.json",
            "view-third-game.json",
            "view-tiebreak.json",
            "view-timed.json",
            "view-timed-draw.json",
            "view-timed-finished.json",
            "view-timed-overtime.json",
            "view-timed-overtime-finished.json",
            "view-undo-before.json",
            "view-unlimited.json",
            "view-unlimited-ended.json",
        ],
    ),
    (
        "crates/server/tests/fixtures_commands.rs",
        &[
            "create-response.json",
            "create-422-invalid-match.json",
            "commands-400-bad-request.json",
            "commands-400-invalid.json",
            "commands-409-conflict.json",
            "commands-422-not-timed.json",
            "commands-422-rejected.json",
            "commands-spectator-token.json",
            "replace-200.json",
            "stream-state.txt",
            "not-found-404.json",
        ],
    ),
    (
        "crates/server/tests/fixtures_accounts.rs",
        &[
            "setup-status-needed.json",
            "setup-403-forbidden.json",
            "setup-422-validation.json",
            "setup-status-done.json",
            "setup-409-done.json",
            "login-401-invalid-credentials.json",
            "login-429-too-many.json",
            "me-admin.json",
            "me-user.json",
            "auth-401-unauthorized.json",
            "invite-created.json",
            "invite-lookup.json",
            "invite-410-invalid.json",
            "invite-accept-409-email-taken.json",
            "invites-list.json",
            "admin-403-forbidden.json",
            "admin-users.json",
            "reset-link-created.json",
        ],
    ),
    (
        "crates/server/tests/fixtures_device.rs",
        &[
            "device-start.json",
            "device-token-pending.json",
            "device-token-slow-down.json",
            "device-token-200.json",
            "device-token-denied.json",
            "device-token-expired.json",
            "device-token-429.json",
            "device-lookup.json",
            "device-409-used.json",
            "device-404-not-found.json",
            "devices-list.json",
        ],
    ),
    (
        "crates/server/tests/fixtures_me_matches.rs",
        &[
            "me-matches.json",
            "me-matches-stream.txt",
            "me-match-stream.txt",
        ],
    ),
    (
        "crates/server/tests/fixtures_owned.rs",
        &[
            "my-matches.json",
            "players-list.json",
            "player-page.json",
            "history-page.json",
        ],
    ),
    (
        "crates/server/tests/tournament.rs",
        &["tournament-labels.json"],
    ),
    (
        "crates/scoring-wasm/tests/fixtures.rs",
        &[
            "replay-ok-three-points.json",
            "replay-err-bad-json.json",
            "replay-err-invalid-rules.json",
            "replay-err-not-timed.json",
        ],
    ),
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixtures_dir() -> PathBuf {
    repo_root().join("web/src/lib/fixtures")
}

fn claimed() -> BTreeSet<&'static str> {
    GENERATORS
        .iter()
        .flat_map(|(_, names)| names.iter().copied())
        .collect()
}

fn files_in_dir() -> BTreeSet<String> {
    std::fs::read_dir(fixtures_dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

fn generator_list() -> String {
    GENERATORS
        .iter()
        .map(|(path, _)| format!("  {path}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Problems with one table row: a missing generator, a name it never writes, or a missing file.
fn row_problems(path: &str, names: &[&str], files: &BTreeSet<String>) -> Vec<String> {
    let Ok(source) = std::fs::read_to_string(repo_root().join(path)) else {
        return vec![format!("generator {path} does not exist")];
    };
    // Comments do not count: the name must appear in code.
    let code: String = source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    // Adding a fixture with UPDATE_FIXTURES=1 runs this before the generators have written it, so
    // the file-exists check would stop the run that creates the file.
    let updating = std::env::var_os("UPDATE_FIXTURES").is_some();
    let mut problems = Vec::new();
    for name in names {
        if !code.contains(&format!("\"{name}\"")) {
            problems.push(format!(
                "{path} never mentions \"{name}\" as a string literal"
            ));
        }
        if !updating && !files.contains(*name) {
            problems.push(format!(
                "{path} claims {name}, which is not in the fixtures folder"
            ));
        }
    }
    problems
}

#[test]
fn every_fixture_has_a_generator() {
    let claimed = claimed();
    let strays: Vec<String> = files_in_dir()
        .into_iter()
        .filter(|f| !HELPERS.contains(&f.as_str()) && !claimed.contains(f.as_str()))
        .collect();
    assert!(
        strays.is_empty(),
        "web/src/lib/fixtures/ has files no generator test claims: {strays:?}. A fixture needs a \
         generator test that writes it (check_json / check_text under UPDATE_FIXTURES=1) and a row \
         in GENERATORS in crates/server/tests/fixtures_index.rs. Generators:\n{}",
        generator_list()
    );
}

#[test]
fn the_generator_table_matches_the_generators() {
    let files = files_in_dir();
    let problems: Vec<String> = GENERATORS
        .iter()
        .flat_map(|(path, names)| row_problems(path, names, &files))
        .collect();
    assert!(
        problems.is_empty(),
        "GENERATORS has drifted:\n{}",
        problems.join("\n")
    );
}
