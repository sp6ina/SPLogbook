// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy widoków 6B.2 (`v1.5.0` #6): wartości wzorcowe policzone ręcznie, wyrocznia z pełnych
//! rekordów, leniwe szczegóły kontra filtr wyroczni i porcje `IN ≤ 200` (tylko `:memory:`).

use super::Sponsor;
use super::views::{
    AwardCell, AwardEntity, AwardViews, CHALLENGE_BANDS, DETAIL_PAGE, FIVE_BANDS, MATRIX_BANDS,
    MarathonYear, SPONSORS, SlotStatus, award_cell_ids, band_position, detail_page, detail_pages,
    members_newest_first, mode_class,
};
use crate::core::database::LogDatabase;
use crate::core::database::award_slots::AggSlot;
use crate::core::database::log_index_sql::ID_CHUNK;
use crate::core::log_index::LogIndex;
use crate::core::qso::QsoRecord;
use std::collections::BTreeMap;

const J: &str = "DEFAULT";

#[allow(clippy::too_many_arguments)]
fn qso(
    call: &str,
    date: &str,
    band: &str,
    mode: &str,
    dxcc: Option<u32>,
    cqz: Option<u32>,
    confirm: (&str, &str, &str),
) -> QsoRecord {
    let mut q = QsoRecord::new(call, band, mode);
    q.qso_date = date.to_string();
    q.time_on = "120000".to_string();
    q.journal_id = Some(J.to_string());
    q.dxcc = dxcc;
    q.cqz = cqz;
    q.country = dxcc.map(|d| format!("ENTITY {d}"));
    q.qsl_rcvd = confirm.0.to_string();
    q.lotw_qsl_rcvd = confirm.1.to_string();
    q.eqsl_qsl_rcvd = confirm.2.to_string();
    q
}

const NONE: (&str, &str, &str) = ("N", "N", "N");
const PAPER: (&str, &str, &str) = ("Y", "N", "N");
const LOTW: (&str, &str, &str) = ("N", "Y", "N");
const EQSL: (&str, &str, &str) = ("N", "N", "Y");

/// Dziennik wzorcowy: wartości każdego widoku policzone ręcznie w komentarzach testu.
fn reference_log() -> LogDatabase {
    let db = LogDatabase::open_in_memory().unwrap();
    let rows = [
        // SP (DXCC 230, strefa 15): 20 m CW LoTW, 60 m SSB karta (poza Challenge), 40 m FT8 eQSL.
        qso("SP6AAA", "20260105", "20m", "CW", Some(230), Some(15), LOTW),
        qso(
            "SP6AAB",
            "20260106",
            "60m",
            "SSB",
            Some(230),
            Some(15),
            PAPER,
        ),
        qso(
            "SP6AAC",
            "20260107",
            "40M",
            "FT8",
            Some(230),
            Some(15),
            EQSL,
        ),
        // K (DXCC 291, strefa 5): 20 m SSB bez potwierdzenia, 10 m CW karta, 6 m FT8 LoTW.
        qso("K1AA", "20260201", "20m", "SSB", Some(291), Some(5), NONE),
        qso("K1AB", "2026-02-02", "10m", "CW", Some(291), Some(5), PAPER),
        qso("K1AC", "20260203", "6m", "FT8", Some(291), Some(5), LOTW),
        // G (DXCC 223, strefa 14), rok 2025: 80 m CW tylko eQSL (ARRL/CQ go nie liczy).
        qso("G1AA", "20250610", "80m", "CW", Some(223), Some(14), EQSL),
        // Rok 2024: bez DXCC, strefa 3 na 30 m (poza pięcioma pasmami).
        qso("XX1AA", "20240101", "30m", "CW", None, Some(3), NONE),
    ];
    db.batch_insert_qsos(&rows).unwrap();
    db
}

fn row<'a>(grid: &'a super::views::BandGrid, entity: &str) -> (usize, &'a super::views::GridRow) {
    grid.rows
        .iter()
        .enumerate()
        .find(|(_, r)| r.entity == entity)
        .unwrap_or_else(|| panic!("row {entity}"))
}

fn column(grid: &super::views::BandGrid, band: &str) -> usize {
    band_position(&grid.bands, band).unwrap()
}

#[test]
fn v150_challenge_counts_ten_bands_without_60m_for_every_sponsor() {
    let views = AwardViews::load(&reference_log(), J).unwrap();
    let challenge = &views.challenge;
    assert_eq!(challenge.bands, CHALLENGE_BANDS.to_vec());
    assert!(band_position(&challenge.bands, "60m").is_none(), "no 60 m");
    let entities: Vec<&str> = challenge.rows.iter().map(|r| r.entity.as_str()).collect();
    assert_eq!(entities, ["223", "230", "291"], "numeric entity order");

    let (sp, sp_row) = row(challenge, "230");
    // 60 m (karta) nie wchodzi do Challenge: SP ma tylko 20 m i 40 m.
    assert_eq!(sp_row.cells.iter().filter(|c| c.worked > 0).count(), 2);
    assert_eq!(
        sp_row.total().paper,
        0,
        "the 60 m paper QSL is outside the grid"
    );
    let arrl = Sponsor::ArrlCq;
    assert_eq!(
        challenge.status(sp, column(challenge, "20m"), arrl),
        SlotStatus::Confirmed
    );
    assert_eq!(
        challenge.status(sp, column(challenge, "40m"), arrl),
        SlotStatus::Worked
    );
    assert_eq!(
        challenge.status(sp, column(challenge, "80m"), arrl),
        SlotStatus::Needed
    );
    assert_eq!(
        challenge.status(sp, column(challenge, "40m"), Sponsor::Any),
        SlotStatus::Confirmed
    );

    // Sloty: zrobione SP 20/40, K 20/10/6, G 80 = 6; potwierdzone według sponsora.
    let expected = [
        (Sponsor::Paper, 1),  // K 10 m
        (Sponsor::Lotw, 2),   // SP 20 m, K 6 m
        (Sponsor::Eqsl, 2),   // SP 40 m, G 80 m
        (Sponsor::ArrlCq, 3), // SP 20 m, K 10 m, K 6 m
        (Sponsor::Any, 5),    // wszystkie poza K 20 m
    ];
    for (sponsor, confirmed) in expected {
        assert_eq!(
            challenge.slot_totals(sponsor),
            (6, confirmed),
            "{sponsor:?}"
        );
    }
}

#[test]
fn v150_five_band_dxcc_and_waz_match_hand_counted_values() {
    let views = AwardViews::load(&reference_log(), J).unwrap();
    let dxcc = &views.five_band_dxcc;
    assert_eq!(dxcc.bands, FIVE_BANDS.to_vec());
    // ARRL: 80 m G (eQSL — zrobione), 40 m SP (eQSL), 20 m SP (LoTW) + K, 15 m nic, 10 m K (karta).
    assert_eq!(
        dxcc.band_totals(Sponsor::ArrlCq),
        [(1, 0), (1, 0), (2, 1), (0, 0), (1, 1)]
    );
    assert_eq!(
        dxcc.band_totals(Sponsor::Any),
        [(1, 1), (1, 1), (2, 1), (0, 0), (1, 1)]
    );

    let waz = &views.five_band_waz;
    assert_eq!(waz.rows.len(), 40, "all 40 zones, also the needed ones");
    assert_eq!(waz.rows[0].entity, "1");
    assert_eq!(waz.rows[39].entity, "40");
    // Strefa 15: 20 m LoTW, 40 m eQSL; strefa 5: 20 m, 10 m karta; strefa 14: 80 m eQSL;
    // strefa 3 tylko na 30 m (poza siatką). 6 m i 60 m poza pięcioma pasmami.
    assert_eq!(waz.slot_totals(Sponsor::ArrlCq), (5, 2));
    assert_eq!(waz.slot_totals(Sponsor::Any), (5, 4));
    assert_eq!(waz.slot_totals(Sponsor::Paper), (5, 1));
    let (zone3, _) = row(waz, "3");
    for band in 0..FIVE_BANDS.len() {
        assert_eq!(waz.status(zone3, band, Sponsor::Any), SlotStatus::Needed);
    }
}

#[test]
fn v150_marathon_counts_distinct_entities_per_year() {
    let views = AwardViews::load(&reference_log(), J).unwrap();
    assert_eq!(
        views.marathon,
        [
            // 2026: SP, K; strefy 15, 5.
            MarathonYear {
                year: 2026,
                dxcc: 2,
                waz: 2
            },
            // 2025: G; strefa 14.
            MarathonYear {
                year: 2025,
                dxcc: 1,
                waz: 1
            },
            // 2024: bez DXCC; strefa 3.
            MarathonYear {
                year: 2024,
                dxcc: 0,
                waz: 1
            },
        ]
    );
    assert_eq!(views.marathon[0].score(), 4);
    // Listy encji roku z liczników = `COUNT(DISTINCT entity)` z SQL.
    let y2026 = &views.marathon_entities[&2026];
    assert_eq!(y2026.dxcc, ["230", "291"]);
    assert_eq!(y2026.waz, ["5", "15"]);
    assert_eq!(views.marathon_entities[&2024].dxcc, Vec::<String>::new());
    for year in &views.marathon {
        let lists = &views.marathon_entities[&year.year];
        assert_eq!((lists.dxcc.len(), lists.waz.len()), (year.dxcc, year.waz));
    }
}

#[test]
fn v150_entity_band_mode_matrix_and_sponsor_breakdown() {
    let views = AwardViews::load(&reference_log(), J).unwrap();
    let sp = views
        .entity_modes
        .iter()
        .find(|r| r.entity == "230")
        .unwrap();
    let band = |b: &str| band_position(&MATRIX_BANDS, b).unwrap();
    assert_eq!(sp.cells[band("20m")][0].lotw, 1, "20 m CW");
    assert_eq!(
        sp.cells[band("60m")][1].paper,
        1,
        "60 m SSB is in the matrix"
    );
    assert_eq!(sp.cells[band("40m")][2].eqsl, 1, "40 m FT8 = data");
    let worked_cells: usize = sp
        .cells
        .iter()
        .map(|b| b.iter().filter(|c| c.worked > 0).count())
        .sum();
    assert_eq!(worked_cells, 3);

    // Encje DXCC: SP (karta 60 m, LoTW, eQSL), K (karta, LoTW), G (eQSL).
    assert_eq!(views.dxcc_breakdown.worked, 3);
    assert_eq!(views.dxcc_breakdown.confirmed, [2, 2, 2, 2, 3]);
    // Strefy: 15 (jak SP), 5 (jak K), 14 (eQSL), 3 (nic).
    assert_eq!(views.waz_breakdown.worked, 4);
    assert_eq!(views.waz_breakdown.confirmed, [2, 2, 2, 2, 3]);
    assert_eq!(SPONSORS[3], Sponsor::ArrlCq);
}

// ---------------------------------------------------------------------------------------------
// Wyrocznia z pełnych rekordów (seeded).
// ---------------------------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn random_qso(rng: &mut Rng, n: u64) -> QsoRecord {
    const BANDS: [&str; 9] = [
        "160m", "80m", "60m", "40m", "20m", "20M", "15m", "10m", "2m",
    ];
    const MODES: [&str; 6] = ["CW", "ssb", "USB", "FT8", "RTTY", "FM"];
    let yn = |rng: &mut Rng| if rng.below(3) == 0 { "Y" } else { "N" };
    let confirm = (yn(rng), yn(rng), yn(rng));
    let dxcc = (rng.below(8) != 0).then(|| 1 + rng.below(12) as u32);
    let cqz = (rng.below(6) != 0).then(|| rng.below(42) as u32);
    let year = 2023 + rng.below(4);
    let date = format!("{year}{:02}{:02}", 1 + rng.below(12), 1 + rng.below(28));
    let mut q = qso(
        &format!("T{n}X"),
        &date,
        BANDS[rng.below(BANDS.len() as u64) as usize],
        MODES[rng.below(MODES.len() as u64) as usize],
        dxcc,
        cqz,
        confirm,
    );
    q.time_on = format!("{:02}{:02}00", rng.below(24), rng.below(60));
    q
}

/// Sloty jak `agg_group_by_sql` (encja, pasmo bez zmian, emisja wielkimi literami, rok).
fn oracle_slots(rows: &[QsoRecord], waz: bool) -> Vec<AggSlot> {
    let mut slots: BTreeMap<(String, String, String, i64), AggSlot> = BTreeMap::new();
    for q in rows {
        let entity = if waz {
            match q.cqz {
                Some(z) if (1..=40).contains(&z) => z.to_string(),
                _ => continue,
            }
        } else {
            match q.dxcc {
                Some(d) => d.to_string(),
                None => continue,
            }
        };
        let year: i64 = q.qso_date.replace('-', "")[..4].parse().unwrap();
        let key = (entity.clone(), q.band.clone(), q.mode.to_uppercase(), year);
        let slot = slots.entry(key).or_insert_with(|| AggSlot {
            entity,
            band: q.band.clone(),
            mode: q.mode.to_uppercase(),
            year,
            worked: 0,
            paper: 0,
            lotw: 0,
            eqsl: 0,
        });
        slot.worked += 1;
        slot.paper += u32::from(q.qsl_rcvd == "Y");
        slot.lotw += u32::from(q.lotw_qsl_rcvd == "Y");
        slot.eqsl += u32::from(q.eqsl_qsl_rcvd == "Y");
    }
    slots.into_values().collect()
}

fn oracle_views(rows: &[QsoRecord]) -> AwardViews {
    let dxcc = oracle_slots(rows, false);
    let waz = oracle_slots(rows, true);
    let mut years: Vec<i64> = dxcc.iter().chain(&waz).map(|s| s.year).collect();
    years.sort_unstable_by(|a, b| b.cmp(a));
    years.dedup();
    let distinct = |slots: &[AggSlot], year: i64| {
        let set: std::collections::BTreeSet<&str> = slots
            .iter()
            .filter(|s| s.year == year)
            .map(|s| s.entity.as_str())
            .collect();
        set.len()
    };
    let marathon = years
        .into_iter()
        .map(|year| MarathonYear {
            year,
            dxcc: distinct(&dxcc, year),
            waz: distinct(&waz, year),
        })
        .collect();
    AwardViews::from_slots(&dxcc, &waz, marathon)
}

fn stored(db: &LogDatabase) -> Vec<QsoRecord> {
    db.get_all_qsos_for_journal(J).unwrap()
}

#[test]
fn v150_award_views_equal_the_full_record_oracle_property() {
    for seed in [0x0006_B200_u64, 0x00C0_FFEE, 0x0BAD_5EED] {
        let mut rng = Rng(seed);
        let db = LogDatabase::open_in_memory().unwrap();
        let rows: Vec<QsoRecord> = (0..600).map(|n| random_qso(&mut rng, n)).collect();
        db.batch_insert_qsos(&rows).unwrap();
        assert_eq!(
            AwardViews::load(&db, J).unwrap(),
            oracle_views(&stored(&db)),
            "seed {seed:#x} after insert"
        );
        // Edycje i usunięcia przez triggery liczników: widoki dalej równe wyroczni.
        let mut all = stored(&db);
        for q in all.iter_mut().take(120) {
            let fresh = random_qso(&mut rng, 10_000 + q.id.unwrap() as u64);
            q.band = fresh.band;
            q.mode = fresh.mode;
            q.dxcc = fresh.dxcc;
            q.cqz = fresh.cqz;
            q.lotw_qsl_rcvd = fresh.lotw_qsl_rcvd;
            db.update_qso(q.id.unwrap(), q).unwrap();
        }
        let doomed: Vec<i64> = all.iter().skip(500).filter_map(|q| q.id).collect();
        db.delete_multiple_qsos(&doomed).unwrap();
        assert_eq!(
            AwardViews::load(&db, J).unwrap(),
            oracle_views(&stored(&db)),
            "seed {seed:#x} after edit/delete"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Leniwe szczegóły (2.4).
// ---------------------------------------------------------------------------------------------

/// Wyrocznia komórki: filtr pełnych rekordów, od najnowszego `(chrono_utc, id)`.
fn oracle_cell(rows: &[QsoRecord], cell: &AwardCell) -> Vec<i64> {
    let mut hits: Vec<(String, i64)> = rows
        .iter()
        .filter(|q| match cell.entity {
            AwardEntity::Dxcc(code) => q.dxcc == Some(u32::from(code)),
            AwardEntity::Zone(zone) => q.cqz == Some(u32::from(zone)),
            AwardEntity::Extra(_) | AwardEntity::Rest(_) => unreachable!("only DXCC and zones"),
        })
        .filter(|q| {
            cell.bands.is_empty()
                || cell
                    .bands
                    .iter()
                    .any(|b| b.eq_ignore_ascii_case(q.band.trim()))
        })
        .filter(|q| cell.mode_class.is_none_or(|c| mode_class(&q.mode) == c))
        .filter(|q| {
            cell.year
                .is_none_or(|y| q.qso_date.replace('-', "")[..4].parse::<i64>().unwrap() == y)
        })
        .map(|q| {
            (
                format!("{}{}", q.qso_date.replace('-', ""), q.time_on),
                q.id.unwrap(),
            )
        })
        .collect();
    hits.sort_unstable_by(|a, b| b.cmp(a));
    hits.into_iter().map(|(_, id)| id).collect()
}

#[test]
fn v150_lazy_details_match_the_oracle_and_read_pages_in_chunks() {
    let mut rng = Rng(0x0D37_A115);
    let db = LogDatabase::open_in_memory().unwrap();
    let mut rows: Vec<QsoRecord> = (0..1500).map(|n| random_qso(&mut rng, n)).collect();
    // Jedna gęsta komórka (DXCC 7, 20 m) większa niż porcja `IN` — kilka porcji po `id`.
    for (n, q) in rows.iter_mut().enumerate().take(450) {
        q.dxcc = Some(7);
        q.band = "20m".to_string();
        q.callsign = format!("D{n}X");
    }
    db.batch_insert_qsos(&rows).unwrap();
    let all = stored(&db);
    let index = LogIndex::build(&db, J).unwrap();

    let mut cells = vec![AwardCell {
        entity: AwardEntity::Dxcc(7),
        bands: vec!["20m".to_string()],
        mode_class: None,
        year: None,
    }];
    for _ in 0..60 {
        let entity = if rng.below(2) == 0 {
            AwardEntity::Dxcc(1 + rng.below(12) as u16)
        } else {
            AwardEntity::Zone(1 + rng.below(40) as u8)
        };
        let bands = match rng.below(3) {
            0 => Vec::new(),
            1 => vec![CHALLENGE_BANDS[rng.below(10) as usize].to_string()],
            _ => FIVE_BANDS.iter().map(ToString::to_string).collect(),
        };
        cells.push(AwardCell {
            entity,
            bands,
            mode_class: (rng.below(2) == 0).then(|| rng.below(3) as usize),
            year: (rng.below(2) == 0).then(|| 2023 + rng.below(4) as i64),
        });
    }
    for cell in &cells {
        assert_eq!(
            award_cell_ids(&index, cell),
            oracle_cell(&all, cell),
            "{cell:?}"
        );
    }

    let dense = award_cell_ids(&index, &cells[0]);
    assert!(dense.len() >= 450 && dense.len() > ID_CHUNK);
    const { assert!(ID_CHUNK <= 200, "IN lists stay within 200 ids") };
    // Wszystkie strony szczegółów odczytane po `id` (porcje `IN ≤ 200`) = komórka wyroczni.
    let mut read = Vec::new();
    for page in 0..detail_pages(dense.len()) {
        let ids = detail_page(&dense, page);
        assert!(ids.len() <= DETAIL_PAGE);
        let rows = db.qsos_by_ids(J, ids).unwrap();
        let mut got: Vec<i64> = rows.iter().filter_map(|q| q.id).collect();
        got.sort_unstable();
        let mut want = ids.to_vec();
        want.sort_unstable();
        assert_eq!(got, want, "page {page}");
        read.extend_from_slice(ids);
    }
    assert_eq!(read, dense);
    // Cała gęsta komórka jednym odczytem: kilka porcji `IN`, komplet wierszy.
    assert_eq!(db.qsos_by_ids(J, &dense).unwrap().len(), dense.len());
}

#[test]
fn v150_detail_paging_and_member_order() {
    assert_eq!(detail_pages(0), 1);
    assert_eq!(detail_pages(DETAIL_PAGE), 1);
    assert_eq!(detail_pages(DETAIL_PAGE + 1), 2);
    let ids: Vec<i64> = (0..120).collect();
    assert_eq!(detail_page(&ids, 2), &ids[100..120]);
    assert_eq!(detail_page(&ids, 3), &[] as &[i64]);
    // `(chrono, id)` od najnowszego; `NULL` chrono (`i64::MIN`) na końcu.
    assert_eq!(
        members_newest_first(&[(5, 1), (i64::MIN, 9), (7, 2), (5, 3)]),
        [2, 3, 1, 9]
    );
}

/// `10B.1b` (`B-15`): QSO z pustą albo nienumeryczną datą (rok `0` w `agg_journal_slot`) nie
/// tworzy roku `0` w CQ DX Marathon — ani w latach, ani w listach encji.
#[test]
fn b_15_marathon_skips_year_zero() {
    let db = reference_log();
    for (call, date) in [("ZL1BAD", ""), ("VK2BAD", "ABCD0101")] {
        db.insert_qso(&qso(call, date, "20m", "CW", Some(170), Some(32), NONE))
            .unwrap();
    }
    let views = AwardViews::load(&db, J).unwrap();
    assert!(
        views.marathon.iter().all(|y| y.year > 0),
        "{:?}",
        views.marathon
    );
    assert!(!views.marathon_entities.contains_key(&0));
    assert_eq!(
        views.marathon.iter().map(|y| y.year).collect::<Vec<_>>(),
        [2026, 2025, 2024]
    );
}

/// Dziennik wzorcowy i jedno QSO `/MM` z `DXCC = 0` (ADIF: brak podmiotu) w osobnym roku.
fn log_with_maritime_mobile() -> LogDatabase {
    let db = reference_log();
    db.insert_qso(&qso(
        "SP6MM/MM",
        "20230401",
        "20m",
        "CW",
        Some(0),
        None,
        LOTW,
    ))
    .unwrap();
    db
}

/// `3.5` (`A-LOW-02`): `DXCC = 0` nie jest krajem w silniku dyplomów ani w ocenie znaku.
#[test]
fn a_low_02_dxcc_zero_is_not_an_entity_of_the_engine() {
    let rows = stored(&log_with_maritime_mobile());
    assert!(
        rows.iter().any(|q| q.dxcc == Some(0)),
        "the record keeps its zero"
    );
    let mut engine = super::AwardsEngine::new();
    engine.rebuild_from_qsos(&rows);
    assert_eq!(engine.worked_dxcc_all().len(), 3);
    assert!(!engine.worked_dxcc_all().contains(&0));
    assert!(!engine.confirmed_dxcc().contains(&0));
    assert!(!engine.worked_dxcc_band().iter().any(|(d, _)| *d == 0));
    assert!(!engine.worked_dxcc_mode().iter().any(|(d, _)| *d == 0));

    let status = super::AwardsEngine::new().check_status("K9MM/MM", "20m", "CW", Some(0), None);
    assert!(!status.is_new_dxcc, "no entity is never a new entity");
    assert!(!status.is_new_band);
    assert!(!status.is_new_mode);
}

/// `3.5` (`A-LOW-02`): odczyty `agg_journal_slot` pomijają encję `0`; wiersz licznika zostaje.
#[test]
fn a_low_02_dxcc_zero_is_not_an_entity_of_the_slot_reads() {
    use crate::core::database::award_slots::AWARD_DXCC;
    let db = log_with_maritime_mobile();
    let raw: i64 = db
        .raw_conn()
        .query_row(
            "SELECT worked FROM agg_journal_slot WHERE award = 'DXCC' AND entity = '0'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(raw, 1, "the triggers are unchanged");
    let slots = db.award_slots(J, AWARD_DXCC).unwrap();
    assert!(slots.iter().all(|s| s.entity != "0"), "{slots:?}");
    assert_eq!(db.award_years(J, AWARD_DXCC).unwrap(), [2026, 2025]);
    assert_eq!(db.marathon_count(J, AWARD_DXCC, 2023).unwrap(), 0);
    assert_eq!(
        AwardViews::load(&db, J).unwrap(),
        AwardViews::load(&reference_log(), J).unwrap(),
        "a QSO without an entity changes no award view"
    );
}

/// Wstęgi i szerokości z radia nie zmieniają klasy: `CW-U` to CW, a `FM-N` i `AM-N` to fonia.
/// Dane nadawane przez SSB (`DATA-U`, `USB-D`) zostają cyfrowe.
#[test]
fn v160_2a_a_sideband_or_width_from_the_radio_keeps_the_mode_class() {
    for (class, modes) in [
        (
            0,
            &[
                "CW", "CW-U", "CW-L", "CW-R", "CWR", "CW-REV", "PCW", " cw-u ",
            ][..],
        ),
        (
            1,
            &[
                "SSB", "USB", "LSB", "AM", "AM-N", "FM", "FM-N", "fm-n", "DV",
            ],
        ),
        (
            2,
            &[
                "FT8", "RTTY", "RTTY-R", "RTTY-L", "PSK31", "DATA-U", "USB-D", "FM-D", "",
            ],
        ),
    ] {
        for mode in modes {
            assert_eq!(mode_class(mode), class, "{mode:?}");
        }
    }
}
