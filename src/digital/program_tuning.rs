// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kiedy pasmo, emisja i częstotliwość z programu cyfrowego (WSJT-X, JTDX, JS8Call) trafiają
//! do formularza QSO.
//!
//! Programy powtarzają swój stan co chwilę, a działać może ich kilka. Formularz zmienia więc
//! tylko program, który **sam zmienił** strojenie, i nigdy w trakcie wpisywania QSO: taka
//! zmiana czeka, aż wpis będzie pusty, i przepada, gdy operator sam przestawił formularz.

use std::collections::BTreeMap;

/// Strojenie programu; `0` i pusty tekst to brak danych.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tuning {
    pub dial_hz: u64,
    pub mode: String,
}

/// Formularz w chwili odczytu zmian.
#[derive(Debug, Clone, Copy)]
pub struct FormState<'a> {
    /// Operator wpisuje QSO.
    pub typing: bool,
    pub band: &'a str,
    pub mode: &'a str,
}

#[derive(Debug)]
struct Waiting {
    source: String,
    tuning: Tuning,
    /// Pasmo i emisja formularza, gdy zmiana zaczęła czekać.
    form: Option<(String, String)>,
}

/// Ostatnie strojenie każdego programu i zmiana czekająca na formularz.
#[derive(Debug, Default)]
pub struct ProgramTuning {
    seen: BTreeMap<String, Tuning>,
    waiting: Option<Waiting>,
    applied: Option<Applied>,
}

/// Program, który ostatnio przestawił formularz, i formularz tuż po tym.
#[derive(Debug)]
struct Applied {
    source: String,
    form: Option<(String, String)>,
}

impl ProgramTuning {
    /// Stan programu `source`. Pierwszy stan liczy się jako zmiana tylko wtedy, gdy to jedyny
    /// znany program: drugi uruchomiony nie zabiera formularza pierwszemu.
    pub fn report(&mut self, source: &str, now: &Tuning) {
        let alone = self.seen.keys().all(|known| known == source);
        let last = self.seen.entry(source.to_string()).or_default();
        let dial_changed =
            now.dial_hz > 0 && now.dial_hz != last.dial_hz && (alone || last.dial_hz > 0);
        let mode_changed =
            !now.mode.is_empty() && now.mode != last.mode && (alone || !last.mode.is_empty());
        if now.dial_hz > 0 {
            last.dial_hz = now.dial_hz;
        }
        if !now.mode.is_empty() {
            last.mode.clone_from(&now.mode);
        }
        if dial_changed || mode_changed {
            self.waiting = Some(Waiting {
                source: source.to_string(),
                tuning: last.clone(),
                form: None,
            });
        }
    }

    /// Program zakończył pracę albo jego odbiór wyłączono. Jeśli to on ustawił formularz,
    /// a został jeszcze jeden program, formularz przejmuje strojenie tamtego, chyba że operator
    /// zdążył go przestawić (`D-09-MED-02`).
    pub fn forget(&mut self, source: &str) {
        if self.seen.remove(source).is_none() {
            return;
        }
        if (self.waiting.as_ref()).is_some_and(|waiting| waiting.source == source) {
            self.waiting = None;
        }
        let Some(applied) = self.applied.take_if(|applied| applied.source == source) else {
            return;
        };
        let mut left = self.seen.iter();
        if let (Some((source, tuning)), None) = (left.next(), left.next())
            && self.waiting.is_none()
        {
            self.waiting = Some(Waiting {
                source: source.clone(),
                tuning: tuning.clone(),
                form: applied.form,
            });
        }
    }

    /// Strojenie do wpisania w formularz, najwyżej raz na zmianę.
    pub fn take(&mut self, form: FormState<'_>) -> Option<Tuning> {
        if let Some(applied) = &mut self.applied {
            (applied.form).get_or_insert_with(|| (form.band.to_string(), form.mode.to_string()));
        }
        let waiting = self.waiting.as_mut()?;
        if form.typing {
            waiting
                .form
                .get_or_insert_with(|| (form.band.to_string(), form.mode.to_string()));
            return None;
        }
        let waiting = self.waiting.take()?;
        let untouched = waiting
            .form
            .is_none_or(|(band, mode)| band == form.band && mode == form.mode);
        if !untouched {
            return None;
        }
        self.applied = Some(Applied {
            source: waiting.source,
            form: None,
        });
        Some(waiting.tuning)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tuning(dial_hz: u64, mode: &str) -> Tuning {
        Tuning {
            dial_hz,
            mode: mode.to_string(),
        }
    }

    fn form(typing: bool, band: &'static str) -> FormState<'static> {
        FormState {
            typing,
            band,
            mode: "FT8",
        }
    }

    #[test]
    fn a_repeated_state_changes_the_form_once() {
        let mut programs = ProgramTuning::default();
        let state = tuning(14_074_000, "FT8");
        programs.report("A", &state);
        assert_eq!(programs.take(form(false, "40m")), Some(state.clone()));
        for _ in 0..100 {
            programs.report("A", &state);
            assert_eq!(programs.take(form(false, "40m")), None);
        }
    }

    #[test]
    fn two_programs_do_not_fight_over_the_form() {
        let mut programs = ProgramTuning::default();
        programs.report("A", &tuning(14_074_000, "FT8"));
        assert!(programs.take(form(false, "40m")).is_some());
        // Drugi program: pierwszy stan i powtórki niczego nie zmieniają, także gdy najpierw
        // przyszedł sam `Heartbeat` bez strojenia.
        programs.report("B", &tuning(0, ""));
        for _ in 0..10 {
            programs.report("B", &tuning(7_074_000, "FT4"));
            programs.report("A", &tuning(14_074_000, "FT8"));
            assert_eq!(programs.take(form(false, "20m")), None);
        }
        let moved = tuning(21_074_000, "FT4");
        programs.report("B", &moved);
        assert_eq!(programs.take(form(false, "20m")), Some(moved));
        programs.forget("A");
        programs.report("C", &tuning(3_573_000, "FT8"));
        assert_eq!(programs.take(form(false, "15m")), None, "B still runs");
    }

    #[test]
    fn a_change_waits_until_the_entry_is_empty() {
        let mut programs = ProgramTuning::default();
        let state = tuning(7_074_000, "FT8");
        programs.report("A", &state);
        assert_eq!(programs.take(form(true, "20m")), None);
        assert_eq!(programs.take(form(true, "20m")), None);
        assert_eq!(programs.take(form(false, "20m")), Some(state));
        assert_eq!(programs.take(form(false, "20m")), None);
    }

    #[test]
    fn the_operators_own_change_cancels_the_waiting_one() {
        let mut programs = ProgramTuning::default();
        programs.report("A", &tuning(7_074_000, "FT8"));
        assert_eq!(programs.take(form(true, "20m")), None);
        assert_eq!(programs.take(form(false, "15m")), None);
        assert_eq!(programs.take(form(false, "20m")), None);
    }

    /// `D-09-MED-02`: po zamknięciu jednego programu formularz przejmuje drugi, ale nie wtedy,
    /// gdy operator sam zmienił pasmo.
    #[test]
    fn v160_7b_the_remaining_program_takes_the_form_over() {
        for (band, expected) in [("20m", Some(7_078_000)), ("15m", None)] {
            let mut programs = ProgramTuning::default();
            programs.report("A", &tuning(14_074_000, "FT8"));
            assert!(programs.take(form(false, "40m")).is_some());
            programs.report("B", &tuning(7_078_000, "JS8"));
            assert_eq!(programs.take(form(false, "20m")), None);
            programs.forget("A");
            programs.report("B", &tuning(7_078_000, "JS8"));
            let taken = programs.take(form(false, band));
            assert_eq!(taken.map(|tuning| tuning.dial_hz), expected, "{band}");
        }
    }
}
