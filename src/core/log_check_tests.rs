// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;

/// QSO bez żadnej usterki.
fn good() -> QsoRecord {
    QsoRecord {
        id: Some(1),
        qso_date: "20261225".into(),
        time_on: "120000".into(),
        freq: Some(7.012),
        station_callsign: Some("SP6INA".into()),
        operator: Some("SP6INA".into()),
        my_gridsquare: Some("JO80".into()),
        my_sig: Some("PGA".into()),
        my_sig_info: Some("KL01".into()),
        ..QsoRecord::new("SP1AAA", "40m", "CW")
    }
}

fn with(change: impl FnOnce(&mut QsoRecord)) -> QsoRecord {
    let mut qso = good();
    change(&mut qso);
    qso
}

fn journal() -> Journal {
    Journal {
        station_callsign: "sp6ina".into(),
        operator: "SP6XYZ".into(),
        my_gridsquare: "jo80hk".into(),
        ..Journal::default()
    }
}

type Change = fn(&mut QsoRecord);

#[test]
fn v160_5b_every_fault_is_found_and_a_good_qso_has_none() {
    use Fault as F;
    assert_eq!(faults(&good()), []);
    let cases: [(Change, &[Fault]); 24] = [
        (|q| q.freq = Some(14.025), &[F::InventedOtherBand]),
        (|q| q.freq = None, &[]),
        (
            |q| (q.band, q.freq) = ("20M".into(), Some(14.025)),
            &[F::InventedPossible],
        ),
        (
            |q| (q.band, q.mode, q.freq) = ("20m".into(), "SSB".into(), Some(14.025)),
            &[F::InventedOtherMode],
        ),
        // `14.025` bez pasma: nie ma z czym jej porównać.
        (
            |q| (q.band, q.freq) = (String::new(), Some(14.025)),
            &[F::NoBand],
        ),
        (|q| (q.band, q.freq) = ("20m".into(), Some(14.0251)), &[]),
        (|q| q.freq = Some(14.2), &[F::OutsideBand]),
        (|q| q.freq = Some(1.0), &[F::OutsideBand]),
        (|q| q.freq = Some(0.0), &[F::OutsideBand]),
        (|q| q.freq = Some(7.0), &[]),
        (|q| q.qsl_rcvd = "V".into(), &[F::PaperConfirmation]),
        (|q| q.lotw_qsl_rcvd = "y".into(), &[F::LotwConfirmation]),
        (|q| q.eqsl_qsl_rcvd = "v".into(), &[F::EqslConfirmation]),
        // Prośba, zakaz i brak potwierdzenia znaczą co innego.
        (|q| q.qsl_rcvd = "R".into(), &[]),
        (|q| q.lotw_qsl_rcvd = "I".into(), &[]),
        (|q| q.eqsl_qsl_rcvd = String::new(), &[]),
        (|q| q.station_callsign = Some(" ".into()), &[F::NoOwnCall]),
        (|q| q.operator = None, &[F::NoOperator]),
        (|q| q.my_gridsquare = None, &[F::NoOwnGrid]),
        (|q| (q.my_sig, q.my_sig_info) = (None, None), &[F::NoOwnPga]),
        (|q| q.my_sig = Some("POTA".into()), &[]),
        (|q| q.mode = String::new(), &[F::NoMode]),
        (|q| q.qso_date = "20260230".into(), &[F::BadDate]),
        (
            |q| {
                (q.mode, q.submode) = ("MFSK".into(), Some("JS8".into()));
                (q.rst_sent, q.rst_rcvd) = ("+0".into(), "+0".into());
            },
            &[F::Js8Report],
        ),
    ];
    for (n, (change, expected)) in cases.into_iter().enumerate() {
        assert_eq!(faults(&with(change)), expected, "case {n}");
    }
    let clock = with(|q| q.time_on = "2561".into());
    assert_eq!(faults(&clock), [Fault::BadDate]);
    let one_way = with(|q| {
        (q.mode, q.rst_sent, q.rst_rcvd) = ("JS8".into(), "+0".into(), "-05".into());
    });
    assert_eq!(faults(&one_way), []);
}

/// Niezmiennik 4: naprawa usuwa zmyśloną częstotliwość i nigdy nie wpisuje innej, a pustych pól
/// nie uzupełnia, gdy dziennik nie ma wartości.
#[test]
fn v160_5b_a_repair_never_invents_a_value() {
    let own = OwnValues::of(&journal());
    let all_faults = with(|q| {
        q.freq = Some(14.2);
        q.lotw_qsl_rcvd = "V".into();
        (q.station_callsign, q.operator, q.my_gridsquare) = (None, None, None);
        (q.my_sig, q.my_sig_info) = (None, None);
    });
    for fault in Fault::ALL {
        for set_band in [false, true] {
            let mut repairs = Repairs::default();
            repairs.add(fault, set_band);
            let mut after = all_faults.clone();
            repairs.apply(&mut after, &own);
            assert!(
                after.freq.is_none() || after.freq == all_faults.freq,
                "{fault:?}"
            );
            assert_eq!(after.my_sig, None, "{fault:?}: the journal has no PGA");
            assert_eq!(after.my_sig_info, None, "{fault:?}");
            if fault.only_by_hand() {
                assert_eq!(after, all_faults, "{fault:?}");
            }
            let mut nothing = all_faults.clone();
            repairs.apply(&mut nothing, &OwnValues::default());
            assert!(nothing.station_callsign.is_none() && nothing.operator.is_none());
        }
    }
    let mut repairs = Repairs::default();
    repairs.add(Fault::OutsideBand, true);
    let mut after = all_faults.clone();
    repairs.apply(&mut after, &own);
    assert_eq!((after.band.as_str(), after.freq), ("20m", Some(14.2)));
}

/// Imię w polu operatora i błędny lokator nie trafiają do QSO.
#[test]
fn v160_5b_only_valid_journal_data_can_fill_a_qso() {
    let own = OwnValues::of(&Journal {
        station_callsign: "N0CALL".into(),
        operator: "Jan".into(),
        my_gridsquare: "Opole".into(),
        ..Journal::default()
    });
    assert_eq!(own, OwnValues::default());
    let own = OwnValues::of(&journal());
    assert_eq!(
        (&*own.call, &*own.operator, &*own.grid),
        ("SP6INA", "SP6XYZ", "JO80HK")
    );
}

#[test]
fn v160_5b_the_check_shows_the_value_now_and_after() {
    let mut checker = LogChecker::new(&journal());
    let mut other_band = with(|q| q.freq = Some(14.2));
    other_band.lotw_qsl_sent = "Y".into();
    checker.add(&good());
    checker.add(&other_band);
    checker.add(&with(|q| q.freq = Some(1.0)));
    checker.add(&with(|q| {
        q.eqsl_qsl_rcvd = "v".into();
        q.operator = None;
        q.my_sig = None;
        q.my_sig_info = None;
    }));
    let check = checker.finish();
    assert_eq!((check.total, check.rows.len()), (4, 3));
    let change =
        |fault: Fault, n: usize, set_band| check.change(fault, &check.group(fault)[n], set_band);
    let pair = |now: &str, then: &str| Some((now.to_string(), then.to_string()));
    assert_eq!(change(Fault::OutsideBand, 0, true), pair("40m", "20m"));
    assert_eq!(change(Fault::OutsideBand, 0, false), pair("14.2 MHz", ""));
    // Częstotliwość spoza wszystkich pasm nie powie, jakie to pasmo.
    assert_eq!(change(Fault::OutsideBand, 1, true), None);
    assert_eq!(change(Fault::EqslConfirmation, 0, false), pair("v", "Y"));
    assert_eq!(change(Fault::NoOperator, 0, false), pair("", "SP6XYZ"));
    assert_eq!(change(Fault::NoOwnPga, 0, false), None);
    assert!(!check.can_repair(Fault::NoOwnPga));
    assert_eq!(
        check.rows.iter().map(|row| row.sent).collect::<Vec<_>>(),
        [true, false, false]
    );
}

/// `V160-L1`: podgląd mówi, o ile wzrosną potwierdzone pozycje dyplomów.
#[test]
fn v160_5b_the_check_counts_the_awards_gained() {
    let mut checker = LogChecker::new(&journal());
    let from = |dxcc: u32, cqz: u32, lotw: &str| {
        with(|q| {
            q.dxcc = Some(dxcc);
            q.cqz = Some(cqz);
            q.lotw_qsl_rcvd = lotw.into();
        })
    };
    checker.add(&from(269, 15, "Y"));
    checker.add(&from(230, 14, "V"));
    checker.add(&from(230, 14, "V"));
    checker.add(&from(291, 5, "N"));
    let gains = checker.finish().gains;
    let dxcc = gains.iter().find(|gain| gain.award == "DXCC").unwrap();
    assert_eq!((dxcc.before, dxcc.after), (1, 2));
    let waz = gains.iter().find(|gain| gain.award == "WAZ").unwrap();
    assert_eq!((waz.before, waz.after), (1, 2));
    assert!(gains.iter().all(|gain| gain.after > gain.before));
}

#[test]
fn v160_5b_a_fingerprint_notices_every_field() {
    let seen = fingerprint(&good());
    assert_eq!(seen, fingerprint(&good()));
    let mut extra = good();
    extra.extra_fields.push(("APP_X".into(), "1".into()));
    assert_eq!(seen, fingerprint(&extra));
    for change in [
        |q: &mut QsoRecord| q.comment = Some("x".into()),
        |q: &mut QsoRecord| q.freq = Some(7.013),
        |q: &mut QsoRecord| q.lotw_qsl_rcvd = "Y".into(),
        |q: &mut QsoRecord| q.rst_sent = "559".into(),
    ] {
        assert_ne!(seen, fingerprint(&with(change)));
    }
}
