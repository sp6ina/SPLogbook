// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Czytanie plików `.ics`. Znaki stacji są zmyślone.

use super::*;

fn file(events: &str) -> Vec<u8> {
    let events = events.trim().replace('\n', "\r\n");
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Test//EN\r\n{events}\r\nEND:VCALENDAR\r\n")
        .into_bytes()
}

fn one(lines: &str) -> Event {
    let calendar = parse(&file(&event(lines))).unwrap();
    assert_eq!((calendar.events.len(), calendar.skipped), (1, 0), "{lines}");
    calendar.events.into_iter().next().unwrap()
}

fn event(lines: &str) -> String {
    format!("BEGIN:VEVENT\nSUMMARY:Test\n{}\nEND:VEVENT", lines.trim())
}

fn at(text: &str) -> i64 {
    text.parse::<Timestamp>().unwrap().as_second()
}

fn starts(event: &Event, from: &str, to: &str) -> Vec<String> {
    let rule = event.recurrence.as_ref().unwrap();
    let found = rule.occurrences(&event.start, &event.end, at(from), at(to));
    found
        .iter()
        .map(|(start, _)| match start {
            When::Day(date) => date.to_string(),
            When::At(at, _) => at.strftime("%Y-%m-%dT%H:%MZ").to_string(),
            When::Local(time) => time.strftime("%Y-%m-%dT%H:%M").to_string(),
        })
        .collect()
}

/// Kształt kalendarza DXpedycji: bez `UID` i `DTSTAMP`, nazwa w `SUMMARY` kalendarza, linie
/// złamane w środku słowa, przecinki i średniki poprzedzone ukośnikiem.
#[test]
fn v160_3a_an_expedition_calendar_without_ids_is_read() {
    let body = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//DX//test/-\r\n\
SUMMARY:DXpedition calendar\r\n\
BEGIN:VEVENT\r\nSUMMARY:Uganda (5X9ZZZ)\r\nDTSTART;VALUE=DATE:20261108\r\n\
DTEND;VALUE=DATE:20261229\r\nDESCRIPTION:By SM0ZZZ\\; 80-10m\\, slow C\r\n W FT8\\nQSL via buro\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\nSUMMARY:Cambodia (XU9ZZ)\r\nDTSTART;VALUE=DATE:20261121\r\n\
DTEND;VALUE=DATE:20261231\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let calendar = parse(body).unwrap();
    assert_eq!(calendar.name, "DXpedition calendar");
    assert_eq!(calendar.product, "-//DX//test/-");
    assert_eq!((calendar.events.len(), calendar.skipped), (2, 0));
    let first = &calendar.events[0];
    assert_eq!((first.uid.as_deref(), first.doubt), (None, None));
    let text = "By SM0ZZZ; 80-10m, slow CW FT8\nQSL via buro";
    assert_eq!(first.description, text);
    // Koniec w pliku jest wyłączny: 29 grudnia już nie należy do zdarzenia.
    assert_eq!(first.end, When::Day(jiff::civil::date(2026, 12, 29)));
}

/// Linia może być złamana nawet w środku litery zapisanej kilkoma bajtami.
#[test]
fn v160_3a_a_line_folded_inside_a_letter_is_joined() {
    let mut body =
        b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:20260101T000000Z\r\nSUMMARY:".to_vec();
    body.extend_from_slice("Łó".as_bytes().split_at(3).0);
    body.extend_from_slice(b"\r\n ");
    body.extend_from_slice("Łó".as_bytes().split_at(3).1);
    body.extend_from_slice("dź\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n".as_bytes());
    assert_eq!(parse(&body).unwrap().events[0].title, "Łódź");
}

#[test]
fn v160_3a_times_are_read_with_their_zone() {
    let utc = one("DTSTART:20261225T120000Z\nDTEND:20261225T235959Z");
    assert_eq!(utc.start.unix(), Some(at("2026-12-25T12:00:00Z")));
    assert_eq!(utc.end.unix(), Some(at("2026-12-25T23:59:59Z")));
    // Ta sama godzina w Warszawie to zimą inna chwila niż latem.
    for (day, wanted) in [
        ("20260115", "2026-01-15T11:00:00Z"),
        ("20260715", "2026-07-15T10:00:00Z"),
    ] {
        let event = one(&format!(
            "DTSTART;TZID=Europe/Warsaw:{day}T120000\nDURATION:PT1H30M"
        ));
        assert_eq!(event.start.unix(), Some(at(wanted)));
        assert_eq!(event.end.unix(), Some(at(wanted) + 5400));
        assert_eq!(event.doubt, None);
    }
}

#[test]
fn v160_3a_durations_follow_the_standard() {
    for (text, secs) in [
        ("P1D", Some(86_400)),
        ("P2W", Some(14 * 86_400)),
        ("P1DT12H", Some(129_600)),
        ("PT24H", Some(86_400)),
        ("+PT90S", Some(90)),
        ("-PT1H", None),
        ("P", None),
        ("PT", None),
        ("P1H", None),
        ("1D", None),
        ("PT5", None),
        ("P99999999999D", None),
    ] {
        let body = file(&event(&format!(
            "DTSTART:20260101T000000Z\nDURATION:{text}"
        )));
        let calendar = parse(&body).unwrap();
        let end = calendar.events.first().and_then(|event| event.end.unix());
        assert_eq!(
            end.map(|end| end - at("2026-01-01T00:00:00Z")),
            secs,
            "{text}"
        );
        assert_eq!(calendar.skipped, usize::from(secs.is_none()), "{text}");
    }
}

/// Bez końca: dzień trwa dobę, a godzina jest samą chwilą.
#[test]
fn v160_3a_an_event_without_an_end_is_not_stretched() {
    let day = one("DTSTART;VALUE=DATE:20260301");
    assert_eq!(day.end, When::Day(jiff::civil::date(2026, 3, 2)));
    let moment = one("DTSTART:20260301T100000Z");
    assert_eq!(moment.start, moment.end);
}

/// Czego plik nie mówi, tego program nie zgaduje: zdarzenie zostaje, ale jest niepewne.
#[test]
fn v160_3a_unclear_times_are_marked_and_have_no_moment() {
    for (lines, doubt) in [
        ("DTSTART:20260301T100000", Doubt::NoZone),
        (
            "DTSTART;TZID=Mars/Olympus:20260301T100000",
            Doubt::UnknownZone,
        ),
        (
            "DTSTART;TZID=\"Central European Standard Time\":20260301T100000",
            Doubt::UnknownZone,
        ),
    ] {
        let event = one(lines);
        assert_eq!(event.doubt, Some(doubt), "{lines}");
        assert_eq!(event.start.unix(), None, "{lines}");
        assert_eq!(event.start.date(), jiff::civil::date(2026, 3, 1));
    }
}

#[test]
fn v160_3a_bad_events_are_counted_and_the_rest_is_read() {
    let events = [
        event("DTSTART:20260301T100000Z"),
        event("DTSTART:20261301T100000Z"),
        event("DTEND:20260301T100000Z"),
        event("DTSTART:20260302T100000Z\nDTEND:20260301T100000Z"),
        "BEGIN:VEVENT\nDTSTART:20260301T100000Z\nEND:VEVENT".to_string(),
        // Odwołane zdarzenie nie jest błędem.
        event("DTSTART:20260301T100000Z\nSTATUS:CANCELLED"),
    ];
    let calendar = parse(&file(&events.join("\n"))).unwrap();
    assert_eq!((calendar.events.len(), calendar.skipped), (1, 4));
}

/// Przypomnienie w środku zdarzenia ma własne pola, które nie mogą zastąpić pól zdarzenia.
#[test]
fn v160_3a_fields_of_an_alarm_do_not_belong_to_the_event() {
    let event =
        one("DTSTART:20260301T100000Z\nBEGIN:VALARM\nDESCRIPTION:Alarm\nDURATION:PT5M\nEND:VALARM");
    assert_eq!(event.description, "");
    assert_eq!(event.start, event.end);
}

/// Adres otwierany kliknięciem to tylko strona WWW.
#[test]
fn v160_3a_only_web_addresses_can_be_opened() {
    let start = "DTSTART:20260301T100000Z\nURL:";
    let web = one(&format!("{start}https://example.org/a"));
    assert_eq!(web.url.as_deref(), Some("https://example.org/a"));
    for url in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "/bin/sh",
        "ssh://host",
    ] {
        assert_eq!(one(&format!("{start}{url}")).url, None, "{url}");
    }
}

#[test]
fn v160_3a_damaged_files_are_refused_with_a_reason() {
    let whole = file(&event("DTSTART:20260301T100000Z"));
    for cut in [whole.len() / 2, whole.len() - 20] {
        assert_eq!(parse(&whole[..cut]), Err(IcsError::Truncated), "{cut}");
    }
    for body in [
        &b""[..],
        b"\r\n",
        b"<html></html>",
        b"{\"a\":1}",
        b"BEGIN:VCARD\r\nEND:VCARD\r\n",
    ] {
        assert_eq!(parse(body), Err(IcsError::NotCalendar), "{body:?}");
    }
    assert_eq!(
        parse(&vec![b'x'; MAX_FILE_BYTES + 1]),
        Err(IcsError::TooLarge)
    );
    let many: Vec<String> = (0..=MAX_EVENTS)
        .map(|n| event(&format!("UID:{n}\nDTSTART:20260301T100000Z")))
        .collect();
    assert_eq!(parse(&file(&many.join("\n"))), Err(IcsError::TooManyEvents));
    // Pusty kalendarz jest poprawny: nic nie ogłoszono.
    assert_eq!(parse(&file("X-WR-CALNAME:Empty")).unwrap().events.len(), 0);
}

#[test]
fn v160_3a_an_event_written_twice_is_kept_once() {
    let same = event("DTSTART:20260301T100000Z");
    let calendar = parse(&file(&format!("{same}\n{same}"))).unwrap();
    assert_eq!(calendar.events.len(), 1);
}

#[test]
fn v160_3a_simple_recurrences_give_every_date() {
    let year = ("2026-01-01T00:00:00Z", "2027-01-01T00:00:00Z");
    for (lines, wanted) in [
        (
            "DTSTART;VALUE=DATE:20260105\nRRULE:FREQ=DAILY;INTERVAL=2;COUNT=3",
            vec!["2026-01-05", "2026-01-07", "2026-01-09"],
        ),
        (
            "DTSTART;VALUE=DATE:20260105\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE;UNTIL=20260114",
            vec!["2026-01-05", "2026-01-07", "2026-01-12", "2026-01-14"],
        ),
        // Miesiąc bez 31 dni nie ma terminu.
        (
            "DTSTART;VALUE=DATE:20260131\nRRULE:FREQ=MONTHLY;COUNT=3",
            vec!["2026-01-31", "2026-03-31", "2026-05-31"],
        ),
        (
            "DTSTART;VALUE=DATE:20260125\nRRULE:FREQ=MONTHLY;BYDAY=-1SU;COUNT=2",
            vec!["2026-01-25", "2026-02-22"],
        ),
        (
            "DTSTART;VALUE=DATE:20241026\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SA",
            vec!["2026-10-31"],
        ),
    ] {
        let event = one(lines);
        assert_eq!(event.doubt, None, "{lines}");
        assert_eq!(starts(&event, year.0, year.1), wanted, "{lines}");
    }
}

/// Spotkanie o 19:00 w Warszawie zostaje o 19:00 po zmianie czasu.
#[test]
fn v160_3a_a_recurring_hour_follows_the_zone() {
    let event =
        one("DTSTART;TZID=Europe/Warsaw:20260326T190000\nDURATION:PT1H\nRRULE:FREQ=WEEKLY;COUNT=2");
    let found = starts(&event, "2026-01-01T00:00:00Z", "2027-01-01T00:00:00Z");
    assert_eq!(found, ["2026-03-26T18:00Z", "2026-04-02T17:00Z"]);
}

/// Wyjęty, odwołany i przeniesiony termin znika z powtórzenia.
#[test]
fn v160_3a_exceptions_replace_a_date_of_the_recurrence() {
    let events = [
        event(
            "UID:net\nDTSTART:20260105T190000Z\nDURATION:PT1H\n\
             RRULE:FREQ=WEEKLY;COUNT=4\nEXDATE:20260112T190000Z",
        ),
        event(
            "UID:net\nRECURRENCE-ID:20260119T190000Z\nDTSTART:20260119T190000Z\nSTATUS:CANCELLED",
        ),
        event("UID:net\nRECURRENCE-ID:20260126T190000Z\nDTSTART:20260127T200000Z"),
    ];
    let calendar = parse(&file(&events.join("\n"))).unwrap();
    assert_eq!(calendar.events.len(), 2);
    let year = ("2026-01-01T00:00:00Z", "2027-01-01T00:00:00Z");
    let left = starts(&calendar.events[0], year.0, year.1);
    assert_eq!(left, ["2026-01-05T19:00Z"]);
    assert_eq!(
        calendar.events[1].start.unix(),
        Some(at("2026-01-27T20:00:00Z"))
    );
}

/// Reguła, której program nie rozumie w całości, nie daje zmyślonych terminów.
#[test]
fn v160_3a_an_unsupported_recurrence_is_marked() {
    for rule in [
        "FREQ=HOURLY",
        "FREQ=MONTHLY;BYDAY=SA,SU",
        "FREQ=MONTHLY;BYSETPOS=1;BYDAY=2SA",
        "FREQ=YEARLY;BYWEEKNO=20",
        "FREQ=DAILY;BYDAY=MO",
        "FREQ=WEEKLY;BYDAY=TU",
        "FREQ=WEEKLY;INTERVAL=0",
        "INTERVAL=2",
        "FREQ=WEEKLY;COUNT=0",
    ] {
        let event = one(&format!("DTSTART:20260105T190000Z\nRRULE:{rule}"));
        assert_eq!(event.doubt, Some(Doubt::Recurrence), "{rule}");
        assert_eq!(event.recurrence, None, "{rule}");
    }
    let dates = one("DTSTART:20260105T190000Z\nRDATE:20260201T190000Z");
    assert_eq!(dates.doubt, Some(Doubt::Recurrence));
}

/// Powtórzenie bez końca i z odległej przeszłości ma ograniczoną liczbę terminów.
#[test]
fn v160_3a_an_endless_recurrence_is_limited() {
    let event = one("DTSTART;VALUE=DATE:19990101\nRRULE:FREQ=DAILY");
    let found = starts(&event, "2026-01-01T00:00:00Z", "2030-01-01T00:00:00Z");
    assert_eq!(found.len(), super::super::recurrence::MAX_OCCURRENCES);
    assert_eq!(found[0], "2026-01-01");
}
