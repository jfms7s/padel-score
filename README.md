# padel-score

A pure Rust padel scoring engine (`padel-scoring`): rules, match state and replay from an event log.
No clock, threads, randomness or I/O, so it also builds for `wasm32-unknown-unknown`.

## Develop

```sh
cargo test
cargo build -p padel-scoring --target wasm32-unknown-unknown
```

## Run locally

The image holds the server with the web app embedded in it. The SQLite database lives in `/data`. A backup of `/data` holds the push signing key, the browsers' push subscriptions, the password hashes and every match, court, event, board, sign-up and profile link token, so store backups as secrets.

```sh
docker build --build-arg APP_VERSION=v0.0.0-dev -t padel-score:dev .
docker run --rm -p 8080:8080 -v padel-score-dev:/data padel-score:dev
```

Then open <http://localhost:8080>. With `podman build`, add `--format docker`, or the `HEALTHCHECK` is dropped.

## Accounts

Starting a match needs an account, as do invites, the admin pages and watch sign-in. Scoring and watching a match by its link need none.

A quick or planned match is one set, best of three or unlimited. An unlimited match has no sets or tie-breaks: games add up until you tap End match. The team with more games wins, and level is a draw. Tournament matches can't be unlimited.

**First run.** Set `SETUP_TOKEN` and use that value as the setup code at `/setup`. The setup creates the first admin.

Without `SETUP_TOKEN`, while there are no users, the server logs a one-time setup code instead (a new one on each restart until the first admin exists). Find it, then open `/setup`:

```sh
kubectl logs -n padel-score deploy/padel-score-padel-score-server | grep "setup code"
```

**Invites.** There is no public sign-up. Any signed-in user creates an invite on `/account` and sends the link (`/invite#<code>`) to the person. The code is in the URL fragment and then in request bodies, never in a URL path, so it never reaches a server log. Invites expire and can be revoked.

**Admin.** The admin page lists the users, disables and re-enables them, and makes password reset links.

**Password resets.** An admin creates a reset link (`/reset#<code>`) for a user and sends it to them. Using it sets a new password and signs the user out everywhere.

**Known gap: no email.** The server sends no email, so a forgotten password is recovered through an admin-made reset link, never by the user alone. If the only admin loses their password, a reset needs database access.

**Known gap: per-address limits are global behind the homelab's load balancer.** Behind the homelab's Traefik ServiceLB, every visitor reaches the app with the same in-cluster address, so the per-address rate limits (login, device start and polling, invite and reset codes) are in effect one shared bucket. The per-email login limit still protects each account. The proper fix (`externalTrafficPolicy: Local`) comes before the app is public.

**Watch sign-in.** The watch shows a code; sign in on the web and enter it at `/link` to approve the device. A signed-in watch is listed on the account page and can be revoked there.

Expired sessions, invites, device codes and reset codes are deleted hourly, together with anonymous matches idle for 30 days. Owned matches are never purged.

## Players and history

Signed in, you also get:

- **Players** (`/players`): a list of the people you play with. Add, rename, archive and restore them; archived players keep their record. Nothing is ever deleted.
- **Picking players for a match**: on New match, each name field suggests players from your list, or adds the typed name to it. A typed name that isn't picked stays free text and is never added on its own.
- **History** (`/history`): your finished matches, newest first, with the winner, the score and a link to the final view.
- **Player pages** (`/players/{id}`): a player's wins, losses and draws, any placings, and their matches, each marked won, lost or drawn.
- **Linking** (`/players`, `/link-player`): link a player to an account, either by a QR code the coordinator shows (the player confirms "That's me"), or by a claim the player sends from a match they played in ("That's me" on the match view) and the coordinator approves. Unlink any time; the coordinator's own records never change.
- **My results** (`/profile`): one record, placings and match list across every coordinator you've played for, your linked entries and claims, and who can see your history: only you, coordinators you've played for (the default), or anyone with your profile link (`/p/{token}`), which shows no other people's names and can be replaced at any time.

Records come from the match's own score, so an undo that un-finishes a match takes it out of history and the records again. Anonymous matches are in no one's history.

Environment variables:

| Variable | Default | Meaning |
| --- | --- | --- |
| `SECURE_COOKIES` | on | The session cookie is `__Host-padel_session` with `Secure`. Set `false` or `0` for plain-HTTP development, e.g. `docker run -e SECURE_COOKIES=false`. |
| `PORT` | `8080` | The port the server listens on. A value that is not a port number stops startup. |
| `TRUSTED_PROXIES` | empty | Comma-separated CIDRs or IPs of reverse proxies whose `X-Forwarded-For` is believed. Empty: the TCP peer is the client, which behind a proxy puts every user in one rate-limit bucket. A bad entry stops startup. |
| `PUBLIC_ORIGIN` | unset | The public URL, e.g. `https://padel.example.com`, no trailing slash. The CSRF check compares a request's `Origin` with it. Unset: it compares the `Origin` host with `Host`. Also the contact web push sends to push services (VAPID `sub`); unset, a placeholder `mailto:push@localhost` is used, which Apple's push service may reject, so set it if you use web push. The server logs a warning at startup when it is unset. Trailing slashes are trimmed; anything else that is not `http://` or `https://` plus a host and optional port (for example a path, query or fragment) stops startup. |
| `SETUP_TOKEN` | unset | The setup code for the first admin. Unset: a random one-time code is logged. |

## Behind a reverse proxy

The app sets its own Content-Security-Policy and framing headers (`X-Frame-Options`, `frame-ancestors`), so a proxy in front need not add them.

Match, court, event, board, sign-up and profile links carry their token in the URL path, so a reverse proxy's access log records them. Mask or drop the path in the access log for these API prefixes: `/api/score/`, `/api/view/`, `/api/court/`, `/api/event-view/`, `/api/join/`, `/api/partner/`, `/api/boards/` and `/api/profiles/`. Do the same for the pages `/s/`, `/v/`, `/c/`, `/cv/`, `/e/`, `/j/` (whose `?partner=` query also carries a partner token), `/b/` and `/p/`. `/api/device/` carries the watch's short-lived sign-in code in its path. A signed-out visitor sent to sign in from a board or sign-up link lands on `/login?next=…`, whose query holds that page's path and query, token included, so mask the `next` query of `/login` too.

The app's own request log records only the route template (e.g. `/api/score/{token}`), never the token. Invite and reset codes travel in the URL fragment and request bodies, so they are not affected.

## Push notifications

The server sends web push notices (signed with a VAPID key it makes on first start and keeps in the database). Browsers only offer push on HTTPS pages, and iPhones only after the app is added to the home screen.

## Events

Signed in, you can also run an event (`/events`): a tournament or a non-stop, with its own teams, courts and results.

- **Teams and courts**: pick two of your players per team (a player is in one team per event), and add courts. Each court has two QR codes: one to score, one to watch.
- **Court phones** (`/c/{token}`): one phone at each court's fence scores every match on that court. Tap Join, choose who serves, then score as usual; offline taps queue as on any scoring link. When a match ends, its score stays on screen with a "Next match" button. A final score can also be typed (`6-4`, `7-6(5)`).
- **Coordinator**: create matches, put them on courts or queue them, type any match's result (which then wins over the court phone), give a court a new scoring code, and finish the event by putting the teams in order (ties allowed). Finishing records each player's placing.
- **Tournament mode**: a knockout for 4, 8, 16 or 32 teams, drawn at random when the event starts (redraw until the first point). Optionally "losers keep playing", so every place is played for; otherwise the semi-final losers play for 3rd and earlier losers share a place. Matches go onto free courts by themselves, in the order they become ready, with the final last. Correct any result and the bracket follows: a match not yet started is made again with the right teams; if a later match has already started you choose to replay it or keep it as played. The bracket is live for the coordinator and spectators, and finishing computes the final places and records each player's placing.
- **Watching** (`/cv/{token}` for one court, `/e/{token}` for the whole event): live scores, results and final positions, with no account and no way to change a score.

Event matches show in history and on player pages as "Sunday cup · Match 1".

## Watch app

`watch/` is a Wear OS 3+ app (built for a Galaxy Watch) that scores a match from the wrist. Pick a live match, tap a half of the screen to give that side the point, and hold Undo to take one back. An unlimited match also has End, beside Undo: hold it to end the match. It signs in with a code, so no password is typed on the watch.

**Local match.** "Local match" is on the first-run settings, sign-in and match-list screens, and needs no server, sign-in or network. Four quick picks set it up: the deuce rule, the number of sets (one, best of three or unlimited), the deciding set (only for best of three) and which team serves first (the other pair's order is set for you). Then score with the usual taps and hold Undo to take a point back. An unlimited match has no sets or tie-breaks: games add up until you hold End, beside Undo. The team with more games wins, level is a draw, and Undo reopens it. Swipe away to keep the match; "Resume local match" and "Discard local match" (which asks first) are on the first screen. When it's finished, Play again starts another and Back closes it. The match is kept on the watch through app restarts and reboots until it's closed or discarded, and nothing is kept after.

**Build.** Needs JDK 21 and the Android SDK:

```sh
cd watch && ./gradlew :app:assembleDebug
```

The APK is `watch/app/build/outputs/apk/debug/app-debug.apk`. It has no server built in: on first launch it opens Server settings and asks for one. In the debug build on an emulator, a server on the same machine is `http://10.0.2.2:8080` (release builds accept https only).

**CI.** The `Watch` workflow (`.github/workflows/watch.yml`) runs the tests and lint, and uploads the APK as an artifact: `padel-score-watch-release-<sha>` (signed, non-debuggable) on pushes to `main` and tags once the signing secrets below are set, otherwise `padel-score-watch-debug-<sha>`. It runs on pushes to `main` and on pull requests only when `watch/`, the web fixtures it tests against, the engine vectors (`crates/scoring/tests/fixtures/`) or the workflow itself change; every `v*` tag builds. Once the signing secrets below are set, builds on pushes to `main` and on tags are the release build, signed with the owner's key; until then, and on pull requests, they are the debug build with a throwaway debug key, so a PR build cannot update an install made from `main`.

**Signing setup, once.** Make a keystore and add four repository secrets:

```sh
keytool -genkeypair -v -keystore padel-watch.jks -alias padel-watch -keyalg RSA -keysize 4096 -validity 10000
```

```sh
base64 -w0 padel-watch.jks
```

Secrets: `WATCH_KEYSTORE_B64` (the output above), `WATCH_KEYSTORE_PASSWORD`, `WATCH_KEY_ALIAS` (`padel-watch`) and `WATCH_KEY_PASSWORD`. `keytool` makes a PKCS12 keystore, which has no separate key password, so `WATCH_KEY_PASSWORD` must be the same as `WATCH_KEYSTORE_PASSWORD`, or the signed build fails. Keep `padel-watch.jks` somewhere safe and never commit it. Losing it means one reinstall of the app and a new sign-in, nothing worse.

**Sideload.** On the watch, turn on Developer options, then Wi-Fi debugging. Then from a computer on the same network:

```sh
adb pair <ip>:<port>
```

```sh
adb connect <ip>:<port>
```

```sh
adb install -r app-release.apk
```

Use the `app-release.apk` from the `padel-score-watch-release-<sha>` artifact (or `app-debug.apk` from a debug artifact or a local build). Moving an existing debug install to the release APK works with `adb install -r` and keeps the sign-in, because both are signed with the same key and the application id is the same. A debug APK from a pull request or a local build uses a different key, so installing it over a release one fails until you uninstall the app.

**Sign in.** The watch shows a code. On the phone, while signed in, open `<server>/link` and enter it. The watch needs the server reachable from its own network: the paired phone's connection (including its VPN) or the watch's own Wi-Fi. Over the phone's Bluetooth link the watch gets DNS servers that only know the server's public address, so the app falls back to the LAN addresses set under Server settings when DNS gives no LAN answer; the certificate is still checked against the host name.

**Server settings.** The server URL and the LAN addresses are set on the watch, never in the build: the first launch opens Server settings, and afterwards they are under Server settings on the sign-in screen or at the bottom of the match list. Set the server first, then its LAN addresses. Changing the server signs the watch out and clears the LAN addresses; changing only the LAN addresses keeps the sign-in.

**Signed out.** The watch returns to the sign-in screen when its device is revoked on the web Account page, when the user's password is changed, an admin resets it or the account is disabled (all device tokens are revoked), or when you pick "Sign out" in the watch's list. That last item only forgets the sign-in on the watch; it does not revoke the device on the server.

## Mutation testing

[cargo-mutants](https://mutants.rs/) 27.1.0 checks that the tests fail when the code changes. The settings are in `.cargo/mutants.toml`; it runs once per package:

```sh
cargo install --locked cargo-mutants@27.1.0
mkdir -p ~/.cache/mutation-tmp mutants.out/scoring mutants.out/server
export TMPDIR=~/.cache/mutation-tmp CARGO_BUILD_JOBS=2
cargo mutants -j 2 -p padel-scoring -o mutants.out/scoring
cargo mutants -j 2 -p padel-score-server -o mutants.out/server --cargo-test-arg=--lib
```

- **Scope:** all of `crates/scoring/src/`, with the crate's full test suite, and the server's non-stop standings (`crates/server/src/competitions/non_stop/standings.rs`), with the server's unit tests only (`--lib`). The rest of the server (about 3,500 mutants) is left out: each server mutant rebuilds every integration test binary and runs a suite of almost two minutes, and even with unit tests only a server mutant costs about 40 s of rebuild, so more modules would push the run well past 45 minutes locally. `crates/scoring-wasm` and `web/` are not mutated. The file list lives in `examine_globs` in `.cargo/mutants.toml` and in the `pull_request` paths and the config check of `.github/workflows/mutation.yml`; keep the three in sync.
- **Baseline:** 96.7% on 2026-12-06 (271 mutants: 231 caught, 2 timed out, 8 missed, 30 unviable and left out; about 22 minutes locally with `-j 2`, 2 of them for the scoring crate). Score = (caught + timeout) / (caught + timeout + missed) over both runs.
- **Threshold:** 91 (baseline floor minus 5), `THRESHOLD` in `.github/workflows/mutation.yml`: the full run fails below it. Raise it as the score improves; don't lower it to get a red run through.
- **Report:** `mutants.out/scoring/mutants.out/` and `mutants.out/server/mutants.out/` (`missed.txt` lists the survivors, `outcomes.json` the counts, `log/` one log per mutant).
- **CI:** `.github/workflows/mutation.yml`. Every Tuesday at 02:47 UTC (and on demand with `gh workflow run mutation.yml`) it runs every mutant and checks the threshold. On pull requests that touch the mutated files, `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml` or `.cargo/mutants.toml` it mutates only the changed lines and only reports; it never blocks a merge and is not a required check. When no mutated file changed it checks the config with `cargo mutants --list`. Both jobs upload `mutants.out/` as the `mutation-report` artifact (14 days).
- **Equivalent mutants:** when a surviving mutant can't change behaviour, add an `exclude_re` entry matching its name (as `cargo mutants --list` prints it) to `.cargo/mutants.toml`, with a comment giving the reason. Don't skip a mutant just because no test catches it; add the test.

## Releases

Pushing a tag `vX.Y.Z` runs `.github/workflows/release.yml`. If the tagged commit is on `main` and every CI check passes on it, the workflow builds `ghcr.io/jfms7s/padel-score:vX.Y.Z`
for `linux/amd64` and `linux/arm64` (cross-compiled, no emulation) and pushes it with signed build provenance:

```sh
gh attestation verify oci://ghcr.io/jfms7s/padel-score:vX.Y.Z --repo jfms7s/padel-score
```
