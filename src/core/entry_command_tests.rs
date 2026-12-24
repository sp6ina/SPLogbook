// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy poleceń pola znaku: odczyt, plan i granica między znakiem a poleceniem.

use super::*;

fn ctx() -> EntryContext<'static> {
    EntryContext {
        band: "20m",
        mode: "CW",
        known_hz: Some(14_020_000),
        radio: true,
        station_call: "SP6INA",
        ..EntryContext::default()
    }
}

fn plan_of(text: &str, ctx: &EntryContext<'_>) -> Result<Plan, Refusal> {
    match read(text) {
        Entry::Command(command) => plan(&command, ctx),
        Entry::Refused(refusal) => Err(refusal),
        Entry::Callsign => panic!("{text} is a callsign"),
    }
}

/// Częstotliwość i pasmo planu strojenia.
fn tuned(text: &str, ctx: &EntryContext<'_>) -> (u64, &'static str) {
    match plan_of(text, ctx) {
        Ok(Plan::Tune(tuning)) => (tuning.frequency_hz.expect("frequency"), tuning.band),
        other => panic!("{text}: {other:?}"),
    }
}

fn split_tx(text: &str, ctx: &EntryContext<'_>) -> u64 {
    match plan_of(text, ctx) {
        Ok(Plan::Tune(Tuning {
            split: SplitChange::At(tx),
            frequency_hz,
            ..
        })) => {
            assert_eq!(frequency_hz, ctx.known_hz, "{text}: RX does not move");
            tx
        }
        other => panic!("{text}: {other:?}"),
    }
}

#[test]
fn full_frequency_in_khz_selects_its_band() {
    for (text, hz, band) in [
        ("14025", 14_025_000, "20m"),
        ("14025.1", 14_025_100, "20m"),
        ("14025,1", 14_025_100, "20m"),
        (" 7005 ", 7_005_000, "40m"),
        ("1840.05", 1_840_050, "160m"),
        ("144300", 144_300_000, "2m"),
        ("1296200", 1_296_200_000, "23cm"),
        ("10489650,125", 10_489_650_125, "3cm"),
    ] {
        assert_eq!(tuned(text, &ctx()), (hz, band), "{text}");
    }
}

#[test]
fn short_frequency_uses_the_megahertz_of_the_band_then_its_lower_edge() {
    for (band, known_hz, text, hz) in [
        ("80m", None, "525", 3_525_000),
        ("80m", None, "25", 3_525_000),
        ("20m", None, "025.1", 14_025_100),
        ("20m", None, "74", 14_074_000),
        ("40m", None, "74", 7_074_000),
        ("160m", None, "840", 1_840_000),
        ("160m", None, "30", 1_830_000),
        ("30m", None, "15", 10_115_000),
        ("60m", None, "357", 5_357_000),
        ("10m", None, "600", 28_600_000),
        ("10m", Some(29_100_000), "600", 29_600_000),
        // Skrót na bieżącym paśmie wyprzedza pasma 630 m i 2190 m.
        ("20m", None, "136", 14_136_000),
        ("630m", None, "475", 475_000),
        ("20m", None, "0", 14_000_000),
        ("80m", None, "0", 3_500_000),
    ] {
        let ctx = EntryContext {
            band,
            known_hz,
            ..ctx()
        };
        assert_eq!(tuned(text, &ctx).0, hz, "{text} on {band}");
    }
    let forty = EntryContext {
        band: "40m",
        ..ctx()
    };
    assert_eq!(
        plan_of("900", &forty),
        Err(Refusal::NotOnBand("40m".to_string()))
    );
}

#[test]
fn offsets_need_a_known_frequency() {
    assert_eq!(tuned("+2", &ctx()).0, 14_022_000);
    assert_eq!(tuned("-3", &ctx()).0, 14_017_000);
    assert_eq!(tuned("+0,5", &ctx()).0, 14_020_500);
    let unknown = EntryContext {
        known_hz: None,
        ..ctx()
    };
    for text in ["+2", "-3", "UP 2", "UP", "SPLIT 14205", "SPLIT +5"] {
        assert_eq!(
            plan_of(text, &unknown),
            Err(Refusal::UnknownFrequency),
            "{text}"
        );
    }
}

#[test]
fn frequencies_outside_amateur_bands_are_refused() {
    assert_eq!(
        plan_of("15000", &ctx()),
        Err(Refusal::OutOfBand(15_000_000))
    );
    assert_eq!(plan_of("-50", &ctx()), Err(Refusal::OutOfBand(13_970_000)));
    // Przesunięcie poniżej zera nie może się przekręcić.
    assert_eq!(plan_of("-99999", &ctx()), Err(Refusal::OutOfBand(0)));
    assert_eq!(
        plan_of("UP 900", &ctx()),
        Err(Refusal::SplitOutOfBand(14_920_000))
    );
    assert_eq!(
        plan_of("SPLIT 7005", &ctx()),
        Err(Refusal::SplitOutOfBand(7_005_000))
    );
}

#[test]
fn ambiguous_or_broken_numbers_are_refused_not_guessed() {
    assert_eq!(
        plan_of("14.025", &ctx()),
        Err(Refusal::MegahertzNotation { khz: 14_025 })
    );
    assert_eq!(
        plan_of("7,074", &ctx()),
        Err(Refusal::MegahertzNotation { khz: 7_074 })
    );
    for text in [
        "+",
        "-",
        ".",
        "14..2",
        "14025.",
        "1,2,3",
        "14025.1234",
        "+-2",
        "1+1",
        "14 025",
        "+0",
        "9999999999",
        "UP 0",
        "UP X",
        "DOWN -2",
    ] {
        assert_eq!(plan_of(text, &ctx()), Err(Refusal::BadNumber), "{text}");
    }
    for text in ["SPLIT ABC", "SPLIT 1 2", "UP 2 3"] {
        assert!(matches!(read(text), Entry::Refused(_)), "{text}");
    }
}

#[test]
fn split_commands_give_the_transmit_frequency() {
    assert_eq!(split_tx("UP 2", &ctx()), 14_022_000);
    assert_eq!(split_tx("DOWN 1", &ctx()), 14_019_000);
    assert_eq!(split_tx("UP", &ctx()), 14_021_000);
    assert_eq!(split_tx("SPLIT 14205", &ctx()), 14_205_000);
    assert_eq!(split_tx("SPLIT 25", &ctx()), 14_025_000);
    assert_eq!(split_tx("SPLIT +5", &ctx()), 14_025_000);
    let phone = EntryContext {
        mode: "USB",
        ..ctx()
    };
    assert_eq!(split_tx("UP", &phone), 14_025_000);
    assert_eq!(split_tx("DOWN", &phone), 14_015_000);
    let digital = EntryContext {
        mode: "RTTY",
        ..ctx()
    };
    assert_eq!(plan_of("UP", &digital), Err(Refusal::SplitNeedsNumber));
    assert_eq!(plan_of("SPLIT", &ctx()), Ok(Plan::Split(true)));
    assert_eq!(plan_of("NOSPLIT", &ctx()), Ok(Plan::Split(false)));
}

#[test]
fn ctrl_enter_turns_a_frequency_into_the_transmit_frequency() {
    for (text, tx) in [
        ("14205", 14_205_000),
        ("25", 14_025_000),
        ("+5", 14_025_000),
    ] {
        let Entry::Command(command) = read(text) else {
            panic!("{text}");
        };
        let Ok(Plan::Tune(tuning)) = plan(&as_split(command), &ctx()) else {
            panic!("{text}");
        };
        assert_eq!(tuning.split, SplitChange::At(tx), "{text}");
        assert_eq!(tuning.frequency_hz, Some(14_020_000));
    }
    assert_eq!(as_split(EntryCommand::Help), EntryCommand::Help);
}

#[test]
fn a_new_frequency_ends_the_old_split_and_an_offset_keeps_it() {
    let split = EntryContext {
        split_on: true,
        ..ctx()
    };
    let split_after = |text: &str| match plan_of(text, &split) {
        Ok(Plan::Tune(tuning)) => tuning.split,
        other => panic!("{other:?}"),
    };
    assert_eq!(split_after("14040"), SplitChange::Off);
    assert_eq!(split_after("40M"), SplitChange::Off);
    assert_eq!(split_after("+1"), SplitChange::Keep);
}

#[test]
fn modes_choose_the_radio_setting_and_the_right_sideband() {
    let mode = |text: &str, ctx: &EntryContext<'_>| match plan_of(text, ctx) {
        Ok(Plan::Mode(change)) => (change.form, change.rig),
        other => panic!("{text}: {other:?}"),
    };
    let forty = EntryContext {
        band: "40m",
        known_hz: None,
        ..ctx()
    };
    let sixty = EntryContext {
        band: "60m",
        known_hz: None,
        ..ctx()
    };
    assert_eq!(mode("CW", &ctx()), ("CW", RigMode::Named("CW", 500)));
    assert_eq!(mode("SSB", &ctx()), ("SSB", RigMode::Named("USB", 2700)));
    assert_eq!(mode("ssb", &forty), ("SSB", RigMode::Named("LSB", 2700)));
    assert_eq!(mode("SSB", &sixty), ("SSB", RigMode::Named("USB", 2700)));
    assert_eq!(mode("LSB", &ctx()), ("LSB", RigMode::Named("LSB", 2700)));
    assert_eq!(mode("AM", &ctx()), ("AM", RigMode::Named("AM", 6000)));
    assert_eq!(mode("RTTY", &ctx()), ("RTTY", RigMode::Named("RTTY", 500)));
    for digital in ["FT8", "FT4", "PSK31"] {
        assert_eq!(mode(digital, &ctx()), (digital, RigMode::DataUsb));
    }
}

#[test]
fn band_command_uses_the_band_button_and_never_invents_a_frequency() {
    assert_eq!(tuned("40M", &ctx()), (7_150_000, "40m"));
    assert_eq!(tuned("160M", &ctx()), (1_840_000, "160m"));
    assert_eq!(tuned("60M", &ctx()), (5_357_000, "60m"));
    let no_radio = EntryContext {
        radio: false,
        ..ctx()
    };
    let Ok(Plan::Tune(tuning)) = plan_of("40M", &no_radio) else {
        panic!("band");
    };
    assert_eq!((tuning.band, tuning.frequency_hz), ("40m", None));
    // CW zostaje CW, a fonia dostaje wstęgę nowego pasma.
    assert_eq!(tuning.mode, None);
    for (mode, form) in [("USB", "LSB"), ("SSB", "SSB")] {
        let phone = EntryContext { mode, ..ctx() };
        for text in ["40M", "7100"] {
            let Ok(Plan::Tune(tuning)) = plan_of(text, &phone) else {
                panic!("{text}");
            };
            let change = tuning.mode.expect("sideband");
            assert_eq!(
                (change.form, change.rig),
                (form, RigMode::Named("LSB", 2700)),
                "{text}"
            );
        }
        let Ok(Plan::Tune(same_band)) = plan_of("14200", &phone) else {
            panic!("same band");
        };
        assert_eq!(same_band.mode, None, "the operator's sideband stays");
    }
}

#[test]
fn a_transmitting_station_refuses_every_radio_command() {
    let on_air = EntryContext {
        transmitting: true,
        has_session: true,
        ..ctx()
    };
    for text in [
        "14025",
        "+2",
        "0",
        "CW",
        "FT8",
        "40M",
        "UP 2",
        "UP",
        "SPLIT",
        "SPLIT 14205",
        "NOSPLIT",
    ] {
        assert_eq!(plan_of(text, &on_air), Err(Refusal::Transmitting), "{text}");
    }
    for text in ["RUN", "SPOTME", "OPON SP6ABC", "HELP"] {
        assert!(plan_of(text, &on_air).is_ok(), "{text}");
    }
}

#[test]
fn session_spot_operator_and_help_commands() {
    assert_eq!(plan_of("RUN", &ctx()), Err(Refusal::NoSession));
    let contest = EntryContext {
        has_session: true,
        last_qso: Some(("DL1ABC", Some(14_031_000))),
        ..ctx()
    };
    let session = |mode| Ok(Plan::Session(mode));
    assert_eq!(plan_of("RUN", &contest), session(OperatingMode::Run));
    for text in ["S&P", "SP"] {
        assert_eq!(
            plan_of(text, &contest),
            session(OperatingMode::SearchAndPounce)
        );
    }
    let spot = |call: &str, hz| {
        Ok(Plan::Spot {
            call: call.to_string(),
            hz: Some(hz),
        })
    };
    assert_eq!(plan_of("SPOT", &contest), spot("DL1ABC", 14_031_000));
    assert_eq!(plan_of("SPOT sp6abc", &ctx()), spot("SP6ABC", 14_020_000));
    assert_eq!(plan_of("SPOTME", &ctx()), spot("SP6INA", 14_020_000));
    assert_eq!(
        plan_of("OPON SP6ABC", &ctx()),
        Ok(Plan::Operator(Some("SP6ABC".to_string())))
    );
    assert_eq!(plan_of("OPON SP6INA", &ctx()), Ok(Plan::Operator(None)));
    assert_eq!(plan_of("OPOFF", &ctx()), Ok(Plan::Operator(None)));
    assert_eq!(
        plan_of("OPON", &ctx()),
        Ok(Plan::ShowOperator("SP6INA".to_string()))
    );
    for text in ["OPON CW", "OPON 14025", "SPOT ABC", "OPON 40M"] {
        assert_eq!(plan_of(text, &ctx()), Err(Refusal::BadCallsign), "{text}");
    }
    assert_eq!(plan_of("HELP", &ctx()), Ok(Plan::Help));
}

#[test]
fn callsigns_that_look_like_commands_stay_callsigns() {
    for call in [
        "2M0ABC",
        "FT8WW",
        "AM3DX",
        "SP6ABC",
        "UP2X",
        "UP2L",
        "R1",
        "4M5A",
        "CW3A",
        "FM5BH",
        "AM1A",
        "FT4YM",
        "SP1A",
        "DN1ABC",
        "2E0AAA",
        "3Z0X",
        "9A1A",
        "S50A",
        "SP6INA/P",
        "UP5",
        "W1/SP6INA",
        "RUN1A",
        "HELP1",
        "20M1",
        "SP?INA",
        "SP6ABC K1ABC",
        "",
    ] {
        assert_eq!(read(call), Entry::Callsign, "{call}");
    }
}

/// Synteza listy `MASTER.SCP`: wszystkie zwykłe postacie znaków dla prefiksów zderzających się
/// z poleceniami oraz siatka pozostałych.
#[test]
fn no_callsign_of_a_synthetic_master_scp_is_a_command() {
    let prefixes = [
        "2M", "4M", "6M", "AM", "FM", "CW", "FT", "UP", "DN", "SP", "S5", "R", "RU", "UN", "US",
        "LS", "HE", "OP", "3Z", "9A", "K", "W", "N", "JT", "Q", "RT", "MS", "OL", "VA",
    ];
    let suffixes = [
        "A", "W", "WW", "SB", "ABC", "AM", "M", "CW", "SSB", "DX", "RUN", "UP",
    ];
    let mut checked = 0;
    for prefix in prefixes {
        for digit in 0..10 {
            for suffix in suffixes {
                for call in [
                    format!("{prefix}{digit}{suffix}"),
                    format!("{prefix}{digit}{suffix}/P"),
                    format!("{prefix}{digit}{suffix}/{digit}"),
                ] {
                    assert!(!is_not_a_callsign(&call), "{call}");
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 29 * 10 * 12 * 3);
}

/// Znaki dokładne z pliku krajów, w którym są też krótkie znaki okolicznościowe.
#[test]
fn no_exact_call_of_a_country_file_is_a_command() {
    let text = "Test: 15: 28: EU: 52.00: -20.00: -1.0: SP:\n    \
                SP,=R1,=4M5A,=2M0ABC,=FT8WW,=AM3DX,=UP2X,=CW5W,=FM5CD,=DN5X;\n";
    check_country_file(text, 9);
}

/// Pełna lista z prawdziwego `cty.dat` wskazanego przez `SPLOGBOOK_CTY_DAT` (dane nie są
/// częścią repozytorium); bez tej zmiennej niczego nie sprawdza.
#[test]
fn no_exact_call_of_the_real_country_file_is_a_command() {
    let Ok(path) = std::env::var("SPLOGBOOK_CTY_DAT") else {
        eprintln!("REAL COUNTRY FILE NOT REQUESTED: set SPLOGBOOK_CTY_DAT to its path");
        return;
    };
    let text = crate::core::reference::cty::read_country_file(std::path::Path::new(&path))
        .expect("country file");
    check_country_file(&text, 1000);
}

fn check_country_file(text: &str, at_least: usize) {
    let data = crate::core::reference::cty::CtyData::parse(text).expect("cty.dat");
    let calls = data.exact_calls();
    assert!(calls.len() >= at_least, "{} calls", calls.len());
    for call in calls {
        assert!(!is_not_a_callsign(&call.matched), "{}", call.matched);
    }
}

#[test]
fn numbers_and_commands_are_never_callsigns() {
    for text in [
        "14025",
        "599",
        "5",
        "+",
        "-3",
        ".",
        "14..2",
        "CW",
        "cw",
        " FT8 ",
        "20M",
        "70CM",
        "RUN",
        "SP",
        "S&P",
        "SPLIT",
        "SPLIT ABC",
        "UP",
        "UP 2",
        "SPOT",
        "SPOTME",
        "OPON",
        "OPON X",
        "OPOFF",
        "HELP",
        "NOSPLIT",
    ] {
        assert!(is_not_a_callsign(text), "{text}");
    }
}

#[test]
fn khz_are_grouped_and_exact() {
    assert_eq!(format_khz(14_025_100, ','), "14\u{a0}025,1");
    assert_eq!(format_khz(14_025_000, '.'), "14\u{a0}025");
    assert_eq!(format_khz(7_000_050, '.'), "7\u{a0}000.05");
    assert_eq!(format_khz(475_000, ','), "475");
    assert_eq!(format_khz(10_489_650_125, ','), "10\u{a0}489\u{a0}650,125");
}

#[test]
fn a_data_reading_of_the_radio_keeps_the_digital_mode_of_the_form() {
    for (form, before, now, kept) in [
        ("FT8", "USB", "PKTUSB", true),
        ("ft8", "USB", "DATA-U", true),
        ("PSK31", "USB", "USB-D", true),
        ("FT8", "USB", "USB", true),
        ("FT8", "PKTUSB", "USB", false),
        ("FT8", "PKTUSB", "CW", false),
        ("USB", "USB", "PKTUSB", false),
        ("CW", "CW", "CW", false),
    ] {
        assert_eq!(
            radio_keeps_digital_mode(form, before, now),
            kept,
            "{form}: {before} -> {now}"
        );
    }
}
