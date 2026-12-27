// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;

fn journal(id: &str, call: &str, active: bool) -> Journal {
    Journal {
        id: id.into(),
        station_callsign: call.into(),
        is_default: active,
        ..Journal::default()
    }
}

fn open(id: &str, settings: &str, current: &str) -> OpenCall {
    OpenCall {
        journal_id: id.into(),
        settings_call: settings.into(),
        current_call: current.into(),
    }
}

/// Start zauważa tylko prawdziwą różnicę dwóch znaków.
#[test]
fn v160_5b1_the_start_finds_only_a_real_difference() {
    let found = |call: &str, settings: &str| {
        found_at_start(Some(&[]), &[journal("DEFAULT", call, true)], settings)
    };
    assert_eq!(found("SP6IN", "SP6INA"), [open("DEFAULT", "SP6INA", "")]);
    assert_eq!(found("sp6ina ", "SP6INA"), []);
    assert_eq!(found("", "SP6INA"), []);
    // Ustawienia bez znaku jeszcze nic nie mówią, ale późniejszy wpis nie jest nową zmianą.
    assert_eq!(found("SP6IN", ""), [open("DEFAULT", "", "")]);
}

/// Punkt 7: `v1.5.0` nie zapamiętywało dziennika wybranego w palecie, więc znak z ustawień, którego
/// nie ma żaden dziennik, może należeć do nieaktywnego. Tylko przy pierwszym starcie.
#[test]
fn v160_5b1_another_journal_can_have_the_same_difference() {
    let journals = [
        journal("DEFAULT", "SP6INA", true),
        journal("CLUB", "SP6KLB", false),
        journal("EMPTY", "", false),
    ];
    let both = [
        open("DEFAULT", "SP6KLB/P", ""),
        open("CLUB", "SP6KLB/P", ""),
    ];
    assert_eq!(found_at_start(None, &journals, "SP6KLB/P"), both);
    assert_eq!(found_at_start(None, &journals, "SP6INA"), []);
    // Znak innego dziennika: ustawienia należą do niego.
    let first = [open("DEFAULT", "SP6KLB", "")];
    assert_eq!(found_at_start(None, &journals, "SP6KLB"), first);
    let known = found_at_start(Some(&[]), &journals, "SP6KLB/P");
    assert_eq!(known, both[..1]);
}

/// Zapisana sprawa przeżywa ponowne uruchomienie, także gdy ustawienia mają już trzeci znak.
#[test]
fn v160_5b1_a_saved_question_stays_until_it_is_answered() {
    let journals = [
        journal("DEFAULT", "SP6IN", true),
        journal("CLUB", "SP6KLB", false),
    ];
    let saved = [
        open("CLUB", "SP6KLB/P", "SP6KLB/P"),
        open("DEFAULT", "SP6INA", "SP9XYZ"),
        open("GONE", "SP1A", ""),
    ];
    let found = found_at_start(Some(&saved), &journals, "SP9XYZ");
    assert_eq!(found, saved[..2]);
}

/// Po przywróceniu kopii niepewny jest też znak dziennika, który kopia zmieniła.
#[test]
fn v160_5b1_a_restored_copy_can_bring_back_an_old_call() {
    let before = [
        journal("DEFAULT", "SP6INA", true),
        journal("CLUB", "SP6KLB", false),
    ];
    let restored = [
        journal("DEFAULT", "SP6IN", true),
        journal("CLUB", "SP6KL", false),
    ];
    let found = found_after_swap(&[], &before, &restored, "SP6INA");
    let both = [open("DEFAULT", "SP6INA", ""), open("CLUB", "SP6KLB", "")];
    assert_eq!(found, both);
    assert_eq!(found_after_swap(&[], &before, &before, "SP6INA"), []);
}
