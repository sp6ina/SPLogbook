// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use rodio::source::SineWave;
use rodio::{DeviceSinkBuilder, Player, Source};
use std::sync::OnceLock;
use std::sync::mpsc;
use std::time::Duration;

/// Sekwencja tonów: (częstotliwość Hz, amplituda, czas trwania ms).
type Tones = Vec<(f32, f32, u64)>;

/// Odtwarza sekwencję tonów.
fn play_chime(tones: &Tones) {
    let Ok(sink) = DeviceSinkBuilder::open_default_sink() else {
        log::warn!("Nie można otworzyć domyślnego wyjścia audio");
        return;
    };
    let player = Player::connect_new(sink.mixer());
    for &(freq, amp, ms) in tones {
        player.append(
            SineWave::new(freq)
                .take_duration(Duration::from_millis(ms))
                .amplify(amp),
        );
    }
    player.sleep_until_end();
}

/// Pojedynczy, współdzielony wątek odtwarzania dźwięków z ograniczoną kolejką.
/// Zapobiega tworzeniu nowego wątku przy każdym alercie oraz nieograniczonemu
/// gromadzeniu się zaległych sygnałów.
fn chime_worker() -> &'static mpsc::SyncSender<Tones> {
    static WORKER: OnceLock<mpsc::SyncSender<Tones>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Tones>(16);
        std::thread::Builder::new()
            .name("splogbook-audio".to_string())
            .spawn(move || {
                let mut cached_sink = DeviceSinkBuilder::open_default_sink().ok();
                while let Ok(tones) = rx.recv() {
                    if cached_sink.is_none() {
                        cached_sink = DeviceSinkBuilder::open_default_sink().ok();
                    }
                    if let Some(ref sink) = cached_sink {
                        let player = Player::connect_new(sink.mixer());
                        for &(freq, amp, ms) in &tones {
                            player.append(
                                SineWave::new(freq)
                                    .take_duration(Duration::from_millis(ms))
                                    .amplify(amp),
                            );
                        }
                        player.sleep_until_end();
                    } else {
                        play_chime(&tones);
                    }
                }
            })
            .expect("uruchomienie wątku audio");
        tx
    })
}

/// Wbudowany sygnał dźwiękowy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chime {
    NewDxcc,
    Duplicate,
    NewIota,
    QsoSaved,
    /// Krótka, wznosząca sekwencja sygnalizująca otwarcie pasma propagacyjnego.
    BandOpened,
}

impl Chime {
    fn tones(self) -> Tones {
        match self {
            Self::NewDxcc => vec![(440.0, 0.2, 150), (660.0, 0.2, 300)],
            Self::Duplicate => vec![(200.0, 0.2, 400)],
            Self::NewIota => vec![(523.25, 0.2, 100), (659.25, 0.2, 100), (783.99, 0.2, 200)],
            Self::QsoSaved => vec![(1000.0, 0.1, 50)],
            Self::BandOpened => vec![(392.0, 0.18, 120), (523.25, 0.18, 120), (659.25, 0.18, 240)],
        }
    }
}

/// Kolejkuje sygnał; przy pełnej kolejce jest pomijany. Testy jednostkowe nie grają, tylko
/// zapisują, co by zagrało.
pub fn play(chime: Chime) {
    #[cfg(test)]
    if played::record(chime) {
        return;
    }
    let _ = chime_worker().try_send(chime.tones());
}

/// Sygnały zagrane w bieżącym teście (wątku).
#[cfg(test)]
pub mod played {
    use super::Chime;
    use std::cell::RefCell;

    thread_local! {
        static LOG: RefCell<Vec<Chime>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn record(chime: Chime) -> bool {
        LOG.with_borrow_mut(|log| log.push(chime));
        true
    }

    /// Oddaje sygnały od poprzedniego wywołania.
    pub fn take() -> Vec<Chime> {
        LOG.with_borrow_mut(std::mem::take)
    }
}
