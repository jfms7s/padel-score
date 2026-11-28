#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use padel_score_server::commands::{
    Authority, Command, CommandOutcome, CommandRequest, apply_command,
};
use padel_score_server::db;
use padel_score_server::store::{NewMatch, Store, Teams};
use padel_scoring::{DecidingSet, DeuceRule, Format, Player, SetRules, SetsFormat, Start, Team};
use serde_json::{Value, json};
use support::fixtures::{check_text, normalise, pretty};

fn assert_pretty_matches(value: &Value) {
    let compact = serde_json::to_string(value).unwrap();
    assert_eq!(
        pretty(&compact),
        serde_json::to_string_pretty(value).unwrap()
    );
}

#[test]
fn pretty_matches_serde_for_nested_and_empty_values() {
    for v in [
        json!({}),
        json!([]),
        json!(null),
        json!(12),
        json!("x"),
        json!({"a": [], "b": {}, "c": [[], [{}], [1, [2, []]]], "d": {"e": {"f": []}}}),
        json!([1, 2, {"k": [true, false, null]}]),
        json!({"z": 1, "a": 2, "m": {"y": 1, "b": 2}}),
    ] {
        assert_pretty_matches(&v);
    }
}

#[test]
fn pretty_respects_string_literals() {
    assert_pretty_matches(&json!({
        "braces": "{[,:]}",
        "quote": "say \"hi\", ok",
        "slash": "back\\slash\\",
        "ends_with_backslash": "x\\",
        "name": "João",
        "newline": "a\nb",
        "{key,}": ["]", "}"],
    }));
}

#[test]
fn pretty_keeps_the_key_order_it_is_given() {
    assert_eq!(
        pretty(r#"{"b":1,"a":{"d":1,"c":2}}"#),
        "{\n  \"b\": 1,\n  \"a\": {\n    \"d\": 1,\n    \"c\": 2\n  }\n}"
    );
}

#[tokio::test]
async fn pretty_matches_serde_for_a_real_match_view() {
    let s = Store::new(db::connect("sqlite::memory:").await.unwrap());
    let m = s
        .create_match(
            NewMatch {
                format: Format::Sets(SetRules {
                    deuce: DeuceRule::Advantage,
                    sets: SetsFormat::One,
                    deciding: DecidingSet::FullSet,
                }),
                start: Start {
                    first_server: Player {
                        team: Team::A,
                        index: 0,
                    },
                    other_first_server: 0,
                },
                teams: Teams {
                    a: ["João".into(), "Bea".into()],
                    b: ["Cris".into(), "Dani".into()],
                },
                owner_user_id: None,
                players: Default::default(),
            },
            1_000,
        )
        .await
        .unwrap();
    let req = CommandRequest {
        client_id: "c1".into(),
        batch: false,
        base_revision: 0,
        commands: vec![Command::Point { team: Team::A }; 3],
    };
    let CommandOutcome::Applied(view) = apply_command(&s, &m, req, 1_001, Authority::Scorer)
        .await
        .unwrap()
    else {
        panic!("expected Applied");
    };
    assert!(!view.events.is_empty());
    let compact = serde_json::to_string(&view).unwrap();
    assert_eq!(
        pretty(&compact),
        serde_json::to_string_pretty(&view).unwrap()
    );
}

const U1: &str = "3f2b8c1e-9a4d-4e6f-b7a1-0c5d2e8f9a10";
const U2: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const T1: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNO_-";
const T2: &str = "ZYXWVUTSRQPONMLKJIHGFEDCBAzyxwvutsrqponml-_";

#[test]
fn normalise_numbers_uuids_by_first_appearance() {
    let text = format!(r#"{{"a":"{U1}","b":"{U2}","c":"{U1}","d":["{U2}"]}}"#);
    let one = "00000000-0000-4000-8000-000000000001";
    let two = "00000000-0000-4000-8000-000000000002";
    assert_eq!(
        normalise(&text, &[]),
        format!(r#"{{"a":"{one}","b":"{two}","c":"{one}","d":["{two}"]}}"#)
    );
}

#[test]
fn normalise_numbers_tokens_separately_from_uuids() {
    assert_eq!(T1.len(), 43);
    assert_eq!(T2.len(), 43);
    let text = format!(r#"["{T1}","{U1}","{T2}","{T1}"]"#);
    let t1 = format!("{:A>43}", 1);
    let t2 = format!("{:A>43}", 2);
    let u1 = "00000000-0000-4000-8000-000000000001";
    assert_eq!(t1.len(), 43);
    assert_eq!(
        normalise(&text, &[]),
        format!(r#"["{t1}","{u1}","{t2}","{t1}"]"#)
    );
}

#[test]
fn normalise_leaves_other_strings_alone() {
    let short = &T1[..42];
    let long = format!("{T1}A");
    let not_hex = "3f2b8c1e-9a4d-4e6f-b7a1-0c5d2e8f9a1g";
    let upper = "3F2B8C1E-9A4D-4E6F-B7A1-0C5D2E8F9A10";
    let text = format!(
        r#"{{"s":"{short}","l":"{long}","n":"{not_hex}","u":"{upper}","w":"Ana","e":"a\"b"}}"#
    );
    assert_eq!(normalise(&text, &[]), text);
}

#[test]
fn normalise_does_not_mistake_escaped_quotes_for_the_end_of_a_string() {
    let text = format!(r#"{{"a":"x\" {U1}","b":"{U1}"}}"#);
    let one = "00000000-0000-4000-8000-000000000001";
    assert_eq!(
        normalise(&text, &[]),
        format!(r#"{{"a":"x\" {U1}","b":"{one}"}}"#)
    );
}

#[test]
fn normalise_replaces_only_the_listed_time_keys() {
    let text = r#"{"at":1000,"other":1000,"events":[{"at":5,"seq":7},{"at":1000,"seq":8}],"created_at":9}"#;
    assert_eq!(
        normalise(text, &["at"]),
        r#"{"at":1793000020,"other":1000,"events":[{"at":1793000040,"seq":7},{"at":1793000020,"seq":8}],"created_at":9}"#
    );
    assert_eq!(normalise(text, &[]), text);
}

#[test]
fn normalise_keeps_equal_times_equal_across_keys() {
    let text = r#"{"at":7,"done":7,"at2":7}"#;
    assert_eq!(
        normalise(text, &["at", "done"]),
        r#"{"at":1793000020,"done":1793000020,"at2":7}"#
    );
}

#[test]
fn normalise_works_on_a_raw_sse_frame() {
    let frame = format!("event: match\ndata: {{\"id\":\"{U1}\",\"at\":3}}\n\n");
    assert_eq!(
        normalise(&frame, &["at"]),
        "event: match\ndata: {\"id\":\"00000000-0000-4000-8000-000000000001\",\"at\":1793000020}\n\n"
    );
}

#[test]
fn normalise_keeps_non_ascii_and_key_order() {
    let text = r#"{"z":"João","a":1}"#;
    assert_eq!(normalise(text, &["at"]), text);
}

#[test]
#[should_panic(expected = "no-such-fixture.json")]
fn check_text_names_the_file_when_it_is_missing() {
    check_text("no-such-fixture.json", "{}\n");
}
