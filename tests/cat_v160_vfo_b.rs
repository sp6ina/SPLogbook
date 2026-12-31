// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 7A: VFO B i split, jedna tabela dla wszystkich sterowników.
//!
//! **Zero sprzętu, zero portów szeregowych, zero RF.** Atrapa pamięta oba VFO, emisje i split,
//! więc test sprawdza, na czym radio by nadało, a nie tylko, co program wysłał. Sterowniki są
//! produkcyjne. Stan z odczytu to ten sam, z którego QSO bierze częstotliwość i emisję.

use splogbook::cat::backend::RigBackend;
use splogbook::cat::rig::{RigCommand, RigError, RigState, VfoButton};
use splogbook::cat::tune::{CommandSink, SplitRequest, TuneProblem, TuneRequest, apply_tune};

#[path = "support/net_sim.rs"]
mod net_sim;
#[path = "support/radio_sim.rs"]
mod radio_sim;

use net_sim::{connected, name_of};
use radio_sim::{HZ_A, HZ_B, Model, SharedRadio, lock, radio};

const ALL: [Model; 14] = [
    Model::Ftdx101,
    Model::Ftdx10,
    Model::Ftdx3000,
    Model::Ft991a,
    Model::Ts590,
    Model::Ts890,
    Model::Ts990,
    Model::K3,
    Model::K4,
    Model::Ic7300,
    Model::Ic706,
    Model::Tci,
    Model::Flrig,
    Model::Hamlib,
];

/// Radio, które umie odbierać na VFO B, a program widzi to z odczytu.
fn receives_on_b(model: Model) -> bool {
    !matches!(
        model,
        Model::Ft991a | Model::K3 | Model::K4 | Model::Tci | Model::Ic7300 | Model::Ic706
    )
}

/// Radio, które podaje częstotliwość i emisję VFO w użyciu, ale nie jego literę.
fn follows_b_without_a_name(model: Model) -> bool {
    matches!(model, Model::Ic7300 | Model::Ic706)
}

/// Stary Icom nie podaje splitu.
fn tells_split(model: Model) -> bool {
    model != Model::Ic706
}

async fn read(backend: &mut Box<dyn RigBackend>) -> RigState {
    for _ in 0..2 {
        backend.poll().await.expect("poll");
    }
    backend.poll().await.expect("poll")
}

/// TCI nie potwierdza poleceń: serwer wykonuje je i rozsyła nowy stan.
async fn arrived(model: Model, backend: &mut Box<dyn RigBackend>) {
    if model == Model::Tci {
        // Każdy odczyt czeka na ciszę, więc zajęty procesor nie zmienia wyniku.
        for _ in 0..20 {
            backend.poll().await.expect("poll");
        }
    }
}

fn split(enabled: bool) -> RigCommand {
    RigCommand::SetSplit {
        enabled,
        tx_vfo: "VFOB".to_string(),
    }
}

fn set_mode(mode: &str) -> RigCommand {
    RigCommand::SetMode {
        mode: mode.to_string(),
        passband_hz: 0,
    }
}

/// To, co widzi operator i co trafia do QSO, zgadza się z radiem.
fn assert_shown(name: &str, radio: &SharedRadio, state: &RigState) {
    let radio = lock(radio);
    let (rx_hz, rx_mode) = radio.receives_on();
    assert_eq!(state.frequency_hz, rx_hz, "{name}: frequency");
    // Yaesu podaje CW ze wstęgą (`CW-U`).
    let mode = state.mode.trim_end_matches("-U");
    assert_eq!(mode, name_of(rx_mode), "{name}: mode");
    if !tells_split(radio.model) {
        assert_eq!(state.tx_frequency_hz, None, "{name}: TX is not known");
        return;
    }
    assert_eq!(state.split_enabled, radio.split, "{name}: split");
    let tx_hz = radio.split.then(|| radio.transmits_on().0);
    assert_eq!(state.tx_frequency_hz, tx_hz, "{name}: TX frequency");
    if !follows_b_without_a_name(radio.model) {
        let vfo = |b| if b { "VFOB" } else { "VFOA" };
        assert_eq!(state.vfo, vfo(radio.on_b), "{name}: VFO");
        assert_eq!(state.tx_vfo, vfo(radio.tx_on_b()), "{name}: TX VFO");
    }
}

fn no_foreign_commands(name: &str, radio: &SharedRadio) {
    let radio = lock(radio);
    let sent = &radio.frames;
    if radio.model == Model::Ftdx101 {
        // Na FTDX101 `FT0`/`FT1` przełącza nadajnik tam i z powrotem.
        let toggles = sent.iter().any(|f| matches!(f.as_str(), "FT0;" | "FT1;"));
        assert!(!toggles, "{name}: {sent:?}");
    }
    if matches!(radio.model, Model::K3 | Model::K4) {
        // Każde ustawienie `FR` kończy split.
        assert!(
            !sent.iter().any(|f| f.starts_with("FR")),
            "{name}: {sent:?}"
        );
    }
    // Nieznane mogą być tylko odczyty, na które stary Icom odpowiada odmową.
    if radio.model != Model::Ic706 {
        assert_eq!(radio.unknown, Vec::<String>::new(), "{name}");
    }
}

/// VFO A z LSB i VFO B z CW: wyświetlacz i QSO dostają to VFO, na którym radio odbiera.
#[tokio::test]
async fn the_program_shows_the_vfo_the_radio_receives_on() {
    for model in ALL {
        for on_b in [false, true] {
            for with_split in [false, true] {
                if on_b && !receives_on_b(model) && !follows_b_without_a_name(model) {
                    continue;
                }
                let name = format!("{model:?}, B: {on_b}, split: {with_split}");
                let radio = radio(model);
                {
                    let mut radio = lock(&radio);
                    radio.on_b = on_b;
                    radio.split = with_split;
                    if model != Model::Tci {
                        radio.mode = ['1', '3'];
                    }
                }
                let mut backend = connected(&radio).await;
                assert_shown(&name, &radio, &read(&mut backend).await);
                no_foreign_commands(&name, &radio);
            }
        }
    }
}

/// Operator zmienia VFO i split na radiu, gdy program jest już połączony.
#[tokio::test]
async fn changes_made_on_the_radio_are_noticed() {
    // Bez powiadomień: radio ich odmawia, więc program musi pytać o wszystko.
    for model in ALL {
        if model == Model::Tci {
            continue;
        }
        let radio = radio(model);
        lock(&radio).mode = ['1', '3'];
        lock(&radio).refuses = vec!["AI"];
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        lock(&radio).on_b = receives_on_b(model);
        lock(&radio).split = true;
        lock(&radio).hz = [HZ_A + 1_000, HZ_B + 1_000];
        assert_shown(&format!("{model:?}"), &radio, &read(&mut backend).await);
    }
}

/// Split z programu: nadawanie na podanej częstotliwości z emisją odbioru, a odbiór bez zmian.
#[tokio::test]
async fn split_from_the_program_transmits_with_the_mode_of_reception() {
    const TX_HZ: u64 = 7_076_000;
    for model in ALL {
        for on_b in [false, true] {
            if on_b && !receives_on_b(model) {
                continue;
            }
            let name = format!("{model:?}, B: {on_b}");
            let radio = radio(model);
            lock(&radio).on_b = on_b;
            // Drugie VFO zostało z innej emisji.
            if model != Model::Tci {
                lock(&radio).mode = if on_b { ['3', '1'] } else { ['1', '3'] };
            }
            let mut backend = connected(&radio).await;
            read(&mut backend).await;
            if model == Model::Ic706 {
                lock(&radio).hz[1] = TX_HZ;
            } else {
                backend
                    .execute(&RigCommand::SetSplitFrequency(TX_HZ))
                    .await
                    .unwrap_or_else(|error| panic!("{name}: {error}"));
                arrived(model, &mut backend).await;
            }
            assert!(!lock(&radio).split, "{name}: the frequency alone");
            lock(&radio).history.clear();
            backend
                .execute(&split(true))
                .await
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            arrived(model, &mut backend).await;
            {
                let radio = lock(&radio);
                assert!(radio.split, "{name}");
                assert_eq!(radio.on_b, on_b, "{name}: reception stays");
                assert_eq!(radio.transmits_on(), (TX_HZ, '1'), "{name}");
                let hz = if on_b { HZ_B } else { HZ_A };
                assert_eq!(radio.receives_on(), (hz, '1'), "{name}");
                for (split, _, transmits) in &radio.history {
                    // Hamlib włącza split poleceniem wcześniejszym niż emisja nadawania.
                    if *split && model != Model::Hamlib {
                        assert_eq!(*transmits, (TX_HZ, '1'), "{name}: on the way");
                    }
                }
            }
            if model != Model::Ic706 {
                assert_shown(&name, &radio, &read(&mut backend).await);
            }
            // Zmiana emisji w splicie dotyczy obu VFO.
            backend
                .execute(&set_mode("CW"))
                .await
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            arrived(model, &mut backend).await;
            assert!(lock(&radio).split, "{name}: still split");
            assert_eq!(lock(&radio).transmits_on(), (TX_HZ, '3'), "{name}");
            assert_eq!(lock(&radio).receives_on().1, '3', "{name}");
            backend.execute(&split(false)).await.expect("split off");
            arrived(model, &mut backend).await;
            assert!(!lock(&radio).split, "{name}: off");
            no_foreign_commands(&name, &radio);
        }
    }
}

/// Strojenie i emisja z programu dotyczą VFO, na którym radio odbiera.
#[tokio::test]
async fn tuning_changes_the_receiving_vfo_only() {
    for model in ALL {
        if !receives_on_b(model) && !follows_b_without_a_name(model) {
            continue;
        }
        let radio = radio(model);
        lock(&radio).on_b = true;
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        backend
            .execute(&RigCommand::SetFrequency(7_030_000))
            .await
            .expect("tune");
        backend.execute(&set_mode("CW")).await.expect("mode");
        assert_eq!(lock(&radio).hz, [HZ_A, 7_030_000], "{model:?}");
        assert_eq!(lock(&radio).mode, ['1', '3'], "{model:?}");
        assert_shown(&format!("{model:?}"), &radio, &read(&mut backend).await);
    }
}

/// Przycisk „⇄ A/B”: albo odbiór na drugim VFO, albo zamiana, zawsze zgodnie z opisem.
#[tokio::test]
async fn the_button_does_what_it_says() {
    for model in ALL {
        let name = format!("{model:?}");
        let radio = radio(model);
        if model != Model::Tci {
            lock(&radio).mode = ['1', '3'];
        }
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        match backend.capabilities().vfo_button {
            VfoButton::Select => {
                let select = RigCommand::SetVfo("VFOB".to_string());
                backend.execute(&select).await.expect("select");
                assert!(lock(&radio).on_b, "{name}");
                assert_eq!(lock(&radio).hz, [HZ_A, HZ_B], "{name}: no exchange");
            }
            VfoButton::Swap => {
                backend.execute(&RigCommand::SwapVfo).await.expect("swap");
                assert_eq!(lock(&radio).hz, [HZ_B, HZ_A], "{name}");
                assert!(!lock(&radio).on_b, "{name}");
                // Wybór VFO B, którego radio nie umie, nie udaje sukcesu.
                let select = RigCommand::SetVfo("VFOB".to_string());
                assert!(backend.execute(&select).await.is_err(), "{name}");
            }
            VfoButton::Unavailable => panic!("{name}: every model of the table has a command"),
        }
        assert_shown(&name, &radio, &read(&mut backend).await);
        no_foreign_commands(&name, &radio);
    }
}

struct Program<'a>(&'a mut Box<dyn RigBackend>);

impl CommandSink for Program<'_> {
    type Error = RigError;

    async fn execute(&mut self, command: RigCommand) -> Result<(), RigError> {
        self.0.execute(&command).await
    }

    fn is_unsupported(error: &RigError) -> bool {
        matches!(error, RigError::Unsupported { .. })
    }
}

fn spot_up_2() -> TuneRequest {
    TuneRequest {
        frequency_hz: 14_025_000,
        mode: Some(("CW".to_string(), 500)),
        split: SplitRequest::On(14_027_000),
    }
}

/// Spot „UP 2”, gdy radio stoi w splicie z poprzedniej stacji. W żadnej chwili nowy odbiór nie
/// łączy się ze starym nadawaniem.
#[tokio::test]
async fn a_spot_with_up_2_never_leaves_the_old_transmit_frequency() {
    for model in ALL {
        if model == Model::Ic706 {
            continue;
        }
        let name = format!("{model:?}");
        let radio = radio(model);
        lock(&radio).split = true;
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        lock(&radio).history.clear();
        let outcome = apply_tune(&mut Program(&mut backend), spot_up_2()).await;
        assert_eq!(outcome.problem, None, "{name}");
        assert_eq!(outcome.split, Some(true), "{name}");
        arrived(model, &mut backend).await;
        {
            let radio = lock(&radio);
            assert!(radio.split, "{name}");
            assert_eq!(radio.receives_on(), (14_025_000, '3'), "{name}");
            assert_eq!(radio.transmits_on(), (14_027_000, '3'), "{name}");
            for (split, receives, transmits) in &radio.history {
                let moved = receives.0 == 14_025_000 && *split;
                // Hamlib sam włącza split przed ustawieniem częstotliwości nadawania.
                if moved && model != Model::Hamlib {
                    assert_eq!(*transmits, (14_027_000, '3'), "{name}: {:?}", radio.history);
                }
            }
        }
        assert_shown(&name, &radio, &read(&mut backend).await);
        no_foreign_commands(&name, &radio);
    }
}

/// Emisja, której radio nie ustawiło na VFO nadawczym: split zostaje wyłączony, a program to
/// mówi.
#[tokio::test]
async fn a_refused_transmit_mode_leaves_split_off() {
    let cases = [
        (Model::Ftdx101, "MD13"),
        (Model::Ts990, "OM13"),
        (Model::K4, "MD$3"),
        (Model::Ic7300, "26 01 03"),
        (Model::Flrig, "rig.set_modeB"),
        (Model::Hamlib, "X"),
    ];
    for (model, refused) in cases {
        let radio = radio(model);
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        lock(&radio).refuses = vec![refused];
        let outcome = apply_tune(&mut Program(&mut backend), spot_up_2()).await;
        assert_eq!(
            outcome.problem,
            Some(TuneProblem::SplitLeftOff),
            "{model:?}"
        );
        assert!(!lock(&radio).split, "{model:?}");
        assert_eq!(lock(&radio).receives_on().0, 14_025_000, "{model:?}");
    }
}

/// Split, którego nie da się wyłączyć: radio zostaje, gdzie było.
#[tokio::test]
async fn a_split_that_stays_on_stops_the_tuning() {
    let cases = [
        (Model::Ftdx101, "ST0"),
        (Model::Ts890, "TB0"),
        (Model::K3, "FT0"),
        (Model::Ic7300, "0F 00"),
        (Model::Flrig, "rig.set_split"),
        (Model::Hamlib, "S 0"),
    ];
    for (model, refused) in cases {
        let radio = radio(model);
        lock(&radio).split = true;
        let mut backend = connected(&radio).await;
        read(&mut backend).await;
        lock(&radio).refuses = vec![refused];
        let outcome = apply_tune(&mut Program(&mut backend), spot_up_2()).await;
        assert_eq!(outcome.problem, Some(TuneProblem::NotTuned), "{model:?}");
        assert_eq!(lock(&radio).hz, [HZ_A, HZ_B], "{model:?}: not tuned");
    }
}
