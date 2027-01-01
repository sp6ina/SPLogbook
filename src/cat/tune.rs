// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Strojenie na spot jako jedna uporządkowana sekwencja poleceń CAT (STAGE-V140-S9).
//!
//! Osobne zadania dla częstotliwości, emisji i split mogą wykonać się w dowolnej kolejności.
//! Tu kolejność jest stała (`v1.6.0` 7A): najpierw split gaśnie, potem idą częstotliwość i
//! emisja odbioru oraz częstotliwość nadawania, a split wraca na końcu, razem z emisją VFO
//! nadawczego. Dzięki temu radio w żadnej chwili nie może nadawać na poprzedniej częstotliwości
//! ani emisji, a przerwana sekwencja zostawia split wyłączony albo jawne ostrzeżenie.

use crate::cat::rig::RigCommand;
use crate::core::i18n::{Msg, key};
use std::future::Future;

/// VFO nadawczy przy pracy split (ten sam, którego używa przełącznik split w GUI).
pub const SPLIT_TX_VFO: &str = "VFOB";

/// Co zrobić z pracą split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitRequest {
    /// Nie zmieniać.
    Keep,
    /// Wyłączyć split.
    Off,
    /// Nadawać na podanej częstotliwości (Hz).
    On(u64),
}

/// Strojenie na stację: częstotliwość odbioru, opcjonalnie emisja i split.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuneRequest {
    pub frequency_hz: u64,
    /// Emisja radia i szerokość pasma.
    pub mode: Option<(String, u32)>,
    pub split: SplitRequest,
}

/// Czego w strojeniu nie udało się zrobić, a co zmienia sposób nadawania.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuneProblem {
    /// Split był albo mógł być włączony i nie dał się wyłączyć: radia nie przestrojono.
    NotTuned,
    /// Radio nie przyjęło częstotliwości odbioru.
    FrequencyRefused,
    /// Radio jest przestrojone, ale nie przyjęło emisji.
    ModeRefused,
    /// FlexRadio nie ma drugiego slice'a tego programu; split jest wyłączony.
    NoSecondSlice,
    /// Radio jest przestrojone, ale split pozostał wyłączony.
    SplitLeftOff,
    /// Split nie dał się włączyć i nie wiadomo, czy jest wyłączony.
    SplitUnknown,
}

impl TuneProblem {
    #[must_use]
    pub fn msg(self) -> Msg {
        Msg::new(match self {
            Self::NotTuned => key::TUNE_NOT_TUNED,
            Self::FrequencyRefused => key::TUNE_FREQUENCY_REFUSED,
            Self::ModeRefused => key::TUNE_MODE_REFUSED,
            Self::NoSecondSlice => key::TUNE_NO_SECOND_SLICE,
            Self::SplitLeftOff => key::TUNE_SPLIT_LEFT_OFF,
            Self::SplitUnknown => key::TUNE_SPLIT_UNKNOWN,
        })
    }
}

/// Wynik strojenia: które części się udały.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TuneOutcome {
    pub problem: Option<TuneProblem>,
    pub frequency: bool,
    pub mode: bool,
    /// Stan split po strojeniu, jeśli został zmieniony.
    pub split: Option<bool>,
}

/// Cel poleceń CAT (aktywny odbiornik w hubie albo atrapa w testach).
pub trait CommandSink {
    type Error: std::fmt::Display;

    fn execute(
        &mut self,
        command: RigCommand,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Czy błąd znaczy, że radio nie ma tego polecenia, więc nic się w nim nie zmieniło.
    fn is_unsupported(error: &Self::Error) -> bool;
}

fn split_command(enabled: bool) -> RigCommand {
    RigCommand::SetSplit {
        enabled,
        tx_vfo: SPLIT_TX_VFO.to_string(),
    }
}

/// Wykonuje strojenie w ustalonej kolejności. Nieudane wyłączenie splitu albo ustawienie
/// częstotliwości przerywa sekwencję, a bez ustawionej emisji split nie jest włączany.
pub async fn apply_tune<S: CommandSink>(sink: &mut S, request: TuneRequest) -> TuneOutcome {
    let mut outcome = TuneOutcome::default();
    let mut has_split = true;
    if request.split != SplitRequest::Keep {
        match sink.execute(split_command(false)).await {
            Ok(()) => outcome.split = Some(false),
            Err(e) if S::is_unsupported(&e) => has_split = false,
            Err(e) => {
                log::warn!("CAT: split not switched off, the radio is not tuned: {e}");
                outcome.problem = Some(TuneProblem::NotTuned);
                return outcome;
            }
        }
    }
    if let Err(e) = sink
        .execute(RigCommand::SetFrequency(request.frequency_hz))
        .await
    {
        log::warn!("CAT: cannot tune to {} Hz: {e}", request.frequency_hz);
        outcome.problem = Some(TuneProblem::FrequencyRefused);
        return outcome;
    }
    outcome.frequency = true;

    let mode_wanted = request.mode.is_some();
    if let Some((mode, passband_hz)) = request.mode {
        match sink
            .execute(RigCommand::SetMode {
                mode: mode.clone(),
                passband_hz,
            })
            .await
        {
            Ok(()) => outcome.mode = true,
            Err(e) => {
                log::warn!("CAT: cannot set mode {mode}: {e}");
                outcome.problem = Some(TuneProblem::ModeRefused);
            }
        }
    }

    let SplitRequest::On(tx_hz) = request.split else {
        return outcome;
    };
    if !has_split || (mode_wanted && !outcome.mode) {
        outcome.problem = Some(TuneProblem::SplitLeftOff);
        return outcome;
    }
    if let Err(e) = sink.execute(RigCommand::SetSplitFrequency(tx_hz)).await {
        log::warn!("CAT: split not enabled, TX frequency {tx_hz} Hz rejected: {e}");
        outcome.problem = Some(
            if e.to_string().contains(crate::cat::rig::NO_SECOND_SLICE) {
                TuneProblem::NoSecondSlice
            } else {
                TuneProblem::SplitLeftOff
            },
        );
        return outcome;
    }
    match sink.execute(split_command(true)).await {
        Ok(()) => outcome.split = Some(true),
        Err(e) => {
            log::warn!("CAT: cannot enable split: {e}");
            // Polecenie mogło dotrzeć mimo błędu.
            outcome.problem = Some(match sink.execute(split_command(false)).await {
                Ok(()) => TuneProblem::SplitLeftOff,
                Err(e) => {
                    log::warn!("CAT: cannot switch split off: {e}");
                    outcome.split = None;
                    TuneProblem::SplitUnknown
                }
            });
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Atrapa radia: zapisuje polecenia i odrzuca wskazane rodzaje.
    #[derive(Default)]
    struct FakeRig {
        sent: Vec<RigCommand>,
        reject: Vec<fn(&RigCommand) -> bool>,
        /// Po pierwszej odmowie radio nie odpowiada na nic.
        dies_after_refusal: bool,
        dead: bool,
    }

    impl CommandSink for FakeRig {
        type Error = &'static str;

        fn execute(
            &mut self,
            command: RigCommand,
        ) -> impl Future<Output = Result<(), &'static str>> + Send {
            let rejected = self.dead || self.reject.iter().any(|f| f(&command));
            self.dead |= rejected && self.dies_after_refusal;
            self.sent.push(command);
            std::future::ready(if rejected { Err("no answer") } else { Ok(()) })
        }

        fn is_unsupported(error: &&'static str) -> bool {
            *error == "unsupported"
        }
    }

    /// Radio bez splitu w opisie poleceń.
    struct NoSplit(Vec<RigCommand>);

    impl CommandSink for NoSplit {
        type Error = &'static str;

        fn execute(
            &mut self,
            command: RigCommand,
        ) -> impl Future<Output = Result<(), &'static str>> + Send {
            let known = !matches!(
                command,
                RigCommand::SetSplit { .. } | RigCommand::SetSplitFrequency(_)
            );
            self.0.push(command);
            std::future::ready(if known { Ok(()) } else { Err("unsupported") })
        }

        fn is_unsupported(error: &&'static str) -> bool {
            *error == "unsupported"
        }
    }

    fn request(split: SplitRequest) -> TuneRequest {
        TuneRequest {
            frequency_hz: 14_025_000,
            mode: Some(("CW".to_string(), 500)),
            split,
        }
    }

    fn split(enabled: bool) -> RigCommand {
        RigCommand::SetSplit {
            enabled,
            tx_vfo: SPLIT_TX_VFO.to_string(),
        }
    }

    #[tokio::test]
    async fn split_is_enabled_after_the_tx_frequency_in_a_fixed_order() {
        let mut rig = FakeRig::default();
        let outcome = apply_tune(&mut rig, request(SplitRequest::On(14_027_000))).await;
        assert_eq!(
            rig.sent,
            vec![
                split(false),
                RigCommand::SetFrequency(14_025_000),
                RigCommand::SetMode {
                    mode: "CW".to_string(),
                    passband_hz: 500
                },
                RigCommand::SetSplitFrequency(14_027_000),
                split(true),
            ]
        );
        assert_eq!(
            outcome,
            TuneOutcome {
                problem: None,
                frequency: true,
                mode: true,
                split: Some(true)
            }
        );
    }

    #[tokio::test]
    async fn rejected_tx_frequency_never_enables_split() {
        let mut rig = FakeRig {
            reject: vec![|c| matches!(c, RigCommand::SetSplitFrequency(_))],
            ..FakeRig::default()
        };
        let outcome = apply_tune(&mut rig, request(SplitRequest::On(14_027_000))).await;
        assert!(!rig.sent.contains(&split(true)));
        assert_eq!(outcome.split, Some(false));
        assert_eq!(outcome.problem, Some(TuneProblem::SplitLeftOff));
    }

    /// Każde polecenie sekwencji może zawieść: split jest potem wyłączony albo jest ostrzeżenie,
    /// że nie wiadomo.
    #[tokio::test]
    async fn v160_7a_a_failure_midway_never_leaves_split_on_unnoticed() {
        let any: [fn(&RigCommand) -> bool; 6] = [
            |c| matches!(c, RigCommand::SetSplit { enabled: false, .. }),
            |c| matches!(c, RigCommand::SetFrequency(_)),
            |c| matches!(c, RigCommand::SetMode { .. }),
            |c| matches!(c, RigCommand::SetSplitFrequency(_)),
            |c| matches!(c, RigCommand::SetSplit { enabled: true, .. }),
            |c| matches!(c, RigCommand::SetSplit { .. }),
        ];
        let mut problems = Vec::new();
        for reject in any {
            let mut rig = FakeRig {
                reject: vec![reject],
                ..FakeRig::default()
            };
            let outcome = apply_tune(&mut rig, request(SplitRequest::On(14_027_000))).await;
            assert_ne!(outcome.split, Some(true));
            problems.push(outcome.problem);
        }
        let left_off = Some(TuneProblem::SplitLeftOff);
        let not_tuned = Some(TuneProblem::NotTuned);
        let refused = Some(TuneProblem::FrequencyRefused);
        let expected = [not_tuned, refused, left_off, left_off, left_off, not_tuned];
        assert_eq!(problems, expected);

        // Włączenie i cofnięcie zawiodły: polecenie mogło dotrzeć.
        let mut rig = FakeRig::default();
        let on_then_nothing: fn(&RigCommand) -> bool =
            |c| matches!(c, RigCommand::SetSplit { enabled: true, .. });
        rig.reject.push(on_then_nothing);
        rig.dies_after_refusal = true;
        let outcome = apply_tune(&mut rig, request(SplitRequest::On(14_027_000))).await;
        assert_eq!(outcome.problem, Some(TuneProblem::SplitUnknown));
        assert_eq!(outcome.split, None);
    }

    #[tokio::test]
    async fn v160_7a_a_radio_without_split_is_tuned_and_says_so() {
        let mut rig = NoSplit(Vec::new());
        let outcome = apply_tune(&mut rig, request(SplitRequest::On(14_027_000))).await;
        assert!(outcome.frequency && outcome.mode);
        assert_eq!(outcome.problem, Some(TuneProblem::SplitLeftOff));
        let mut rig = NoSplit(Vec::new());
        let outcome = apply_tune(&mut rig, request(SplitRequest::Off)).await;
        assert!(outcome.frequency && outcome.problem.is_none());
    }

    #[tokio::test]
    async fn failed_frequency_stops_the_sequence_and_mode_failure_does_not() {
        let mut rig = FakeRig {
            reject: vec![|c| matches!(c, RigCommand::SetFrequency(_))],
            ..FakeRig::default()
        };
        assert_eq!(
            apply_tune(&mut rig, request(SplitRequest::Off)).await,
            TuneOutcome {
                problem: Some(TuneProblem::FrequencyRefused),
                split: Some(false),
                ..TuneOutcome::default()
            }
        );
        assert_eq!(rig.sent.len(), 2);

        let mut rig = FakeRig {
            reject: vec![|c| matches!(c, RigCommand::SetMode { .. })],
            ..FakeRig::default()
        };
        let outcome = apply_tune(&mut rig, request(SplitRequest::Off)).await;
        assert_eq!(rig.sent.first(), Some(&split(false)));
        assert!(outcome.frequency && !outcome.mode);
        assert_eq!(outcome.split, Some(false));
        // `RD-1-LOW-02`: operator dowiaduje się, że emisja została stara.
        assert!(outcome.problem.is_some());
        let text = outcome.problem.unwrap().msg();
        let text = text.text(crate::core::i18n::Language::En);
        assert!(text.contains("mode"), "{text}");
    }

    #[tokio::test]
    async fn keep_leaves_split_alone() {
        let mut rig = FakeRig::default();
        let mut req = request(SplitRequest::Keep);
        req.mode = None;
        apply_tune(&mut rig, req).await;
        assert_eq!(rig.sent, vec![RigCommand::SetFrequency(14_025_000)]);
    }
}
