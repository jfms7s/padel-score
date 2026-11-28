//! Compare-or-write helper for the committed web fixtures (`web/src/lib/fixtures/`).
//!
//! The fixtures must be the bytes the server sends, so everything here works on the raw compact
//! JSON text and never on a parsed `Value` (the server's serde_json sorts keys on a round trip).
//! Pipeline: raw compact text -> [`normalise`] -> [`pretty`] -> trailing newline -> compare.

use std::collections::HashMap;
use std::path::PathBuf;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/src/lib/fixtures/");
const FIRST_TIME: i64 = 1_793_000_000;
const TIME_STEP: i64 = 20;

/// Compare `want` with the fixture `name`; with `UPDATE_FIXTURES` set, write it first.
pub fn check_text(name: &str, want: &str) {
    let path = PathBuf::from(DIR).join(name);
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        std::fs::write(&path, want)
            .unwrap_or_else(|e| panic!("cannot write fixture {}: {e}", path.display()));
    }
    let got = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "fixture {name} ({}) cannot be read: {e}; rerun the failing test binary with UPDATE_FIXTURES=1 to write it",
            path.display()
        )
    });
    if got != want {
        panic!(
            "fixture {name} is out of date; rerun the failing test binary with UPDATE_FIXTURES=1 \
             (cargo test -p padel-score-server --test <binary>)\n--- committed ---\n{got}\n--- generated ---\n{want}"
        );
    }
}

/// Compare the normalised, pretty-printed `compact` JSON with the fixture `name`.
pub fn check_json(name: &str, compact: &str, time_keys: &[&str]) {
    check_text(name, &(pretty(&normalise(compact, time_keys)) + "\n"));
}

/// Like [`check_json`], but numbering times per occurrence ([`normalise_clock`]), for answers
/// that carry the real wall clock.
pub fn check_json_clock(name: &str, compact: &str, time_keys: &[&str]) {
    check_text(name, &(pretty(&normalise_clock(compact, time_keys)) + "\n"));
}

/// Replace the integer after every `"key":` with `value`, leaving everything else untouched.
pub fn pin_int(text: &str, key: &str, value: i64) -> String {
    let needle = format!("\"{key}\":");
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(&needle) {
        let end = at + needle.len();
        out.push_str(&rest[..end]);
        rest = &rest[end..];
        let spaces = rest.len() - rest.trim_start_matches(' ').len();
        let tail = &rest[spaces..];
        let sign = usize::from(tail.starts_with('-'));
        let digits = tail[sign..]
            .bytes()
            .take_while(|c| c.is_ascii_digit())
            .count();
        if digits == 0 {
            continue;
        }
        out.push_str(&rest[..spaces]);
        out.push_str(&value.to_string());
        rest = &tail[sign + digits..];
    }
    out.push_str(rest);
    out
}

fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_digit() || (b'a'..=b'f').contains(c),
        })
}

fn is_token(s: &str) -> bool {
    s.len() == 43
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

const USER_CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

fn is_user_code(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 9
        && b.iter().enumerate().all(|(i, c)| match i {
            4 => *c == b'-',
            _ => USER_CODE_ALPHABET.contains(c),
        })
}

fn is_token_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-' || c == b'_'
}

fn number(map: &mut HashMap<String, usize>, key: &str) -> usize {
    let next = map.len() + 1;
    *map.entry(key.to_string()).or_insert(next)
}

/// Replace ids, tokens and (under `time_keys`) times with stable placeholders, numbered by first
/// appearance. Everything else is copied byte for byte.
///
/// Besides uuids and 43-character tokens this covers device access tokens (`pdl_` + token), the
/// device list's 4-character prefixes, device user codes (`XXXX-XXXX`) and `...#token` links.
/// Equal times get equal placeholders (the views use a fixed clock).
pub fn normalise(text: &str, time_keys: &[&str]) -> String {
    normalise_with(text, time_keys, false)
}

/// Like [`normalise`], but every occurrence of a time gets its own placeholder, in text order:
/// two times the real clock made in the same second may or may not be equal.
pub fn normalise_clock(text: &str, time_keys: &[&str]) -> String {
    normalise_with(text, time_keys, true)
}

/// The placeholder maps of one [`normalise_with`] pass.
#[derive(Default)]
struct Placeholders {
    uuids: HashMap<String, usize>,
    tokens: HashMap<String, usize>,
    prefixes: HashMap<String, usize>,
    codes: HashMap<String, usize>,
    times: HashMap<i64, usize>,
    occurrences: usize,
    per_occurrence: bool,
}

impl Placeholders {
    /// The placeholder for a secret or id string `body` (without quotes), or `None` to keep it.
    fn string(&mut self, body: &str) -> Option<String> {
        if is_uuid(body) {
            let n = number(&mut self.uuids, body);
            return Some(format!("00000000-0000-4000-8000-{n:012}"));
        }
        if is_token(body) {
            let n = number(&mut self.tokens, body);
            return Some(format!("{n:A>43}"));
        }
        if let Some(t) = body.strip_prefix("pdl_").filter(|t| is_token(t)) {
            let n = number(&mut self.tokens, t);
            return Some(format!("pdl_{n:A>43}"));
        }
        if let Some(p) = body
            .strip_prefix("pdl_")
            .filter(|p| p.len() == 4 && p.bytes().all(is_token_char))
        {
            let n = number(&mut self.prefixes, p);
            return Some(format!("pdl_{n:A>4}"));
        }
        if is_user_code(body) {
            let n = number(&mut self.codes, body);
            let letter = USER_CODE_ALPHABET.get(n).copied().unwrap_or(b'A');
            return Some(format!("ABCD-EFG{}", char::from(letter)));
        }
        let (head, t) = body.rsplit_once('#').filter(|(_, t)| is_token(t))?;
        let n = number(&mut self.tokens, t);
        Some(format!("{head}#{n:A>43}"))
    }

    /// The placeholder for the time `value`.
    fn time(&mut self, value: i64) -> i64 {
        let n = if self.per_occurrence {
            self.occurrences += 1;
            self.occurrences
        } else {
            let next = self.times.len() + 1;
            *self.times.entry(value).or_insert(next)
        };
        FIRST_TIME + TIME_STEP * n as i64
    }
}

/// The index of the quote closing a string whose body starts at `start`, skipping escapes.
fn closing_quote(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    while i < bytes.len() && bytes[i] != b'"' {
        i += if bytes[i] == b'\\' { 2 } else { 1 };
    }
    (i < bytes.len()).then_some(i)
}

/// The integer after a key's `:` at the start of `rest`, as (digit count, value); `None` when the
/// value is not a plain integer.
fn integer_value(rest: &str) -> Option<(usize, i64)> {
    let after_colon = rest.strip_prefix(':')?;
    let digits = after_colon
        .bytes()
        .take_while(|c| c.is_ascii_digit())
        .count();
    let after = after_colon.as_bytes().get(digits);
    if digits == 0 || matches!(after, Some(b'.' | b'e' | b'E')) {
        return None;
    }
    after_colon[..digits].parse().ok().map(|v| (digits, v))
}

fn normalise_with(text: &str, time_keys: &[&str], per_occurrence: bool) -> String {
    let mut marks = Placeholders {
        per_occurrence,
        ..Placeholders::default()
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('"') {
        out.push_str(&rest[..open]);
        let Some(close) = closing_quote(rest.as_bytes(), open + 1) else {
            out.push_str(&rest[open..]);
            return out;
        };
        let body = &rest[open + 1..close];
        rest = &rest[close + 1..];
        out.push('"');
        out.push_str(&marks.string(body).unwrap_or_else(|| body.to_string()));
        out.push('"');
        if !time_keys.contains(&body) {
            continue;
        }
        if let Some((digits, value)) = integer_value(rest) {
            out.push_str(&format!(":{}", marks.time(value)));
            rest = &rest[1 + digits..];
        }
    }
    out.push_str(rest);
    out
}

/// Re-indent compact JSON exactly as `serde_json::to_string_pretty` does, keeping key order.
pub fn pretty(compact: &str) -> String {
    fn newline(out: &mut String, depth: usize) {
        out.push('\n');
        for _ in 0..depth {
            out.push_str("  ");
        }
    }
    let mut out = String::with_capacity(compact.len() * 2);
    let mut depth = 0usize;
    let mut chars = compact.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                out.push('"');
                while let Some(s) = chars.next() {
                    out.push(s);
                    match s {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '{' | '[' => {
                out.push(c);
                if matches!(chars.peek(), Some('}' | ']')) {
                    out.extend(chars.next());
                } else {
                    depth += 1;
                    newline(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(',');
                newline(&mut out, depth);
            }
            ':' => out.push_str(": "),
            _ => out.push(c),
        }
    }
    out
}
