// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy wiadomości i stacji JS8Call. Przykłady są złożone według źródeł JS8Call opisanych
//! w `docs/DIGITAL_MODES_CONTRACT.md`; to nie są nagrania z programu.

use super::*;

const AT: i64 = 1_798_113_600;

fn message(json: &str) -> Js8Message {
    serde_json::from_str(json).unwrap()
}

/// Ta sama wiadomość w obu wersjach JS8Call.
const OLDER: &str = r#"{"type":"RX.DIRECTED","value":"K1ABC: SP6INA MSG HELLO THERE ♢ ","params":{"_ID":-1,"FROM":"K1ABC","TO":"SP6INA","CMD":" MSG","GRID":" FN42","EXTRA":"","TEXT":"K1ABC: SP6INA MSG HELLO THERE ♢ ","FREQ":7079500,"DIAL":7078000,"OFFSET":1500,"SNR":-12,"SPEED":0,"UTC":1798113600000}}"#;
const NEWER: &str = r#"{"type":"RX.DIRECTED","value":"","params":{"_ID":-1,"FROM":"K1ABC","TO":"SP6INA","CMD":" MSG","GRID":" FN42","EXTRA":"","TEXT":"HELLO THERE ♢ ","FREQ":7079500,"DIAL":7078000,"OFFSET":1500,"SNR":-12,"SPEED":0,"UTC":1798113600000}}"#;

#[test]
fn v160_4a_both_versions_give_the_same_message() {
    let older = Directed::of(&message(OLDER), AT).unwrap();
    assert_eq!(Some(&older), Directed::of(&message(NEWER), AT).as_ref());
    let expected = Directed {
        from: "K1ABC".to_string(),
        to: "SP6INA".to_string(),
        command: "MSG".to_string(),
        text: "HELLO THERE".to_string(),
        complete: true,
        cut: false,
        snr: Some(-12),
        grid: Some("FN42".to_string()),
        freq_hz: 7_079_500,
        at: AT,
    };
    assert_eq!(older, expected);
    let part = message(&NEWER.replace(" ♢ ", ""));
    assert!(
        !Directed::of(&part, AT).unwrap().complete,
        "the end is missing"
    );
}

#[test]
fn v160_4a_a_heartbeat_is_a_station_and_not_a_message() {
    let heartbeat = NEWER.replace(" MSG", " HEARTBEAT").replace("SP6INA", "@HB");
    let heartbeat = message(&heartbeat);
    assert_eq!(Directed::of(&heartbeat, AT), None);
    let heard = Heard::of(&heartbeat, AT).unwrap();
    assert_eq!((heard.call.as_str(), heard.freq_hz), ("K1ABC", 7_079_500));
}

#[test]
fn v160_4a_broken_messages_are_ignored_or_cut() {
    for broken in [
        r#"{"type":"RX.DIRECTED"}"#,
        r#"{"type":"RX.DIRECTED","params":{"FROM":7,"TO":null}}"#,
        r#"{"type":"RX.DIRECTED","params":{"FROM":"<....>","TO":"SP6INA","TEXT":"X"}}"#,
        r#"{"type":"RX.SPOT","params":[]}"#,
        r#"{"type":"RX.ACTIVITY","value":"K1ABC: SP6INA HI"}"#,
    ] {
        let broken = message(broken);
        assert_eq!(Directed::of(&broken, AT), None);
        assert_eq!(
            Heard::of(&broken, AT).filter(|h| h.call.contains('<')),
            None
        );
    }
    let long = message(&NEWER.replace("HELLO THERE", &"Ż".repeat(MAX_TEXT + 1)));
    let long = Directed::of(&long, AT).unwrap();
    assert!(long.cut && long.text.chars().count() == MAX_TEXT);
    // Lokator to tylko lokator, a raport spoza skali to brak raportu.
    let odd = NEWER.replace(" FN42", "RR73").replace("-12", "4000000000");
    let odd = Heard::of(&message(&odd), AT).unwrap();
    assert_eq!((odd.grid, odd.snr), (None, None));
}

#[test]
fn v160_4a_messages_are_sorted_by_addressee() {
    let groups = ["SPNET".to_string(), "@JS8CHESS".to_string()];
    let mine = ["SP6INA", ""];
    for (to, expected) in [
        ("SP6INA", Audience::Me),
        ("SP6INA/P", Audience::Me),
        ("@SPNET", Audience::MyGroup),
        ("@js8chess", Audience::MyGroup),
        ("@ALLCALL", Audience::Other),
        ("SPNET", Audience::Other),
        ("SP9ABC", Audience::Other),
        ("", Audience::Other),
    ] {
        assert_eq!(audience(to, &mine, &groups), expected, "{to}");
    }
}

#[test]
fn v160_4a_the_lists_are_limited_and_count_unread_messages_to_me() {
    let mut inbox = Inbox::default();
    let template = Directed::of(&message(NEWER), AT).unwrap();
    for _ in 0..3 {
        inbox.add(template.clone(), Audience::Me);
        inbox.add(template.clone(), Audience::Other);
    }
    assert_eq!(inbox.unread(), 3);
    inbox.mark_read();
    assert_eq!(inbox.unread(), 0);
    for n in 0..MAX_MESSAGES as i64 + 50 {
        let message = Directed {
            at: AT + n,
            ..template.clone()
        };
        inbox.add(message, Audience::Other);
    }
    assert_eq!(inbox.items().len(), MAX_MESSAGES);
    assert_eq!(inbox.items()[0].message.at, AT + MAX_MESSAGES as i64 + 49);
    assert_eq!(inbox.items()[0].number, 6 + MAX_MESSAGES as u64 + 50);

    let heard = |call: String, grid: Option<&str>, at| Heard {
        call,
        grid: grid.map(str::to_string),
        snr: Some(-3),
        freq_hz: 0,
        at,
    };
    inbox.hear(heard("K1ABC".to_string(), Some("FN42"), AT));
    inbox.hear(heard("K1ABC".to_string(), None, AT + 5));
    assert_eq!(inbox.stations().len(), 1);
    assert_eq!(inbox.stations()[0].grid.as_deref(), Some("FN42"));
    for n in 0..MAX_STATIONS as i64 {
        inbox.hear(heard(format!("DL{n}A"), None, AT + 10 + n));
    }
    assert_eq!(inbox.stations().len(), MAX_STATIONS);
    assert!(
        inbox
            .stations()
            .iter()
            .all(|station| station.call != "K1ABC")
    );
}
