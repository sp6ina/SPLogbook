// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::core::feed::testing::SAMPLE_TIME;

fn station() -> Station {
    reporting_station("SP6INA", "JO81ha", false).unwrap()
}

fn all_modes() -> PskSendSettings {
    PskSendSettings {
        enabled: true,
        fm: true,
        rtty: true,
        psk: true,
        ..PskSendSettings::default()
    }
}

fn moment(secs: u64) -> Moment {
    Moment {
        unix: SAMPLE_TIME + i64::try_from(secs).unwrap(),
        mono: Duration::from_secs(1000 + secs),
    }
}

/// QSO z 2026-12-25 02:48 UTC (minuta `SAMPLE_TIME`).
fn qso(call: &str) -> QsoRecord {
    let time = jiff::Timestamp::from_second(SAMPLE_TIME).unwrap();
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = time.strftime("%Y%m%d").to_string();
    qso.time_on = time.strftime("%H%M").to_string();
    qso.freq = Some(14.025);
    qso
}

fn report(call: &str) -> Report {
    report_of(&qso(call), None, Some(station()), &all_modes(), SAMPLE_TIME).unwrap()
}

#[test]
fn v160_3a_a_report_says_only_what_the_operator_knows() {
    let mut record = qso("dl8tst/p");
    record.gridsquare = Some("JO31".to_string());
    record.rst_rcvd = "599".to_string();
    let made = |typed| report_of(&record, typed, Some(station()), &all_modes(), SAMPLE_TIME);
    let plain = made(None).unwrap();
    assert_eq!(plain.record.callsign, "DL8TST/P");
    assert_eq!(plain.record.frequency_hz, 14_025_000);
    assert_eq!(
        (plain.record.mode.as_str(), plain.record.information_source),
        ("CW", 2)
    );
    assert_eq!(
        plain.record.locator, None,
        "a callbook locator is not reported"
    );
    let located = made(Some("jo31aa")).unwrap();
    assert_eq!(located.record.locator.as_deref(), Some("jo31aa"));
    assert_eq!(made(Some("599")).unwrap().record.locator, None);
}

/// Każdy powód odmowy; żadna wartość nie jest zastępowana domyślną.
#[test]
fn v160_3a_an_uncertain_qso_is_not_reported() {
    let refused = |change: &dyn Fn(&mut QsoRecord)| {
        let mut record = qso("DL8TST");
        change(&mut record);
        report_of(&record, None, Some(station()), &all_modes(), SAMPLE_TIME).unwrap_err()
    };
    let at = |secs: i64| {
        let time = jiff::Timestamp::from_second(SAMPLE_TIME + secs).unwrap();
        (
            time.strftime("%Y%m%d").to_string(),
            time.strftime("%H%M").to_string(),
        )
    };
    assert_eq!(refused(&|q| q.freq = None), NotReported::Frequency);
    assert_eq!(refused(&|q| q.freq = Some(0.0)), NotReported::Frequency);
    assert_eq!(
        refused(&|q| q.freq = Some(10_368.1)),
        NotReported::Frequency
    );
    assert_eq!(
        refused(&|q| (q.qso_date, q.time_on) = at(-11 * 60)),
        NotReported::Time
    );
    assert_eq!(
        refused(&|q| (q.qso_date, q.time_on) = at(3 * 60)),
        NotReported::Time
    );
    assert_eq!(refused(&|q| q.time_on = String::new()), NotReported::Time);
    assert_eq!(
        refused(&|q| q.callsign = "TEST".to_string()),
        NotReported::Callsign
    );
    assert_eq!(
        refused(&|q| q.sat_name = Some("QO-100".to_string())),
        NotReported::Relayed
    );
    for path in [
        "SAT",
        "RPT",
        "ECH",
        "IRL",
        "INTERNET",
        "rpt",
        "Irl",
        " internet ",
    ] {
        assert_eq!(
            refused(&|q| q.prop_mode = Some(path.to_string())),
            NotReported::Relayed,
            "{path}"
        );
    }
    for mode in [
        "FT8", "FT4", "JS8", "JT65", "MFSK", "FST4", "WSPR", "Q65", "DMR", "C4FM", "",
    ] {
        assert_eq!(
            refused(&|q| q.mode = mode.to_string()),
            NotReported::Mode,
            "{mode}"
        );
    }
    let no_station = report_of(&qso("DL8TST"), None, None, &all_modes(), SAMPLE_TIME);
    assert_eq!(no_station.unwrap_err(), NotReported::Station);
}

/// Propagacja bez pośrednika nie blokuje zgłoszenia.
#[test]
fn v160_3a1_a_direct_propagation_mode_is_reported() {
    for path in ["", "TR", "ES", "EME", "F2"] {
        let mut record = qso("DL8TST");
        record.prop_mode = Some(path.to_string());
        let made = report_of(&record, None, Some(station()), &all_modes(), SAMPLE_TIME);
        assert!(made.is_ok(), "{path}: {made:?}");
    }
}

/// Tabela częstotliwości działa dla każdej emisji, także tuż przy granicy segmentu.
#[test]
fn v160_3a1_a_relay_frequency_is_not_reported_in_any_mode() {
    let made = |mode: &str, mhz: f64| {
        let mut record = qso("DL8TST");
        (record.mode, record.freq) = (mode.to_string(), Some(mhz));
        report_of(&record, None, Some(station()), &all_modes(), SAMPLE_TIME)
    };
    for mode in ["CW", "USB", "AM", "FM", "RTTY", "PSK31", "FT8"] {
        for mhz in [29.3, 29.61, 145.194, 145.7935, 146.0, 438.0, 1260.0, 2450.0] {
            let why = made(mode, mhz).unwrap_err();
            assert_eq!(why, NotReported::RelayFrequency, "{mode} {mhz}");
        }
    }
    for mhz in [29.299_999, 145.206_001, 145.793_6, 438.000_001] {
        assert!(made("FM", mhz).is_ok(), "{mhz}");
    }
}

/// CW, SSB i AM od razu, FM, RTTY i PSK po osobnej zgodzie.
#[test]
fn v160_3a_rtty_and_psk_need_their_own_consent() {
    let sent = |mode: &str, rules: &PskSendSettings| {
        let mut record = qso("DL8TST");
        record.mode = mode.to_string();
        let made = report_of(&record, None, Some(station()), rules, SAMPLE_TIME);
        made.ok().map(|report| report.record.mode)
    };
    let default = PskSendSettings::default();
    for (mode, reported) in [("CW", "CW"), ("USB", "SSB"), ("SSB", "SSB"), ("AM", "AM")] {
        assert_eq!(sent(mode, &default).as_deref(), Some(reported));
    }
    for (mode, reported) in [
        ("FM", "FM"),
        ("RTTY", "RTTY"),
        ("PSK31", "PSK"),
        ("BPSK63", "PSK"),
    ] {
        assert_eq!(sent(mode, &default), None, "{mode}");
        assert_eq!(sent(mode, &all_modes()).as_deref(), Some(reported));
    }
}

#[test]
fn v160_3a_the_station_locator_has_four_characters_unless_the_operator_chose_six() {
    let locator = |grid, fine| reporting_station("SP6INA", grid, fine).map(|s| s.locator);
    assert_eq!(locator("JO81ha", false).as_deref(), Some("JO81"));
    assert_eq!(locator("JO81ha", true).as_deref(), Some("JO81ha"));
    assert_eq!(locator("JO81", true).as_deref(), Some("JO81"));
    assert_eq!(locator("JO81ha12", true).as_deref(), Some("JO81ha"));
    assert_eq!(locator("", true), None);
    assert_eq!(reporting_station("N0CALL", "JO81", false), None);
}

/// Numer liczy zgłoszenia; opisy pól są w trzech pierwszych pakietach i potem co godzinę.
#[test]
fn v160_3a_numbering_and_descriptors_follow_the_documentation() {
    let mut reporter = Reporter::new(7);
    let mut packets = Vec::new();
    for n in 0..16_u64 {
        let now = moment(n * 300);
        for call in ["DL8TST", "G4TST"] {
            let mut report = report(&format!("{call}/{n}"));
            report.record.at = u32::try_from(now.unix).unwrap();
            assert!(reporter.add(report, now.mono, 0));
        }
        let packet = reporter.packet(now).unwrap();
        assert_eq!(packet.reports, 2);
        reporter.sent(&packet, now.mono);
        packets.push(packet.bytes);
    }
    let number =
        |bytes: &[u8], at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    for (n, bytes) in packets.iter().enumerate() {
        assert_eq!(number(bytes, 8), 1 + 2 * u32::try_from(n).unwrap());
        assert_eq!(number(bytes, 12), 7, "one identifier for the session");
        let described = bytes[16..18] == [0, 3];
        assert_eq!(described, n < 3 || n == 14, "packet {n}");
    }
}

/// Pierwszy lokator w sesji ma swój opis pól, choć zwykły opis wyszedł już trzy razy.
#[test]
fn v160_3a_a_new_kind_of_report_brings_its_descriptor() {
    let mut reporter = Reporter::new(7);
    for n in 0..4 {
        reporter.add(report(&format!("DL8TST/{n}")), moment(n).mono, 0);
        let packet = reporter.packet(moment(n)).unwrap();
        reporter.sent(&packet, moment(n).mono);
    }
    let mut located = report("G4TST");
    located.record.locator = Some("IO91".to_string());
    reporter.add(located, moment(9).mono, 0);
    let packet = reporter.packet(moment(9)).unwrap();
    assert_eq!(packet.bytes[16..22], [0, 2, 0, 0x34, 0x99, 0x94]);
}

#[test]
fn v160_3a_a_call_is_reported_once_an_hour_per_band() {
    let mut reporter = Reporter::new(7);
    assert!(reporter.add(report("DL8TST"), moment(0).mono, 0));
    assert!(
        !reporter.add(report("DL8TST"), moment(1).mono, 0),
        "already queued"
    );
    let packet = reporter.packet(moment(60)).unwrap();
    reporter.sent(&packet, moment(60).mono);
    assert!(!reporter.add(report("DL8TST"), moment(3659).mono, 0));
    let mut other_band = report("DL8TST");
    other_band.band = "40m".to_string();
    assert!(reporter.add(other_band, moment(61).mono, 0));
    assert!(reporter.add(report("DL8TST"), moment(3660).mono, 0));
}

#[test]
fn v160_3a_changed_stale_and_foreign_reports_leave_the_queue() {
    let mut reporter = Reporter::new(7);
    let with_id = |call: &str, id| Report {
        qso_id: Some(id),
        ..report(call)
    };
    reporter.add(with_id("DL8TST", 1), moment(0).mono, 20);
    reporter.add(with_id("G4TST", 2), moment(0).mono, 0);
    assert_eq!(
        reporter.wait_secs(moment(0).mono),
        Some(80),
        "time to correct the QSO"
    );
    reporter.withdraw(1);
    assert_eq!(reporter.queue().len(), 1);

    // Inna stacja zgłaszająca: jeden pakiet nie miesza dwóch znaków.
    let other = Report {
        station: reporting_station("SP9ZZZ", "KO00", false).unwrap(),
        ..report("F4TST")
    };
    reporter.add(other, moment(1).mono, 0);
    let calls: Vec<&str> = (reporter.queue().iter())
        .map(|r| r.record.callsign.as_str())
        .collect();
    assert_eq!(calls, ["F4TST"]);

    assert_eq!(reporter.packet(moment(20 * 60)), None, "too old to report");
    assert_eq!(reporter.queue().len(), 0);
    assert_eq!(reporter.wait_secs(moment(20 * 60).mono), None);
}

#[test]
fn v160_3a_a_test_packet_is_marked_and_holds_no_qso() {
    let mut reporter = Reporter::new(7);
    reporter.add(report("DL8TST"), moment(0).mono, 0);
    let bytes = reporter.test_packet(&station(), moment(0)).unwrap();
    let holds = |text: &[u8]| bytes.windows(text.len()).any(|part| part == text);
    assert!(!holds(b"DL8TST"));
    assert!(holds(b"\x06SP6INA\x04JO81"));
    assert!(holds(b"\x02CW\x82"), "log source with the test bit");
    assert_eq!(reporter.queue().len(), 1);
}

/// Nazwy, które naprawdę podają sterowniki CAT, Hamlib i TCI. Wstęga jest tą samą emisją,
/// a wariant danych nie jest fonią i nie wychodzi.
#[test]
fn v160_3b_mode_names_of_a_radio_are_recognised() {
    let sent = |mode: &str, rules: &PskSendSettings| {
        let mut record = qso("DL8TST");
        record.mode = mode.to_string();
        report_of(&record, None, Some(station()), rules, SAMPLE_TIME).map(|r| r.record.mode)
    };
    let default = PskSendSettings::default();
    for mode in ["CW-U", "CW-L", "CW-R", "CWR", "CWU", "CWL", "CWN", "cw-u"] {
        assert_eq!(sent(mode, &default).as_deref(), Ok("CW"), "{mode}");
    }
    for mode in ["AM-N", "AMN"] {
        assert_eq!(sent(mode, &default).as_deref(), Ok("AM"), "{mode}");
    }
    for (mode, reported) in [
        ("FM-N", "FM"),
        ("FMN", "FM"),
        ("NFM", "FM"),
        ("RTTY-L", "RTTY"),
        ("RTTY-R", "RTTY"),
        ("RTTYR", "RTTY"),
        ("PSK-R", "PSK"),
    ] {
        assert_eq!(sent(mode, &default), Err(NotReported::Mode), "{mode}");
        assert_eq!(sent(mode, &all_modes()).as_deref(), Ok(reported), "{mode}");
    }
    for mode in [
        "USB-D",
        "LSB-D",
        "AM-D",
        "FM-D",
        "DATA",
        "DATA-U",
        "DATA-L",
        "DATA-R",
        "DATA-FM",
        "DATA-FM-N",
        "PKTUSB",
        "PKTLSB",
        "PKTFM",
        "DIGU",
        "DIGL",
        "DV",
        "DD",
        "C4FM",
        "WFM",
        "SAM",
        "AFSK",
        "UNKNOWN",
    ] {
        assert_eq!(sent(mode, &all_modes()), Err(NotReported::Mode), "{mode}");
    }
}
