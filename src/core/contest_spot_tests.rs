// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy statusu spotu w zawodach (`v1.6.0` `1C.3`). Pliki krajów są syntetyczne, bez sieci i
//! profilu użytkownika.

use super::*;
use crate::core::contest_rules::{RULES, calculate_score};
use crate::core::contest_session::cabrillo_id_for;
use crate::core::prefix::PrefixMatcher;

const DAT: &str = "\
Poland:                   15:  28:  EU:   52.00:   -19.00:    -1.0:  SP:
    SP,SQ,SN;
Germany:                  14:  28:  EU:   51.00:   -10.00:    -1.0:  DL:
    DA,DF,DK,DL;
Liechtenstein:            14:  28:  EU:   47.00:    -9.00:    -1.0:  HB0:
    HB0;
Switzerland:              14:  28:  EU:   47.00:    -8.00:    -1.0:  HB:
    HB9;
Spain:                    14:  37:  EU:   40.00:     4.00:    -1.0:  EA:
    EA;
Ukraine:                  16:  29:  EU:   50.00:   -30.00:    -2.0:  UR:
    UR,UT,=UT1EXC(15);
Japan:                    25:  45:  AS:   36.00:  -138.00:    -9.0:  JA:
    JA;
United States:             5:   8:  NA:   38.00:    98.00:     5.0:  K:
    K,W,K6(3)[6],W0(4)[7];
Canada:                    5:   9:  NA:   45.00:    80.00:     5.0:  VE:
    VE,VE3(4)[4];
";
const CSV: &str = "\
SP,Poland,269,EU,15,28,52.00,-19.00,-1.0,SP SQ SN;
DL,Germany,230,EU,14,28,51.00,-10.00,-1.0,DA DF DK DL;
HB0,Liechtenstein,251,EU,14,28,47.00,-9.00,-1.0,HB0;
HB,Switzerland,287,EU,14,28,47.00,-8.00,-1.0,HB9;
EA,Spain,281,EU,14,37,40.00,4.00,-1.0,EA;
UR,Ukraine,288,EU,16,29,50.00,-30.00,-2.0,UR UT;
JA,Japan,339,AS,25,45,36.00,-138.00,-9.0,JA;
K,United States,291,NA,5,8,38.00,98.00,5.0,K W;
VE,Canada,1,NA,5,9,45.00,80.00,5.0,VE;
";

fn countries() -> PrefixMatcher {
    let dir = tempfile::tempdir().unwrap();
    let (dat, csv) = (dir.path().join("cty.dat"), dir.path().join("cty.csv"));
    std::fs::write(&dat, DAT).unwrap();
    std::fs::write(&csv, CSV).unwrap();
    PrefixMatcher::load_from_country_files(&dat, Some(&csv))
        .unwrap()
        .0
}

/// Sesja zawodów z własną stacją i QSO dopisywanymi jak w programie.
struct Contest {
    matcher: PrefixMatcher,
    snapshot: ContestSnapshot,
    log: Vec<QsoRecord>,
}

const START: i64 = 1_795_824_000; // 2026-11-28 00:00 UTC

impl Contest {
    fn new(name: &str, own_call: &str) -> Self {
        Self::custom(name, own_call, false)
    }

    fn custom(name: &str, own_call: &str, custom: bool) -> Self {
        let matcher = countries();
        let own = matcher.lookup(own_call).unwrap();
        let own = OwnStation {
            dxcc: own.dxcc,
            cq_zone: own.cqz as u8,
            itu_zone: own.ituz,
            continent: own.continent,
        };
        let session = ContestSession::start(name, "DEFAULT", "#".into(), START);
        let scope = ContestScope::new(&session, custom, own, Arc::new(matcher.country_zones()));
        Self {
            matcher,
            snapshot: ContestSnapshot::new(scope, &[]),
            log: Vec::new(),
        }
    }

    /// Ta sama sesja bez QSO.
    fn clear(&mut self) {
        self.log.clear();
        self.snapshot = ContestSnapshot::new(self.snapshot.scope().clone(), &[]);
    }

    /// QSO sesji numer `n` (minuta zawodów) z wymianą `exchange`, uzupełnione jak przy zapisie.
    fn qso(&self, n: i64, call: &str, band: &str, mode: &str, exchange: &str) -> QsoRecord {
        let mut q = QsoRecord::new(call, band, mode);
        q.id = Some(n + 1);
        q.journal_id = Some("DEFAULT".into());
        q.qso_date = "20261128".into();
        q.time_on = format!("{:02}{:02}00", n / 60, n % 60);
        q.contest_id = Some(cabrillo_id_for(
            &self.snapshot.scope().session().contest_name,
        ));
        if !exchange.is_empty() {
            q.srx_string = Some(exchange.into());
            q.cqz = exchange.parse().ok().filter(|z| (1..=40).contains(z));
        }
        if let Some(info) = self.matcher.lookup(call) {
            q.dxcc = Some(info.dxcc);
            q.continent = Some(info.continent);
            q.cqz = q.cqz.or(Some(info.cqz));
            q.ituz = Some(info.ituz);
        }
        q
    }

    fn work(&mut self, call: &str, band: &str, mode: &str, exchange: &str) -> QsoRecord {
        let q = self.qso(self.log.len() as i64, call, band, mode, exchange);
        self.log.push(q.clone());
        self.change(&QsoChange::Inserted(Box::new(q.clone())));
        q
    }

    /// Nakłada zmianę i zwraca, od czego zależne statusy mogły się zmienić.
    fn change(&mut self, change: &QsoChange) -> HashSet<u64> {
        let mut touched = HashSet::new();
        assert!(self.snapshot.apply(change, &mut touched).unwrap());
        touched
    }

    fn assess(&self, call: &str, band: &str, mode: Option<&str>) -> ContestAssessment {
        let country = self.matcher.lookup(call);
        self.snapshot.assess(&ContestSpot {
            call,
            band,
            mode,
            country: country.as_ref(),
        })
    }

    fn need(&self, call: &str, band: &str, mode: &str) -> ContestNeed {
        self.assess(call, band, Some(mode)).need
    }
}

fn mults(assessment: &ContestAssessment) -> Vec<(MultType, &str)> {
    let new = assessment.new_mults.iter();
    new.map(|m| (m.kind, m.value.as_str())).collect()
}

fn possible(assessment: &ContestAssessment) -> Vec<(MultType, Option<&str>, Uncertainty)> {
    let possible = assessment.possible.iter();
    possible
        .map(|p| (p.kind, p.guess.as_deref(), p.why))
        .collect()
}

use ContestNeed::{DoubleMult, Dupe, Mult, NewQso, PossibleMult as Possible};
use MultType::{
    Canton, Country, CqZone, Dok, IaruHq, ItuZone, LicenceYear, Oblast, Prefix, SpanishProvince,
    UsStateOrProvince, Voivodeship,
};

const CQ_WW: &str = "CQ World Wide DX Contest (CW)";

#[test]
fn v160_1c3_cq_ww_counts_the_country_and_the_zone() {
    let mut contest = Contest::new(CQ_WW, "SP6INA");
    // Niemcy leżą w jednej strefie, więc strefa ze znaku jest pewna.
    let double = contest.assess("DL1ABC", "20m", Some("CW"));
    assert_eq!(double.need, DoubleMult);
    assert_eq!(mults(&double), [(CqZone, "14"), (Country, "D230")]);
    assert_eq!(double.possible, []);

    contest.work("DL1ABC", "20m", "CW", "14");
    assert_eq!(contest.need("DL1ABC", "20m", "CW"), Dupe);
    assert_eq!(contest.need("DL2XYZ", "20m", "CW"), NewQso);
    // Ta sama strefa, nowy kraj; na innym paśmie oba mnożniki są znowu nowe.
    let country = contest.assess("EA3AA", "20m", Some("CW"));
    assert_eq!(country.need, Mult);
    assert_eq!(mults(&country), [(Country, "D281")]);
    assert_eq!(contest.need("DL2XYZ", "40m", "CW"), DoubleMult);
}

#[test]
fn v160_1c3_cq_ww_own_country_is_a_multiplier_without_points() {
    let mut contest = Contest::new(CQ_WW, "SP6INA");
    assert_eq!(contest.need("SP1AA", "20m", "CW"), DoubleMult);
    contest.work("SP1AA", "20m", "CW", "15");
    // Bez punktów i bez mnożnika: nie ma po co wołać.
    let own = contest.assess("SP2BB", "20m", Some("CW"));
    assert_eq!(own.need, ContestNeed::NotCounted);
    assert_eq!(own.not_counted, Some(NotCounted::Station));
}

#[test]
fn v160_1c3_zone_of_a_country_with_several_zones_is_never_certain() {
    let mut contest = Contest::new(CQ_WW, "SP6INA");
    let usa = contest.assess("K1ABC", "20m", Some("CW"));
    assert_eq!(usa.need, Mult, "only the country is certain");
    assert_eq!(mults(&usa), [(Country, "D291")]);
    assert_eq!(
        possible(&usa),
        [(CqZone, Some("05"), Uncertainty::SeveralZones)]
    );
    contest.work("K1ABC", "20m", "CW", "5");
    // Kraj zrobiony, a strefy 3 i 4 nie: każda stacja z USA może w nich być.
    let other = contest.assess("W2AA", "20m", Some("CW"));
    assert_eq!(other.need, Possible);
    assert_eq!(other.possible[0].missing, ["03", "04"]);
    contest.work("K6AA", "20m", "CW", "3");
    contest.work("W0AA", "20m", "CW", "4");
    assert_eq!(contest.need("W2AA", "20m", "CW"), NewQso);
    // Ukraina ma w pliku krajów znak z innej strefy, więc i tu strefa nie jest pewna.
    let ukraine = contest.assess("UR5AA", "20m", Some("CW"));
    assert_eq!(mults(&ukraine), [(Country, "D288")]);
    assert_eq!(ukraine.need, Mult);
}

#[test]
fn v160_1c3_exchange_received_in_this_session_makes_the_zone_certain() {
    let mut contest = Contest::new(CQ_WW, "SP6INA");
    contest.work("W2AA", "20m", "CW", "4");
    let on_40m = contest.assess("W2AA", "40m", Some("CW"));
    assert_eq!(on_40m.need, DoubleMult);
    assert_eq!(mults(&on_40m), [(CqZone, "04"), (Country, "D291")]);
    // Strefa uzupełniona ze znaku przy zapisie bez wymiany niczego nie potwierdza.
    contest.work("W3BB", "20m", "CW", "");
    let guessed = contest.assess("W3BB", "40m", Some("CW"));
    assert_eq!(mults(&guessed), [(Country, "D291")]);
    assert_eq!(guessed.need, Mult);
}

#[test]
fn v160_1c3_cq_ww_ignores_the_mode_in_the_dupe_key_and_rejects_other_modes() {
    let mut contest = Contest::new(CQ_WW, "SP6INA");
    contest.work("DL1ABC", "20m", "CW", "14");
    assert_eq!(contest.assess("DL1ABC", "20m", None).need, Dupe);
    let ssb = contest.assess("DL1ABC", "40m", Some("SSB"));
    assert_eq!(ssb.not_counted, Some(NotCounted::Mode));
    let warc = contest.assess("DL1ABC", "30m", Some("CW"));
    assert_eq!(warc.not_counted, Some(NotCounted::Band));
    assert_eq!(warc.need, ContestNeed::NotCounted);
}

#[test]
fn v160_1c3_wpx_prefix_counts_once_in_the_whole_contest() {
    let mut contest = Contest::new("CQ WPX Contest (CW)", "SP6INA");
    let new = contest.assess("DL1ABC", "20m", Some("CW"));
    assert_eq!((new.need, mults(&new)), (Mult, vec![(Prefix, "DL1")]));
    contest.work("DL1ABC", "20m", "CW", "001");
    assert_eq!(contest.need("DL1XYZ", "40m", "CW"), NewQso);
    assert_eq!(contest.need("DL2AA", "40m", "CW"), Mult);
    // Własny kraj daje w WPX punkt, więc to zwykłe QSO.
    contest.work("SP1AA", "20m", "CW", "002");
    assert_eq!(contest.need("SP1BB", "20m", "CW"), NewQso);
}

#[test]
fn v160_1c3_sp_dx_from_poland_counts_countries_and_skips_polish_stations() {
    let mut contest = Contest::new("SP DX Contest", "SP6INA");
    let polish = contest.assess("SP1AA", "20m", Some("CW"));
    assert_eq!(polish.not_counted, Some(NotCounted::Station));
    assert_eq!(contest.need("DL1ABC", "20m", "CW"), Mult);
    contest.work("DL1ABC", "20m", "CW", "001");
    // Klucz duplikatu zawiera emisję: fonia to następne QSO, już bez mnożnika.
    assert_eq!(contest.need("DL1ABC", "20m", "CW"), Dupe);
    assert_eq!(contest.need("DL1ABC", "20m", "SSB"), NewQso);
    assert_eq!(contest.assess("DL1ABC", "20m", None).need, NewQso);
}

#[test]
fn v160_1c3_sp_dx_from_abroad_waits_for_the_voivodeship() {
    let mut contest = Contest::new("SP DX Contest", "DL1ABC");
    assert_eq!(
        contest.need("EA3AA", "20m", "CW"),
        ContestNeed::NotCounted,
        "only Polish stations count"
    );
    let spot = contest.assess("SP1AA", "20m", Some("CW"));
    assert_eq!(spot.need, Possible);
    let unknown = [(Voivodeship, None, Uncertainty::ExchangeOnly)];
    assert_eq!(possible(&spot), unknown);
    contest.work("SP1AA", "20m", "CW", "Z");
    let on_40m = contest.assess("SP1AA", "40m", Some("CW"));
    assert_eq!(
        (on_40m.need, mults(&on_40m)),
        (Mult, vec![(Voivodeship, "Z")])
    );
    // Komplet 16 województw na 20 m: następna stacja nie da już mnożnika.
    let codes = "BCDFGJKLMOPRSUW";
    for (n, code) in codes.chars().enumerate() {
        assert_eq!(
            contest.need("SQ9ZZ", "20m", "CW"),
            Possible,
            "before {code}"
        );
        contest.work(
            &format!("SP2{}A", (b'A' + n as u8) as char),
            "20m",
            "CW",
            &code.to_string(),
        );
    }
    assert_eq!(contest.need("SQ9ZZ", "20m", "CW"), NewQso);
    assert_eq!(contest.need("SQ9ZZ", "40m", "CW"), Possible);
}

#[test]
fn v160_1c3_wag_counts_countries_from_germany_and_doks_from_abroad() {
    let german = Contest::new("Worked All Germany", "DL1ABC");
    let own = german.assess("DL2AA", "20m", Some("CW"));
    assert_eq!((own.need, mults(&own)), (Mult, vec![(Country, "D230")]));

    let mut abroad = Contest::new("Worked All Germany", "SP6INA");
    assert_eq!(abroad.need("EA3AA", "20m", "CW"), ContestNeed::NotCounted);
    let dok = [(Dok, None, Uncertainty::ExchangeOnly)];
    assert_eq!(possible(&abroad.assess("DL1ABC", "20m", Some("CW"))), dok);
    abroad.work("DL1ABC", "20m", "CW", "B01");
    let known = abroad.assess("DL1ABC", "40m", Some("CW"));
    assert_eq!((known.need, mults(&known)), (Mult, vec![(Dok, "B")]));
}

/// `D-05-MED-04`: w WAG mnożnik liczy się raz w CW i raz w SSB. Bez znanej emisji jest pewny tylko
/// wtedy, gdy brakuje go w obu.
#[test]
fn v160_7b_wag_counts_a_multiplier_once_in_each_mode() {
    let mut contest = Contest::new("Worked All Germany", "SP6INA");
    contest.work("DL1ABC", "20m", "CW", "B01");
    let unsure = contest.assess("DL1ABC", "20m", None);
    let expected = [(Dok, Some("B"), Uncertainty::UnknownMode)];
    assert_eq!((unsure.need, mults(&unsure)), (Possible, Vec::new()));
    assert_eq!(possible(&unsure), expected);
    let phone = contest.assess("DL1ABC", "20m", Some("SSB"));
    assert_eq!((phone.need, mults(&phone)), (Mult, vec![(Dok, "B")]));
    assert_eq!(contest.need("DL1ABC", "40m", "CW"), Mult);
    contest.work("DL1ABC", "20m", "SSB", "B01");
    assert_eq!(contest.need("DL1ABC", "20m", "SSB"), ContestNeed::Dupe);
}

#[test]
fn v160_1c3_arrl_dx_counts_countries_from_the_usa_and_states_from_abroad() {
    let usa = Contest::new("ARRL International DX (CW)", "K1ABC");
    let dx = usa.assess("DL1ABC", "20m", Some("CW"));
    assert_eq!((dx.need, mults(&dx)), (Mult, vec![(Country, "D230")]));
    assert_eq!(usa.need("VE3AA", "20m", "CW"), ContestNeed::NotCounted);

    let abroad = Contest::new("ARRL International DX (CW)", "SP6INA");
    assert_eq!(abroad.need("DL1ABC", "20m", "CW"), ContestNeed::NotCounted);
    let state = [(UsStateOrProvince, None, Uncertainty::ExchangeOnly)];
    let spot = abroad.assess("K1ABC", "20m", Some("CW"));
    assert_eq!(
        (spot.need, possible(&spot).as_slice()),
        (Possible, &state[..])
    );
}

#[test]
fn v160_1c3_iaru_hf_never_promises_a_zone_or_an_hq_station() {
    let mut contest = Contest::new("IARU HF Championship", "SP6INA");
    let zone = contest.assess("DL1ABC", "20m", Some("CW"));
    assert_eq!(zone.need, Possible);
    assert_eq!(
        possible(&zone),
        [(ItuZone, Some("28"), Uncertainty::ExchangeOnly)]
    );
    contest.work("DL1ABC", "20m", "CW", "28");
    assert_eq!(contest.need("DK2AA", "20m", "CW"), NewQso);
    // Stacja HQ daje osobny mnożnik, ale jaki, mówi dopiero wymiana.
    let hq = contest.assess("DA0HQ", "20m", Some("CW"));
    assert_eq!(hq.need, Possible);
    assert_eq!(possible(&hq), [(IaruHq, None, Uncertainty::ExchangeOnly)]);
    contest.work("DA0HQ", "20m", "CW", "DARC");
    let on_40m = contest.assess("DA0HQ", "40m", Some("CW"));
    assert_eq!(
        (on_40m.need, mults(&on_40m)),
        (Mult, vec![(IaruHq, "DARC")])
    );
    // Emisja jest w kluczu duplikatu, a cyfrowe się nie liczą.
    assert_eq!(contest.need("DL1ABC", "20m", "CW"), Dupe);
    assert_eq!(contest.need("DL1ABC", "20m", "SSB"), NewQso);
    let digital = contest.assess("DL1ABC", "20m", Some("FT8"));
    assert_eq!(digital.not_counted, Some(NotCounted::Mode));
    assert_eq!(contest.need("DL1ABC", "30m", "CW"), ContestNeed::NotCounted);
}

/// Co wiadomo o pierwszej stacji w pozostałych zweryfikowanych zawodach.
#[test]
fn v160_1c3_every_other_contest_knows_what_the_call_does_not_tell() {
    type Row = (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static [(MultType, &'static str)],
        &'static [MultType],
    );
    let rows: &[Row] = &[
        (
            "CQ World Wide DX Contest (RTTY)",
            "SP6INA",
            "K1ABC",
            "20m",
            "RTTY",
            &[(Country, "D291")],
            &[CqZone, UsStateOrProvince],
        ),
        (
            "CQ 160-Meter Contest (CW)",
            "SP6INA",
            "K1ABC",
            "160m",
            "CW",
            &[],
            &[UsStateOrProvince],
        ),
        (
            "CQ 160-Meter Contest (CW)",
            "SP6INA",
            "DL1ABC",
            "160m",
            "CW",
            &[(Country, "D230")],
            &[],
        ),
        (
            "EU HF Championship",
            "SP6INA",
            "DL1ABC",
            "20m",
            "CW",
            &[],
            &[LicenceYear],
        ),
        (
            "King of Spain DX Contest (CW)",
            "SP6INA",
            "EA3AA",
            "20m",
            "CW",
            &[(Country, "D281")],
            &[SpanishProvince],
        ),
        (
            "King of Spain DX Contest (CW)",
            "SP6INA",
            "DL1ABC",
            "20m",
            "CW",
            &[(Country, "D230")],
            &[],
        ),
        (
            "Helvetia Contest",
            "SP6INA",
            "HB9AA",
            "20m",
            "CW",
            &[(Country, "D287")],
            &[Canton],
        ),
        (
            "Helvetia Contest",
            "SP6INA",
            "HB0AA",
            "20m",
            "CW",
            &[(Country, "D251")],
            &[],
        ),
        (
            "Ukrainian DX Contest",
            "SP6INA",
            "UR5AA",
            "20m",
            "CW",
            &[(Country, "D288")],
            &[Oblast],
        ),
        (
            "Marconi Memorial HF CW",
            "SP6INA",
            "DL1ABC",
            "20m",
            "CW",
            &[(Country, "D230")],
            &[],
        ),
        (
            "All Asian DX Contest (CW)",
            "SP6INA",
            "JA1ABC",
            "20m",
            "CW",
            &[(Prefix, "JA1")],
            &[],
        ),
        (
            "All Asian DX Contest (CW)",
            "JA1ABC",
            "DL1ABC",
            "20m",
            "CW",
            &[(Country, "D230")],
            &[],
        ),
        (
            "CQ WPX RTTY Contest",
            "SP6INA",
            "DL1ABC",
            "20m",
            "RTTY",
            &[(Prefix, "DL1")],
            &[],
        ),
    ];
    for (name, own, call, band, mode, certain, uncertain) in rows {
        assert!(score_rule_verified(name), "{name}");
        let spot = Contest::new(name, own).assess(call, band, Some(mode));
        assert_eq!(mults(&spot), *certain, "{name} {call}");
        let kinds: Vec<MultType> = spot.possible.iter().map(|p| p.kind).collect();
        assert_eq!(kinds, *uncertain, "{name} {call}");
        let need = if certain.is_empty() { Possible } else { Mult };
        assert_eq!(spot.need, need, "{name} {call}");
    }
}

#[test]
fn v160_1c3_maritime_mobile_and_unknown_calls_promise_nothing() {
    let contest = Contest::new(CQ_WW, "SP6INA");
    for call in ["DL1ABC/MM", "DL1ABC/AM", "QQ1AA"] {
        let spot = contest.assess(call, "20m", Some("CW"));
        assert_eq!((spot.need, mults(&spot)), (Possible, vec![]), "{call}");
    }
}

#[test]
fn v160_1c3_contests_without_verified_rules_know_only_dupes() {
    let mut iota = Contest::new("RSGB IOTA Contest", "SP6INA");
    let spot = iota.assess("DL1ABC", "20m", Some("CW"));
    assert_eq!((spot.need, spot.rules_known), (NewQso, false));
    iota.work("DL1ABC", "20m", "CW", "001");
    assert_eq!(iota.need("DL1ABC", "20m", "CW"), Dupe);
    assert_eq!(iota.need("DL1ABC", "20m", "SSB"), NewQso);
    assert_eq!(iota.assess("DL1ABC", "20m", None).need, NewQso);

    // Zawody własne nie biorą reguł znanych zawodów, nawet o tej samej nazwie.
    let mut custom = Contest::custom(CQ_WW, "SP6INA", true);
    custom.work("DL1ABC", "20m", "CW", "14");
    assert_eq!(custom.need("DL1ABC", "20m", "SSB"), Dupe);
    let other = custom.assess("DL2AA", "20m", Some("CW"));
    assert_eq!((other.need, other.rules_known), (NewQso, false));
}

#[test]
fn v160_1c3_deleting_or_editing_a_qso_gives_the_multiplier_back() {
    let mut contest = Contest::new(CQ_WW, "SP6INA");
    let first = contest.work("DL1ABC", "20m", "CW", "14");
    let second = contest.work("DL1ABC", "20m", "CW", "14");
    // Powtórzenie zostaje: mnożnik dalej jest zdobyty.
    contest.change(&QsoChange::Deleted(Box::new(first)));
    assert_eq!(contest.need("DL1ABC", "20m", "CW"), Dupe);
    assert_eq!(contest.need("DL2AA", "20m", "CW"), NewQso);
    let mut moved = second.clone();
    moved.band = "40m".into();
    contest.change(&QsoChange::Updated {
        before: Box::new(second),
        after: Box::new(moved.clone()),
    });
    assert_eq!(contest.need("DL1ABC", "20m", "CW"), DoubleMult);
    assert_eq!(contest.need("DL1ABC", "40m", "CW"), Dupe);
    contest.change(&QsoChange::Deleted(Box::new(moved.clone())));
    assert_eq!(contest.need("DL1ABC", "40m", "CW"), DoubleMult);
    assert!(contest.snapshot.is_empty());
    // Rekord, którego w migawce nie ma, znaczy, że trzeba ją wczytać od nowa.
    let again = QsoChange::Deleted(Box::new(moved));
    let result = contest.snapshot.apply(&again, &mut HashSet::new());
    assert_eq!(result, Err(SnapshotMismatch));
}

#[test]
fn v160_1c3_only_qsos_of_the_session_count() {
    let mut contest = Contest::new(CQ_WW, "SP6INA");
    let mut other_journal = contest.qso(0, "DL1ABC", "20m", "CW", "14");
    other_journal.journal_id = Some("OTHER".into());
    let mut before_start = contest.qso(1, "DL1ABC", "20m", "CW", "14");
    before_start.qso_date = "20261127".into();
    let mut untagged = contest.qso(2, "DL1ABC", "20m", "CW", "14");
    untagged.contest_id = None;
    for q in [other_journal, before_start, untagged] {
        let change = QsoChange::Inserted(Box::new(q));
        let mut touched = HashSet::new();
        assert_eq!(contest.snapshot.apply(&change, &mut touched), Ok(false));
        assert!(touched.is_empty());
    }
    assert_eq!(contest.need("DL1ABC", "20m", "CW"), DoubleMult);
}

/// Mnożniki, których wartość wynika z miejsca pracy stacji, a nie z samego znaku czy wymiany.
const fn needs_a_place(kind: MultType) -> bool {
    !matches!(kind, Prefix | CqZone | ItuZone | IaruHq)
}

const OWN_CALLS: [&str; 7] = [
    "SP6INA", "K1ABC", "DL1ABC", "JA1ABC", "UR5AA", "HB9AA", "EA3AA",
];

fn mode_for(contest: &str) -> &'static str {
    if contest.contains("RTTY") {
        "RTTY"
    } else if contest.contains("SSB") {
        "SSB"
    } else {
        "CW"
    }
}

/// CQ 160 ma jedno pasmo, pozostałe zawody mają 20 m.
fn band_for(contest: &str) -> &'static str {
    if contest.contains("160") {
        "160m"
    } else {
        "20m"
    }
}

/// `B-MED-01`: stacja na morzu lub w powietrzu i stacja z nieznanego kraju nie dostaje mnożnika
/// wynikającego z kraju znaku, także wtedy, gdy jej QSO jest już w sesji. Zostają prefiks WPX
/// i strefa, którą poda w wymianie.
#[test]
fn v160_1d1_b_med_01_the_call_alone_gives_no_multiplier_without_a_place() {
    let mut wrong = Vec::new();
    for rule in RULES.iter().filter(|rule| score_rule_verified(rule.name)) {
        let mode = mode_for(rule.name);
        for own in OWN_CALLS {
            let mut contest = Contest::new(rule.name, own);
            for base in CALLS {
                for suffix in ["/MM", "/AM", "/MM/QRP", ""] {
                    if suffix.is_empty() && base != "QQ1AA" {
                        continue;
                    }
                    let call = format!("{base}{suffix}");
                    contest.clear();
                    let mut check = |contest: &Contest, when: &str| {
                        let spot = contest.assess(&call, band_for(rule.name), Some(mode));
                        let certain = spot.new_mults.iter().map(|m| (m.kind, true));
                        let possible = spot.possible.iter().map(|p| (p.kind, false));
                        for (kind, sure) in certain.chain(possible) {
                            if needs_a_place(kind) || (sure && kind != Prefix) {
                                wrong.push(format!(
                                    "{} from {own}: {call} {when}: {kind:?}, certain: {sure}",
                                    rule.name
                                ));
                            }
                        }
                    };
                    check(&contest, "new");
                    contest.work(&call, "40m", mode, "599");
                    check(&contest, "worked on 40 m");
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{}: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(12)]
    );
}

/// Kontynent, którego nie da się rozpoznać, nie jest Europą.
#[test]
fn v160_1d1_b_med_01_an_unknown_continent_is_not_europe() {
    let contest = Contest::new("EU HF Championship", "SP6INA");
    let mut country = contest.matcher.lookup("DL1ABC").unwrap();
    let assess = |country: &PrefixInfo| {
        contest.snapshot.assess(&ContestSpot {
            call: "DL1ABC",
            band: "20m",
            mode: Some("CW"),
            country: Some(country),
        })
    };
    assert_eq!(assess(&country).need, Possible);
    (country.continent, country.cqz) = ("??".into(), 0);
    let spot = assess(&country);
    assert_eq!((spot.need, spot.possible), (NewQso, vec![]));
}

/// Mnożniki, które punktacja zalicza stacji `/MM` albo `/AM` według kraju znaku, bo regulamin
/// organizatora o takich stacjach nie mówi albo mówi niejednoznacznie. Spot ich nie obiecuje.
const UNWRITTEN: &[(&str, &str)] = &[
    ("SP DX", "/MM"),
    ("SP DX", "/AM"),
    // Regulamin mówi tylko o `/MM`.
    ("CQ World Wide", "/AM"),
    ("CQ 160", "/AM"),
    // OPRG.5.1: zapis nie rozstrzyga, co liczy stacja spoza USA i Kanady.
    ("ARRL", "/MM"),
    ("ARRL", "/AM"),
    ("Worked All Germany", "/MM"),
    ("Worked All Germany", "/AM"),
    ("King of Spain", "/MM"),
    ("King of Spain", "/AM"),
    ("Helvetia", "/MM"),
    ("Helvetia", "/AM"),
    ("EU HF", "/MM"),
    ("EU HF", "/AM"),
];

/// Status spotu stacji `/MM` i `/AM` zgadza się z tym, co po zapisaniu QSO zaliczy punktacja,
/// a jedyne różnice to mnożniki z listy [`UNWRITTEN`].
#[test]
fn v160_1d1_b_med_01_the_spot_and_the_score_agree_on_mobile_stations() {
    let mut wrong = Vec::new();
    let mut unwritten = HashSet::new();
    for rule in RULES.iter().filter(|rule| score_rule_verified(rule.name)) {
        let mode = mode_for(rule.name);
        for own in OWN_CALLS {
            let mut contest = Contest::new(rule.name, own);
            for base in CALLS.iter().chain(&["IT9AA", "GM/S"]) {
                for suffix in ["/MM", "/AM"] {
                    for exchange in EXCHANGES {
                        let call = format!("{base}{suffix}");
                        contest.clear();
                        let band = band_for(rule.name);
                        let spot = contest.assess(&call, band, Some(mode));
                        let q = contest.work(&call, band, mode, exchange);
                        let credit = contest.snapshot.scope().credit(&q);
                        let points = credit.as_ref().map_or(0, |credit| credit.points);
                        let scored = &contest.snapshot.mults;
                        let mut fail = |what: &str| {
                            wrong.push(format!(
                                "{} from {own}: {call} {exchange}: {what}: {:?} and {points}, {scored:?}",
                                rule.name, spot.need
                            ));
                        };
                        if spot.need == ContestNeed::NotCounted {
                            if points > 0 || !scored.is_empty() {
                                fail("the score counts it");
                            }
                            continue;
                        }
                        if spot.new_mults.iter().any(|m| !scored.contains_key(m)) {
                            fail("a certain multiplier is not scored");
                        }
                        for mult in scored.keys() {
                            // W IARU HF strefa i skrót HQ to jedno pole wymiany.
                            let field = |kind| if kind == IaruHq { ItuZone } else { kind };
                            let mut possible = spot.possible.iter();
                            let possible = possible.any(|p| field(p.kind) == field(mult.kind));
                            if possible || spot.new_mults.contains(mult) {
                                continue;
                            }
                            let known = UNWRITTEN
                                .iter()
                                .find(|(name, s)| rule.name.contains(name) && *s == suffix);
                            match known {
                                Some(known) if needs_a_place(mult.kind) => {
                                    unwritten.insert(*known);
                                }
                                _ => fail("the score gives more"),
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{}: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(12)]
    );
    let unused: Vec<_> = UNWRITTEN
        .iter()
        .filter(|k| !unwritten.contains(k))
        .collect();
    assert!(unused.is_empty(), "{unused:?}");
}

/// xorshift64
fn below(state: &mut u64, n: usize) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state % n as u64) as usize
}

const CALLS: [&str; 14] = [
    "SP1AA", "SQ2BB", "DL1ABC", "DL2AA", "DA0HQ", "HB9AA", "HB0AA", "EA3AA", "UR5AA", "JA1ABC",
    "K1ABC", "K6AA", "VE3AA", "QQ1AA",
];
const EXCHANGES: [&str; 12] = [
    "", "14", "5", "28", "MA", "Z", "K", "B01", "DARC", "98", "BE", "001",
];

/// Migawka zmieniana przyrostowo jest równa wczytanej od nowa, jej mnożniki — wynikowi punktacji,
/// a każdy status, który się zmienił, zależy od czegoś z `touched`.
#[test]
fn v160_1c3_incremental_snapshot_equals_a_fresh_one_and_the_score() {
    let mut state = 0x1C3_u64;
    let modes = ["CW", "CW", "SSB", "RTTY"];
    let bands = ["160m", "40m", "20m", "30m"];
    for rule in RULES.iter().filter(|rule| score_rule_verified(rule.name)) {
        for own in ["SP6INA", "K1ABC", "DL1ABC", "JA1ABC", "UR5AA"] {
            let mut contest = Contest::new(rule.name, own);
            for step in 0..25 {
                let assessed = |contest: &Contest| -> Vec<ContestAssessment> {
                    let spots = CALLS
                        .iter()
                        .flat_map(|call| bands.map(|band| (*call, band)));
                    spots
                        .flat_map(|(call, band)| {
                            [None, Some("CW"), Some("SSB")]
                                .map(|mode| contest.assess(call, band, mode))
                        })
                        .collect()
                };
                let before = assessed(&contest);
                let new = contest.qso(
                    below(&mut state, 600) as i64,
                    CALLS[below(&mut state, CALLS.len())],
                    bands[below(&mut state, bands.len())],
                    modes[below(&mut state, modes.len())],
                    EXCHANGES[below(&mut state, EXCHANGES.len())],
                );
                let known = contest.log.iter().position(|q| q.id == new.id);
                let picked = (below(&mut state, 3) == 0 && !contest.log.is_empty())
                    .then(|| below(&mut state, contest.log.len()));
                let change = match (known, picked) {
                    (Some(at), _) => {
                        let before = std::mem::replace(&mut contest.log[at], new.clone());
                        QsoChange::Updated {
                            before: Box::new(before),
                            after: Box::new(new),
                        }
                    }
                    (None, Some(at)) => QsoChange::Deleted(Box::new(contest.log.remove(at))),
                    (None, None) => {
                        contest.log.push(new.clone());
                        QsoChange::Inserted(Box::new(new))
                    }
                };
                let touched = contest.change(&change);
                let context = format!("{} from {own}, step {step}", rule.name);
                let fresh = ContestSnapshot::new(contest.snapshot.scope().clone(), &contest.log);
                assert_eq!(contest.snapshot, fresh, "{context}");
                for (old, new) in before.iter().zip(assessed(&contest)) {
                    let depends = old.depends_on.iter().any(|d| touched.contains(d));
                    assert!(
                        old.need == new.need || depends,
                        "{context}: {old:?} -> {new:?}"
                    );
                }
                if rule.name != "IARU HF Championship" {
                    let mut log = contest.log.clone();
                    log.sort_by_key(crate::core::cabrillo::canonical_qso_sort_key);
                    let own = &contest.snapshot.scope().own;
                    let (_, mults, _) = calculate_score(rule, &log, own.dxcc, own.cq_zone);
                    assert_eq!(contest.snapshot.mults.len(), mults as usize, "{context}");
                }
            }
        }
    }
}

/// Status mówi prawdę: pewny mnożnik naprawdę podnosi liczbę mnożników punktacji, cokolwiek
/// stacja poda w wymianie, a `nowe QSO` i `duplikat` nigdy jej nie podnoszą.
#[test]
fn v160_1c3_a_promised_multiplier_always_scores() {
    let mut state = 0x5EED_u64;
    let (mut certain, mut double) = (0, 0);
    for rule in RULES.iter().filter(|rule| score_rule_verified(rule.name)) {
        if rule.name == "IARU HF Championship" {
            continue; // Wartość podaje wyłącznie wymiana, więc żaden status nie jest pewny.
        }
        for own in ["SP6INA", "K1ABC", "DL1ABC", "JA1ABC"] {
            let mut contest = Contest::new(rule.name, own);
            for _ in 0..40 {
                let station = below(&mut state, CALLS.len());
                let call = CALLS[station];
                let band = ["160m", "40m", "20m"][below(&mut state, 3)];
                let mode = if rule.name.contains("RTTY") {
                    "RTTY"
                } else {
                    ["CW", "SSB"][below(&mut state, 2)]
                };
                // Strefa zgodna z krajem: tylko tyle zakłada pewność strefy.
                let zone = contest
                    .matcher
                    .lookup(call)
                    .map_or(0, |i| i.cqz)
                    .to_string();
                let exchange = [zone.as_str(), "MA", "Z", "B01", "98", "BE"][station % 6];
                let need = contest.need(call, band, mode);
                let before = contest.snapshot.mults.len();
                contest.work(call, band, mode, exchange);
                let gained = contest.snapshot.mults.len() - before;
                let context = format!("{} from {own}: {call} {band} {mode} {exchange}", rule.name);
                match need {
                    DoubleMult => {
                        double += 1;
                        assert!(gained >= 2, "{context}");
                    }
                    Mult => {
                        certain += 1;
                        assert!(gained >= 1, "{context}");
                    }
                    Dupe | ContestNeed::NotCounted => assert_eq!(gained, 0, "{context}"),
                    NewQso | Possible => {}
                }
            }
        }
    }
    assert!(
        certain > 200 && double > 50,
        "{certain} and {double} promises"
    );
}

/// `RD-2-LOW-02`: strefa z wymiany jest pewna, także gdy w rekordzie jest inna.
#[test]
fn v160_7c_a_received_zone_is_certain_for_a_spot() {
    let mut contest = Contest::new(CQ_WW, "SP6INA");
    let mut q = contest.qso(0, "K1ABC", "20m", "CW", "03");
    q.cqz = Some(5);
    contest.change(&QsoChange::Inserted(Box::new(q)));
    let found = contest.assess("K1ABC", "40m", Some("CW"));
    assert_eq!(found.possible, [], "the zone was received");
    assert_eq!(mults(&found), [(CqZone, "03"), (Country, "D291")]);
}
