// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy integracyjne dla `F-21` (eksport Cabrillo bez limitu 10 000 QSO):
//! - pełny, bezstratny eksport Cabrillo dla dziennika > 10 000 QSO (brak ucięcia najstarszych QSO),
//! - wyliczanie `CLAIMED-SCORE` z tego samego pełnego, kanonicznie posortowanego zbioru,
//! - ścisła separacja między dziennikami (`journal_id`) przy eksporcie i punktacji.

use splogbook::core::cabrillo::{
    CabrilloInput, CabrilloOperatorCategory, CabrilloTransmitterCategory, build,
    canonical_qso_sort_key, format_and_validate_cabrillo_date, format_and_validate_cabrillo_time,
};
use splogbook::core::contest_rules::ContestError;
use splogbook::core::contest_stats::{Scoreboard, compute_scoreboard};
use splogbook::core::database::{Journal, LogDatabase};
use splogbook::core::qso::QsoRecord;

fn make_journal(id: &str, name: &str, is_default: bool) -> Journal {
    Journal {
        id: id.to_string(),
        name: name.to_string(),
        station_callsign: "SP6INA".to_string(),
        operator: "Mariusz".to_string(),
        my_gridsquare: "JO81".to_string(),
        my_pga: String::new(),
        description: "synthetic F-21 contest fixture".to_string(),
        is_default,
    }
}

fn synthetic_contest_qso(
    journal_id: &str,
    index: usize,
    callsign: &str,
    band: &str,
    dxcc: u32,
    cqz: u32,
    continent: &str,
) -> QsoRecord {
    // Rozkładamy 10 500+ łączności na 2 dni zawodów (20260404 i 20260405),
    // z deterministycznym czasem HHMMSS rosnącym co 8 sekund.
    let total_secs = (index as u64) * 8;
    let day_offset = total_secs / 86_400;
    let sec_in_day = total_secs % 86_400;
    let hh = sec_in_day / 3_600;
    let mm = (sec_in_day % 3_600) / 60;
    let ss = sec_in_day % 60;

    let mut q = QsoRecord::new(callsign, band, "CW");
    q.journal_id = Some(journal_id.to_string());
    q.qso_date = format!("202604{:02}", 4 + day_offset);
    q.time_on = format!("{hh:02}{mm:02}{ss:02}");
    q.freq = Some(14.025);
    q.rst_sent = "599".to_string();
    q.rst_rcvd = "599".to_string();
    q.stx = Some((index + 1) as u32);
    q.srx = Some(1);
    q.dxcc = Some(dxcc);
    q.cqz = Some(cqz);
    q.continent = Some(continent.to_string());
    q
}

#[test]
fn p1_f21_cabrillo_export_over_10000_qsos_has_no_truncation_and_scores_full_set() {
    let db = LogDatabase::open_in_memory().expect("in-memory db");
    let journal_a = "CONTEST_A";
    db.create_journal(&make_journal(journal_a, "Contest A", true))
        .expect("create CONTEST_A");

    // Budujemy log 10 500 QSO w CONTEST_A:
    // - Pierwsze 500 QSO (indeksy 0..500, najstarsze chronologicznie — te, które dawniej
    //   odpadały przez `ORDER BY ... DESC LIMIT 10000`):
    //   stacje DX spoza Europy (NA, по 3 pkt w SP DX Contest) oraz 5 unikalnych mnożników
    //   DXCC na paśmie 15m (DXCC 291..=295), które NIE występują nigdzie w pozostałych 10 000 QSO.
    // - Kolejne 10 000 QSO (indeksy 500..10500):
    //   stacje europejskie (DL, DXCC 230, EU, po 1 pkt w SP DX Contest) na paśmie 20m (1 mnożnik: 20m:D230).
    let mut records = Vec::with_capacity(10_500);
    for i in 0..500usize {
        let call = format!("K{}DX{}", (i % 9) + 1, i);
        let dxcc = 291 + (i % 5) as u32; // 5 unikalnych podmiotów DXCC na 15m: 291, 292, 293, 294, 295
        records.push(synthetic_contest_qso(
            journal_a, i, &call, "15m", dxcc, 5, "NA",
        ));
    }
    for i in 500..10_500usize {
        let call = format!("DL{}EU{}", (i % 9) + 1, i);
        records.push(synthetic_contest_qso(
            journal_a, i, &call, "20m", 230, 14, "EU",
        ));
    }

    let inserted = db.batch_insert_qsos(&records).expect("batch insert 10500");
    assert_eq!(inserted, 10_500);
    assert_eq!(db.count_qsos_for_journal(journal_a).expect("count"), 10_500);

    // Pobieramy pełny zbiór ścieżką produkcyjną eksportu Cabrillo (`get_all_qsos_for_journal`)
    let qsos = db
        .get_all_qsos_for_journal(journal_a)
        .expect("get_all_qsos_for_journal");
    assert_eq!(
        qsos.len(),
        10_500,
        "Full journal query must return all 10 500 QSOs without silent 10 000 cap"
    );

    // Weryfikujemy kanoniczny porządek rosnący
    assert!(
        qsos.windows(2)
            .all(|w| canonical_qso_sort_key(&w[0]) <= canonical_qso_sort_key(&w[1])),
        "Returned QSOs must be in canonical chronological ascending order"
    );
    assert_eq!(qsos.first().unwrap().callsign, "K1DX0");
    assert_eq!(qsos.last().unwrap().callsign, "DL6EU10499");

    // Punktacja SP DX Contest dla stacji polskiej (my_dxcc = 269, my_cqzone = 15):
    // - Pierwsze 500 QSO (NA, 15m): 500 * 3 pkt = 1 500 pkt, 5 mnożników (15m:D291..295)
    // - Kolejne 10 000 QSO (EU, 20m): 10 000 * 1 pkt = 10 000 pkt, 1 mnożnik (20m:D230)
    // Razem pełny log: 11 500 pkt * 6 mnożników = 69 000.
    // (Gdyby zbiór był ucięty do 10 000 najnowszych QSO, wynik wynosiłby tylko 10 000 * 1 = 10 000!).
    let scoreboard = compute_scoreboard("SP DX Contest", &[], &qsos, 269, 15);
    assert_eq!(scoreboard.qsos, 10_500);
    assert_eq!(scoreboard.points, 11_500);
    assert_eq!(scoreboard.mults, 6);
    assert_eq!(scoreboard.total, 69_000);

    let input = CabrilloInput {
        contest_name: "SP DX Contest",
        callsign: "SP6INA",
        operator: "Mariusz",
        city: "Wroclaw",
        country: "Poland",
        claimed_score: scoreboard.total,
        qsos: &qsos,
        transmitter_category: Some(CabrilloTransmitterCategory::One),
        operator_category: Some(CabrilloOperatorCategory::SingleOp),
    };
    let cabrillo_text = build(&input).expect("build cabrillo for 10 500 QSOs");

    assert!(
        cabrillo_text.contains("CLAIMED-SCORE: 69000\n"),
        "Cabrillo header must carry CLAIMED-SCORE from the full 10 500-QSO set"
    );

    let qso_lines: Vec<&str> = cabrillo_text
        .lines()
        .filter(|line| line.starts_with("QSO:"))
        .collect();
    assert_eq!(
        qso_lines.len(),
        10_500,
        "Cabrillo output must contain all 10 500 QSO lines"
    );
    assert!(
        qso_lines.first().unwrap().contains("K1DX0"),
        "First Cabrillo QSO line must be the oldest QSO #1 (K1DX0), got: {}",
        qso_lines.first().unwrap()
    );
    assert!(
        qso_lines.last().unwrap().contains("DL6EU10499"),
        "Last Cabrillo QSO line must be QSO #10500 (DL6EU10499), got: {}",
        qso_lines.last().unwrap()
    );
}

#[test]
fn p1_f21_cabrillo_export_and_claimed_score_strictly_isolate_journals() {
    let db = LogDatabase::open_in_memory().expect("in-memory db");
    let journal_a = "JOURNAL_CONTEST_A";
    let journal_b = "JOURNAL_CONTEST_B";
    db.create_journal(&make_journal(journal_a, "Contest A", true))
        .expect("create JOURNAL_CONTEST_A");
    db.create_journal(&make_journal(journal_b, "Contest B", false))
        .expect("create JOURNAL_CONTEST_B");

    // Wstawiamy łączności do dwóch różnych dzienników w tej samej bazie SQLite:
    // - JOURNAL_CONTEST_A: 3 łączności z Europą na 20m (DXCC 230, 231, 232 -> 3 pkt * 3 mults = 9)
    // - JOURNAL_CONTEST_B: 2 łączności z Japonią na 15m (DXCC 339, AS -> 3 pkt * 1 mult = 3)
    let qsos_a = vec![
        synthetic_contest_qso(journal_a, 0, "DL1AAA", "20m", 230, 14, "EU"),
        synthetic_contest_qso(journal_a, 1, "G3BBB", "20m", 231, 14, "EU"),
        synthetic_contest_qso(journal_a, 2, "F5CCC", "20m", 232, 14, "EU"),
    ];
    let qsos_b = vec![
        synthetic_contest_qso(journal_b, 0, "JA1XYZ", "15m", 339, 25, "AS"),
        synthetic_contest_qso(journal_b, 1, "JA2QRS", "15m", 339, 25, "AS"),
    ];

    db.batch_insert_qsos(&qsos_a).expect("insert A");
    db.batch_insert_qsos(&qsos_b).expect("insert B");

    let fetched_a = db.get_all_qsos_for_journal(journal_a).expect("fetch A");
    let fetched_b = db.get_all_qsos_for_journal(journal_b).expect("fetch B");

    assert_eq!(fetched_a.len(), 3);
    assert_eq!(fetched_b.len(), 2);
    assert!(
        fetched_a
            .iter()
            .all(|q| q.journal_id.as_deref() == Some(journal_a))
    );
    assert!(
        fetched_b
            .iter()
            .all(|q| q.journal_id.as_deref() == Some(journal_b))
    );

    let sb_a = compute_scoreboard("SP DX Contest", &[], &fetched_a, 269, 15);
    assert_eq!(sb_a.qsos, 3);
    assert_eq!(sb_a.points, 3);
    assert_eq!(sb_a.mults, 3);
    assert_eq!(sb_a.total, 9);

    let sb_b = compute_scoreboard("SP DX Contest", &[], &fetched_b, 269, 15);
    assert_eq!(sb_b.qsos, 2);
    assert_eq!(sb_b.points, 6);
    assert_eq!(sb_b.mults, 1);
    assert_eq!(sb_b.total, 6);

    let cab_a = build(&CabrilloInput {
        contest_name: "SP DX Contest",
        callsign: "SP6INA",
        operator: "Mariusz",
        city: "Wroclaw",
        country: "Poland",
        claimed_score: sb_a.total,
        qsos: &fetched_a,
        transmitter_category: Some(CabrilloTransmitterCategory::One),
        operator_category: Some(CabrilloOperatorCategory::SingleOp),
    })
    .expect("build A");

    assert!(cab_a.contains("CLAIMED-SCORE: 9\n"));
    assert!(cab_a.contains("DL1AAA") && cab_a.contains("G3BBB") && cab_a.contains("F5CCC"));
    assert!(
        !cab_a.contains("JA1XYZ") && !cab_a.contains("JA2QRS"),
        "Journal A Cabrillo export must never leak records from Journal B"
    );

    let cab_b = build(&CabrilloInput {
        contest_name: "SP DX Contest",
        callsign: "SP6INA",
        operator: "Mariusz",
        city: "Wroclaw",
        country: "Poland",
        claimed_score: sb_b.total,
        qsos: &fetched_b,
        transmitter_category: Some(CabrilloTransmitterCategory::One),
        operator_category: Some(CabrilloOperatorCategory::SingleOp),
    })
    .expect("build B");

    assert!(cab_b.contains("CLAIMED-SCORE: 6\n"));
    assert!(cab_b.contains("JA1XYZ") && cab_b.contains("JA2QRS"));
    assert!(
        !cab_b.contains("DL1AAA") && !cab_b.contains("G3BBB") && !cab_b.contains("F5CCC"),
        "Journal B Cabrillo export must never leak records from Journal A"
    );
}

#[test]
fn p1_f21_cabrillo_date_and_time_validation_is_fail_closed_and_never_uses_wall_clock() {
    assert_eq!(
        format_and_validate_cabrillo_date("20260404").unwrap(),
        "2026-04-04"
    );
    assert_eq!(
        format_and_validate_cabrillo_date(" 2026-04-04 ").unwrap(),
        "2026-04-04"
    );

    for invalid_date in [
        "",
        "   ",
        "20261301",
        "2026-02-30",
        "2026/04/04",
        "ABCDEFGH",
    ] {
        assert!(
            matches!(
                format_and_validate_cabrillo_date(invalid_date),
                Err(ContestError::InvalidQsoTimestamp { .. })
            ),
            "invalid date '{invalid_date}' must be rejected fail-closed"
        );
    }

    assert_eq!(format_and_validate_cabrillo_time("1234").unwrap(), "1234");
    assert_eq!(format_and_validate_cabrillo_time("123456").unwrap(), "1234");
    assert_eq!(format_and_validate_cabrillo_time("12:34").unwrap(), "1234");
    assert_eq!(
        format_and_validate_cabrillo_time("12:34:56").unwrap(),
        "1234"
    );
    assert_eq!(format_and_validate_cabrillo_time("000000").unwrap(), "0000");
    assert_eq!(
        format_and_validate_cabrillo_time("23:59:59").unwrap(),
        "2359"
    );

    for invalid_time in [
        "", "   ", "123", "12345", "2400", "2360", "235960", "24:00", "12:60:00", "12:34:60",
        "ABCD",
    ] {
        assert!(
            matches!(
                format_and_validate_cabrillo_time(invalid_time),
                Err(ContestError::InvalidQsoTimestamp { .. })
            ),
            "invalid time '{invalid_time}' must be rejected fail-closed"
        );
    }

    let mut bad_date_qso = synthetic_contest_qso("J", 0, "W1AW", "20m", 291, 5, "NA");
    bad_date_qso.qso_date.clear();
    let res_date = build(&CabrilloInput {
        contest_name: "CQ WW CW",
        callsign: "SP6INA",
        operator: "Mariusz",
        city: "Wroclaw",
        country: "Poland",
        claimed_score: 3,
        qsos: &[bad_date_qso],
        transmitter_category: None,
        operator_category: None,
    });
    assert!(matches!(
        res_date,
        Err(ContestError::InvalidQsoTimestamp { ref callsign, .. }) if callsign == "W1AW"
    ));

    let mut bad_time_qso = synthetic_contest_qso("J", 0, "DL1XYZ", "20m", 230, 14, "EU");
    bad_time_qso.time_on = "9999".to_string();
    let res_time = build(&CabrilloInput {
        contest_name: "CQ WW CW",
        callsign: "SP6INA",
        operator: "Mariusz",
        city: "Wroclaw",
        country: "Poland",
        claimed_score: 1,
        qsos: &[bad_time_qso],
        transmitter_category: None,
        operator_category: None,
    });
    assert!(matches!(
        res_time,
        Err(ContestError::InvalidQsoTimestamp { ref callsign, .. }) if callsign == "DL1XYZ"
    ));
}

#[test]
fn p1_f21_same_minute_mixed_formats_and_scoreboard_asc_desc_invariance() {
    let mut q_sec30 = synthetic_contest_qso("J", 0, "DL3SEC", "20m", 230, 14, "EU");
    q_sec30.id = Some(10);
    q_sec30.qso_date = "2026-04-04".to_string();
    q_sec30.time_on = "120030".to_string();
    q_sec30.stx = None;

    let mut q_sec05_colon = synthetic_contest_qso("J", 0, "DL2COL", "20m", 230, 14, "EU");
    q_sec05_colon.id = Some(20);
    q_sec05_colon.qso_date = "20260404".to_string();
    q_sec05_colon.time_on = "12:00:05".to_string();
    q_sec05_colon.stx = None;

    let mut q_min_id2 = synthetic_contest_qso("J", 0, "DL1ID2", "20m", 230, 14, "EU");
    q_min_id2.id = Some(2);
    q_min_id2.qso_date = "20260404".to_string();
    q_min_id2.time_on = "120000".to_string();
    q_min_id2.stx = None;

    let mut q_min_id1 = synthetic_contest_qso("J", 0, "DL0ID1", "20m", 230, 14, "EU");
    q_min_id1.id = Some(1);
    q_min_id1.qso_date = "20260404".to_string();
    q_min_id1.time_on = "1200".to_string();
    q_min_id1.stx = None;

    let qsos = vec![q_sec30, q_sec05_colon, q_min_id2, q_min_id1];
    let text = build(&CabrilloInput {
        contest_name: "SP DX Contest",
        callsign: "SP6INA",
        operator: "Mariusz",
        city: "Wroclaw",
        country: "Poland",
        claimed_score: 4,
        qsos: &qsos,
        transmitter_category: None,
        operator_category: None,
    })
    .expect("valid cabrillo");

    let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("QSO:")).collect();
    assert_eq!(lines.len(), 4);
    assert!(
        lines[0].contains("2026-04-04 1200")
            && lines[0].contains("001")
            && lines[0].contains("DL0ID1")
    );
    assert!(
        lines[1].contains("2026-04-04 1200")
            && lines[1].contains("002")
            && lines[1].contains("DL1ID2")
    );
    assert!(
        lines[2].contains("2026-04-04 1200")
            && lines[2].contains("003")
            && lines[2].contains("DL2COL")
    );
    assert!(
        lines[3].contains("2026-04-04 1200")
            && lines[3].contains("004")
            && lines[3].contains("DL3SEC")
    );

    // Niezależność compute_scoreboard od kierunku wejścia (ASC vs DESC) przy duplikatach
    let mut first = synthetic_contest_qso("J", 0, "SP1AA", "20m", 269, 15, "EU");
    first.id = Some(1);
    first.qso_date = "20260404".to_string();
    first.time_on = "120000".to_string();
    first.srx_string = Some("R".to_string());

    let mut dup_later = synthetic_contest_qso("J", 1, "SP1AA", "20m", 269, 15, "EU");
    dup_later.id = Some(2);
    dup_later.qso_date = "20260404".to_string();
    dup_later.time_on = "130000".to_string();
    dup_later.srx_string = None;

    let mut other = synthetic_contest_qso("J", 2, "SP2BB", "40m", 269, 15, "EU");
    other.id = Some(3);
    other.qso_date = "20260404".to_string();
    other.time_on = "123000".to_string();
    other.srx_string = Some("D".to_string());

    let asc = vec![first.clone(), other.clone(), dup_later.clone()];
    let desc = vec![dup_later, other, first];

    let sb_asc = compute_scoreboard("SP DX Contest", &[], &asc, 230, 14);
    let sb_desc = compute_scoreboard("SP DX Contest", &[], &desc, 230, 14);
    assert_eq!(
        sb_asc,
        Scoreboard {
            qsos: 3,
            points: 6,
            mults: 2,
            total: 12,
        }
    );
    assert_eq!(sb_asc, sb_desc);
}

#[test]
fn cqww_and_wpx_enforce_mode_validation_and_verified_names_match() {
    use splogbook::core::contest_rules::{ContestId, ContestProfile, score_rule_verified};

    let mut cw_qso = synthetic_contest_qso("15", 1, "K1ABC", "20m", 291, 5, "NA");
    cw_qso.mode = "CW".to_string();
    let mut ssb_qso = synthetic_contest_qso("15", 2, "W1AW", "20m", 291, 5, "NA");
    ssb_qso.mode = "SSB".to_string();
    let qsos = vec![cw_qso, ssb_qso];

    let cw_ww = ContestProfile::for_id(ContestId::CqWwCw)
        .score_qsos(&qsos, 269, 15)
        .unwrap();
    assert_eq!(cw_ww.0, 3, "CQ WW CW must score only CW QSOs");

    let ssb_ww = ContestProfile::for_id(ContestId::CqWwSsb)
        .score_qsos(&qsos, 269, 15)
        .unwrap();
    assert_eq!(ssb_ww.0, 3, "CQ WW SSB must score only SSB QSOs");

    let cw_wpx = ContestProfile::for_id(ContestId::CqWpxCw)
        .score_qsos(&qsos, 269, 15)
        .unwrap();
    assert_eq!(cw_wpx.0, 3, "CQ WPX CW must score only CW QSOs");

    let ssb_wpx = ContestProfile::for_id(ContestId::CqWpxSsb)
        .score_qsos(&qsos, 269, 15)
        .unwrap();
    assert_eq!(ssb_wpx.0, 3, "CQ WPX SSB must score only SSB QSOs");

    assert!(score_rule_verified("CQ WPX Contest"));
    assert!(score_rule_verified("CQ-WPX"));
    assert!(ContestId::parse_from_name("CQ WPX Contest").is_some());
    assert!(!score_rule_verified("CQ WW DX"));
    assert!(ContestId::parse_from_name("CQ WW DX").is_none());

    // IARU HF bez strefy ITU/kontynentu stacji musi być fail-closed (0, 0, 0).
    let iaru_sb = compute_scoreboard("IARU HF Championship", &[], &qsos, 269, 15);
    assert_eq!(iaru_sb.points, 0);
    assert_eq!(iaru_sb.mults, 0);
    assert_eq!(iaru_sb.total, 0);
}

fn make_rule_qso(
    call: &str,
    band: &str,
    mode: &str,
    dxcc: u32,
    cqz: u32,
    cont: &str,
    srx: &str,
) -> QsoRecord {
    let mut q = QsoRecord::new(call, band, mode);
    q.qso_date = "20261114".to_string();
    q.time_on = "120000".to_string();
    q.dxcc = Some(dxcc);
    q.cqz = Some(cqz);
    q.continent = Some(cont.to_string());
    if !srx.is_empty() {
        q.srx_string = Some(srx.to_string());
    }
    q.stx_string = Some("001".to_string());
    q
}

#[test]
fn verified_multiplier_tables_and_wae_entities_match_rules() {
    use splogbook::core::contest_multipliers::{
        SPANISH_PROVINCES, SWISS_CANTONS, UKRAINIAN_OBLASTS, US_CONTIGUOUS_STATES_AND_DC,
        VE_PROVINCES, WAE_EXTRA_ENTITIES, WAG_DOK_DISTRICTS, detect_wae_entity,
        extract_wag_dok_district, normalize_ea_province, normalize_hb_canton, normalize_ur_oblast,
        normalize_us_state, normalize_ve_province,
    };
    use splogbook::core::contest_rules::{ContestId, ContestProfile};

    assert_eq!(WAE_EXTRA_ENTITIES.len(), 6);
    assert_eq!(US_CONTIGUOUS_STATES_AND_DC.len(), 49);
    assert_eq!(VE_PROVINCES.len(), 14);
    assert_eq!(UKRAINIAN_OBLASTS.len(), 27);
    assert_eq!(SPANISH_PROVINCES.len(), 52);
    assert_eq!(SWISS_CANTONS.len(), 26);
    assert_eq!(WAG_DOK_DISTRICTS.len(), 26);

    // US excludes AK and HI (DX KL7/KH6), includes DC.
    assert_eq!(normalize_us_state("DC"), Some("DC"));
    assert_eq!(normalize_us_state("AK"), None);
    assert_eq!(normalize_us_state("HI"), None);

    // VE aliases normalized; MAR explicitly rejected.
    assert_eq!(normalize_ve_province("NF"), Some("NL"));
    assert_eq!(normalize_ve_province("NWT"), Some("NT"));
    assert_eq!(normalize_ve_province("PEI"), Some("PE"));
    assert_eq!(normalize_ve_province("PQ"), Some("QC"));
    assert_eq!(normalize_ve_province("YUK"), Some("YT"));
    assert_eq!(normalize_ve_province("MAR"), None);

    // Regional tables + WAG NM exclusion.
    assert_eq!(normalize_ur_oblast("KV"), Some("KV"));
    assert_eq!(normalize_ur_oblast("XX"), None);
    assert_eq!(normalize_ea_province("M"), Some("M"));
    assert_eq!(normalize_ea_province("BI"), Some("BI"));
    assert_eq!(normalize_ea_province("ZZ"), None);
    assert_eq!(normalize_hb_canton("ZH"), Some("ZH"));
    assert_eq!(normalize_hb_canton("XX"), None);
    assert_eq!(extract_wag_dok_district("A01"), Some('A'));
    assert_eq!(extract_wag_dok_district("Q05"), Some('Q'));
    assert_eq!(extract_wag_dok_district("Z42"), Some('Z'));
    assert_eq!(extract_wag_dok_district("J12"), Some('J'));
    assert_eq!(extract_wag_dok_district("NM"), None);

    // All 6 WAE entities recognized.
    assert_eq!(detect_wae_entity("4U1VIC"), Some("4U1V"));
    assert_eq!(detect_wae_entity("GZ0ABC"), Some("GM/S"));
    assert_eq!(detect_wae_entity("IG9ABC"), Some("IG9"));
    assert_eq!(detect_wae_entity("IH9XYZ"), Some("IG9"));
    assert_eq!(detect_wae_entity("IT9ABC"), Some("IT9"));
    assert_eq!(detect_wae_entity("JW/B"), Some("JW/B"));
    assert_eq!(detect_wae_entity("TA1ABC"), Some("TA1"));

    // WAE entities count separately from parent DXCC in CQ WW, but NOT in SP DX.
    let qsos = vec![
        make_rule_qso("I1ABC", "20m", "CW", 248, 15, "EU", "15"),
        make_rule_qso("IT9ABC", "20m", "CW", 248, 15, "EU", "15"),
        make_rule_qso("IG9ABC", "20m", "CW", 248, 33, "AF", "33"),
        make_rule_qso("TA2ABC", "20m", "CW", 390, 20, "AS", "20"),
        make_rule_qso("TA1ABC", "20m", "CW", 390, 20, "EU", "20"),
        make_rule_qso("OE1ABC", "20m", "CW", 206, 15, "EU", "15"),
        make_rule_qso("4U1VIC", "20m", "CW", 206, 15, "EU", "15"),
    ];
    let cqww = ContestProfile::for_id(ContestId::CqWwCw)
        .score_qsos(&qsos, 269, 15)
        .unwrap();
    // Countries: D248, WAE:IT9, WAE:IG9, D390, WAE:TA1, D206, WAE:4U1V = 7 countries + zones 15, 33, 20 (3) = 10 mults.
    assert_eq!(
        cqww.1, 10,
        "CQ WW must count WAE entities as separate country mults"
    );

    let spdx = ContestProfile::for_id(ContestId::SpDx)
        .score_qsos(&qsos, 269, 15)
        .unwrap();
    // SP DX does NOT use WAE: only 3 unique DXCC (248, 390, 206).
    assert_eq!(spdx.1, 3, "SP DX must use plain DXCC without WAE splits");
}

#[test]
fn arrl_dx_cqww_rtty_cq160_and_wpx_rtty_rules_verified() {
    use splogbook::core::contest_rules::{ContestId, ContestProfile};

    // 1. ARRL DX (CW): W/VE <-> DX only; KH6 (110) and KL7 (6) are DX!
    let arrl_qsos = vec![
        make_rule_qso("K1ABC", "20m", "CW", 291, 5, "NA", "MA"),
        make_rule_qso("VE3XYZ", "20m", "CW", 1, 4, "NA", "ON"),
        make_rule_qso("VO1AAA", "20m", "CW", 1, 5, "NA", "NF"), // NF -> NL
        make_rule_qso("KH6ABC", "20m", "CW", 110, 31, "OC", "HI"), // DX!
        make_rule_qso("KL7ABC", "20m", "CW", 6, 1, "NA", "AK"), // DX!
        make_rule_qso("DL1ABC", "20m", "CW", 230, 14, "EU", "100"), // DX!
        make_rule_qso("K2SSB", "20m", "SSB", 291, 5, "NA", "NY"), // Wrong mode for CW!
    ];
    // From DX station (SP, 269): only K1ABC, VE3XYZ, VO1AAA count (3 * 3 = 9 pts, 3 mults: MA, ON, NL).
    let arrl_from_dx = ContestProfile::for_id(ContestId::ArrlDxCw)
        .score_qsos(&arrl_qsos, 269, 15)
        .unwrap();
    assert_eq!(arrl_from_dx, (9, 3, 27));
    // From W/VE station (US, 291): only KH6ABC, KL7ABC, DL1ABC count (3 * 3 = 9 pts, 3 DXCC mults).
    let arrl_from_w = ContestProfile::for_id(ContestId::ArrlDxCw)
        .score_qsos(&arrl_qsos, 291, 5)
        .unwrap();
    assert_eq!(arrl_from_w, (9, 3, 27));

    // 2. CQ WW RTTY: 80-10m only (160m rejected), RTTY only, 3 mult types + WAE.
    let rtty_qsos = vec![
        make_rule_qso("SP1AAA", "20m", "RTTY", 269, 15, "EU", "15"), // own country = 1 pt; Z15 + D269
        make_rule_qso("IT9ABC", "20m", "RTTY", 248, 15, "EU", "15"), // same cont = 2 pts; WAE:IT9
        make_rule_qso("K1ABC", "20m", "RTTY", 291, 5, "NA", "05 MA"), // diff cont = 3 pts; Z05 + D291 + S:MA
        make_rule_qso("DL1BAD", "160m", "RTTY", 230, 14, "EU", "14"), // 160m rejected!
    ];
    let cqww_rtty = ContestProfile::for_id(ContestId::CqWwRtty)
        .score_qsos(&rtty_qsos, 269, 15)
        .unwrap();
    // pts = 1 + 2 + 3 = 6; mults = Z15, D269, WAE:IT9, Z05, D291, S:MA = 6; total = 36.
    assert_eq!(cqww_rtty, (6, 6, 36));

    // 3. CQ 160m (CW): 160m only, /MM = 5 pts & 0 mult, US/VE states + DXCC/WAE (once).
    let cq160_qsos = vec![
        make_rule_qso("SP2AAA", "160m", "CW", 269, 15, "EU", "15"), // own = 2 pts, C:D269
        make_rule_qso("IT9ABC", "160m", "CW", 248, 15, "EU", "15"), // same cont = 5 pts, C:WAE:IT9
        make_rule_qso("K1ABC", "160m", "CW", 291, 5, "NA", "MA"), // diff cont = 10 pts, S:MA (no C:D291!)
        make_rule_qso("KH6ABC", "160m", "CW", 110, 31, "OC", "31"), // diff cont = 10 pts, C:D110
        make_rule_qso("DL1ABC/MM", "160m", "CW", 230, 14, "EU", "14"), // /MM = 5 pts, 0 mult
        make_rule_qso("DL2BAD", "80m", "CW", 230, 14, "EU", "14"), // 80m rejected!
    ];
    let cq160 = ContestProfile::for_id(ContestId::Cq160Cw)
        .score_qsos(&cq160_qsos, 269, 15)
        .unwrap();
    // pts = 2 + 5 + 10 + 10 + 5 = 32; mults = C:D269, C:WAE:IT9, S:MA, C:D110 = 4; total = 128.
    assert_eq!(cq160, (32, 4, 128));

    // 4. CQ WPX RTTY: 80-10m (160m rejected), low=80/40 (6/4/2), high=20/15/10 (3/2/1).
    let wpx_rtty_qsos = vec![
        make_rule_qso("SP1AAA", "40m", "RTTY", 269, 15, "EU", "001"), // own low = 2
        make_rule_qso("DL1AAA", "40m", "RTTY", 230, 14, "EU", "002"), // same cont low = 4
        make_rule_qso("K1AAA", "40m", "RTTY", 291, 5, "NA", "003"),   // diff cont low = 6
        make_rule_qso("K1BBB", "20m", "RTTY", 291, 5, "NA", "004"), // diff cont high = 3 (same prefix K1!)
        make_rule_qso("DL9BAD", "160m", "RTTY", 230, 14, "EU", "005"), // 160m rejected!
    ];
    let wpx_rtty = ContestProfile::for_id(ContestId::CqWpxRtty)
        .score_qsos(&wpx_rtty_qsos, 269, 15)
        .unwrap();
    // pts = 2 + 4 + 6 + 3 = 15; prefixes = SP1, DL1, K1 = 3; total = 45.
    assert_eq!(wpx_rtty, (15, 3, 45));
}

#[test]
fn wag_ukrainian_king_of_spain_helvetia_euhf_marconi_and_all_asian_verified() {
    use splogbook::core::contest_rules::{ContestId, ContestProfile};

    // 5. WAG: 80-10m (160m rejected), Mixed (1x CW + 1x SSB).
    let wag_qsos = vec![
        make_rule_qso("DL1AAA", "20m", "CW", 230, 14, "EU", "A01"),
        make_rule_qso("DL1AAA", "20m", "SSB", 230, 14, "EU", "A01"), // valid second mode!
        make_rule_qso("DL2NM", "20m", "CW", 230, 14, "EU", "NM"),    // NM: 3 pts, 0 mult!
        make_rule_qso("K1ABC", "20m", "CW", 291, 5, "NA", "001"),    // DX
        make_rule_qso("DL9BAD", "160m", "CW", 230, 14, "EU", "B02"), // 160m rejected!
    ];
    // Non-DL (SP, 269): 3 DL QSOs = 9 pts, DOK 'A' once in CW and once in SSB (NM excluded) = 18.
    assert_eq!(
        ContestProfile::for_id(ContestId::Wag)
            .score_qsos(&wag_qsos, 269, 15)
            .unwrap(),
        (9, 2, 18)
    );
    // DL (230): 3 DL QSOs (3*1) + 1 NA DX (5) = 8 pts, 230 in CW and SSB + 291 in CW = 24.
    assert_eq!(
        ContestProfile::for_id(ContestId::Wag)
            .score_qsos(&wag_qsos, 230, 14)
            .unwrap(),
        (8, 3, 24)
    );

    // 6. Ukrainian DX: non-UR with UR = 10 pts + country + oblast; WAE supported.
    let ur_qsos = vec![
        make_rule_qso("UT5ABC", "20m", "CW", 288, 16, "EU", "KV"), // 10 pts + D288 + O:KV
        make_rule_qso("IT9ABC", "20m", "CW", 248, 15, "EU", "001"), // 2 pts + WAE:IT9
        make_rule_qso("K1ABC", "20m", "CW", 291, 5, "NA", "002"),  // 3 pts + D291
    ];
    // Non-UR (SP, 269): pts = 10 + 2 + 3 = 15; mults = D288, O:KV, WAE:IT9, D291 = 4; total = 60.
    assert_eq!(
        ContestProfile::for_id(ContestId::UkrainianDx)
            .score_qsos(&ur_qsos, 269, 15)
            .unwrap(),
        (15, 4, 60)
    );
    // UR (288): UT5ABC own=1, IT9ABC eu=2, K1ABC dx=3 -> 6 pts; mults = D288, WAE:IT9, D291 = 3 -> 18.
    assert_eq!(
        ContestProfile::for_id(ContestId::UkrainianDx)
            .score_qsos(&ur_qsos, 288, 16)
            .unwrap(),
        (6, 3, 18)
    );

    // 7. King of Spain DX (CW): EA/EA6/EA8/EA9 vs DX + 52 Spanish provinces.
    let ea_qsos = vec![
        make_rule_qso("EA1ABC", "20m", "CW", 281, 14, "EU", "M"),
        make_rule_qso("EA8XYZ", "20m", "CW", 29, 33, "AF", "GC"),
        make_rule_qso("DL1ABC", "20m", "CW", 230, 14, "EU", "001"),
    ];
    // DX (SP, 269): EA1=3, EA8=3, DL1=1 -> 7 pts; mults = D281, P:M, D29, P:GC, D230 = 5 -> 35.
    assert_eq!(
        ContestProfile::for_id(ContestId::KingOfSpainCw)
            .score_qsos(&ea_qsos, 269, 15)
            .unwrap(),
        (7, 5, 35)
    );
    // EA (281): EA1=2, EA8=2, DL1=1 -> 5 pts; mults = 5 -> 25.
    assert_eq!(
        ContestProfile::for_id(ContestId::KingOfSpainCw)
            .score_qsos(&ea_qsos, 281, 14)
            .unwrap(),
        (5, 5, 25)
    );

    // 8. Helvetia: HB = 10 pts, same cont = 1, diff cont = 3; DXCC + 26 cantons; CW/SSB/DG dedup.
    let hb_qsos = vec![
        make_rule_qso("HB9ABC", "20m", "CW", 287, 14, "EU", "ZH"),
        make_rule_qso("HB9ABC", "20m", "FT8", 287, 14, "EU", "ZH"), // digital mode = valid!
        make_rule_qso("DL1ABC", "20m", "CW", 230, 14, "EU", "001"),
        make_rule_qso("K1ABC", "20m", "CW", 291, 5, "NA", "002"),
    ];
    // pts = 10 + 10 + 1 + 3 = 24; mults = D287, K:ZH, D230, D291 = 4; total = 96.
    assert_eq!(
        ContestProfile::for_id(ContestId::Helvetia)
            .score_qsos(&hb_qsos, 269, 15)
            .unwrap(),
        (24, 4, 96)
    );

    // 9. EU HF Championship: EU <-> EU only (1 pt), 2-digit license year mults; non-EU own = (0,0,0).
    let euhf_qsos = vec![
        make_rule_qso("SP1ABC", "20m", "CW", 269, 15, "EU", "95"),
        make_rule_qso("DL1ABC", "20m", "SSB", 230, 14, "EU", "04"),
        make_rule_qso("K1ABC", "20m", "CW", 291, 5, "NA", "88"), // non-EU ignored!
    ];
    assert_eq!(
        ContestProfile::for_id(ContestId::EuHf)
            .score_qsos(&euhf_qsos, 269, 15)
            .unwrap(),
        (2, 2, 4)
    );
    assert_eq!(
        ContestProfile::for_id(ContestId::EuHf)
            .score_qsos(&euhf_qsos, 291, 5)
            .unwrap(),
        (0, 0, 0)
    );

    // 10. Marconi Memorial HF CW: CW only, 1 pt, DXCC/band.
    let mmc_qsos = vec![
        make_rule_qso("I1ABC", "20m", "CW", 248, 15, "EU", "001"),
        make_rule_qso("DL1ABC", "20m", "CW", 230, 14, "EU", "002"),
        make_rule_qso("DL2SSB", "20m", "SSB", 230, 14, "EU", "003"), // SSB rejected!
    ];
    assert_eq!(
        ContestProfile::for_id(ContestId::MarconiMemorial)
            .score_qsos(&mmc_qsos, 269, 15)
            .unwrap(),
        (2, 2, 4)
    );

    // 11. All Asian DX: CW (160-10m) vs SSB (80-10m, NO 160m!); AS vs non-AS.
    let aa_cw_qsos = vec![
        make_rule_qso("JA1ABC", "160m", "CW", 339, 25, "AS", "45"), // weight 3
        make_rule_qso("BY1XYZ", "80m", "CW", 318, 24, "AS", "00"),  // weight 2 (YL 00)
        make_rule_qso("DL1ABC", "20m", "CW", 230, 14, "EU", "33"),  // weight 1 (non-AS)
    ];
    // Non-AS (SP, 269): only JA1ABC (3) + BY1XYZ (2) = 5 pts, 2 WPX mults (160m:JA1, 80m:BY1) = 10.
    assert_eq!(
        ContestProfile::for_id(ContestId::AllAsianCw)
            .score_qsos(&aa_cw_qsos, 269, 15)
            .unwrap(),
        (5, 2, 10)
    );
    // AS (JA, 339): JA1ABC skipped (own DXCC!), BY1XYZ (2*1=2), DL1ABC (1*3=3) -> 5 pts, 2 DXCC mults = 10.
    assert_eq!(
        ContestProfile::for_id(ContestId::AllAsianCw)
            .score_qsos(&aa_cw_qsos, 339, 25)
            .unwrap(),
        (5, 2, 10)
    );
    // All Asian SSB has the 160m band (JARL rules 2026): 3 pts, 1 DXCC mult.
    let aa_ssb_160 = vec![make_rule_qso("JA1ABC", "160m", "SSB", 339, 25, "AS", "45")];
    assert_eq!(
        ContestProfile::for_id(ContestId::AllAsianSsb)
            .score_qsos(&aa_ssb_160, 269, 15)
            .unwrap(),
        (3, 1, 3)
    );
}

#[test]
fn all_15_verified_families_emit_claimed_score_and_unverified_stay_fail_closed() {
    use splogbook::core::contest_rules::{ContestId, score_rule_verified};
    use splogbook::core::contest_session::cabrillo_id_for;

    let verified_pairs = [
        ("SP DX Contest", "SP-DX-CONTEST"),
        ("CQ World Wide DX Contest (CW)", "CQ-WW-CW"),
        ("CQ World Wide DX Contest (SSB)", "CQ-WW-SSB"),
        ("CQ World Wide DX Contest (RTTY)", "CQ-WW-RTTY"),
        ("CQ WPX Contest (CW)", "CQ-WPX-CW"),
        ("CQ WPX Contest (SSB)", "CQ-WPX-SSB"),
        ("CQ WPX RTTY Contest", "CQ-WPX-RTTY"),
        ("IARU HF Championship", "IARU-HF"),
        ("ARRL International DX (CW)", "ARRL-DX-CW"),
        ("ARRL International DX (SSB)", "ARRL-DX-SSB"),
        ("CQ 160-Meter Contest (CW)", "CQ-160-CW"),
        ("CQ 160-Meter Contest (SSB)", "CQ-160-SSB"),
        ("Worked All Germany", "WAG"),
        ("Ukrainian DX Contest", "UKRAINIAN-DX"),
        ("King of Spain DX Contest (CW)", "EA-MAJESTAD-CW"),
        ("King of Spain DX Contest (SSB)", "EA-MAJESTAD-SSB"),
        ("Helvetia Contest", "HELVETIA"),
        ("EU HF Championship", "EUHFC"),
        ("Marconi Memorial HF CW", "MMC-HF-CW"),
        ("All Asian DX Contest (CW)", "ALL-ASIAN-DX-CW"),
        ("All Asian DX Contest (SSB)", "ALL-ASIAN-DX-SSB"),
    ];

    let sample = vec![make_rule_qso("DL1ABC", "20m", "CW", 230, 14, "EU", "001")];
    for (ui_name, cab_id) in verified_pairs {
        assert!(score_rule_verified(ui_name), "{ui_name} must be verified");
        assert!(score_rule_verified(cab_id), "{cab_id} must be verified");
        assert_eq!(cabrillo_id_for(ui_name), cab_id);
        if ui_name != "IARU HF Championship" {
            assert!(ContestId::parse_from_name(ui_name).is_some());
            assert!(ContestId::parse_from_name(cab_id).is_some());
        }
        let cab = build(&CabrilloInput {
            contest_name: cab_id,
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 42,
            qsos: &sample,
            transmitter_category: Some(CabrilloTransmitterCategory::One),
            operator_category: Some(CabrilloOperatorCategory::SingleOp),
        })
        .expect("cabrillo build");
        assert!(
            cab.contains("CLAIMED-SCORE: 42\n"),
            "{cab_id} must emit CLAIMED-SCORE"
        );
    }

    for unverified in [
        "WAE DX Contest",
        "ARRL Field Day",
        "RSGB IOTA Contest",
        "RDA Contest",
        "BARTG HF RTTY",
        "NA RTTY Sprint",
        "VHFUHF (SP)",
        "Scandinavian Activity Contest",
        "OK/OM DX Contest",
        "JIDX Contest",
        "SP DX RTTY",
        "ARI DX",
        "RDXC",
        "ARRL 10m",
        "ARRL 160m",
    ] {
        assert!(
            !score_rule_verified(unverified),
            "{unverified} must remain unverified"
        );
        let sb = compute_scoreboard(unverified, &[], &sample, 269, 15);
        assert_eq!(
            sb,
            Scoreboard::default(),
            "{unverified} must be fail-closed"
        );
        let cab = build(&CabrilloInput {
            contest_name: unverified,
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 99,
            qsos: &sample,
            transmitter_category: Some(CabrilloTransmitterCategory::One),
            operator_category: Some(CabrilloOperatorCategory::SingleOp),
        })
        .expect("cabrillo build");
        assert!(
            !cab.contains("CLAIMED-SCORE:"),
            "{unverified} must NOT emit CLAIMED-SCORE"
        );
    }
}
