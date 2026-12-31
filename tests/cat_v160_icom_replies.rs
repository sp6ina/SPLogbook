// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 5A: odpowiedzi Icom CI-V należą do właściwych poleceń (`3.8`).
//!
//! **Zero sprzętu, zero portów szeregowych, zero RF.** Produkcyjny `IcomCiVBackend` rozmawia z
//! atrapą magistrali w pamięci, sterowaną przez test ramka po ramce; zegar jest sterowany.

use splogbook::cat::backend::RigBackend;
use splogbook::cat::native::icom::IcomCiVBackend;
use splogbook::cat::native::registry::ICOM_IC7300;
use splogbook::cat::native::transport::SerialConfig;
use splogbook::cat::rig::{RigCommand, RigError};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

const FB: &[u8] = &[0xFB];
const FA: &[u8] = &[0xFA];
const PTT_READ: &str = "1C00";
const PTT_ON: &str = "1C0001";
const PTT_OFF: &str = "1C0000";
/// 7,030 MHz i 14,074 MHz w zapisie CI-V.
const HZ_7030: [u8; 5] = [0x00, 0x00, 0x03, 0x07, 0x00];
const HZ_14074: [u8; 5] = [0x00, 0x40, 0x07, 0x14, 0x00];

/// Strona radia: test czyta polecenia i decyduje, co i kiedy odpowiada radio.
struct Bus {
    io: DuplexStream,
    echo: bool,
    buffer: Vec<u8>,
}

impl Bus {
    /// Następne polecenie programu (bez adresów), a `None`, gdy przez `limit` nic nie przyszło.
    async fn next(&mut self, limit: Duration) -> Option<String> {
        tokio::time::timeout(limit, async {
            loop {
                if let Some(end) = self.buffer.iter().position(|byte| *byte == 0xFD) {
                    let frame: Vec<u8> = self.buffer.drain(..=end).collect();
                    assert_eq!(frame[..4], [0xFE, 0xFE, 0x94, 0xE0], "{frame:02X?}");
                    if self.echo {
                        self.io.write_all(&frame).await.unwrap();
                    }
                    let body = &frame[4..frame.len() - 1];
                    return body.iter().map(|byte| format!("{byte:02X}")).collect();
                }
                let mut chunk = [0_u8; 64];
                let n = self.io.read(&mut chunk).await.unwrap();
                assert!(n > 0, "the program closed the line");
                self.buffer.extend_from_slice(&chunk[..n]);
            }
        })
        .await
        .ok()
    }

    async fn expect(&mut self, command: &str) {
        let got = self.next(Duration::from_secs(2)).await;
        assert_eq!(got.as_deref(), Some(command));
    }

    async fn raw(&mut self, bytes: &[u8]) {
        self.io.write_all(bytes).await.unwrap();
    }

    /// Ramka od radia do programu.
    async fn answer(&mut self, body: &[u8]) {
        self.raw(&[&[0xFE, 0xFE, 0xE0, 0x94][..], body, &[0xFD]].concat())
            .await;
    }

    async fn answer_hz(&mut self, hz: [u8; 5]) {
        self.answer(&[&[0x03][..], &hz].concat()).await;
    }
}

async fn session(echo: bool) -> (IcomCiVBackend, Bus) {
    let (program, radio) = tokio::io::duplex(4096);
    let mut backend = IcomCiVBackend::with_stream(
        program,
        SerialConfig::new("mem", 115_200),
        ICOM_IC7300.clone(),
        Some(0x94),
    );
    backend.connect().await.unwrap();
    let bus = Bus {
        io: radio,
        echo,
        buffer: Vec::new(),
    };
    (backend, bus)
}

/// Polecenie porzucone zaraz po wysłaniu (tak przerywa je `PTT OFF`): odpowiedzi jeszcze nie ma.
async fn abandoned(backend: &mut IcomCiVBackend, bus: &mut Bus, command: RigCommand, wire: &str) {
    tokio::select! {
        biased;
        () = bus.expect(wire) => {}
        result = backend.execute(&command) => panic!("answered without a reply: {result:?}"),
    }
}

/// Wykonuje polecenie, a równolegle prowadzi radio.
macro_rules! exchange {
    ($backend:expr, $command:expr, $radio:expr) => {{
        let command = $command;
        let (result, ()) = tokio::join!($backend.execute(&command), $radio);
        result
    }};
}

const QSY: RigCommand = RigCommand::SetFrequency(7_030_000);
const QSY_WIRE: &str = "050000030700";
const QSY_2: RigCommand = RigCommand::SetFrequency(14_074_000);
const QSY_2_WIRE: &str = "050040071400";

fn hz(backend: &IcomCiVBackend) -> u64 {
    backend.current_state().frequency_hz
}

/// `FA` spóźnione o jedno polecenie nie odrzuca następnego, a `FB` go nie potwierdza.
#[tokio::test(start_paused = true)]
async fn v160_civ_reply_late_by_one_command_belongs_to_the_earlier_one() {
    for echo in [false, true] {
        let (mut backend, mut bus) = session(echo).await;
        abandoned(&mut backend, &mut bus, QSY, QSY_WIRE).await;
        let result = exchange!(backend, QSY_2, async {
            bus.expect(QSY_2_WIRE).await;
            bus.answer(FA).await;
            bus.answer(FB).await;
        });
        assert_eq!(result, Ok(()), "echo {echo}");
        assert_eq!(hz(&backend), 14_074_000);

        abandoned(&mut backend, &mut bus, QSY, QSY_WIRE).await;
        let result = exchange!(backend, QSY_2, async {
            bus.expect(QSY_2_WIRE).await;
            bus.answer(FB).await;
            bus.answer(FA).await;
        });
        assert!(
            matches!(result, Err(RigError::Rejected { .. })),
            "echo {echo}: {result:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn v160_civ_replies_late_by_two_commands_are_both_skipped() {
    for echo in [false, true] {
        let (mut backend, mut bus) = session(echo).await;
        abandoned(&mut backend, &mut bus, QSY, QSY_WIRE).await;
        abandoned(&mut backend, &mut bus, QSY_2, QSY_2_WIRE).await;
        let result = exchange!(backend, RigCommand::SetPtt(false), async {
            bus.expect(PTT_OFF).await;
            bus.answer(FB).await;
            bus.answer(FB).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
            bus.answer(FA).await;
        });
        assert!(
            matches!(result, Err(RigError::Rejected { .. })),
            "echo {echo}: OFF was refused, the two late FB are not its answer: {result:?}"
        );
    }
}

/// Zgubiona odpowiedź: rachunek nie wie, czyje jest jedyne `FB`, więc program pyta radio.
/// Następne polecenie jest już liczone normalnie.
#[tokio::test(start_paused = true)]
async fn v160_civ_lost_reply_is_settled_by_a_reading_and_never_shifts_the_count() {
    for echo in [false, true] {
        let (mut backend, mut bus) = session(echo).await;
        abandoned(&mut backend, &mut bus, QSY, QSY_WIRE).await;
        let result = exchange!(backend, QSY_2, async {
            bus.expect(QSY_2_WIRE).await;
            bus.answer(FB).await;
            bus.expect("03").await;
            bus.answer_hz(HZ_14074).await;
        });
        assert_eq!(result, Ok(()), "echo {echo}");
        assert_eq!(hz(&backend), 14_074_000);

        let result = exchange!(backend, QSY, async {
            bus.expect(QSY_WIRE).await;
            bus.answer(FB).await;
        });
        assert_eq!(result, Ok(()), "echo {echo}: the count is not shifted");
        assert_eq!(bus.next(Duration::from_millis(300)).await, None);
    }
}

/// Radio ma inną częstotliwość niż żądana: stan jej nie dostaje.
#[tokio::test(start_paused = true)]
async fn v160_civ_state_never_holds_a_value_the_radio_did_not_accept() {
    let (mut backend, mut bus) = session(false).await;
    let result = exchange!(backend, QSY, async {
        bus.expect(QSY_WIRE).await;
        bus.answer(FB).await;
    });
    assert_eq!(result, Ok(()));

    abandoned(&mut backend, &mut bus, QSY, QSY_WIRE).await;
    let result = exchange!(backend, QSY_2, async {
        bus.expect(QSY_2_WIRE).await;
        bus.answer(FB).await;
        bus.expect("03").await;
        bus.answer_hz(HZ_7030).await;
    });
    assert!(result.is_err(), "{result:?}");
    assert_eq!(hz(&backend), 7_030_000);

    // Emisja: radio przyjęło USB, ale nie tryb DATA.
    let mode = RigCommand::SetMode {
        mode: "DATA-U".to_string(),
        passband_hz: 0,
    };
    let result = exchange!(backend, mode, async {
        let base = bus.next(Duration::from_secs(1)).await.unwrap();
        assert!(base.starts_with("0601"), "{base}");
        bus.answer(FB).await;
        bus.expect("1A060101").await;
        bus.answer(FA).await;
    });
    assert_eq!(result, Ok(()));
    assert_eq!(backend.current_state().mode, "USB");

    // Podział częstotliwości: najpierw emisja drugiego VFO, na końcu split.
    let split = RigCommand::SetSplit {
        enabled: true,
        tx_vfo: "VFOB".to_string(),
    };
    let result = exchange!(backend, split, async {
        bus.expect("2600").await;
        bus.answer(&[0x26, 0x00, 0x01, 0x00, 0x01]).await;
        bus.expect("2601010001").await;
        bus.answer(FB).await;
        bus.expect("2601").await;
        bus.answer(&[0x26, 0x01, 0x01, 0x00, 0x01]).await;
        bus.expect("0F01").await;
        bus.answer(FA).await;
    });
    assert!(result.is_err());
    assert!(!backend.current_state().split_enabled);
}

/// Odpowiedź radia zgubiona dawno temu nie zabiera odpowiedzi następnemu poleceniu.
#[tokio::test(start_paused = true)]
async fn v160_civ_reply_is_lost_after_a_second() {
    let (mut backend, mut bus) = session(false).await;
    abandoned(&mut backend, &mut bus, QSY, QSY_WIRE).await;
    // Porzucone dopiero z chwilą następnego polecenia.
    abandoned(&mut backend, &mut bus, QSY_2, QSY_2_WIRE).await;
    let result = exchange!(backend, RigCommand::SetPtt(false), async {
        bus.expect(PTT_OFF).await;
        bus.answer(FB).await;
        bus.expect(PTT_READ).await;
        bus.answer(&[0x1C, 0x00, 0x00]).await;
    });
    assert_eq!(result, Ok(()));

    abandoned(&mut backend, &mut bus, QSY, QSY_WIRE).await;
    let result = exchange!(backend, RigCommand::SetSplitFrequency(7_030_000), async {
        bus.expect("25010000030700").await;
        tokio::time::sleep(Duration::from_millis(400)).await;
    });
    assert!(result.is_err(), "no reply at all");
    tokio::time::sleep(Duration::from_millis(500)).await;
    // Pierwsze QSY porzucone ponad sekundę temu, drugie polecenie pół sekundy temu.
    let result = exchange!(backend, QSY_2, async {
        bus.expect(QSY_2_WIRE).await;
        bus.answer(FB).await;
        bus.answer(FB).await;
    });
    assert_eq!(result, Ok(()), "one abandoned command left, two replies");
}

/// Podwójne `FB`: przy echu druga ramka przychodzi przed echem następnego polecenia, więc go
/// nie potwierdza.
#[tokio::test(start_paused = true)]
async fn v160_civ_double_reply_does_not_answer_the_next_command_when_echo_is_visible() {
    let (mut backend, mut bus) = session(true).await;
    let result = exchange!(backend, QSY, async {
        bus.expect(QSY_WIRE).await;
        bus.answer(FB).await;
        bus.answer(FB).await;
    });
    assert_eq!(result, Ok(()));
    let result = exchange!(backend, QSY_2, async {
        bus.expect(QSY_2_WIRE).await;
        bus.answer(FA).await;
    });
    assert!(
        matches!(result, Err(RigError::Rejected { .. })),
        "{result:?}"
    );
    assert_eq!(hz(&backend), 7_030_000);
}

/// Odpowiedź na odczyt `1C 00` i potwierdzenie zapisu `1C 00 xx` to dwie różne rzeczy.
#[tokio::test(start_paused = true)]
async fn v160_civ_ptt_reading_is_not_an_acknowledgement() {
    for echo in [false, true] {
        let (mut backend, mut bus) = session(echo).await;
        tokio::select! {
            biased;
            () = bus.expect(PTT_READ) => {}
            result = backend.verify_ptt() => panic!("{result:?}"),
        }
        // Spóźnione „RX” sprzed włączenia nadajnika; radio odmawia OFF.
        let result = exchange!(backend, RigCommand::SetPtt(false), async {
            bus.expect(PTT_OFF).await;
            bus.answer(&[0x1C, 0x00, 0x00]).await;
            bus.answer(FA).await;
        });
        assert!(
            matches!(result, Err(RigError::Rejected { .. })),
            "echo {echo}: {result:?}"
        );
    }
}

/// `FB` na OFF nie jest dowodem RX: rozłączenie dalej wysyła OFF, a stan zmienia dopiero odczyt.
#[tokio::test(start_paused = true)]
async fn v160_civ_acknowledged_off_is_not_a_proof_of_receive() {
    let (mut backend, mut bus) = session(false).await;
    let result = exchange!(backend, RigCommand::SetPtt(true), async {
        bus.expect(PTT_ON).await;
        bus.answer(FB).await;
    });
    assert_eq!(result, Ok(()));
    let result = exchange!(backend, RigCommand::SetPtt(false), async {
        bus.expect(PTT_OFF).await;
        bus.answer(FB).await;
    });
    assert_eq!(result, Ok(()));
    assert!(backend.current_state().ptt, "nobody has read the state yet");
    let (state, ()) = tokio::join!(backend.verify_ptt(), async {
        bus.expect(PTT_READ).await;
        bus.answer(&[0x1C, 0x00, 0x00]).await;
    });
    assert!(!state.unwrap().ptt);
    assert!(backend.ptt_reading_fresh());
}

/// Kolizja (`FC`): OFF wychodzi jeszcze raz, ON nigdy.
#[tokio::test(start_paused = true)]
async fn v160_civ_collision_repeats_off_but_never_on() {
    let jam = [0xFC, 0xFC, 0xFC, 0xFC, 0xFC, 0xFD];
    for echo in [false, true] {
        // Kod kolizji sam oraz w środku ramki.
        for prefix in [&[][..], &[0xFE, 0xFE, 0xE0, 0x94][..]] {
            let (mut backend, mut bus) = session(echo).await;
            let result = exchange!(backend, RigCommand::SetPtt(false), async {
                bus.expect(PTT_OFF).await;
                bus.raw(&[prefix, &jam].concat()).await;
                bus.expect(PTT_OFF).await;
                bus.answer(FB).await;
                // Które z dwóch OFF zostało przyjęte, rozstrzyga odczyt.
                bus.expect(PTT_READ).await;
                bus.answer(&[0x1C, 0x00, 0x00]).await;
            });
            assert_eq!(result, Ok(()), "echo {echo}");

            let result = exchange!(backend, RigCommand::SetPtt(true), async {
                bus.expect(PTT_ON).await;
                bus.raw(&[prefix, &jam].concat()).await;
                // Awaryjne OFF, a nie drugie ON.
                bus.expect(PTT_OFF).await;
            });
            assert!(result.is_err(), "echo {echo}");
            assert_eq!(bus.next(Duration::from_secs(1)).await, None);
        }
    }
}

/// Magistrala jest wspólna: ramki innych urządzeń i ramki rozsyłane nie są odpowiedzią.
#[tokio::test(start_paused = true)]
async fn v160_civ_foreign_and_broadcast_frames_are_not_replies() {
    for echo in [false, true] {
        let (mut backend, mut bus) = session(echo).await;
        let result = exchange!(backend, QSY, async {
            bus.expect(QSY_WIRE).await;
            // Inne radio odmawia programowi i komuś innemu.
            bus.raw(&[0xFE, 0xFE, 0xE0, 0x70, 0xFA, 0xFD]).await;
            bus.raw(&[0xFE, 0xFE, 0xE1, 0x94, 0xFA, 0xFD]).await;
            // Inne radio rozsyła swoją częstotliwość.
            bus.raw(&[
                0xFE, 0xFE, 0x00, 0x70, 0x00, 0x00, 0x00, 0x50, 0x03, 0x00, 0xFD,
            ])
            .await;
            // Nasze radio rozsyła zmianę emisji (`01`): CW.
            bus.raw(&[0xFE, 0xFE, 0x00, 0x94, 0x01, 0x03, 0x01, 0xFD])
                .await;
            bus.answer(FB).await;
        });
        assert_eq!(result, Ok(()), "echo {echo}");
        assert_eq!(hz(&backend), 7_030_000);
        assert_eq!(backend.current_state().mode, "CW");
        // Częstotliwość rozsyłana przez nasze radio (`00`).
        let result = exchange!(backend, RigCommand::SetPtt(false), async {
            bus.expect(PTT_OFF).await;
            bus.raw(&[&[0xFE, 0xFE, 0x00, 0x94, 0x00][..], &HZ_14074, &[0xFD]].concat())
                .await;
            // Potem inne radio rozsyła swoją: nie jest nasza.
            bus.raw(&[&[0xFE, 0xFE, 0x00, 0x70, 0x00][..], &HZ_7030, &[0xFD]].concat())
                .await;
            bus.answer(FB).await;
        });
        assert_eq!(result, Ok(()));
        assert_eq!(hz(&backend), 14_074_000);
    }
}

/// Echo wyłączone w radiu w trakcie sesji: jedno polecenie kończy się limitem czasu, następne
/// działają dalej.
#[tokio::test(start_paused = true)]
async fn v160_civ_echo_switched_off_during_the_session_recovers() {
    let (mut backend, mut bus) = session(true).await;
    let result = exchange!(backend, QSY, async {
        bus.expect(QSY_WIRE).await;
        bus.answer(FB).await;
    });
    assert_eq!(result, Ok(()));
    bus.echo = false;
    let (first, ()) = tokio::join!(backend.verify_ptt(), async {
        while bus.next(Duration::from_millis(400)).await.is_some() {
            bus.answer(&[0x1C, 0x00, 0x00]).await;
        }
    });
    assert!(first.is_err(), "{first:?}");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let result = exchange!(backend, QSY_2, async {
        bus.expect(QSY_2_WIRE).await;
        bus.answer(FB).await;
    });
    assert_eq!(result, Ok(()));
}
