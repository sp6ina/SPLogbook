// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wymiana z własnego dziennika i z Call History: co wolno wpisać, a co tylko pokazać.

use super::*;
use crate::core::call_history::{Limits, contest_label, from_rows, read, write};
use crate::core::contest_rules::RULES;
use ExchangeField as F;

fn file(text: &str) -> CallHistory {
    let source = std::io::Cursor::new(text.as_bytes().to_vec());
    read(source, Limits::default(), |_| true).unwrap().0
}

fn from_file(fields: &[F], history: &CallHistory, call: &str, base_call: bool) -> Source {
    Source {
        origin: Origin::File,
        base_call,
        values: from_row(fields, history.get(call).unwrap()),
    }
}

fn from_own_log(fields: &[F], received: &str) -> Source {
    let mut qso = QsoRecord::new("SP6ABC", "20m", "CW");
    qso.srx_string = Some(received.to_string());
    Source {
        origin: Origin::OwnLog,
        base_call: false,
        values: from_log(fields, &qso),
    }
}

fn hints(proposal: &Proposal) -> Vec<(F, &str)> {
    let hints = proposal.hints.iter();
    hints.map(|f| (f.field, f.value.as_str())).collect()
}

/// Dla każdego rodzaju wymiany: tylko pola trwałe, na swoich miejscach.
#[test]
fn a_file_fills_only_what_fits_in_the_right_place() {
    let history = file(
        "!!Order!!,Call,Name,Loc1,Sect,State,CK,Exch1,Power,CqZone,ITUZone\n\
         K1A,Bob,FN31,CT,CT,76,2A,100,5,8\n\
         JA1A,Taro,PM95,,TKY,,47,400,25,45\n\
         EA4A,Luis,IN80,,,,M,,14,37\n\
         SP6A,Jan,JO81,,,,D,,15,28\n\
         G3A,John,IO91,,,,EU005,,14,27\n",
    );
    for (fields, call, text, hint) in [
        (vec![F::Rst, F::Zone], "K1A", "599 5", vec![]),
        (
            vec![F::Rst, F::Zone, F::OptionalState],
            "K1A",
            "599 5 CT",
            vec![],
        ),
        // Prefektura w kolumnie stanu to nie stan W/VE.
        (
            vec![F::Rst, F::Zone, F::OptionalState],
            "JA1A",
            "599 25",
            vec![],
        ),
        (vec![F::Rst, F::StateOrZone], "K1A", "599 CT", vec![]),
        (vec![F::Rst, F::StateOrZone], "JA1A", "599 25", vec![]),
        (vec![F::Rst, F::StateOrPower], "K1A", "599 CT", vec![]),
        (vec![F::Rst, F::StateOrPower], "JA1A", "599 400", vec![]),
        (vec![F::Rst, F::ZoneOrHq], "SP6A", "599 28", vec![]),
        (vec![F::Rst, F::Grid], "SP6A", "599 JO81", vec![]),
        (vec![F::Rst, F::Age], "JA1A", "599 47", vec![]),
        (vec![F::Rst, F::Year], "K1A", "599 76", vec![]),
        (vec![F::Rst, F::EaProvinceOrSerial], "EA4A", "599 M", vec![]),
        (
            vec![F::Rst, F::SerialOrVoivodeship],
            "SP6A",
            "599 D",
            vec![],
        ),
        (vec![F::Rst, F::Voivodeship], "SP6A", "599 D", vec![]),
        (vec![F::Category, F::Section], "K1A", "2A CT", vec![]),
        // Numeru nikt nie zna, więc nic za nim nie stoi na swoim miejscu.
        (vec![F::Rst, F::Serial], "SP6A", "", vec![]),
        (
            vec![F::Rst, F::Serial, F::Iota],
            "G3A",
            "",
            vec![(F::Iota, "EU005")],
        ),
        (
            vec![F::Rst, F::Serial, F::Name, F::Qth],
            "K1A",
            "",
            vec![(F::Name, "BOB")],
        ),
        (vec![F::Rst, F::Zone, F::Serial], "K1A", "599 5 ", vec![]),
        // Liczba w kolumnie wymiany może być numerem: nie jest wpisywana.
        (vec![F::Rst, F::CantonOrSerial], "JA1A", "", vec![]),
    ] {
        let proposal = propose(&fields, "599", &[from_file(&fields, &history, call, false)]);
        assert_eq!(proposal.text, text, "{fields:?} {call}");
        assert_eq!(hints(&proposal), hint, "{fields:?} {call}");
    }
}

/// Numer kolejny, raport i czas nigdy nie są z historii — w żadnych zawodach z listy.
#[test]
fn serial_report_and_time_are_never_taken_from_history() {
    let history = file(
        "!!Order!!,Call,Name,Loc1,Sect,State,CK,Exch1,Misc,Power,CqZone,ITUZone\n\
         K1A,599,599,599,599,599,599,599,599,599,599\n",
    );
    for rule in RULES {
        let fields = rule.exchange_fields;
        let row = from_row(fields, history.get("K1A").unwrap());
        let log = from_own_log(fields, "123 1234").values;
        for (field, value) in row.into_iter().chain(log) {
            assert!(
                !matches!(field, F::Rst | F::Serial | F::Time),
                "{}: {field:?} {value}",
                rule.name
            );
        }
    }
    for fields in [
        [F::Rst, F::EaProvinceOrSerial],
        [F::Rst, F::CantonOrSerial],
        [F::Rst, F::SerialOrVoivodeship],
    ] {
        assert_eq!(from_own_log(&fields, "123").values, []);
        assert_eq!(
            from_own_log(&fields, "ZH M D").values.len(),
            usize::from(fields[1] == F::CantonOrSerial)
        );
    }
}

#[test]
fn the_own_log_goes_before_the_file_and_the_difference_is_shown() {
    let fields = [F::Rst, F::Zone, F::OptionalState];
    let history = file("!!Order!!,Call,CqZone,State\nSP6ABC,14,CT\n");
    let sources = [
        from_own_log(&fields, "15"),
        from_file(&fields, &history, "SP6ABC", false),
    ];
    let proposal = propose(&fields, "599", &sources);
    assert_eq!(proposal.text, "599 15 CT");
    let origins: Vec<Origin> = proposal.used.iter().map(|f| f.origin).collect();
    assert_eq!(origins, [Origin::OwnLog, Origin::File]);
    assert_eq!(hints(&proposal), [(F::Zone, "14")]);
}

/// Przy znaku przenośnym dane miejsca ze znaku podstawowego są tylko podpowiedzią.
#[test]
fn place_data_of_the_base_call_is_only_a_hint() {
    let history = file(
        "!!Order!!,Call,Name,Loc1,State,Power,Exch1,CqZone\n\
         K1A,Bob,FN31,CT,100,55,5\n",
    );
    for (fields, exact, base, hint) in [
        (vec![F::Rst, F::Zone], "599 5", "", vec![(F::Zone, "5")]),
        (
            vec![F::Rst, F::Grid],
            "599 FN31",
            "",
            vec![(F::Grid, "FN31")],
        ),
        (vec![F::Rst, F::State], "599 CT", "", vec![(F::State, "CT")]),
        (vec![F::Rst, F::Age], "599 55", "599 55", vec![]),
        (vec![F::Rst, F::Power], "599 100", "599 100", vec![]),
    ] {
        let source = |base_call| from_file(&fields, &history, "K1A", base_call);
        assert_eq!(propose(&fields, "599", &[source(false)]).text, exact);
        let proposal = propose(&fields, "599", &[source(true)]);
        assert_eq!(proposal.text, base, "{fields:?}");
        assert_eq!(hints(&proposal), hint, "{fields:?}");
        assert!(proposal.hints.iter().all(|f| f.other_place));
        // Inne miejsce to nie sprzeczność z historią.
        assert!(
            proposal.differences(&fields, "599 7", false).len() <= usize::from(hint.is_empty())
        );
    }
}

#[test]
fn a_different_received_exchange_is_noticed() {
    let fields = [F::Rst, F::Zone, F::OptionalState];
    let proposal = propose(&fields, "599", &[from_own_log(&fields, "05 CT")]);
    assert_eq!(proposal.text, "599 05 CT");
    let different = |text: &str| -> Vec<(String, String)> {
        let found = proposal.differences(&fields, text, true).into_iter();
        found.map(|(fact, got)| (fact.value, got)).collect()
    };
    assert_eq!(different("599 05 CT"), []);
    assert!(different("579 5 CT").is_empty(), "the same zone");
    assert!(different("599 5").is_empty(), "not typed yet");
    assert!(different("5NN TE CT").is_empty(), "cut numbers");
    assert_eq!(
        different("5NN A4 CT"),
        [("05".to_string(), "14".to_string())]
    );
    assert_eq!(different("599 4 CT"), [("05".to_string(), "4".to_string())]);
    assert_eq!(
        different("599 5 NY"),
        [("CT".to_string(), "NY".to_string())]
    );
}

#[test]
fn the_exchange_finds_the_call() {
    let history = file(
        "!!Order!!,Call,Name,State,CqZone,Exch1\n\
         K1ABC,Bob,CT,5,\nK2ABC,Bob,NY,5,\nK3XYZ,Al,CT,5,\nW6A,Bob,CA,3,\n",
    );
    let find = |fields: &[F], text: &str, fragment: &str| -> Option<Vec<String>> {
        let typed = reverse_query(fields, text, fragment, true)?;
        let found = reverse_search(&history, fields, &typed, fragment, 100);
        Some(found.into_iter().map(|m| m.call).collect())
    };
    let strings = |calls: &[&str]| Some(calls.iter().map(ToString::to_string).collect());
    let rtty = [F::Rst, F::Zone, F::OptionalState];
    assert_eq!(find(&rtty, "599 5 CT", ""), strings(&["K1ABC", "K3XYZ"]));
    assert_eq!(find(&rtty, "05 ct", ""), strings(&["K1ABC", "K3XYZ"]));
    assert_eq!(find(&rtty, "599 5 CT", "1AB"), strings(&["K1ABC"]));
    assert_eq!(find(&rtty, "599 5 CT", "K?XY"), strings(&["K3XYZ"]));
    assert_eq!(find(&rtty, "5NN TE CT", ""), strings(&["K1ABC", "K3XYZ"]));
    // Jedna dana to za mało, ale z fragmentem znaku już wystarcza.
    assert_eq!(find(&rtty, "599 5", ""), None);
    assert_eq!(find(&rtty, "599 5", "A"), None);
    assert_eq!(find(&rtty, "599 5", "ABC"), strings(&["K1ABC", "K2ABC"]));
    let names = [F::Rst, F::Serial, F::Name, F::Qth];
    // Numer i raport nie są danymi do szukania.
    assert_eq!(find(&names, "599 001", "K1"), None);
    assert_eq!(find(&names, "599 001 BOB", "K1"), strings(&["K1ABC"]));
}

/// Plik z dziennika: ostatnie QSO każdej stacji w tych zawodach, a po wczytaniu te same dane.
#[test]
fn a_file_from_the_log_gives_the_same_exchange_in_every_contest() {
    let samples = |field: F| match field {
        F::Rst => "599",
        F::Serial => "123",
        F::Zone | F::ZoneOrHq => "15",
        F::ItuZone => "28",
        F::StateOrPower | F::OptionalState | F::State => "CT",
        F::StateOrZone => "ON",
        F::Grid => "JO81",
        F::EaProvinceOrSerial => "M",
        F::CantonOrSerial => "ZH",
        F::Power => "100",
        F::Age => "55",
        F::Year => "91",
        F::Iota => "EU-115",
        F::Name => "JAN",
        F::Qth => "OPOLE",
        F::Time => "1234",
        F::Hq => "PZK",
        F::Category => "2A",
        F::District => "F12",
        F::Voivodeship | F::SerialOrVoivodeship => "D",
        F::Section => "EPA",
    };
    for rule in RULES {
        let fields = rule.exchange_fields;
        let received: Vec<&str> = fields
            .iter()
            .filter(|f| **f != F::Rst)
            .map(|f| samples(*f))
            .collect();
        let qso = |call: &str, contest: &str, date: &str, received: &str| {
            let mut qso = QsoRecord::new(call, "20m", "CW");
            qso.contest_id = Some(contest.to_string());
            qso.qso_date = date.to_string();
            qso.time_on = "120000".to_string();
            qso.srx_string = Some(received.to_string());
            qso
        };
        let latest = qso("sp6abc", "TEST-CW", "20251101", &received.join(" "));
        let log = [
            qso("SP6ABC", "TEST-CW", "20241101", "X"),
            latest.clone(),
            qso("SP6ABC", "OTHER", "20261101", "Y"),
            qso("SP6DEF", "TEST-CW", "20251101", ""),
        ];
        let rows = rows_from_log(fields, "test-cw", &log);
        let expected = from_log(fields, &latest);
        assert_eq!(
            rows.len(),
            usize::from(!expected.is_empty()),
            "{}",
            rule.name
        );
        let Some(row) = rows.first() else {
            continue;
        };
        assert_eq!(row.call, "SP6ABC");
        let read_back = file(&write(&contest_label("TEST-CW"), &rows));
        for history in [&read_back, &from_rows(&rows)] {
            let found = from_row(fields, history.get("SP6ABC").unwrap());
            assert_eq!(found, expected, "{}", rule.name);
        }
    }
}
