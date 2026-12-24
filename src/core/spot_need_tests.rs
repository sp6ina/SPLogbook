// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy oceny spotu (`v1.6.0` `1C.1`): tabela przypadków i test różnicowy wobec
//! `AwardsEngine` (tylko `:memory:`).

use super::*;
use crate::core::awards::AwardsEngine;
use crate::core::database::LogDatabase;
use crate::core::qso::QsoRecord;

const J: &str = "DEFAULT";
const NONE: (&str, &str, &str) = ("N", "N", "N");
const PAPER: (&str, &str, &str) = ("Y", "N", "N");
const LOTW: (&str, &str, &str) = ("N", "Y", "N");
const EQSL: (&str, &str, &str) = ("N", "N", "Y");

fn qso(
    n: usize,
    call: &str,
    band: &str,
    mode: &str,
    dxcc: u32,
    confirm: (&str, &str, &str),
) -> QsoRecord {
    let mut q = QsoRecord::new(call, band, mode);
    q.qso_date = format!(
        "{}{:02}{:02}",
        2020 + n / 336,
        1 + (n / 28) % 12,
        1 + n % 28
    );
    q.time_on = "120000".to_string();
    q.journal_id = Some(J.to_string());
    q.dxcc = Some(dxcc);
    q.qsl_rcvd = confirm.0.to_string();
    q.lotw_qsl_rcvd = confirm.1.to_string();
    q.eqsl_qsl_rcvd = confirm.2.to_string();
    q
}

fn snapshot_of(db: &LogDatabase) -> NeedSnapshot {
    db.need_snapshot(J, &|| false).unwrap().unwrap().1
}

fn log(rows: &[QsoRecord]) -> LogDatabase {
    let db = LogDatabase::open_in_memory().unwrap();
    db.batch_insert_qsos(rows).unwrap();
    db
}

fn spot<'a>(call: &'a str, dxcc: u32, band: &'a str, mode: Option<&'a str>) -> SpotFacts<'a> {
    SpotFacts {
        call,
        dxcc: Some(dxcc),
        band,
        mode,
    }
}

#[test]
fn v160_every_status_has_its_place_and_its_reason() {
    use SlotStatus::{Confirmed as C, Needed as N, Worked as W};
    let snapshot = snapshot_of(&log(&[
        // 230: 20 m CW i 40 m fonia potwierdzone; 40 m CW i 20 m fonia niezrobione.
        qso(0, "DL1AA", "20m", "CW", 230, LOTW),
        qso(1, "DL1AB", "40m", "SSB", 230, PAPER),
        // 291: potwierdzone 20 m CW, 15 m CW bez potwierdzenia.
        qso(2, "K1AA", "20m", "CW", 291, PAPER),
        qso(3, "K1AB", "15m", "CW", 291, NONE),
        // 223: potwierdzone tylko eQSL.
        qso(4, "G1AA", "20m", "FT8", 223, EQSL),
        // 281: pasma i kraj potwierdzone na CW, fonia zrobiona bez potwierdzenia.
        qso(5, "EA1AA", "20m", "CW", 281, LOTW),
        qso(6, "EA1AB", "20m", "SSB", 281, NONE),
    ]));
    let cases = [
        // (opis, spot, status, kraj, pasmo, emisja, slot, stacja)
        (
            "ATNO",
            spot("JA1AA", 339, "20m", Some("CW")),
            SpotNeed::Atno,
            N,
            N,
            Some(N),
            Some(N),
            false,
        ),
        (
            "ATNO, unknown mode",
            spot("JA1AA", 339, "20m", None),
            SpotNeed::Atno,
            N,
            N,
            None,
            None,
            false,
        ),
        (
            "new band",
            spot("DL9ZZ", 230, "15m", Some("CW")),
            SpotNeed::NewBand,
            C,
            N,
            Some(C),
            Some(N),
            false,
        ),
        (
            "new band before new mode",
            spot("DL9ZZ", 230, "15m", Some("FT8")),
            SpotNeed::NewBand,
            C,
            N,
            Some(N),
            Some(N),
            false,
        ),
        (
            "new mode",
            spot("DL9ZZ", 230, "20m", Some("RTTY")),
            SpotNeed::NewMode,
            C,
            C,
            Some(N),
            Some(N),
            false,
        ),
        (
            "new slot",
            spot("DL9ZZ", 230, "40m", Some("CW")),
            SpotNeed::NewSlot,
            C,
            C,
            Some(C),
            Some(N),
            false,
        ),
        (
            "nothing new",
            spot("DL9ZZ", 230, "20m", Some("CW")),
            SpotNeed::Standard,
            C,
            C,
            Some(C),
            Some(C),
            false,
        ),
        (
            "nothing new, unknown mode",
            spot("DL9ZZ", 230, "20m", None),
            SpotNeed::Standard,
            C,
            C,
            None,
            None,
            false,
        ),
        (
            "the same station",
            spot("dl1aa", 230, "20m", Some("cw")),
            SpotNeed::Worked,
            C,
            C,
            Some(C),
            Some(C),
            true,
        ),
        (
            "the same station, unknown mode",
            spot("DL1AA", 230, "20m", None),
            SpotNeed::Standard,
            C,
            C,
            None,
            None,
            false,
        ),
        (
            "confirmed entity, unconfirmed band",
            spot("K9ZZ", 291, "15m", Some("CW")),
            SpotNeed::Unconfirmed,
            C,
            W,
            Some(C),
            Some(W),
            false,
        ),
        (
            "unconfirmed band, unknown mode",
            spot("K9ZZ", 291, "15m", None),
            SpotNeed::Unconfirmed,
            C,
            W,
            None,
            None,
            false,
        ),
        (
            "worked goes before unconfirmed",
            spot("K1AB", 291, "15m", Some("CW")),
            SpotNeed::Worked,
            C,
            W,
            Some(C),
            Some(W),
            true,
        ),
        (
            "eQSL alone does not confirm",
            spot("G9ZZ", 223, "20m", Some("FT8")),
            SpotNeed::Unconfirmed,
            W,
            W,
            Some(W),
            Some(W),
            false,
        ),
        (
            "unconfirmed mode class",
            spot("EA9ZZ", 281, "20m", Some("SSB")),
            SpotNeed::Unconfirmed,
            C,
            C,
            Some(W),
            Some(W),
            false,
        ),
    ];
    for (name, facts, need, entity, band, mode, slot, station_worked) in cases {
        let result = assess(Some(&snapshot), &facts, &NeedRules::default());
        assert_eq!(result.need, need, "{name}");
        assert_eq!(
            result.reason,
            Some(NeedReason {
                entity,
                band: Some(band),
                mode,
                slot,
                band_ignored: false,
                station_worked
            }),
            "{name}"
        );
    }
}

/// Slot bez potwierdzenia, gdy kraj, pasmo i emisja są potwierdzone osobno, nie jest
/// „niepotwierdzony”; powód nadal go pokazuje.
#[test]
fn v160_an_unconfirmed_slot_alone_is_standard() {
    let snapshot = snapshot_of(&log(&[
        qso(0, "DL1AA", "20m", "CW", 230, LOTW),
        qso(1, "DL1AB", "40m", "SSB", 230, LOTW),
        qso(2, "DL1AC", "40m", "CW", 230, NONE),
    ]));
    let result = assess(
        Some(&snapshot),
        &spot("DL9ZZ", 230, "40m", Some("CW")),
        &NeedRules::default(),
    );
    assert_eq!(result.need, SpotNeed::Standard);
    assert_eq!(result.reason.unwrap().slot, Some(SlotStatus::Worked));
}

#[test]
fn v160_the_confirmation_policy_is_a_parameter() {
    let snapshot = snapshot_of(&log(&[qso(0, "G1AA", "20m", "FT8", 223, EQSL)]));
    let facts = spot("G9ZZ", 223, "20m", Some("FT8"));
    let need = |confirmation| {
        let rules = NeedRules {
            confirmation,
            ..NeedRules::default()
        };
        assess(Some(&snapshot), &facts, &rules).need
    };
    assert_eq!(need(SpotConfirmation::CardOrLotw), SpotNeed::Unconfirmed);
    assert_eq!(need(SpotConfirmation::Card), SpotNeed::Unconfirmed);
    assert_eq!(need(SpotConfirmation::Lotw), SpotNeed::Unconfirmed);
    assert_eq!(need(SpotConfirmation::Any), SpotNeed::Standard);
}

/// Każda polityka potwierdzeń: które QSO (karta, LoTW, eQSL, bez) potwierdza kraj.
#[test]
fn v160_every_confirmation_rule_counts_its_own_confirmations() {
    let rows = [
        ("card", PAPER),
        ("LoTW", LOTW),
        ("eQSL", EQSL),
        ("none", NONE),
    ];
    for (confirmation, confirmed) in [
        (SpotConfirmation::CardOrLotw, [true, true, false, false]),
        (SpotConfirmation::Lotw, [false, true, false, false]),
        (SpotConfirmation::Card, [true, false, false, false]),
        (SpotConfirmation::Any, [true, true, true, false]),
    ] {
        let rules = NeedRules {
            confirmation,
            ..NeedRules::default()
        };
        for ((name, confirm), confirmed) in rows.into_iter().zip(confirmed) {
            let snapshot = snapshot_of(&log(&[qso(0, "G1AA", "20m", "CW", 223, confirm)]));
            let facts = spot("G9ZZ", 223, "20m", Some("CW"));
            let result = assess(Some(&snapshot), &facts, &rules);
            let (need, entity) = if confirmed {
                (SpotNeed::Standard, SlotStatus::Confirmed)
            } else {
                (SpotNeed::Unconfirmed, SlotStatus::Worked)
            };
            assert_eq!(result.need, need, "{confirmation:?}: {name}");
            assert_eq!(result.reason.unwrap().entity, entity, "{confirmation:?}");
        }
    }
}

/// Wyłączony status ustępuje następnemu pasującemu, a powód się nie zmienia. ATNO zostaje
/// zawsze.
#[test]
fn v160_a_switched_off_status_gives_way_to_the_next_one() {
    let snapshot = snapshot_of(&log(&[
        qso(0, "DL1AA", "20m", "CW", 230, NONE),
        qso(1, "DL1AB", "40m", "SSB", 230, LOTW),
        qso(2, "K1AA", "20m", "CW", 291, LOTW),
    ]));
    let all = NeedRules::default();
    let off = |change: &[fn(&mut NeedRules)]| {
        let mut rules = all.clone();
        for change in change {
            change(&mut rules);
        }
        rules
    };
    let band: fn(&mut NeedRules) = |r| r.show_new_band = false;
    let mode: fn(&mut NeedRules) = |r| r.show_new_mode = false;
    let slot: fn(&mut NeedRules) = |r| r.show_new_slot = false;
    let worked: fn(&mut NeedRules) = |r| r.show_worked = false;
    let unconfirmed: fn(&mut NeedRules) = |r| r.show_unconfirmed = false;
    let every: &[fn(&mut NeedRules)] = &[band, mode, slot, worked, unconfirmed];

    let atno = spot("JA1AA", 339, "20m", Some("CW"));
    // Nowe pasmo i nowa klasa emisji naraz.
    let new_band_and_mode = spot("DL9ZZ", 230, "15m", Some("FT8"));
    let new_band = spot("DL9ZZ", 230, "15m", Some("SSB"));
    let new_mode = spot("DL9ZZ", 230, "20m", Some("FT8"));
    let new_slot = spot("DL9ZZ", 230, "20m", Some("SSB"));
    let worked_unconfirmed = spot("DL1AA", 230, "20m", Some("CW"));
    let worked_confirmed = spot("K1AA", 291, "20m", Some("CW"));
    let not_confirmed = spot("DL9ZZ", 230, "20m", Some("CW"));
    let cases: [(&str, SpotFacts<'_>, &[fn(&mut NeedRules)], SpotNeed); 16] = [
        ("ATNO", atno, &[], SpotNeed::Atno),
        ("ATNO stays", atno, every, SpotNeed::Atno),
        ("band first", new_band_and_mode, &[], SpotNeed::NewBand),
        (
            "band -> mode",
            new_band_and_mode,
            &[band],
            SpotNeed::NewMode,
        ),
        ("band -> slot", new_band, &[band], SpotNeed::NewSlot),
        ("mode -> slot", new_mode, &[mode], SpotNeed::NewSlot),
        ("slot", new_slot, &[], SpotNeed::NewSlot),
        (
            "slot -> unconfirmed",
            new_slot,
            &[slot],
            SpotNeed::Unconfirmed,
        ),
        (
            "slot -> nothing",
            new_slot,
            &[slot, unconfirmed],
            SpotNeed::Standard,
        ),
        ("worked", worked_unconfirmed, &[], SpotNeed::Worked),
        (
            "worked -> unconfirmed",
            worked_unconfirmed,
            &[worked],
            SpotNeed::Unconfirmed,
        ),
        (
            "worked -> nothing",
            worked_confirmed,
            &[worked],
            SpotNeed::Standard,
        ),
        ("unconfirmed", not_confirmed, &[], SpotNeed::Unconfirmed),
        (
            "unconfirmed off",
            not_confirmed,
            &[unconfirmed],
            SpotNeed::Standard,
        ),
        ("all off", new_band_and_mode, every, SpotNeed::Standard),
        (
            "all but worked",
            worked_unconfirmed,
            &[band, mode, slot, unconfirmed],
            SpotNeed::Worked,
        ),
    ];
    for (name, facts, changes, need) in cases {
        let result = assess(Some(&snapshot), &facts, &off(changes));
        assert_eq!(result.need, need, "{name}");
        let with_all = assess(Some(&snapshot), &facts, &all);
        assert_eq!(result.reason, with_all.reason, "{name}: the reason stays");
    }
}

/// 60 m domyślnie nie jest nowym pasmem ani slotem: liczą się kraj i emisja, a „ta sama
/// stacja” nadal z prawdziwego pasma. Po włączeniu pasmo jest oceniane jak każde inne.
#[test]
fn v160_an_uncounted_band_is_assessed_by_country_and_mode() {
    let snapshot = snapshot_of(&log(&[
        qso(0, "DL1AA", "20m", "CW", 230, LOTW),
        qso(1, "DL1AB", "60m", "CW", 230, NONE),
        qso(2, "K1AA", "20m", "CW", 291, LOTW),
    ]));
    let default = NeedRules::default();
    let mut with_60m = default.clone();
    with_60m.set_band("60m", true);
    let cases = [
        (
            "ATNO",
            spot("JA1AA", 339, "60m", Some("CW")),
            SpotNeed::Atno,
            SpotNeed::Atno,
        ),
        (
            "band",
            spot("K9ZZ", 291, "60m", Some("CW")),
            SpotNeed::Standard,
            SpotNeed::NewBand,
        ),
        (
            "mode",
            spot("K9ZZ", 291, "60m", Some("SSB")),
            SpotNeed::NewMode,
            SpotNeed::NewBand,
        ),
        (
            "same station",
            spot("DL1AB", 230, "60m", Some("CW")),
            SpotNeed::Worked,
            SpotNeed::Worked,
        ),
        (
            "other station",
            spot("DL9ZZ", 230, "60m", Some("CW")),
            SpotNeed::Standard,
            SpotNeed::Unconfirmed,
        ),
    ];
    for (name, facts, off, on) in cases {
        let result = assess(Some(&snapshot), &facts, &default);
        assert_eq!(result.need, off, "{name}: 60 m off");
        let reason = result.reason.unwrap();
        assert_eq!((reason.band, reason.slot), (None, None), "{name}");
        assert!(reason.band_ignored, "{name}");
        let result = assess(Some(&snapshot), &facts, &with_60m);
        assert_eq!(result.need, on, "{name}: 60 m on");
        let reason = result.reason.unwrap();
        assert!(reason.band.is_some() && !reason.band_ignored, "{name}");
    }
    // Nieznane pasmo to nie „nieliczone”.
    let unknown = spot("DL9ZZ", 230, "OTHER", Some("CW"));
    let result = assess(Some(&snapshot), &unknown, &default);
    assert!(!result.reason.unwrap().band_ignored);
}

/// Domyślna lista to istniejące pasma amatorskie bez 60 m; przełączanie zachowuje kolejność.
#[test]
fn v160_counted_bands_are_real_bands_without_60m() {
    let mut rules = NeedRules::default();
    let names: Vec<&str> = crate::core::bandplan::AMATEUR_BANDS
        .iter()
        .map(|band| band.name)
        .collect();
    for band in DEFAULT_COUNTED_BANDS {
        assert!(names.contains(&band), "{band}");
        assert!(rules.counts_band(band));
    }
    for band in ["60m", "2190m", "630m", "4m", "OTHER", ""] {
        assert!(!rules.counts_band(band), "{band}");
    }
    assert!(rules.counts_band("20M"));
    rules.set_band("60m", true);
    assert_eq!(rules.counted_bands[..3], ["160m", "80m", "60m"]);
    rules.set_band("60m", false);
    assert_eq!(rules, NeedRules::default());
}

/// Klasy emisji: FT4 po FT8 i USB po SSB to nic nowego.
#[test]
fn v160_modes_count_by_class_and_not_by_name() {
    let snapshot = snapshot_of(&log(&[
        qso(0, "DL1AA", "20m", "FT8", 230, LOTW),
        qso(1, "K1AA", "20m", "SSB", 291, LOTW),
    ]));
    for (dxcc, mode, need) in [
        (230, "FT4", SpotNeed::Standard),
        (230, "RTTY", SpotNeed::Standard),
        (230, "SSB", SpotNeed::NewMode),
        (230, "CW", SpotNeed::NewMode),
        (291, "USB", SpotNeed::Standard),
        (291, "FM", SpotNeed::Standard),
        (291, "FT8", SpotNeed::NewMode),
    ] {
        let facts = spot("XX1XX", dxcc, "20m", Some(mode));
        let result = assess(Some(&snapshot), &facts, &NeedRules::default());
        assert_eq!(result.need, need, "{dxcc} {mode}");
    }
}

/// Spot spoza pasm amatorskich (`OTHER`) albo bez pasma: oceniane są kraj i klasa emisji, a stan
/// pasma i slotu jest nieznany — nigdy fałszywe `New Band`. ATNO zostaje możliwe.
#[test]
fn v160_an_unknown_band_is_never_a_new_band() {
    let snapshot = snapshot_of(&log(&[
        // 230: CW potwierdzone, fonia bez potwierdzenia; 291: bez potwierdzenia.
        qso(0, "DL1AA", "20m", "CW", 230, LOTW),
        qso(1, "DL1AB", "20m", "SSB", 230, NONE),
        qso(2, "K1AA", "20m", "CW", 291, NONE),
        // QSO zapisane poza pasmami nie jest pasmem ani „tą samą stacją”.
        qso(3, "DL1AC", "OTHER", "CW", 230, LOTW),
    ]));
    let cases = [
        (339, Some("CW"), SpotNeed::Atno),
        (339, None, SpotNeed::Atno),
        (291, Some("CW"), SpotNeed::Unconfirmed),
        (291, None, SpotNeed::Unconfirmed),
        (291, Some("SSB"), SpotNeed::NewMode),
        (230, Some("CW"), SpotNeed::Standard),
        (230, None, SpotNeed::Standard),
        (230, Some("SSB"), SpotNeed::Unconfirmed),
        (230, Some("FT8"), SpotNeed::NewMode),
    ];
    for band in ["OTHER", "other", " OTHER ", "", "  "] {
        for (dxcc, mode, need) in cases {
            let facts = spot("DL1AC", dxcc, band, mode);
            let result = assess(Some(&snapshot), &facts, &NeedRules::default());
            assert_eq!(result.need, need, "{band:?} {dxcc} {mode:?}");
            let reason = result.reason.unwrap();
            assert_eq!((reason.band, reason.slot), (None, None), "{band:?}");
            assert_eq!(reason.mode.is_some(), mode.is_some());
            assert!(!reason.station_worked);
        }
    }
    // Prawdziwe pasmo bez zmian.
    let facts = spot("DL9ZZ", 230, "40m", Some("CW"));
    let result = assess(Some(&snapshot), &facts, &NeedRules::default());
    assert_eq!(result.need, SpotNeed::NewBand);
}

/// Brak danych to nie „nowe”: bez migawki, bez kraju i dla `DXCC = 0` nie ma ATNO.
#[test]
fn v160_missing_data_is_never_new() {
    let full = snapshot_of(&log(&[qso(0, "SP6MM/MM", "20m", "CW", 0, LOTW)]));
    let facts = spot("DL1AA", 230, "20m", Some("CW"));
    let unknown = SpotAssessment {
        need: SpotNeed::Standard,
        reason: None,
    };
    assert_eq!(assess(None, &facts, &NeedRules::default()), unknown);
    for dxcc in [None, Some(0)] {
        let facts = SpotFacts { dxcc, ..facts };
        assert_eq!(assess(Some(&full), &facts, &NeedRules::default()), unknown);
    }
    // Wczytany dziennik bez tego kraju to prawdziwe ATNO.
    assert_eq!(
        assess(Some(&full), &facts, &NeedRules::default()).need,
        SpotNeed::Atno
    );
}

/// Pasmo i emisja z importu ADIF (`20M`, `ssb`) to to samo pasmo i ta sama emisja.
#[test]
fn v160_band_and_mode_ignore_letter_case() {
    let snapshot = snapshot_of(&log(&[qso(0, "dl1aa", "20M", "ssb", 230, LOTW)]));
    let need = |call| {
        let facts = spot(call, 230, "20m", Some("SSB"));
        assess(Some(&snapshot), &facts, &NeedRules::default()).need
    };
    assert_eq!(need("DL1AA"), SpotNeed::Worked);
    assert_eq!(need("DL9ZZ"), SpotNeed::Standard);
}

/// Liczniki migawki to suma liczników slotów po latach, bez encji `0`.
#[test]
fn v160_needed_slots_sum_the_years_of_every_slot() {
    use crate::core::database::award_slots::AWARD_DXCC;
    let mut rows = synthetic_log(400);
    rows.push(qso(401, "SP6MM/MM", "20m", "CW", 0, LOTW));
    let db = log(&rows);
    let mut expected: std::collections::BTreeMap<(u32, String, String), Counters> =
        std::collections::BTreeMap::new();
    for slot in db.award_slots(J, AWARD_DXCC).unwrap() {
        let counters = Counters {
            worked: slot.worked,
            paper: slot.paper,
            lotw: slot.lotw,
            eqsl: slot.eqsl,
        };
        let key = (slot.entity.parse().unwrap(), slot.band, slot.mode);
        merge(expected.entry(key).or_default(), &counters);
    }
    let slots = db.needed_slots(J).unwrap();
    assert_eq!(slots.len(), expected.len());
    for slot in slots {
        assert_ne!(slot.dxcc, 0);
        let key = (slot.dxcc, slot.band, slot.mode);
        assert_eq!(expected.get(&key), Some(&slot.counters), "{key:?}");
    }
    assert_eq!(db.needed_slots("OTHER").unwrap(), []);
}

const BANDS: [&str; 5] = ["80m", "40m", "20m", "15m", "10m"];
const MODES: [&str; 7] = ["CW", "SSB", "USB", "FM", "FT8", "FT4", "RTTY"];

fn synthetic_log(count: usize) -> Vec<QsoRecord> {
    let mut state = 0x1C1_u64;
    let mut below = |n: usize| {
        // xorshift64
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    (0..count)
        .map(|n| {
            // Kraje o numerach rosnąco rzadszych, żeby zostały luki w pasmach i emisjach.
            let dxcc = 1 + (below(40) * below(40) / 40) as u32;
            let confirm = [NONE, NONE, PAPER, LOTW, EQSL][below(5)];
            qso(
                n,
                &format!("T{dxcc}X{}", below(30)),
                BANDS[below(BANDS.len())],
                MODES[below(MODES.len())],
                dxcc,
                confirm,
            )
        })
        .collect()
}

/// Test różnicowy: ATNO i `New Band` identyczne z `AwardsEngine`; `New Mode` różni się dokładnie
/// tam, gdzie silnik nie zna nazwy emisji, a jej klasa jest już zrobiona. „Ta sama stacja” różni
/// się tylko dla `USB` i `SSB`, które silnik ma za różne emisje (`A-MED-02`).
#[test]
fn v160_assessment_agrees_with_the_awards_engine_except_for_mode_classes() {
    let db = log(&synthetic_log(400));
    let rows = db.get_all_qsos_for_journal(J).unwrap();
    let mut engine = AwardsEngine::new();
    engine.rebuild_for_journal(J, &rows);
    let snapshot = snapshot_of(&db);
    let (mut atno, mut new_band, mut new_mode, mut by_class) = (0, 0, 0, 0);
    let mut by_sideband = 0;
    let phone = |mode: &str| ["SSB", "USB"].contains(&mode);
    for dxcc in 1..=45u32 {
        for band in BANDS {
            for mode in MODES {
                for call in [format!("T{dxcc}X1"), format!("T{dxcc}X2"), "N0NE".into()] {
                    let context = format!("{call} {dxcc} {band} {mode}");
                    let old = engine.check_status(&call, band, mode, Some(dxcc), None);
                    let result = assess(
                        Some(&snapshot),
                        &spot(&call, dxcc, band, Some(mode)),
                        &NeedRules::default(),
                    );
                    let reason = result.reason.unwrap();
                    let is_new = |status| status == SlotStatus::Needed;
                    assert_eq!(is_new(reason.entity), old.is_new_dxcc, "{context}");
                    assert_eq!(is_new(reason.band.unwrap()), old.is_new_band, "{context}");
                    let worked = rows.iter().any(|q| {
                        let same_mode = q.mode == mode || (phone(&q.mode) && phone(mode));
                        q.callsign == call && q.band == band && same_mode
                    });
                    assert_eq!(reason.station_worked, worked, "{context}");
                    if worked != old.is_worked_b4 {
                        assert!(worked && phone(mode), "{context}");
                        by_sideband += 1;
                    }
                    assert_eq!(result.need == SpotNeed::Atno, old.is_new_dxcc, "{context}");
                    assert_eq!(
                        result.need == SpotNeed::NewBand,
                        !old.is_new_dxcc && old.is_new_band,
                        "{context}"
                    );
                    let class_worked = rows
                        .iter()
                        .any(|q| q.dxcc == Some(dxcc) && mode_class(&q.mode) == mode_class(mode));
                    assert_eq!(is_new(reason.mode.unwrap()), !class_worked, "{context}");
                    assert_eq!(
                        is_new(reason.mode.unwrap()),
                        old.is_new_mode && !class_worked,
                        "{context}: a new class is always a new name"
                    );
                    atno += usize::from(result.need == SpotNeed::Atno);
                    new_band += usize::from(result.need == SpotNeed::NewBand);
                    new_mode += usize::from(result.need == SpotNeed::NewMode);
                    by_class += usize::from(old.is_new_mode && class_worked);
                }
            }
        }
    }
    // Każda gałąź naprawdę wystąpiła.
    assert!(atno > 0 && new_band > 0 && new_mode > 0 && by_class > 0 && by_sideband > 0);

    // Różnice wyliczone jawnie dla kraju zrobionego tylko FT8 i SSB.
    let db = log(&[
        qso(0, "DL1AA", "20m", "FT8", 230, LOTW),
        qso(1, "DL1AB", "20m", "SSB", 230, LOTW),
    ]);
    let mut engine = AwardsEngine::new();
    engine.rebuild_for_journal(J, &db.get_all_qsos_for_journal(J).unwrap());
    let snapshot = snapshot_of(&db);
    let differences: Vec<&str> = MODES
        .into_iter()
        .filter(|mode| {
            let old = engine.check_status("DL9ZZ", "20m", mode, Some(230), None);
            let facts = spot("DL9ZZ", 230, "20m", Some(mode));
            let new = assess(Some(&snapshot), &facts, &NeedRules::default()).need;
            old.is_new_mode != (new == SpotNeed::NewMode)
        })
        .collect();
    assert_eq!(differences, ["USB", "FM", "FT4", "RTTY"]);
}
