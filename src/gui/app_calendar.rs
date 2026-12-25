// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kalendarz zawodów i DXpedycji z plików operatora (`v1.6.0` #3, `3A`).

use crate::core::calendar::store::{CalendarWorker, Command};
use crate::core::calendar::{Entry, EntryKey};
use crate::core::geo::{
    Coordinates, calculate_bearing_deg, calculate_distance_km, locator_to_coordinates,
};
use crate::core::i18n::{Msg, key, tr};
use crate::core::spot_alert::{AlertAction, AlertConditions, AlertRule};
use crate::gui::app::SpLogApp;
use crate::gui::state::calendar::CallFacts;
use crate::media::sounds::{self, Chime};
use std::path::Path;
use std::sync::Arc;

const DAY: i64 = 86_400;
/// Tak często lista przypomnień jest sprawdzana bez powodu; najbliższe ma własną chwilę.
const CHECK_SECS: i64 = 60;
/// Tyle nazw mieści jedno przypomnienie o kilku zdarzeniach.
const NAMED: usize = 3;

pub(crate) const CALENDAR_BANDS: [&str; 11] = [
    "160m", "80m", "60m", "40m", "30m", "20m", "17m", "15m", "12m", "10m", "6m",
];

impl SpLogApp {
    /// Kopie plików kalendarza leżą w `dir`.
    pub(crate) fn start_calendar(&mut self, dir: &Path) {
        let now = self.feeds.clock.now().unix;
        let wake = self.repaint_waker();
        self.calendar.day = now.div_euclid(DAY);
        self.calendar.worker = Some(CalendarWorker::spawn(dir.to_path_buf(), now, wake));
    }

    /// Faza zdarzeń w tle: gotowe terminy z wątku kalendarza, nowy dzień, przypomnienia.
    pub(crate) fn poll_calendar(&mut self) {
        if self.calendar.worker.is_none() && self.feeds.is_online() {
            let dir = self.database_dir().join("calendars");
            self.start_calendar(&dir);
        }
        let now = self.feeds.clock.now().unix;
        let state = &mut self.calendar;
        let Some(worker) = &state.worker else {
            return;
        };
        if state.day != now.div_euclid(DAY) {
            state.day = now.div_euclid(DAY);
            worker.send(Command::Refresh { now });
        }
        let mut moved = false;
        for snapshot in worker.drain() {
            state.files = snapshot.files;
            state.entries = snapshot.entries;
            state.picked_for = None;
            if let Some(reminders) = snapshot.reminders {
                state.reminders = reminders;
            }
            if snapshot.outcome.is_some() {
                state.outcome = snapshot.outcome;
            }
            moved |= state.reminders.follow(&state.entries, now);
            if let Some(selected) = &state.selected {
                let same = state.entries.iter().find(|entry| entry.key == selected.key);
                state.selected = same.cloned();
            }
            state.checked = 0;
        }
        if moved {
            worker.send(Command::Reminders(state.reminders.clone()));
        }
        let due = state.next_reminder.is_some_and(|at| at <= now);
        if due || (now - state.checked).abs() >= CHECK_SECS {
            state.checked = now;
            self.remind_of_events(now);
        }
    }

    fn remind_of_events(&mut self, now: i64) {
        self.calendar.next_reminder = None;
        if self.calendar.reminders.chosen.is_empty() {
            return;
        }
        let entries = Arc::clone(&self.calendar.entries);
        let due: Vec<&Entry> = self.calendar.reminders.due(&entries, now);
        if !due.is_empty() {
            let lang = self.gui.appearance.language;
            let text = match due.as_slice() {
                [entry] => Msg::new(key::CALENDAR_REMINDER)
                    .arg("title", &entry.title)
                    .arg("start", crate::gui::calendar_view::when_text(&entry.start)),
                many => {
                    let names: Vec<&str> = many.iter().map(|e| e.title.as_str()).collect();
                    let shown = names[..names.len().min(NAMED)].join(", ");
                    Msg::new(key::CALENDAR_REMINDERS)
                        .arg("n", many.len())
                        .arg("titles", shown)
                }
            };
            if self.gui.chrome.toasts.push_alert(text.text(lang)) {
                let moment = self.alert_moment(now);
                let settings = &self.config.spot_alerts;
                let silence = self.cluster.alerts.engine.silence(settings, moment);
                if silence.is_none() && !moment.transmitting {
                    sounds::play(Chime::BandOpened);
                }
                self.save_reminders();
            } else {
                // Pełna kolejka dymków: przypomnienie wróci przy następnym sprawdzeniu.
                for entry in due {
                    self.calendar.reminders.done.remove(&entry.key);
                }
            }
        }
        let next = self.calendar.reminders.next_in(&entries, now);
        self.calendar.next_reminder = next.map(|secs| now.saturating_add_unsigned(secs));
    }

    /// Za ile sekund program musi się obudzić, żeby przypomnieć o wybranym zdarzeniu.
    pub(crate) fn next_reminder_in(&self, now: i64) -> Option<u64> {
        let secs = self.calendar.next_reminder? - now;
        Some(secs.clamp(1, 3600).unsigned_abs())
    }

    pub(crate) fn save_reminders(&mut self) {
        if let Some(worker) = &self.calendar.worker {
            worker.send(Command::Reminders(self.calendar.reminders.clone()));
        }
    }

    pub(crate) fn toggle_reminder(&mut self, key: &EntryKey) {
        self.calendar.reminders.toggle(key);
        self.calendar.checked = 0;
        self.save_reminders();
    }

    pub(crate) fn add_calendar_files(&mut self) {
        let lang = self.gui.appearance.language;
        let picked = rfd::FileDialog::new()
            .add_filter(tr(key::CALENDAR_FILE_FILTER, lang), &["ics", "ical"])
            .set_title(tr(key::CALENDAR_ADD, lang))
            .pick_files();
        for path in picked.unwrap_or_default() {
            self.add_calendar_file(path);
        }
    }

    pub(crate) fn add_calendar_file(&mut self, path: std::path::PathBuf) {
        let now = self.feeds.clock.now().unix;
        if let Some(worker) = &self.calendar.worker {
            worker.send(Command::Add { path, now });
        }
    }

    pub(crate) fn remove_calendar_file(&mut self, number: u32) {
        let now = self.feeds.clock.now().unix;
        if let Some(worker) = &self.calendar.worker {
            worker.send(Command::Remove { number, now });
        }
    }

    /// Kraj, kierunek i ocena „potrzebne” stacji, z pamięci do zmiany dziennika, bazy prefiksów
    /// albo lokatora.
    pub(crate) fn calendar_facts(&mut self, call: &str) -> Arc<CallFacts> {
        self.refresh_badges();
        let key = (
            self.cluster.badge_epoch,
            self.services.prefix_matcher.rules_version(),
            self.config.station.gridsquare.clone(),
            self.active_journal.id.clone(),
        );
        if self.calendar.facts_key.as_ref() != Some(&key) {
            self.calendar.facts.clear();
            self.calendar.facts_key = Some(key);
        }
        if let Some(facts) = self.calendar.facts.get(call) {
            return Arc::clone(facts);
        }
        let country = self.services.prefix_matcher.lookup(call);
        let place = country
            .as_ref()
            .map(|c| Coordinates::new(c.latitude, c.longitude));
        let station = locator_to_coordinates(&self.config.station.gridsquare).ok();
        let path = station.zip(place);
        let journal = &self.active_journal.id;
        let loaded = self.cluster.needed.snapshot(journal).is_some() && country.is_some();
        let needs = CALENDAR_BANDS.into_iter().filter(|_| loaded).map(|band| {
            let rating = self.assess_spot(call, band, None).rating;
            (band, rating.assessment.need)
        });
        let facts = Arc::new(CallFacts {
            needs: needs.collect(),
            distance_km: path.map(|(from, to)| calculate_distance_km(from, to)),
            azimuth_deg: path.map(|(from, to)| calculate_bearing_deg(from, to)),
            country: country.map(|c| c.country).unwrap_or_default(),
        });
        let known = Arc::clone(&facts);
        self.calendar.facts.insert(call.to_string(), known);
        facts
    }

    /// Otwiera okno alertów z gotową regułą na znaki stacji. Reguła zapisuje się dopiero po
    /// zatwierdzeniu przez operatora.
    pub(crate) fn propose_alert_rule(&mut self, name: &str, calls: &[String]) {
        let name: String = name
            .chars()
            .take(crate::core::spot_alert::rule::MAX_NAME_CHARS)
            .collect();
        self.cluster.alerts.window.proposed = Some(AlertRule {
            id: self.config.spot_alerts.free_id(),
            name,
            starter: None,
            enabled: true,
            when: AlertConditions {
                calls: calls.to_vec(),
                ..AlertConditions::default()
            },
            action: AlertAction::default(),
        });
        self.cluster.alerts.window.open = true;
    }
}
