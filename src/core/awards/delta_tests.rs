// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy `v1.5.0` #6 (6B.1): `QsoDelta` + `AwardsSink` == pełna przebudowa (test właściwości
//! z ziarnem), `agg_journal_slot` == `GROUP BY`, liczniki DXCC/WAZ w RAM == `agg_journal_slot`,
//! zgodność z dawnym silnikiem (wyrocznia), wyścig przebudowy, przepełnienie bufora delt i
//! `qso_history`. Wyłącznie `tempdir` / `:memory:`.

use super::legacy_oracle::LegacyAwards;
use super::sink::{AwardsSink, REBUILD_BUFFER_LIMIT};
use super::{AwardsEngine, MemberMap, Sponsor, Tally};
use crate::core::bandplan::band_key;
use crate::core::database::{DbHandle, Journal, LogDatabase, QsoDelta, agg_group_by_sql};
use crate::core::qso::QsoRecord;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::hash::Hash;
use std::sync::{Arc, Mutex};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

const CALLS: &[&str] = &[
    "SP6INA", "SP5ABC", "SO9XYZ", "SN1A", "3Z6AA", "K1ABC", "DL1ABC", "IT9ZZZ", "4U1VIC", "TA1AA",
    "JW/LA1B", "UA3RDA", "VK2AAA", "W1AW/P", "G4ABC",
];
const BANDS: &[&str] = &["20m", "40m", "6m", "2m", "70cm", "15m", "20M"];
const MODES: &[&str] = &["CW", "SSB", "FT8", "ft8", "USB", "MFSK"];

/// Rekord ze wszystkimi polami dyplomów (bez zduplikowanych tokenów list referencji).
fn random_qso(rng: &mut Rng, journal: &str, n: u64) -> QsoRecord {
    let mut q = QsoRecord::new(*rng.pick(CALLS), *rng.pick(BANDS), *rng.pick(MODES));
    q.qso_date = match rng.below(20) {
        0 => "2026/02/30".to_string(),
        _ => format!("{}{:02}{:02}", 2020 + rng.below(7), 1 + n % 12, 1 + n % 28),
    };
    q.time_on = format!("{:02}{:02}{:02}", n % 24, (n / 24) % 60, n % 60);
    q.dxcc = [None, Some(269), Some(291), Some(54), Some(150), Some(248)][rng.below(6) as usize];
    if q.mode == "MFSK" {
        q.submode = [None, Some("FT4"), Some("JS8")][rng.below(3) as usize].map(str::to_string);
    }
    q.cnty = [None, None, Some("SP-07"), Some("hello")][rng.below(4) as usize].map(str::to_string);
    q.vucc_grids = [None, None, Some("JO81,JO82")][rng.below(3) as usize].map(str::to_string);
    q.cqz = [None, Some(15), Some(5), Some(41), Some(14)][rng.below(5) as usize];
    q.state = [None, Some("CA"), Some("DC"), Some("ma-01"), Some("XX")][rng.below(5) as usize]
        .map(str::to_string);
    q.continent =
        [None, Some("EU"), Some("na"), Some("AN")][rng.below(4) as usize].map(str::to_string);
    q.iota = [None, Some("EU-001"), Some(" oc-001 "), Some("")][rng.below(4) as usize]
        .map(str::to_string);
    q.sota_ref =
        [None, Some("SP/SZ-001"), Some("w7a/ma-001")][rng.below(3) as usize].map(str::to_string);
    q.pota_ref = [
        None,
        Some("US-0001"),
        Some("US-0001, US-0002"),
        Some("SPFF-0002"),
    ][rng.below(4) as usize]
        .map(str::to_string);
    q.pga_ref = [None, Some("WR01"), Some("kr02")][rng.below(3) as usize].map(str::to_string);
    q.wwff_ref = [None, Some("SPFF-0001"), Some("spff-0001, SPFF-0003")][rng.below(3) as usize]
        .map(str::to_string);
    q.comment = [
        None,
        Some("park SPFF-0003"),
        Some("RDA MO-12"),
        Some("hello"),
    ][rng.below(4) as usize]
        .map(str::to_string);
    q.gridsquare = [None, Some("JO81"), Some("jo82ab"), Some("KO"), Some("ŁÓDŹ")]
        [rng.below(5) as usize]
        .map(str::to_string);
    q.prop_mode = [None, Some("SAT")][rng.below(2) as usize].map(str::to_string);
    q.qsl_rcvd = rng.pick(&["N", "Y"]).to_string();
    q.lotw_qsl_rcvd = rng.pick(&["N", "Y", "V"]).to_string();
    q.eqsl_qsl_rcvd = rng.pick(&["N", "Y"]).to_string();
    q.journal_id = Some(journal.to_string());
    q
}

fn tally<K: Ord + Eq + Hash + Clone + Debug>(t: &Tally<K>) -> String {
    let sorted: BTreeMap<K, _> = t.iter().map(|(k, c)| (k.clone(), *c)).collect();
    format!("{sorted:?}")
}

fn members(m: &MemberMap) -> String {
    let sorted: BTreeMap<_, _> = m.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    format!("{sorted:?}")
}

/// Pełny stan silnika jako tekst (porównania delta == przebudowa).
fn fingerprint(e: &AwardsEngine) -> String {
    let mut wb: Vec<_> = e.worked_calls.combinations().into_iter().collect();
    wb.sort();
    [
        format!("{:?}", e.scoped_journal_id),
        tally(&e.dxcc),
        tally(&e.dxcc_band),
        tally(&e.dxcc_mode),
        tally(&e.waz),
        tally(&e.was),
        tally(&e.wac),
        tally(&e.antarctica),
        tally(&e.vucc_band),
        tally(&e.sp_districts),
        tally(&e.wae),
        tally(&e.wae_extra),
        members(&e.wpx),
        members(&e.iota),
        members(&e.vucc),
        members(&e.sota),
        members(&e.pota),
        members(&e.pga),
        members(&e.wwff),
        members(&e.rda),
        format!("{wb:?}"),
    ]
    .join("\n")
}

struct Fixture {
    _dir: tempfile::TempDir,
    handle: DbHandle,
    awards: Arc<Mutex<AwardsEngine>>,
    sink: Arc<AwardsSink>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let db = LogDatabase::open(dir.path().join("log.db")).unwrap();
    db.create_journal(&Journal {
        id: "PORT".into(),
        name: "Portable".into(),
        ..Default::default()
    })
    .unwrap();
    let handle = DbHandle::new(Arc::new(Mutex::new(db)));
    let awards = Arc::new(Mutex::new(AwardsEngine::new()));
    let sink = AwardsSink::attach(&handle.delta_hub(), Arc::clone(&awards));
    let fx = Fixture {
        _dir: dir,
        handle,
        awards,
        sink,
    };
    rebuild(&fx);
    fx
}

fn rebuild(fx: &Fixture) {
    fx.sink.begin_rebuild();
    let (seq, engine) = fx
        .handle
        .read_blocking(|db| AwardsEngine::build_from_db(db, "DEFAULT", &|| false))
        .unwrap()
        .unwrap();
    fx.sink.finish_rebuild(engine, seq).unwrap();
}

fn fresh(fx: &Fixture) -> AwardsEngine {
    fx.handle
        .read_blocking(|db| AwardsEngine::build_from_db(db, "DEFAULT", &|| false))
        .unwrap()
        .unwrap()
        .1
}

fn ids_of(fx: &Fixture, journal: &str) -> Vec<i64> {
    let journal = journal.to_string();
    fx.handle
        .read_blocking(move |db| {
            Ok(db
                .get_recent_qsos_for_journal(&journal, 100_000)?
                .into_iter()
                .filter_map(|q| q.id)
                .collect())
        })
        .unwrap()
}

/// `agg_journal_slot` jest równy `GROUP BY` po `qso_records`.
fn agg_matches_group_by(fx: &Fixture) {
    let (table, grouped) = fx
        .handle
        .read_blocking(|db| {
            let rows = |sql: &str| -> rusqlite::Result<Vec<String>> {
                let mut stmt = db.raw_conn().prepare(sql)?;
                let out = stmt.query_map([], |r| {
                    Ok(format!(
                        "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, i64>(7)?,
                        r.get::<_, i64>(8)?,
                        r.get::<_, i64>(9)?
                    ))
                })?;
                out.collect()
            };
            Ok((
                rows("SELECT * FROM agg_journal_slot ORDER BY 1, 2, 3, 4, 5, 6")?,
                rows(&format!(
                    "SELECT * FROM ({}) ORDER BY 1, 2, 3, 4, 5, 6",
                    agg_group_by_sql()
                ))?,
            ))
        })
        .unwrap();
    assert_eq!(table, grouped, "agg_journal_slot == GROUP BY");
}

/// Liczniki DXCC/WAZ w RAM (zrobione, potwierdzone ARRL/CQ, encja × pasmo) == `agg_journal_slot`.
fn ram_matches_agg(fx: &Fixture) {
    let slots: Vec<(String, String, String, i64, i64)> = fx
        .handle
        .read_blocking(|db| {
            let mut stmt = db.raw_conn().prepare(
                "SELECT award, entity, band, conf_paper, conf_lotw FROM agg_journal_slot \
                 WHERE journal_id = 'DEFAULT'",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            rows.collect()
        })
        .unwrap();
    let set = |award: &str, confirmed: bool| -> BTreeSet<u32> {
        slots
            .iter()
            .filter(|s| s.0 == award && (!confirmed || s.3 > 0 || s.4 > 0))
            .map(|s| s.1.parse().unwrap())
            .collect()
    };
    let bands: BTreeSet<(u32, String)> = slots
        .iter()
        .filter(|s| s.0 == "DXCC")
        // Agregat trzyma zapis z bazy; widoki czytają go bez względu na wielkość liter.
        .map(|s| (s.1.parse().unwrap(), band_key(&s.2).to_string()))
        .collect();
    let e = fx.awards.lock().unwrap();
    let sorted = |v: std::collections::HashSet<u32>| v.into_iter().collect::<BTreeSet<_>>();
    assert_eq!(set("DXCC", false), sorted(e.worked_dxcc_all().to_set()));
    assert_eq!(set("DXCC", true), sorted(e.confirmed_dxcc().to_set()));
    assert_eq!(set("WAZ", false), sorted(e.worked_waz().to_set()));
    assert_eq!(set("WAZ", true), sorted(e.confirmed_waz().to_set()));
    assert_eq!(
        bands,
        e.worked_dxcc_band()
            .to_set()
            .into_iter()
            .collect::<BTreeSet<_>>()
    );
}

#[test]
fn v150_awards_deltas_equal_a_full_rebuild_property() {
    for seed in [0x06B1_u64, 0x000D_E17A, 0x00A1_1AA0] {
        let fx = fixture();
        let mut rng = Rng(seed);
        let mut n = 0u64;
        for round in 0..160 {
            n += 1;
            let journal = if rng.below(5) == 0 { "PORT" } else { "DEFAULT" };
            let ids = ids_of(&fx, "DEFAULT");
            match rng.below(9) {
                0..=2 => {
                    let q = random_qso(&mut rng, journal, n);
                    fx.handle
                        .write_blocking(move |db| db.insert_qso(&q))
                        .unwrap();
                }
                3 if !ids.is_empty() => {
                    let id = *rng.pick(&ids);
                    let q = random_qso(&mut rng, "DEFAULT", n);
                    fx.handle
                        .write_blocking(move |db| db.update_qso_scoped(id, "DEFAULT", &q))
                        .unwrap();
                }
                4 if !ids.is_empty() => {
                    // Przeniesienie do innego dziennika (`update_qso` bez zakresu).
                    let id = *rng.pick(&ids);
                    let q = random_qso(&mut rng, "PORT", n);
                    fx.handle
                        .write_blocking(move |db| db.update_qso(id, &q))
                        .unwrap();
                }
                5 if !ids.is_empty() => {
                    let id = *rng.pick(&ids);
                    fx.handle
                        .write_blocking(move |db| db.delete_qso_scoped(id, "DEFAULT"))
                        .unwrap();
                }
                6 if ids.len() > 3 => {
                    let doomed: Vec<i64> = ids.iter().take(3).copied().collect();
                    fx.handle
                        .write_blocking(move |db| {
                            db.delete_multiple_qsos_scoped(&doomed, "DEFAULT")
                        })
                        .unwrap();
                }
                7 if !ids.is_empty() => {
                    // Potwierdzenie LoTW istniejącego QSO (`QsoDelta::Batch` z `qsl.rs`).
                    let id = *rng.pick(&ids);
                    fx.handle
                        .write_blocking(move |db| {
                            let q = db.get_qso_by_id(id)?.unwrap();
                            db.mark_lotw_confirmed_scoped(
                                "DEFAULT",
                                &q.callsign,
                                &q.band,
                                &q.mode,
                                &q.qso_date,
                                "20261210",
                            )
                        })
                        .unwrap();
                }
                _ => {
                    let batch: Vec<QsoRecord> = (0..=rng.below(6))
                        .map(|k| random_qso(&mut rng, journal, n * 10 + k))
                        .collect();
                    fx.handle
                        .write_blocking(move |db| db.batch_insert_qsos(&batch))
                        .unwrap();
                }
            }
            if round % 20 == 19 {
                let live = fingerprint(&fx.awards.lock().unwrap());
                assert_eq!(
                    live,
                    fingerprint(&fresh(&fx)),
                    "seed {seed:#x} round {round}"
                );
                agg_matches_group_by(&fx);
                ram_matches_agg(&fx);
            }
        }
        // Przeniesienie całego dziennika (`JournalReset`) — przebudowa daje ten sam stan.
        fx.handle
            .write_blocking(|db| {
                db.create_journal(&Journal {
                    id: "TEMP".into(),
                    name: "Temp".into(),
                    ..Default::default()
                })?;
                db.batch_insert_qsos(&[QsoRecord {
                    journal_id: Some("TEMP".into()),
                    dxcc: Some(1),
                    ..QsoRecord::new("VE3AAA", "20m", "CW")
                }])
            })
            .unwrap();
        let rx = fx.handle.delta_hub().subscribe(Box::new(|| {}));
        fx.handle
            .write_blocking(|db| {
                db.set_active_journal("DEFAULT")
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
                db.delete_journal("TEMP")
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
            })
            .unwrap();
        assert!(matches!(
            rx.try_recv().unwrap().as_ref(),
            QsoDelta::JournalReset { journal_ids, .. } if journal_ids.contains(&"DEFAULT".to_string())
        ));
        rebuild(&fx);
        assert_eq!(
            fingerprint(&fx.awards.lock().unwrap()),
            fingerprint(&fresh(&fx))
        );
        assert!(fx.awards.lock().unwrap().worked_dxcc_all().contains(&1));
        agg_matches_group_by(&fx);
        ram_matches_agg(&fx);
    }
}

/// Zamierzone różnice „znaku zrobionego wcześniej” wobec dawnego silnika (nazwa w dzienniku,
/// nazwa wspólna). Dawny silnik porównywał surowy tekst, więc QSO z radia (`USB`) nie było tą
/// samą stacją co spot i formularz (`SSB`). Poza tym `20M` to dziś to samo pasmo co `20m`
/// ([`same_names`]). Żadna inna wartość nie może się różnić.
const RENAMED_MODES: &[(&str, &str)] = &[("USB", "SSB")];

fn shared_mode_name(mode: &str) -> String {
    let mode = mode.to_uppercase();
    RENAMED_MODES
        .iter()
        .find(|(old, _)| *old == mode)
        .map_or(mode, |(_, new)| (*new).to_string())
}

/// Dziennik dla dawnego silnika: pasma i emisje pod jedną nazwą.
fn same_names(rows: &[QsoRecord]) -> Vec<QsoRecord> {
    let mut rows = rows.to_vec();
    for q in &mut rows {
        q.band = band_key(&q.band).to_string();
        q.mode = match q.submode.take() {
            Some(submode) => submode,
            None => shared_mode_name(&q.mode),
        };
    }
    rows
}

/// Zbiory wszystkich 14 programów i statusy `check_status_full` — jak dawny silnik, poza
/// [`RENAMED_MODES`].
fn compare_with_oracle(rows: &[QsoRecord], journal: &str, rng: &mut Rng) {
    let mut legacy = LegacyAwards::new();
    legacy.rebuild_for_journal(journal, &same_names(rows));
    let mut engine = AwardsEngine::for_journal(journal);
    for q in rows {
        engine.register_qso_record(q);
    }
    macro_rules! same {
        ($new:expr, $old:expr) => {
            assert_eq!($new.to_set(), $old, stringify!($old));
        };
    }
    same!(engine.worked_dxcc_all(), legacy.worked_dxcc_all);
    same!(engine.confirmed_dxcc(), legacy.confirmed_dxcc);
    same!(engine.worked_dxcc_band(), legacy.worked_dxcc_band);
    same!(engine.worked_dxcc_mode(), legacy.worked_dxcc_mode);
    same!(engine.worked_waz(), legacy.worked_waz);
    same!(engine.confirmed_waz(), legacy.confirmed_waz);
    same!(engine.worked_was(), legacy.worked_was);
    same!(engine.confirmed_was(), legacy.confirmed_was);
    same!(engine.worked_wac(), legacy.worked_wac);
    same!(engine.confirmed_wac(), legacy.confirmed_wac);
    same!(engine.worked_vucc_band(), legacy.worked_vucc_band);
    same!(engine.worked_sp_districts(), legacy.worked_sp_districts);
    same!(
        engine.confirmed_sp_districts(),
        legacy.confirmed_sp_districts
    );
    same!(engine.worked_wae(), legacy.worked_wae);
    same!(engine.confirmed_wae(), legacy.confirmed_wae);
    same!(engine.worked_wae_extra(), legacy.worked_wae_extra);
    same!(engine.confirmed_wae_extra(), legacy.confirmed_wae_extra);
    let worked_calls: std::collections::HashSet<(String, String, String)> = legacy
        .worked_calls
        .iter()
        .map(|(call, band, mode)| (call.clone(), band.clone(), shared_mode_name(mode)))
        .collect();
    assert_eq!(engine.worked_calls.combinations(), worked_calls);
    let keys = |m: &MemberMap| m.keys().cloned().collect::<std::collections::HashSet<_>>();
    assert_eq!(keys(&engine.wpx), legacy.worked_wpx);
    assert_eq!(keys(&engine.iota), legacy.worked_iota);
    assert_eq!(keys(&engine.sota), legacy.worked_sota);
    assert_eq!(keys(&engine.pota), legacy.worked_pota);
    assert_eq!(keys(&engine.pga), legacy.worked_pga);
    assert_eq!(keys(&engine.wwff), legacy.worked_wwff);
    assert_eq!(keys(&engine.rda), legacy.worked_rda);
    let grids: std::collections::HashSet<String> = engine
        .vucc
        .keys()
        .map(|k| k.split_once(':').map_or(k.clone(), |(_, g)| g.to_string()))
        .collect();
    assert_eq!(grids, legacy.worked_vucc);
    assert_eq!(engine.worked_vucc().len(), legacy.worked_vucc.len());
    assert_eq!(engine.confirmed_wwff().len(), legacy.confirmed_wwff.len());
    assert_eq!(engine.confirmed_rda().len(), legacy.confirmed_rda.len());
    // Szczegóły: te same klucze, liczba QSO i potwierdzenie według polityki programu.
    for (new, old, sponsor) in [
        (&engine.wpx, &legacy.details_wpx, Sponsor::ArrlCq),
        (&engine.iota, &legacy.details_iota, Sponsor::ArrlCq),
        (&engine.vucc, &legacy.details_vucc, Sponsor::ArrlCq),
        (&engine.sota, &legacy.details_sota, Sponsor::Any),
        (&engine.pota, &legacy.details_pota, Sponsor::Any),
        (&engine.pga, &legacy.details_pga, Sponsor::Any),
        (&engine.wwff, &legacy.details_wwff, Sponsor::Any),
        (&engine.rda, &legacy.details_rda, Sponsor::Any),
    ] {
        assert_eq!(new.len(), old.len());
        for (key, list) in old {
            let m = &new[key];
            assert_eq!(m.counters.worked as usize, list.len(), "{key}");
            assert_eq!(
                m.counters.confirmed(sponsor),
                list.iter().any(|r| r.is_confirmed),
                "{key}"
            );
        }
    }
    for _ in 0..400 {
        let n = rng.below(1000);
        let q = random_qso(rng, journal, n);
        let named = same_names(std::slice::from_ref(&q)).remove(0);
        let expected = legacy.check_status_full(
            &q.callsign,
            &named.band,
            &named.mode,
            q.dxcc,
            q.pga_ref.as_deref(),
            q.cqz,
            q.state.as_deref(),
            q.continent.as_deref(),
            q.iota.as_deref(),
        );
        assert_eq!(engine.status_of(&q), expected, "{q:?}");
    }
}

#[test]
fn v150_counters_match_the_legacy_engine() {
    let sizes: Vec<u64> = match std::env::var("SPLOG_RUN_AWARDS_ORACLE").as_deref() {
        Ok("1") => vec![50_000],
        _ => vec![2_000],
    };
    for size in sizes {
        let mut rng = Rng(0x000B_AC1E);
        let rows: Vec<QsoRecord> = (0..size)
            .map(|n| {
                let mut q = random_qso(&mut rng, "DEFAULT", n);
                q.id = Some(i64::try_from(n).unwrap() + 1);
                q
            })
            .collect();
        compare_with_oracle(&rows, "DEFAULT", &mut rng);
    }
}

/// „Znak zrobiony wcześniej” zna jedną nazwę emisji: wstęgi i szerokości z radia oraz `SUBMODE`
/// z ADIF. Odjęcie rekordu jest nadal dokładną odwrotnością dodania.
#[test]
fn v160_2a_worked_before_uses_one_name_of_the_mode() {
    let mut engine = AwardsEngine::for_journal("DEFAULT");
    let qso = |mode: &str, submode: Option<&str>| {
        let mut q = QsoRecord::new("SP6INA", "20m", "CW");
        q.mode = mode.to_string();
        q.submode = submode.map(str::to_string);
        q.journal_id = Some("DEFAULT".to_string());
        q
    };
    for (mode, submode, same, other) in [
        ("USB", None, &["SSB", "LSB", "usb"][..], "FM"),
        ("CW-U", None, &["CW", "CW-R", "cw"], "SSB"),
        ("PSK", Some("PSK31"), &["PSK31", "BPSK31"], "PSK63"),
        ("MFSK", Some("FT4"), &["FT4", "ft4"], "JS8"),
        ("FM-N", None, &["FM"], "AM"),
    ] {
        let record = qso(mode, submode);
        engine.register_qso_record(&record);
        for name in same {
            let status = engine.check_status("sp6ina", "20m", name, None, None);
            assert!(status.is_worked_b4, "{mode} {submode:?} is {name}");
        }
        let status = engine.check_status("SP6INA", "20m", other, None, None);
        assert!(!status.is_worked_b4, "{mode} {submode:?} is not {other}");
        engine.unregister_qso_record(&record);
        assert!(engine.worked_calls.is_empty());
    }
}

#[test]
fn v150_register_then_unregister_is_exactly_empty() {
    let mut rng = Rng(0x00E1);
    let mut engine = AwardsEngine::for_journal("DEFAULT");
    let rows: Vec<QsoRecord> = (0..500)
        .map(|n| {
            let mut q = random_qso(&mut rng, "DEFAULT", n);
            q.id = Some(i64::try_from(n).unwrap() + 1);
            q
        })
        .collect();
    let empty = fingerprint(&engine);
    for q in &rows {
        engine.register_qso_record(q);
    }
    assert_ne!(fingerprint(&engine), empty);
    for q in rows.iter().rev() {
        engine.unregister_qso_record(q);
    }
    assert_eq!(
        fingerprint(&engine),
        empty,
        "each slot grew by at most one per QSO"
    );
    // Okręg SP: jedno QSO = +1, potwierdzenie dowolnym kanałem.
    let mut q = QsoRecord::new("SP6INA", "20m", "CW");
    q.eqsl_qsl_rcvd = "Y".into();
    engine.register_qso_record(&q);
    assert_eq!(engine.sp_districts.get("SP6").unwrap().worked, 1);
    assert!(engine.confirmed_sp_districts().contains("SP6"));
}

#[test]
fn v150_newest_member_is_the_latest_qso() {
    let mut engine = AwardsEngine::for_journal("DEFAULT");
    for (id, date) in [(1, "20260101"), (2, "20260301"), (3, "20260201")] {
        let mut q = QsoRecord::new("SP6INA", "20m", "CW");
        q.id = Some(id);
        q.qso_date = date.into();
        q.time_on = "1200".into();
        q.iota = Some("EU-001".into());
        engine.register_qso_record(&q);
    }
    assert_eq!(engine.iota["EU-001"].newest().map(|(_, id)| id), Some(2));
}

#[test]
fn v150_rebuild_replays_deltas_committed_after_the_snapshot() {
    let fx = fixture();
    let seed: Vec<QsoRecord> = (0..300)
        .map(|n| QsoRecord {
            dxcc: Some(269),
            qso_date: format!("2026{:02}{:02}", 1 + n % 12, 1 + n % 28),
            time_on: format!("{:02}{:02}00", n % 24, n % 60),
            journal_id: Some("DEFAULT".into()),
            ..QsoRecord::new(format!("SP{n}SEED"), "20m", "CW")
        })
        .collect();
    fx.handle
        .write_blocking(move |db| db.batch_insert_qsos(&seed))
        .unwrap();
    rebuild(&fx);
    // Przebudowa: migawka (seq S) otwarta, zanim inne zapisy się zatwierdzą.
    fx.sink.begin_rebuild();
    let (snapshot_tx, snapshot_rx) = std::sync::mpsc::channel();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let reader = fx.handle.clone();
    let builder = std::thread::spawn(move || {
        reader
            .read_blocking(move |db| {
                db.read_snapshot(|db| {
                    let seq = db.history_seq()?;
                    snapshot_tx.send(seq).unwrap();
                    go_rx.recv().unwrap();
                    let mut engine = AwardsEngine::for_journal("DEFAULT");
                    db.for_each_award_row("DEFAULT", |q| {
                        engine.register_qso_record(&q);
                        std::ops::ControlFlow::Continue(())
                    })?;
                    Ok((seq, engine))
                })
            })
            .unwrap()
    });
    let snapshot = snapshot_rx.recv().unwrap();
    // Zapisy w trakcie przebudowy: wstawienie, edycja, usunięcie.
    let ids = ids_of(&fx, "DEFAULT");
    fx.handle
        .write_blocking(|db| {
            db.insert_qso(&QsoRecord {
                dxcc: Some(230),
                ..QsoRecord::new("DL1RACE", "40m", "SSB")
            })
        })
        .unwrap();
    let (edit, gone) = (ids[0], ids[1]);
    fx.handle
        .write_blocking(move |db| {
            let mut q = db.get_qso_by_id(edit)?.unwrap();
            q.dxcc = Some(150);
            db.update_qso_scoped(edit, "DEFAULT", &q)?;
            db.delete_qso_scoped(gone, "DEFAULT")
        })
        .unwrap();
    go_tx.send(()).unwrap();
    let (seq, engine) = builder.join().unwrap();
    assert_eq!(seq, snapshot);
    assert!(
        !engine.worked_dxcc_all().contains(&230),
        "the snapshot does not see the later commits"
    );
    fx.sink.finish_rebuild(engine, seq).unwrap();
    assert_eq!(
        fingerprint(&fx.awards.lock().unwrap()),
        fingerprint(&fresh(&fx)),
        "deltas with seq > S replayed once: no duplicates, nothing lost"
    );
}

#[test]
fn v150_rebuild_buffer_overflow_discards_the_result() {
    let fx = fixture();
    fx.sink.begin_rebuild();
    let (seq, engine) = fx
        .handle
        .read_blocking(|db| AwardsEngine::build_from_db(db, "DEFAULT", &|| false))
        .unwrap()
        .unwrap();
    for n in 0..=REBUILD_BUFFER_LIMIT {
        let q = QsoRecord {
            journal_id: Some("DEFAULT".into()),
            time_on: format!("{:06}", n % 235_959),
            ..QsoRecord::new(format!("SP{n}OVF"), "20m", "CW")
        };
        fx.handle
            .write_blocking(move |db| db.insert_qso(&q))
            .unwrap();
    }
    assert!(fx.sink.finish_rebuild(engine, seq).is_err(), "overflow");
    // Silnik bieżący nadal ma wszystkie delty (stosowane od razu), a nowa przebudowa się udaje.
    rebuild(&fx);
    assert_eq!(
        fingerprint(&fx.awards.lock().unwrap()),
        fingerprint(&fresh(&fx))
    );
}

/// `10B.1b` (`B-02`): operacja masowa (`JournalReset`) zatwierdzona w trakcie przebudowy
/// odrzuca wynik (jak przepełnienie) — przebudowa rusza z nowej migawki i nie gubi rekordów;
/// `JournalReset` innego dziennika nie unieważnia przebudowy.
#[test]
fn b_02_journal_reset_during_a_rebuild_discards_the_result() {
    use crate::core::database::delta::BATCH_DELTA_LIMIT;
    let fx = fixture();
    let batch = |journal: &str, tag: &str| -> Vec<QsoRecord> {
        (0..=BATCH_DELTA_LIMIT)
            .map(|n| QsoRecord {
                journal_id: Some(journal.into()),
                dxcc: Some(1 + (n % 300) as u32),
                time_on: format!("{:06}", n % 235_959),
                ..QsoRecord::new(format!("SP{n}{tag}"), "20m", "CW")
            })
            .collect()
    };
    // `JournalReset` innego dziennika — wynik przebudowy DEFAULT jest aktualny.
    fx.sink.begin_rebuild();
    let (seq, engine) = fx
        .handle
        .read_blocking(|db| AwardsEngine::build_from_db(db, "DEFAULT", &|| false))
        .unwrap()
        .unwrap();
    let other = batch("PORT", "P");
    fx.handle
        .write_blocking(move |db| db.batch_insert_qsos(&other))
        .unwrap();
    assert!(fx.sink.finish_rebuild(engine, seq).is_ok());

    // `JournalReset` tego dziennika w trakcie przebudowy — wynik odrzucony.
    fx.sink.begin_rebuild();
    let (seq, engine) = fx
        .handle
        .read_blocking(|db| AwardsEngine::build_from_db(db, "DEFAULT", &|| false))
        .unwrap()
        .unwrap();
    let mass = batch("DEFAULT", "M");
    fx.handle
        .write_blocking(move |db| db.batch_insert_qsos(&mass))
        .unwrap();
    assert!(
        fx.sink.finish_rebuild(engine, seq).is_err(),
        "a mass operation during the rebuild invalidates the snapshot"
    );
    rebuild(&fx);
    assert_eq!(
        fingerprint(&fx.awards.lock().unwrap()),
        fingerprint(&fresh(&fx))
    );
}

#[test]
fn v150_history_is_atomic_with_the_qso_write() {
    let db = LogDatabase::open_in_memory().unwrap();
    let handle = DbHandle::new(Arc::new(Mutex::new(db)));
    let rx = handle.delta_hub().subscribe(Box::new(|| {}));
    // Wycofana transakcja: ani wiersza historii, ani delty.
    handle
        .write_blocking(|db| {
            db.raw_conn().execute_batch("BEGIN")?;
            db.insert_qso(&QsoRecord::new("SP1ROLL", "20m", "CW"))?;
            db.raw_conn().execute_batch("ROLLBACK")?;
            Ok(())
        })
        .unwrap();
    assert_eq!(handle.read_blocking(LogDatabase::history_len).unwrap(), 0);
    assert!(rx.try_recv().is_err(), "no delta for a rolled-back write");
    // Zatwierdzona transakcja wywołującego: delta po zadaniu.
    handle
        .write_blocking(|db| {
            db.raw_conn().execute_batch("BEGIN")?;
            db.insert_qso(&QsoRecord::new("SP1KEEP", "20m", "CW"))?;
            db.raw_conn().execute_batch("COMMIT")?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        rx.try_recv().unwrap().as_ref(),
        QsoDelta::Single { .. }
    ));
    // Pełne migawki JSON z `qso_extra`; edycja ma obie.
    let mut q = QsoRecord::new("SP1JSON", "20m", "CW");
    q.extra_fields = vec![("MY_FIELD".into(), "value-1".into())];
    let id = handle.write_blocking(move |db| db.insert_qso(&q)).unwrap();
    handle
        .write_blocking(move |db| {
            let mut q = db.get_qso_by_id(id)?.unwrap();
            q.comment = Some("edited".into());
            db.update_qso(id, &q)
        })
        .unwrap();
    let rows = handle.read_blocking(|db| db.history_rows(0)).unwrap();
    let ops: Vec<&str> = rows.iter().map(|r| r.3.as_str()).collect();
    assert_eq!(ops, ["I", "I", "U"]);
    let (_, _, qso_id, _, before, after, origin) = &rows[2];
    assert_eq!(*qso_id, id);
    assert!(
        before.as_deref().unwrap().contains("value-1"),
        "qso_extra in JSON"
    );
    assert!(after.as_deref().unwrap().contains("edited"));
    assert_eq!(origin, "app");
    // Import partią: jeden wiersz `B` z zakresami i licznikiem.
    let batch: Vec<QsoRecord> = (0..5)
        .map(|n| QsoRecord::new(format!("SP{n}BAT"), "20m", "CW"))
        .collect();
    handle
        .write_blocking(move |db| {
            db.with_origin(crate::core::database::ChangeOrigin::Import, |db| {
                db.batch_insert_qsos(&batch)
            })
        })
        .unwrap();
    let rows = handle.read_blocking(|db| db.history_rows(0)).unwrap();
    let last = rows.last().unwrap();
    assert_eq!(last.3, "B");
    assert!(last.5.as_deref().unwrap().contains("\"count\":5"));
    assert!(last.5.as_deref().unwrap().contains("ranges"));
    assert_eq!(last.6, "import");
}

#[test]
fn v150_history_retention_is_chunked_and_bounded() {
    let db = LogDatabase::open_in_memory().unwrap();
    let rows: Vec<QsoRecord> = (0..50)
        .map(|n| QsoRecord::new(format!("SP{n}RET"), "20m", "CW"))
        .collect();
    for q in &rows {
        db.insert_qso(q).unwrap();
    }
    assert_eq!(db.history_len().unwrap(), 50);
    // Wiek: 10 najstarszych wierszy sprzed 200 dni.
    db.raw_conn()
        .execute("UPDATE qso_history SET at_utc = 0 WHERE seq <= 10", [])
        .unwrap();
    let removed = db
        .prune_history(1_000, 180 * 86_400, std::time::Duration::from_secs(1))
        .unwrap();
    assert_eq!(removed, 10);
    // Liczba: zostaje ostatnie 25.
    let removed = db
        .prune_history(25, 180 * 86_400, std::time::Duration::from_secs(1))
        .unwrap();
    assert_eq!(removed, 15);
    assert_eq!(db.history_len().unwrap(), 25);
    // Budżet czasu 0: nic się nie dzieje.
    assert_eq!(
        db.prune_history(1, 180 * 86_400, std::time::Duration::ZERO)
            .unwrap(),
        0
    );
}

#[test]
fn v150_sink_ignores_other_journals() {
    let fx = fixture();
    let before = fingerprint(&fx.awards.lock().unwrap());
    fx.handle
        .write_blocking(|db| {
            db.insert_qso(&QsoRecord {
                journal_id: Some("PORT".into()),
                dxcc: Some(1),
                ..QsoRecord::new("VE3PORT", "20m", "CW")
            })
        })
        .unwrap();
    assert_eq!(
        fingerprint(&fx.awards.lock().unwrap()),
        before,
        "a write to another journal never touches the active counters (DATA-005)"
    );
}
