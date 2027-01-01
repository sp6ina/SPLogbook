// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy reguł dyplomów (`v1.6.0`, bramka 7B): przeliczenie z bazy zna te same pola co
//! liczenie na bieżąco, rejony RDA, WAC z Antarktydą, WAE i Marathon.

use super::views::AwardViews;
use super::{AwardsEngine, Sponsor, WAE_EUROPEAN_ENTITIES, WAE_EUROPEAN_EXTRA_ENTITIES};
use crate::core::database::LogDatabase;
use crate::core::qso::QsoRecord;

fn qso(call: &str, dxcc: u32) -> QsoRecord {
    let mut q = QsoRecord::new(call, "2m", "CW");
    q.dxcc = Some(dxcc);
    q.qso_date = "20260105".to_string();
    q.time_on = "120000".to_string();
    q.journal_id = Some("DEFAULT".to_string());
    q
}

fn recounted(rows: &[QsoRecord]) -> AwardsEngine {
    let db = LogDatabase::open_in_memory().unwrap();
    db.batch_insert_qsos(rows).unwrap();
    AwardsEngine::build_from_db(&db, "DEFAULT", &|| false)
        .unwrap()
        .unwrap()
        .1
}

fn rda(q: &QsoRecord) -> Vec<String> {
    let mut engine = AwardsEngine::for_journal("DEFAULT");
    engine.register_qso_record(q);
    let mut found: Vec<String> = engine.rda.keys().cloned().collect();
    found.sort();
    found
}

/// `D-04-MED-19`: przeliczenie z bazy czytało wiersz bez podemisji.
#[test]
fn v160_7b_a_recount_reads_the_submode_the_county_and_the_grids() {
    let mut q = qso("UA3ABC", 54);
    q.mode = "MFSK".to_string();
    q.submode = Some("FT4".to_string());
    q.cnty = Some("MO-12".to_string());
    q.vucc_grids = Some("KO85,KO86".to_string());
    let engine = recounted(&[q]);
    let status = engine.check_status("UA3ABC", "2m", "FT4", None, None);
    assert!(status.is_worked_b4, "FT4 is known after a recount");
    assert!(engine.worked_rda().contains("MO-12"));
    assert!(engine.worked_vucc().contains("KO85") && engine.worked_vucc().contains("KO86"));
}

/// `U2`: rejon z `CNTY`, potem ze starych miejsc; tylko kraje programu i istniejące numery.
#[test]
fn v160_7b_rda_needs_a_russian_station_and_an_existing_district() {
    let mut q = qso("UA3ABC", 54);
    q.comment = Some("via AO-91, SO-50 and RS-44".to_string());
    assert_eq!(
        rda(&q),
        Vec::<String>::new(),
        "satellites are not districts"
    );
    q.comment = Some("RDA MO-12, tnx".to_string());
    assert_eq!(rda(&q), ["MO-12"]);
    q.cnty = Some("ma-04".to_string());
    assert_eq!(rda(&q), ["MA-04"], "the county field comes first");
    q.dxcc = Some(269);
    assert_eq!(rda(&q), Vec::<String>::new());
    q.dxcc = None;
    assert_eq!(rda(&q), Vec::<String>::new());
    for country in [15, 61, 126, 151] {
        q.dxcc = Some(country);
        assert_eq!(rda(&q), ["MA-04"], "{country}");
    }
}

/// `G-05-MED-06`: wszystkie kwadraty z `VUCC_GRIDS`; tekst, który nie jest kwadratem, nie.
#[test]
fn v160_7b_vucc_counts_every_valid_square() {
    let mut q = qso("DL1ABC", 230);
    q.gridsquare = Some("JO70AA".to_string());
    q.vucc_grids = Some("JO70, JO71,JN79,JN80".to_string());
    let mut bad = qso("DL2ABC", 230);
    bad.gridsquare = Some("TEST".to_string());
    let engine = recounted(&[q, bad]);
    let mut grids: Vec<String> = engine.vucc.keys().cloned().collect();
    grids.sort();
    assert_eq!(grids, ["2m:JN79", "2m:JN80", "2m:JO70", "2m:JO71"]);
    assert_eq!(engine.vucc["2m:JO70"].counters.worked, 1);
}

/// `U1`: Antarktyda nie liczy się do WAC, ale program zna jej stan.
#[test]
fn v160_7b_antarctica_is_known_but_is_not_a_wac_continent() {
    let mut q = qso("RI1ANC", 13);
    q.continent = Some("AN".to_string());
    let worked = recounted(std::slice::from_ref(&q));
    assert_eq!(worked.worked_wac().len(), 0);
    assert!(worked.antarctica.worked().contains(&()));
    assert!(!worked.antarctica.confirmed(Sponsor::ArrlCq).contains(&()));
    q.lotw_qsl_rcvd = "Y".to_string();
    let confirmed = recounted(&[q]);
    assert!(
        confirmed
            .antarctica
            .confirmed(Sponsor::ArrlCq)
            .contains(&())
    );
}

/// `D-05-MED-01`: oficjalna lista DARC ma 73 kraje.
#[test]
fn v160_7b_the_wae_list_is_the_official_one() {
    let total = WAE_EUROPEAN_ENTITIES.len() + WAE_EUROPEAN_EXTRA_ENTITIES.len();
    assert_eq!(total, 73);
    // Bałtowie, Kosowo, Wyspy Alandzkie, Mount Athos i siedziba ONZ w Genewie są na liście.
    for listed in [52, 145, 146, 522, 5, 180, 117] {
        assert!(WAE_EUROPEAN_ENTITIES.contains(&listed), "{listed}");
    }
    // Armenia, Gruzja, Madera, Turcja i Cypr nie.
    for other in [14, 75, 256, 390, 215] {
        assert!(!WAE_EUROPEAN_ENTITIES.contains(&other), "{other}");
    }
}

/// `D-05-MED-02`: Marathon liczy też kraje listy WAE i „African Italy”.
#[test]
fn v160_7b_the_marathon_knows_the_countries_outside_the_dxcc_list() {
    let db = LogDatabase::open_in_memory().unwrap();
    let mut later = qso("I2ABC", 248);
    later.qso_date = "20270105".to_string();
    db.batch_insert_qsos(&[
        qso("IT9ABC", 248),
        qso("IH9ABC", 248),
        qso("GM3ABC", 279),
        qso("GZ3ABC", 279),
        later,
    ])
    .unwrap();
    let views = AwardViews::load(&db, "DEFAULT").unwrap();
    assert_eq!(
        views.marathon_entities[&2026].dxcc,
        ["279", "IG9", "IT9", "GM/S"]
    );
    assert_eq!(views.marathon_entities[&2027].dxcc, ["248"]);
    let score = |year| views.marathon.iter().find(|m| m.year == year).unwrap().dxcc;
    assert_eq!((score(2026), score(2027)), (4, 1));
}

/// `RD-2-MED-10`: IG9 i IH9 to nie Włochy na liście WAE.
#[test]
fn v160_7c_african_italy_is_not_in_the_wae_list() {
    for (call, expected) in [("IG9ABC", 0), ("IH9ABC", 0), ("IT9ABC", 1), ("I2ABC", 1)] {
        let mut engine = AwardsEngine::for_journal("DEFAULT");
        engine.register_qso_record(&qso(call, 248));
        assert_eq!(engine.wae_worked_count(), expected, "{call}");
    }
}

/// `RG-2-MED-03`: encja spoza DXCC ma własną listę QSO, a kraj nie pokazuje jej stacji.
#[test]
fn v160_7c_a_marathon_entity_lists_only_its_own_contacts() {
    use crate::core::awards::views::{AwardCell, AwardEntity, award_cell_ids};
    let db = LogDatabase::open_in_memory().unwrap();
    let ids = ["I1ABC", "IT9ABC", "IH9ABC"].map(|call| db.insert_qso(&qso(call, 248)).unwrap());
    let index = crate::core::log_index::LogIndex::build(&db, "DEFAULT").unwrap();
    let of = |entity: &str| {
        let cell = AwardCell {
            entity: AwardEntity::of_marathon(entity).unwrap(),
            bands: Vec::new(),
            mode_class: None,
            year: Some(2026),
        };
        award_cell_ids(&index, &cell)
    };
    assert_eq!(of("248"), [ids[0]]);
    assert_eq!(of("IT9"), [ids[1]]);
    assert_eq!(of("IG9"), [ids[2]]);
    for entity in ["4U1V", "GM/S", "JW/B", "TA1"] {
        assert_eq!(of(entity), [] as [i64; 0], "{entity}");
    }
}
