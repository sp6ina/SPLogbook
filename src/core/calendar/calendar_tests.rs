// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Lista terminów, zmiany po ponownym wczytaniu, przypomnienia i kopie plików.
//! Znaki stacji są zmyślone.

use super::store::{CalendarWorker, Command, MAX_FILES, Outcome};
use super::*;
use std::path::{Path, PathBuf};

/// Piątek 2026-12-25, 05:48 UTC.
const NOW: i64 = 1_798_177_680;

fn calendar(events: &[(&str, &str, &str)]) -> Vec<u8> {
    named("DX test", events)
}

fn named(name: &str, events: &[(&str, &str, &str)]) -> Vec<u8> {
    use std::fmt::Write as _;
    let mut text = format!("BEGIN:VCALENDAR\nPRODID:-//T//EN\nX-WR-CALNAME:{name}\n");
    for (title, start, end) in events {
        let _ = write!(
            text,
            "BEGIN:VEVENT\nSUMMARY:{title}\nDTSTART{start}\nDTEND{end}\nEND:VEVENT\n"
        );
    }
    text.push_str("END:VCALENDAR\n");
    text.into_bytes()
}

fn listed(body: &[u8], now: i64) -> Vec<Entry> {
    let calendar = ics::parse(body).unwrap();
    entries([(1, &calendar)].into_iter(), now)
}

fn titles(entries: &[Entry], range: Range, now: i64) -> Vec<&str> {
    let shown = entries.iter().filter(|entry| range.holds(entry, now));
    shown.map(|entry| entry.title.as_str()).collect()
}

fn write(dir: &Path, name: &str, body: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    path
}

fn worker(dir: &Path, now: i64) -> CalendarWorker {
    CalendarWorker::spawn(dir.join("calendars"), now, || {})
}

#[test]
fn v160_3a_ranges_show_what_is_on_and_what_comes() {
    let body = calendar(&[
        ("Ended", ";VALUE=DATE:20261220", ";VALUE=DATE:20261225"),
        ("On now", ";VALUE=DATE:20261224", ";VALUE=DATE:20261226"),
        ("Tonight", ":20261225T200000Z", ":20261225T220000Z"),
        ("Unclear", ":20261225T200000", ":20261225T220000"),
        ("New Year", ":20261231T000000Z", ":20261231T235959Z"),
        ("Later", ":20270201T000000Z", ":20270202T000000Z"),
    ]);
    let list = listed(&body, NOW);
    assert_eq!(titles(&list, Range::Now, NOW), ["On now"]);
    let today = ["On now", "Tonight", "Unclear"];
    assert_eq!(titles(&list, Range::Today, NOW), today);
    let week = ["On now", "Tonight", "Unclear", "New Year"];
    assert_eq!(titles(&list, Range::Week, NOW), week);
    assert_eq!(titles(&list, Range::All, NOW).len(), 5);
    let unclear = list.iter().find(|entry| entry.title == "Unclear").unwrap();
    assert_eq!(unclear.starts_at(), None);
    assert!(
        !unclear.is_on(NOW + 15 * 3600),
        "an unknown hour is never on now"
    );
}

/// To samo zdarzenie z dwóch plików jest na liście raz.
#[test]
fn v160_3a_an_event_of_two_calendars_is_listed_once() {
    let event = ("Same", ":20261226T000000Z", ":20261227T000000Z");
    let first = ics::parse(&named("A", &[event])).unwrap();
    let second = ics::parse(&named("B", &[event])).unwrap();
    let list = entries([(1, &first), (2, &second)].into_iter(), NOW);
    assert_eq!(list.len(), 1);
}

#[test]
fn v160_3a_calls_are_read_only_from_a_certain_title() {
    for (title, wanted) in [
        ("Uganda (5X9ZZZ)", &["5X9ZZZ"][..]),
        ("Kiribati (T30ZZ T30YY)", &["T30ZZ", "T30YY"]),
        ("Aland (OH0/SP9ZZZ)", &["OH0/SP9ZZZ"]),
        ("Curacao (PJ2/a, pj2/zz9zz)", &[]),
        ("Canary Is (EA8)", &[]),
        ("British Virgin Is (VP2V)", &[]),
        ("Somewhere (call TBA)", &[]),
        ("Two places (5X9ZZZ and EA8)", &[]),
        ("CQ WW DX Contest, SSB", &[]),
        ("5X9ZZZ Uganda", &[]),
        ("", &[]),
    ] {
        assert_eq!(title::calls(title), wanted, "{title}");
    }
}

/// Zawody są wskazywane tylko przy pełnej zgodności nazwy i emisji.
#[test]
fn v160_3a_a_contest_is_matched_by_its_whole_name() {
    let known = title::contest("CQ Worldwide DX Contest, SSB");
    let same = title::contest("CQ World Wide DX Contest, SSB");
    assert!(same.is_some_and(|name| name.contains("SSB")), "{same:?}");
    assert_eq!(known, same);
    assert_ne!(title::contest("CQ World Wide DX Contest, CW"), same);
    for other in [
        "CQ World Wide VHF Contest",
        "Contest",
        "SSB",
        "",
        "Uganda (5X9ZZZ)",
    ] {
        assert_eq!(title::contest(other), None, "{other}");
    }
}

#[test]
fn v160_3a_changes_name_what_was_added_removed_and_moved() {
    let kept = ("Kept", ";VALUE=DATE:20261228", ";VALUE=DATE:20261230");
    let old = calendar(&[
        ("Ended", ";VALUE=DATE:20261201", ";VALUE=DATE:20261205"),
        kept,
        ("Moved", ";VALUE=DATE:20270101", ";VALUE=DATE:20270103"),
        ("Gone", ";VALUE=DATE:20270101", ";VALUE=DATE:20270103"),
    ]);
    let new = calendar(&[
        ("Moved", ";VALUE=DATE:20270105", ";VALUE=DATE:20270108"),
        kept,
        ("New", ";VALUE=DATE:20270101", ";VALUE=DATE:20270103"),
    ]);
    let (old, new) = (ics::parse(&old).unwrap(), ics::parse(&new).unwrap());
    let changes = Changes::between(&old, &new, NOW);
    assert_eq!(changes.added, ["New"]);
    assert_eq!(changes.removed, ["Gone"], "an ended event is not a change");
    assert_eq!(changes.changed, ["Moved"]);
    assert!(Changes::between(&new, &new, NOW).is_empty());
}

/// Po uśpieniu komputera każdy wybrany termin wraca raz i razem z innymi; zakończony przepada.
#[test]
fn v160_3a_a_reminder_comes_once_also_after_sleep() {
    let body = calendar(&[
        ("Short", ":20261225T080000Z", ":20261225T090000Z"),
        ("First", ":20261225T120000Z", ":20261226T120000Z"),
        ("Second", ":20261225T130000Z", ":20261226T120000Z"),
        ("Unchosen", ":20261225T120000Z", ":20261226T120000Z"),
        ("Unclear", ":20261225T120000", ":20261226T120000"),
    ]);
    let list = listed(&body, NOW);
    let mut reminders = Reminders::default();
    for entry in list.iter().filter(|entry| entry.title != "Unchosen") {
        reminders.toggle(&entry.key);
    }
    let short = jiff::civil::date(2026, 12, 25).at(8, 0, 0, 0);
    let short = rough(&When::Local(short));
    let lead = i64::from(reminders.lead_minutes) * 60;
    let next = reminders.next_in(&list, NOW).unwrap();
    assert_eq!(i64::try_from(next).unwrap(), short - lead - NOW);
    assert_eq!(reminders.due(&list, short - lead - 1).len(), 0);

    // Komputer spał do 14:00: „Short” już się skończyło.
    let woke = short + 6 * 3600;
    let due: Vec<&str> = reminders
        .due(&list, woke)
        .iter()
        .map(|e| e.title.as_str())
        .collect();
    assert_eq!(due, ["First", "Second"]);
    assert_eq!(reminders.due(&list, woke + 5).len(), 0);
    // Cofnięty zegar nie powtarza przypomnienia.
    assert_eq!(reminders.due(&list, woke - 3600).len(), 0);
}

/// Przesunięte zdarzenie zachowuje przypomnienie, z nową chwilą.
#[test]
fn v160_3a_a_reminder_follows_a_moved_event() {
    let old = listed(
        &calendar(&[("Move", ":20261226T100000Z", ":20261226T110000Z")]),
        NOW,
    );
    let new = listed(
        &calendar(&[("Move", ":20261227T100000Z", ":20261227T110000Z")]),
        NOW,
    );
    let mut reminders = Reminders::default();
    reminders.toggle(&old[0].key);
    assert!(!reminders.follow(&old, NOW));
    assert!(reminders.follow(&new, NOW));
    assert!(reminders.chosen.contains(&new[0].key) && reminders.chosen.len() == 1);
    // Plik bez tego zdarzenia nie kasuje wyboru: może wrócić.
    assert!(!reminders.follow(&[], NOW));
    assert_eq!(reminders.chosen.len(), 1);
}

/// Kopie, wybór i nazwy zostają po ponownym uruchomieniu, także bez pliku operatora.
#[test]
fn v160_3a_loaded_calendars_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let event = (
        "Uganda (5X9ZZZ)",
        ";VALUE=DATE:20261224",
        ";VALUE=DATE:20261229",
    );
    let path = write(dir.path(), "dx.ics", &calendar(&[event]));
    let first = worker(dir.path(), NOW);
    let start = first.wait();
    assert_eq!((start.files.len(), start.entries.len()), (0, 0));
    first.send(Command::Add {
        path: path.clone(),
        now: NOW,
    });
    let added = first.wait();
    let name = "DX test".to_string();
    assert_eq!(added.outcome, Some(Outcome::Added { name, events: 1 }));
    let mut reminders = Reminders::default();
    reminders.toggle(&added.entries[0].key);
    first.send(Command::Reminders(reminders.clone()));
    first.send(Command::Refresh { now: NOW });
    first.wait();
    drop(first);
    std::fs::remove_file(path).unwrap();

    let again = worker(dir.path(), NOW).wait();
    assert_eq!(again.reminders, Some(reminders));
    assert_eq!(*again.entries, *added.entries);
    assert_eq!(again.entries[0].calls, ["5X9ZZZ"]);
    assert_eq!(again.files, added.files);
}

/// Ten sam kalendarz pobrany pod inną nazwą zastępuje poprzedni; błędny plik niczego nie psuje.
#[test]
fn v160_3a_loading_a_calendar_again_replaces_it() {
    let dir = tempfile::tempdir().unwrap();
    let worker = worker(dir.path(), NOW);
    worker.wait();
    let add = |name: &str, body: &[u8]| {
        let path = write(dir.path(), name, body);
        worker.send(Command::Add { path, now: NOW });
        worker.wait()
    };
    let a = ("A", ";VALUE=DATE:20261228", ";VALUE=DATE:20261229");
    let b = ("B", ";VALUE=DATE:20261228", ";VALUE=DATE:20261229");
    add("dx.ics", &calendar(&[a]));
    let replaced = add("dx (1).ics", &calendar(&[a, b]));
    assert_eq!((replaced.files.len(), replaced.entries.len()), (1, 2));
    let Some(Outcome::Replaced { changes, .. }) = replaced.outcome else {
        panic!("{:?}", replaced.outcome);
    };
    assert_eq!(changes.added, ["B"]);

    let whole = calendar(&[a]);
    let broken = add("dx.ics", &whole[..whole.len() - 8]);
    let file = "dx.ics".to_string();
    let error = IcsError::Truncated;
    assert_eq!(broken.outcome, Some(Outcome::Failed { file, error }));
    assert_eq!((broken.files.len(), broken.entries.len()), (1, 2));

    let other = add("other.ics", &named("Contests", &[b]));
    assert_eq!(other.files.len(), 2);
    let number = other.files[0].info.number;
    worker.send(Command::Remove { number, now: NOW });
    let left = worker.wait();
    assert_eq!(left.files.len(), 1);
    assert_eq!(left.files[0].info.name, "Contests");
    assert!(
        !dir.path()
            .join(format!("calendars/calendar-{number}.ics"))
            .exists()
    );
}

#[test]
fn v160_3a_the_number_of_calendars_is_limited() {
    let dir = tempfile::tempdir().unwrap();
    let worker = worker(dir.path(), NOW);
    worker.wait();
    let mut last = None;
    for n in 0..=MAX_FILES {
        let body = named(&format!("Calendar {n}"), &[]);
        let path = write(dir.path(), "c.ics", &body);
        worker.send(Command::Add { path, now: NOW });
        last = Some(worker.wait());
    }
    let last = last.unwrap();
    assert_eq!(last.outcome, Some(Outcome::TooManyFiles));
    assert_eq!(last.files.len(), MAX_FILES);
}

/// Plik sprzed miesiąca jest oznaczony; uszkodzony spis nie gubi kopii.
#[test]
fn v160_3a_an_old_file_is_marked_and_a_damaged_index_is_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    let body = calendar(&[("A", ";VALUE=DATE:20270601", ";VALUE=DATE:20270602")]);
    let path = write(dir.path(), "dx.ics", &body);
    let first = worker(dir.path(), NOW);
    first.wait();
    // Data pliku z przyszłości (zły zegar) liczy się od wczytania.
    let past = NOW - 60 * 86_400;
    first.send(Command::Add { path, now: past });
    let info = first.wait().files[0].info.clone();
    assert!(info.dated <= past);
    assert!(info.is_stale(NOW) && !info.is_stale(info.dated + 86_400));
    drop(first);
    std::fs::write(dir.path().join("calendars/calendars.json"), b"{broken").unwrap();
    let again = worker(dir.path(), NOW).wait();
    assert_eq!((again.files.len(), again.entries.len()), (1, 1));
    assert_eq!(again.files[0].info.name, "DX test");
}
