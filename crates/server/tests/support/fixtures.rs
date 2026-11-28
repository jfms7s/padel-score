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

/// Replace ids, tokens and (under `time_keys`) times with stable placeholders, numbered by first
/// appearance. Everything else is copied byte for byte.
pub fn normalise(text: &str, time_keys: &[&str]) -> String {
    let mut uuids: HashMap<String, usize> = HashMap::new();
    let mut tokens: HashMap<String, usize> = HashMap::new();
    let mut times: HashMap<i64, usize> = HashMap::new();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('"') {
        out.push_str(&rest[..open]);
        let body_start = open + 1;
        // Find the closing quote, skipping escaped characters.
        let bytes = rest.as_bytes();
        let mut i = body_start;
        while i < bytes.len() && bytes[i] != b'"' {
            i += if bytes[i] == b'\\' { 2 } else { 1 };
        }
        if i >= bytes.len() {
            out.push_str(&rest[open..]);
            return out;
        }
        let body = &rest[body_start..i];
        rest = &rest[i + 1..];
        if is_uuid(body) {
            let next = uuids.len() + 1;
            let n = *uuids.entry(body.to_string()).or_insert(next);
            out.push_str(&format!("\"00000000-0000-4000-8000-{n:012}\""));
        } else if is_token(body) {
            let next = tokens.len() + 1;
            let n = *tokens.entry(body.to_string()).or_insert(next);
            out.push_str(&format!("\"{n:A>43}\""));
        } else {
            out.push('"');
            out.push_str(body);
            out.push('"');
            if time_keys.contains(&body) && rest.starts_with(':') {
                let digits = rest[1..].bytes().take_while(|c| c.is_ascii_digit()).count();
                let after = rest.as_bytes().get(1 + digits);
                let is_int = digits > 0 && !matches!(after, Some(b'.' | b'e' | b'E'));
                if let (true, Ok(value)) = (is_int, rest[1..1 + digits].parse::<i64>()) {
                    let next = times.len() + 1;
                    let n = *times.entry(value).or_insert(next);
                    out.push_str(&format!(":{}", FIRST_TIME + TIME_STEP * n as i64));
                    rest = &rest[1 + digits..];
                }
            }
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
