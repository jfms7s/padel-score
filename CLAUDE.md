# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Rules

- Docs live in the Obsidian vault at `personal/projects/padel-score/`, not in this repo.
- Use Conventional Commits (`type(scope): description`); CI checks every subject (`scripts/ci/commit-subjects.sh`).
- The scoring crate must never panic (bad input returns `Err`) and must stay wasm-clean:
  it builds for `wasm32-unknown-unknown` with no extra features and uses no `std::time`, threads, `rand` or filesystem.
- The workspace denies `unwrap_used`, `expect_used`, `panic` and `indexing_slicing` (clippy, `Cargo.toml`); tests opt out with a file-level `#![allow(...)]`.
- Before committing: `cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked && cargo build -p padel-scoring --target wasm32-unknown-unknown --locked && cargo build -p padel-scoring-wasm --target wasm32-unknown-unknown --locked && cargo deny check advisories bans sources` (`cargo-deny` is a local install: `cargo install cargo-deny --locked`).
  If `web/` changed, also run in `web/`: `npm run check && npm run format:check && npm test && npm run build`.
  If `watch/`, the web fixtures or `crates/scoring/` changed, also run `cd watch && ./gradlew :app:testDebugUnitTest`.
- A migration whose result depends on existing rows ships with a populated-row test in `crates/server/tests/migrations.rs` in the same pull request (built on `support::migrated_below` / `migrate_rest`): `UPDATE`, `DELETE`, `INSERT ... SELECT`, a dropped or rebuilt table, a new `UNIQUE` index, or an added column with `NOT NULL` or a `CHECK`. Only a new table, a plain index or an added nullable column with no constraint needs none. Released migrations are never edited (sqlx checks checksums).

## Commands

Rust toolchain is pinned in `rust-toolchain.toml` (keep CI's `toolchain:` in sync).

```sh
cargo test -p padel-scoring --test tiebreak            # one integration test file
cargo test -p padel-score-server --test api some_name  # one test by name filter
cargo test -p padel-score-server --test migrations     # populated-row migration tests
```

Mutation testing (cargo-mutants, the scoring crate plus the server's non-stop standings, one run per package): the commands, scope and threshold are in the README's "Mutation testing" section.

Web (SvelteKit SPA, `web/`). It needs the wasm engine bindings first, which are git-ignored:

```sh
cargo install wasm-bindgen-cli --version <pin in crates/scoring-wasm/Cargo.toml> --locked
bash scripts/build-wasm.sh          # writes web/src/lib/wasm/
cd web && npm ci && npm run dev     # proxies /api to the server on :8080
npx vitest --run src/lib/queue.test.ts   # one test file
```

Browser smoke test (`web/e2e/`, Playwright, drives the real server binary on :8099): after `bash scripts/build-wasm.sh`, run `npm run build` in `web/`, then `cargo build -p padel-score-server`, then in `web/` `npx playwright install chromium && npm run e2e`.

Server: `cargo run -p padel-score-server` (env: `PORT`, `DATA_DIR`/`DATABASE_URL`, `SECURE_COOKIES=false` for plain-HTTP local use, `SETUP_TOKEN`, `TRUSTED_PROXIES`, `PUBLIC_ORIGIN`, `LOG_LEVEL`; see `crates/server/src/config.rs`). It embeds `web/build/`; `build.rs` writes a placeholder page if the web app isn't built, so Rust builds and tests never need Node. Full image: see README (`docker build`).

Watch (Wear OS, Kotlin, JDK 21 + Android SDK): `cd watch && ./gradlew :app:assembleDebug` (tests: `./gradlew :app:testDebugUnitTest`).
`KeystoreTokenStoreTest` (`watch/app/src/androidTest/.../auth/`) is an instrumented test (`./gradlew :app:connectedDebugAndroidTest`, needs a device or emulator) that CI does not run; run it by hand when the watch's `auth/` token storage changes.

## Architecture

One scoring engine, four consumers:

- **`crates/scoring` (`padel-scoring`)** — pure rules engine. `replay(format, start, events)` folds an event log (`Point`, `TimeUp`) through `MatchState` into a `Score`. There is no undo event: callers undo by dropping the event from the log and replaying. Also validates/expands typed final scores (`events_for_final`).
- **`crates/scoring-wasm`** — `wasm-bindgen` JSON-in/JSON-out wrapper (`replay`, `validate_final`) used by the browser to score offline (`web/src/lib/engine.ts`). The wasm-bindgen crate version is pinned with `=` and must match the CLI.
- **`crates/server` (`padel-score-server`)** — axum + SQLite (sqlx, migrations in `crates/server/migrations/`, runtime queries, no offline `.sqlx` data). The match is stored as an event log; every view is a fresh `replay`. `commands.rs` owns the command semantics (live points, offline batches against a base revision, undo, replace, typed-final locking, `client_id` idempotency where a resend returns the saved response byte-for-byte). `hub.rs` fans changes out to SSE streams per match, per owner and per event; mutations describe their effect as a `hub::Changes` and `Hub::apply` sends it, and `tests/hub_calls.rs` keeps direct hub calls out of the rest of `src/`.
  - Matches: `matches/` (`store`, `commands`, `api` for the match routes, `owned`, `results`); `hub` stays top level.
  - Accounts: `accounts/` (`api`, `store`, `auth`, `device`, `privacy`), `tokens` (which secrets are hashed).
  - Players: `players/` (`api`, `linking`, `linking_api`, `claims`, `linked_history`).
  - Competitions: `competitions/` (tournament, non-stop, sign-ups, courts) and its HTTP layer `competitions/api/` (`events`, `court` for court phone and event spectator routes, `tournament`, `non_stop` — the clock runner is `competitions/non_stop/runner.rs` — and `signups`).
  - Boards: `boards/`, `boards/api`.
  - Scheduling: `scheduled` (and `scheduled/api`).
  - Agenda: `agenda/` (`calendar`, `calendar_api`, `organised`, `organised_api`, `starting`), with the per-feature calendar and Organise queries in `agenda/calendar/` and `agenda/organised/`. `agenda` depends on `boards`, `competitions` and `scheduled`, never the other way.
  - Push and timed jobs: `push/`, `push/api`, `tick` (the minute tick).
  - Operations: `retention`, `ratelimit`, `client_ip`, `config`, `db`, `web`, `clock` (the one system-clock read), `ids` (guest id shape).

  `*_api.rs` files are the HTTP layers. Top-level `api.rs` holds the shared HTTP helpers (error type, extractors, command publishing, SSE helpers). `lib.rs`'s `router` merges each area's `routes()` beside its own `/api/health` and `/api` not-found routes. `accounts/api.rs` and `accounts/device.rs` hold the accounts routes.
- **`web/`** — SvelteKit with `adapter-static` (pure SPA, `fallback: index.html`), Svelte 5 runes. `src/lib/` holds the logic with colocated tests; `queue.ts` is the offline tap queue that batches to the server on reconnect and surfaces conflicts instead of merging. `*.svelte.test.ts` run in a browser-like vitest project, `*.dom.test.ts` mount components in a happy-dom document (`#lib/test/dom.ts`), other tests in node.
- **`watch/`** — Wear OS app with its own Kotlin port of the engine for local matches.

### Cross-language contracts (fixtures)

Wire formats are pinned by committed fixtures shared across languages, so changing a serialized type usually means regenerating fixtures and fixing the other side:

- `crates/scoring/tests/fixtures/engine-vectors.json` — engine outputs the watch's Kotlin engine must reproduce. Regenerate: `UPDATE_ENGINE_VECTORS=1 cargo test -p padel-scoring --test engine_vectors`. A rule change in `crates/scoring` ships with a new vector case in the same PR; the vector test only catches changed outputs of existing cases.
- `web/src/lib/fixtures/*` — every file here is generated by a test (apart from the TS helpers `load.ts` and `queue-harness.ts`); the web checks them against strict TS guards (`fixtures.test.ts`, `guards.ts`) and the watch's tests read the folder too. Server tests write them under `UPDATE_FIXTURES=1` and compare them byte for byte otherwise, through `crates/server/tests/support/fixtures.rs` (ids, tokens and HTTP-clock times become stable placeholders; key order is the server's own). Generators: `tests/fixtures_views.rs` (`view-*`), `fixtures_commands.rs` (match and command responses: `create-*`, `commands-*`, `replace-200`, `not-found-404`, `stream-state.txt`), `fixtures_accounts.rs` (setup, login, `me-*`, invites, admin, reset), `fixtures_device.rs` (device family and the watch's `device-start`/`device-token-*`), `fixtures_me_matches.rs` (the watch's `me-matches.json`, `me-match*-stream.txt`), `fixtures_owned.rs` (`my-matches`, `players-list`, `player-page`, `history-page`) and `tournament.rs` (`tournament-labels.json`), all in `crates/server/`, plus `crates/scoring-wasm/tests/fixtures.rs` (the four `replay-*.json`). Regenerate all: `UPDATE_FIXTURES=1 cargo test -p padel-score-server -p padel-scoring-wasm --locked`, then read the diff. A new fixture needs a generator listed in `crates/server/tests/fixtures_index.rs`, or its guard test fails.

## CI and releases

`.github/workflows/ci.yml` runs the Rust checks (tests under `cargo llvm-cov`), the web checks, commit subjects, `cargo-deny` advisories and an eng-metrics-lab quality report. `watch.yml` runs only when `watch/`, the web fixtures or `crates/scoring/**` change. `image.yml` builds the amd64 image and waits for it to report healthy, on PRs and pushes that touch image inputs (`release.yml` does the same before pushing). `advisories.yml` runs `cargo-deny` advisories, bans and sources weekly and on manual dispatch. `scripts/ci/workflow-pins.test.sh` requires every action `uses:` to be pinned by 40-hex SHA and every Dockerfile `FROM` by `@sha256:` digest. Pushing a `vX.Y.Z` tag on `main` runs `release.yml`, which reruns CI and publishes a multi-arch image to `ghcr.io/jfms7s/padel-score`.

The PR quality gate fails if duplication, dead code, complexity, cognitive complexity, CRAP or coverage get worse than `.quality-baseline.json`. It also fails if one improved and the baseline wasn't lowered. The fix is to copy the JSON between the `----- BEGIN .quality-baseline.json -----` and `----- END .quality-baseline.json -----` markers in the CI log into `.quality-baseline.json` in the same PR.
