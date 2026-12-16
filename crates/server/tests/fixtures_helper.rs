#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;

use padel_score_server::db;
use padel_score_server::matches::commands::{
    Authority, Command, CommandOutcome, CommandRequest, apply_command,
};
use padel_score_server::matches::store::{NewMatch, Store, Teams};
use padel_scoring::{DecidingSet, DeuceRule, Format, Player, SetRules, SetsFormat, Start, Team};
use serde_json::{Value, json};
use support::fixtures::{check_text, normalise, normalise_clock, pin_int, pretty};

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
    let CommandOutcome::Applied(view) = apply_command(&s, &m, req, Authority::Scorer, 1_001)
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
    // With UPDATE_FIXTURES set, check_text would write the file; never leave it behind.
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        panic!("no-such-fixture.json: not checked while UPDATE_FIXTURES is set");
    }
    check_text("no-such-fixture.json", "{}\n");
}

#[test]
fn normalise_numbers_device_access_tokens_sharing_the_token_map() {
    let a = format!("pdl_{T1}");
    let b = format!("pdl_{T2}");
    assert_eq!(a.len(), 47);
    let text = format!(r#"["{a}","{T2}","{b}","{a}"]"#);
    let p1 = format!("pdl_{:A>43}", 1);
    let p2 = format!("{:A>43}", 2);
    let p3 = format!("pdl_{:A>43}", 2);
    assert_eq!(
        normalise(&text, &[]),
        format!(r#"["{p1}","{p2}","{p3}","{p1}"]"#)
    );
}

#[test]
fn normalise_numbers_device_prefixes_on_their_own_map() {
    let text = r#"[{"prefix":"pdl_aB3_"},{"prefix":"pdl_zZ9-"},{"prefix":"pdl_aB3_"}]"#;
    assert_eq!(
        normalise(text, &[]),
        r#"[{"prefix":"pdl_AAA1"},{"prefix":"pdl_AAA2"},{"prefix":"pdl_AAA1"}]"#
    );
}

#[test]
fn normalise_leaves_pdl_strings_of_other_lengths_alone() {
    let text = format!(
        r#"["pdl_abc","pdl_abcde","pdl_{}","pdl_{}A","pdl_"]"#,
        &T1[..42],
        T1
    );
    assert_eq!(normalise(&text, &[]), text);
}

#[test]
fn normalise_numbers_user_codes_by_first_appearance() {
    let text = r#"["WXYZ-2345","ABCD-EFGH","WXYZ-2345"]"#;
    assert_eq!(
        normalise(text, &[]),
        r#"["ABCD-EFGB","ABCD-EFGC","ABCD-EFGB"]"#
    );
}

#[test]
fn normalise_leaves_lookalike_user_codes_alone() {
    // I and O are outside the alphabet, so are 0 and 1; wrong length, lowercase and no dash.
    let text = r#"["WXIZ-2345","WXYZ-2305","WXYZ-1345","WXYO-2345","wxyz-2345","WXYZ-23456","WXYZ-234","WXYZ_2345","WXYZ23456"]"#;
    assert_eq!(normalise(text, &[]), text);
}

#[test]
fn normalise_numbers_link_fragments_sharing_the_token_map() {
    let text = format!(r#"["https://x.test/invite#{T1}","/reset#{T2}","/invite#{T1}","{T1}"]"#);
    let t1 = format!("{:A>43}", 1);
    let t2 = format!("{:A>43}", 2);
    assert_eq!(
        normalise(&text, &[]),
        format!(r#"["https://x.test/invite#{t1}","/reset#{t2}","/invite#{t1}","{t1}"]"#)
    );
}

#[test]
fn normalise_leaves_hash_strings_with_other_suffixes_alone() {
    let text = format!(
        r##"["/invite#short","/invite#{}","/invite#{}A","#","a#b#c","/invite#{T1}#x"]"##,
        &T1[..42],
        T1
    );
    assert_eq!(normalise(&text, &[]), text);
}

#[test]
fn normalise_uses_the_last_hash_for_the_fragment() {
    let text = format!(r#"["/a#b#{T1}"]"#);
    assert_eq!(normalise(&text, &[]), format!(r#"["/a#b#{:A>43}"]"#, 1));
}

#[test]
fn normalise_clock_numbers_every_occurrence() {
    let text = r#"{"at":5,"other":5,"events":[{"at":5},{"at":9}],"created_at":5}"#;
    assert_eq!(
        normalise_clock(text, &["at", "created_at"]),
        r#"{"at":1793000020,"other":5,"events":[{"at":1793000040},{"at":1793000060}],"created_at":1793000080}"#
    );
    assert_eq!(normalise_clock(text, &[]), text);
}

#[test]
fn normalise_clock_applies_the_same_string_rules() {
    let text = format!(r#"{{"id":"{U1}","code":"WXYZ-2345","at":3,"t":"{T1}"}}"#);
    assert_eq!(
        normalise_clock(&text, &["at"]),
        format!(
            r#"{{"id":"00000000-0000-4000-8000-000000000001","code":"ABCD-EFGB","at":1793000020,"t":"{:A>43}"}}"#,
            1
        )
    );
}

#[test]
fn pin_int_replaces_every_value_of_the_key_only() {
    let text = r#"{"b":1,"retry_after_secs":57,"n":{"retry_after_secs":3},"x_retry_after_secs":4,"s":"retry_after_secs:9","a":2}"#;
    assert_eq!(
        pin_int(text, "retry_after_secs", 60),
        r#"{"b":1,"retry_after_secs":60,"n":{"retry_after_secs":60},"x_retry_after_secs":4,"s":"retry_after_secs:9","a":2}"#
    );
    assert_eq!(pin_int(text, "missing", 1), text);
}

#[test]
fn pin_int_handles_spaces_negatives_and_the_end_of_text() {
    assert_eq!(
        pin_int(r#"{"k": -4,"j":"k","k":12}"#, "k", 0),
        r#"{"k": 0,"j":"k","k":0}"#
    );
}
