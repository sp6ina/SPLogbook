// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Call History w oknie zawodów (`v1.6.0`, Bramka `#2`): wczytanie pliku poza wątkiem klatki,
//! wymiana z historii po wyjściu z pola znaku, szukanie znaku z wymiany i zapis pliku.
//!
//! Dane są w pamięci tylko podczas sesji zawodów, a tekst operatora nigdy nie jest zmieniany.

use super::SpLogApp;
use super::app_export::journal_qsos_where;
use crate::core::call_history::{
    self, CallHistory, Limits, ReadError, Report, SkipReason, contest_label,
};
use crate::core::contest_rules::{RULES, find_rule};
use crate::core::contest_session::cabrillo_id_for;
use crate::core::cut_numbers;
use crate::core::exchange::{ExchangeField, fields_from_format_string, fits};
use crate::core::exchange_history::{
    Fact, Match, Origin, Source, from_log, from_row, is_of_contest, propose, reverse_query,
    reverse_search, rows_from_log,
};
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::qso::QsoRecord;
use crate::gui::a11y;
use crate::gui::contest::exchange_field_label;
use crate::gui::state::ToastSeverity;
use crate::gui::state::call_history::{
    CallHistoryState, Fill, HistoryData, HistoryKey, Imported, Job, Loaded, Progress,
};
use crate::gui::theme::{Palette, ext::ThemeExt};
use eframe::egui;
use egui::accesskit::Live;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

/// Najwięcej znaków w wyniku odwrotnego szukania.
const MAX_MATCHES: usize = 40;

fn read_file(path: &Path, progress: &Progress) -> Result<(CallHistory, Report), ReadError> {
    let file = std::fs::File::open(path)?;
    progress
        .total
        .store(file.metadata()?.len(), Ordering::Relaxed);
    call_history::read(file, Limits::default(), |done| {
        progress.done.store(done, Ordering::Relaxed);
        !progress.cancelled.load(Ordering::Relaxed)
    })
}

/// Sprawdza plik operatora i zapisuje jego kopię `name` w katalogu `folder`. Niepoprawny plik
/// nie zastępuje poprzedniej kopii.
fn import_file(source: &Path, folder: &Path, name: &str, progress: &Progress) -> Imported {
    let (_, report) = read_file(source, progress)?;
    std::fs::create_dir_all(folder)?;
    let copied = super::app_files::write_file_atomic_with(&folder.join(name), |out| {
        let file = std::fs::File::open(source)?;
        let mut limited = std::io::Read::take(file, Limits::default().bytes);
        Ok(std::io::copy(&mut limited, out)?)
    });
    match copied {
        Ok(_) => Ok((name.to_string(), report)),
        Err(e) => Err(ReadError::Io(std::io::Error::other(e.to_string()))),
    }
}

/// Uruchamia pracę w wątku tła z postępem i odświeżeniem okna po wyniku.
fn spawn_job<T: Send + 'static>(
    name: &str,
    wake: impl Fn() + Send + 'static,
    work: impl FnOnce(&Progress) -> T + Send + 'static,
) -> Option<Job<T>> {
    let progress = Arc::new(Progress::default());
    let (sender, result) = sync_channel(1);
    let shared = Arc::clone(&progress);
    let spawned = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            if sender.send(work(&shared)).is_ok() {
                wake();
            }
        });
    match spawned {
        Ok(_) => Some(Job { result, progress }),
        Err(e) => {
            log::warn!("{name}: {e}");
            None
        }
    }
}

/// Wynik gotowej pracy; praca przerwana bez wyniku też się kończy.
fn finished<T>(job: &mut Option<Job<T>>) -> Option<T> {
    let result = job.as_ref()?.result.try_recv();
    if matches!(result, Err(TryRecvError::Empty)) {
        return None;
    }
    *job = None;
    result.ok()
}

impl SpLogApp {
    /// Pola wymiany odbieranej w wybranych zawodach; `None` dla nieznanych reguł.
    pub(crate) fn contest_exchange_fields(&self) -> Option<Vec<ExchangeField>> {
        let mut custom = self.config.custom_contests.iter();
        if let Some(contest) = custom.find(|c| c.name == self.contest.name) {
            return Some(fields_from_format_string(&contest.exchange_format));
        }
        // D4: w SP DX wymiana odbierana zależy od kraju operatora (SP odbiera numer, DX województwo).
        let own_call = &self.config.station.callsign;
        let own_dxcc = self.services.prefix_matcher.lookup(own_call);
        let own_is_sp =
            crate::core::contest_rules::own_station_is_sp(own_call, own_dxcc.map(|m| m.dxcc));
        find_rule(&self.contest.name)
            .map(|rule| crate::core::contest_rules::received_exchange_fields(rule, own_is_sp))
    }

    fn call_history_folder(&self) -> PathBuf {
        let config = self.paths.config_file_path.parent();
        config.unwrap_or(Path::new(".")).join("call_history")
    }

    fn call_history_key(&self) -> Option<HistoryKey> {
        let session = self
            .active_contest_session()
            .filter(|s| s.contest_name == self.contest.name)?;
        let file = self.config.call_history_files.get(&session.contest_id);
        Some(HistoryKey {
            journal_id: session.journal_id.clone(),
            contest_id: session.contest_id.clone(),
            contest_name: session.contest_name.clone(),
            started_at: session.started_at,
            file: file.cloned().unwrap_or_default(),
        })
    }

    /// Dane historii istnieją dokładnie tak długo jak sesja zawodów: wczytuje je po jej
    /// rozpoczęciu i zwalnia po zakończeniu. Wywoływane w każdej klatce, bez pracy O(N).
    pub(crate) fn poll_call_history(&mut self) {
        if let Some(imported) = finished(&mut self.contest.history.importing) {
            self.call_history_imported(imported);
        }
        let key = self.call_history_key();
        let history = &mut self.contest.history;
        if history.key != key {
            *history = CallHistoryState {
                key: key.clone(),
                importing: history.importing.take(),
                import_contest: std::mem::take(&mut history.import_contest),
                ..CallHistoryState::default()
            };
            if let Some(key) = key {
                self.load_call_history(key);
            }
            return;
        }
        if let Some(loaded) = finished(&mut history.loading)
            && history.key.as_ref() == Some(&loaded.key)
        {
            history.data = Some(Arc::new(loaded.data));
            history.report = loaded.report;
            if let Some(Err(e)) = &history.report {
                let msg = Msg::new(key::CALL_HISTORY_ERR)
                    .arg("reason", read_error_text(e, self.gui.appearance.language));
                self.report_warning(msg.text(self.gui.appearance.language));
            }
        }
        let search = &mut self.contest.history.search;
        match search.running.as_ref().map(Receiver::try_recv) {
            Some(Ok(matches)) => {
                search.matches = matches;
                search.running = None;
            }
            Some(Err(TryRecvError::Disconnected)) => search.running = None,
            Some(Err(TryRecvError::Empty)) | None => {}
        }
    }

    fn load_call_history(&mut self, key: HistoryKey) {
        let fields = self.contest_exchange_fields().unwrap_or_default();
        let path = (!key.file.is_empty()).then(|| self.call_history_folder().join(&key.file));
        let db = self.services.db.clone();
        self.contest.history.loading =
            spawn_job("call-history", self.repaint_waker(), move |progress| {
                let contest_id = key.contest_id.clone();
                let of_contest = move |q: &QsoRecord| is_of_contest(q, &contest_id);
                let qsos = journal_qsos_where(&db, key.journal_id.clone(), of_contest)
                    .unwrap_or_else(|e| {
                        log::warn!("own contest history could not be read: {e}");
                        Vec::new()
                    });
                let own = rows_from_log(&fields, &key.contest_id, &qsos);
                let mut data = HistoryData {
                    own: call_history::from_rows(&own),
                    file: CallHistory::default(),
                };
                let report = path.map(|path| {
                    let (file, report) = read_file(&path, progress)?;
                    data.file = file;
                    Ok(report)
                });
                Loaded { key, data, report }
            });
    }

    /// Wczytuje plik wskazany przez operatora dla wybranych zawodów.
    pub(crate) fn import_call_history(&mut self, source: PathBuf) {
        let contest = cabrillo_id_for(&self.contest.name);
        let (folder, name) = (self.call_history_folder(), format!("{contest}.txt"));
        self.contest.history.import_contest = contest;
        self.contest.history.importing = spawn_job(
            "call-history-import",
            self.repaint_waker(),
            move |progress| import_file(&source, &folder, &name, progress),
        );
    }

    fn call_history_imported(&mut self, imported: Imported) {
        let lang = self.gui.appearance.language;
        let contest = std::mem::take(&mut self.contest.history.import_contest);
        match imported {
            Ok((name, report)) => {
                let files = &mut self.config.call_history_files;
                // Linia `#` przypisuje plik także do innych zawodów, które program zna.
                let labels: Vec<String> = report.labels.iter().map(|l| contest_label(l)).collect();
                for id in RULES.iter().map(|rule| cabrillo_id_for(rule.name)) {
                    if labels.contains(&contest_label(&id)) {
                        files.insert(id, name.clone());
                    }
                }
                files.insert(contest, name);
                self.save_station_config();
                self.say(Msg::new(key::CALL_HISTORY_LOADED).arg("count", report.calls));
                // Ta sama nazwa kopii ma nową treść: klucz bez zmian nie wczytałby jej ponownie.
                self.contest.history.key = None;
                self.contest.history.report = Some(Ok(report));
            }
            Err(ReadError::Cancelled) => {}
            Err(e) => {
                let msg = Msg::new(key::CALL_HISTORY_ERR).arg("reason", read_error_text(&e, lang));
                self.gui
                    .chrome
                    .push_status_toast(ToastSeverity::Error, msg.text(lang));
            }
        }
    }

    /// Odłącza plik od wybranych zawodów; kopia pliku zostaje na dysku.
    fn detach_call_history(&mut self) {
        let contest = cabrillo_id_for(&self.contest.name);
        if self.config.call_history_files.remove(&contest).is_some() {
            self.save_station_config();
        }
    }

    /// Zapisuje plik Call History z QSO wybranych zawodów w bieżącym dzienniku.
    pub(crate) fn export_call_history(&self, path: PathBuf) {
        let fields = self.contest_exchange_fields().unwrap_or_default();
        let contest = cabrillo_id_for(&self.contest.name);
        let journal = self.active_journal.id.clone();
        let db = self.services.db.clone();
        let notices = self.runtime.notice_sender();
        let _ = spawn_job("call-history-export", self.repaint_waker(), move |_| {
            let id = contest.clone();
            let failed = |e: String| Msg::new(key::CALL_HISTORY_EXPORT_ERR).arg("err", e);
            let qsos = match journal_qsos_where(&db, journal, move |q| is_of_contest(q, &id)) {
                Ok(qsos) => qsos,
                Err(e) => return notices.send(ToastSeverity::Error, failed(e.to_string())),
            };
            let rows = rows_from_log(&fields, &contest, &qsos);
            if rows.is_empty() {
                let nothing = Msg::new(key::CALL_HISTORY_EXPORT_EMPTY);
                return notices.send(ToastSeverity::Warning, nothing);
            }
            let text = call_history::write(&contest.replace('-', ""), &rows);
            match super::app_files::write_file_atomic(&path, text.as_bytes()) {
                Ok(()) => notices.send(
                    ToastSeverity::Success,
                    Msg::new(key::CALL_HISTORY_EXPORTED).arg("count", rows.len()),
                ),
                Err(e) => notices.send(ToastSeverity::Error, failed(e.to_string())),
            }
        });
    }

    /// Dopisuje zapisane QSO do historii, z której szuka się znaku po wymianie.
    pub(crate) fn remember_contest_exchange(&mut self, qso: &QsoRecord) {
        let Some(contest) = self
            .contest
            .history
            .key
            .as_ref()
            .map(|k| k.contest_id.clone())
        else {
            return;
        };
        let fields = self.contest_exchange_fields().unwrap_or_default();
        let rows = rows_from_log(&fields, &contest, [qso]);
        self.contest.history.saved.extend(rows);
        self.contest.history.fill = None;
        self.contest.history.sent_to.clear();
    }

    /// Wypełnia wymianę po wyjściu z pola znaku: własny dziennik, potem plik; najpierw dokładny
    /// znak, potem podstawowy. Wpisana wymiana operatora zostaje bez zmian.
    pub(crate) fn fill_exchange_from_history(&mut self) {
        let call = self.entry.callsign.trim().to_uppercase();
        let ready = !call.is_empty() && !crate::core::entry_command::is_not_a_callsign(&call);
        let Some(contest) = self
            .contest
            .history
            .key
            .as_ref()
            .map(|k| k.contest_id.clone())
        else {
            return;
        };
        let Some(fields) = self.contest_exchange_fields().filter(|_| ready) else {
            return;
        };
        if self.history_fill().is_some() {
            return;
        }
        let base = crate::core::callbook::extract_base_call(&call).to_string();
        let mut sources = Vec::new();
        let mut details = Vec::new();
        for (name, base_call) in [(&call, false), (&base, true)] {
            if base_call && *name == call {
                continue;
            }
            let previous = self.previous_qsos(name);
            if let Some(qso) = previous.iter().find(|q| is_of_contest(q, &contest)) {
                sources.push(Source {
                    origin: Origin::OwnLog,
                    base_call,
                    values: from_log(&fields, qso),
                });
            }
            let data = self.contest.history.data.as_ref();
            if let Some(row) = data.and_then(|data| data.file.get(name)) {
                sources.push(Source {
                    origin: Origin::File,
                    base_call,
                    values: from_row(&fields, row),
                });
                if details.is_empty() {
                    details = row
                        .values()
                        .filter(|(name, _)| !is_exchange_column(name, &fields))
                        .map(|(name, value)| (name.to_string(), value.to_string()))
                        .collect();
                }
            }
        }
        let proposal = propose(&fields, self.received_report(), &sources);
        if self.entry.exchange.trim().is_empty() && !proposal.text.is_empty() {
            self.entry.exchange.clone_from(&proposal.text);
        }
        self.contest.history.fill = Some(Fill {
            call,
            proposal,
            details,
        });
    }

    /// `Spacja` w polu znaku przechodzi do wymiany, jak w N1MM+. W poleceniu (`UP 2`) i za oknem
    /// modalnym zostaje zwykłą spacją.
    pub(crate) fn leave_callsign_with_space(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx();
        let is_space = |event: &egui::Event| matches!(event, egui::Event::Text(t) if t == " ");
        let call = self.entry.callsign.trim();
        if !ctx.memory(|m| m.has_focus(egui::Id::new("contest_entry_callsign")))
            || !ctx.input(|i| i.events.iter().any(is_space))
            || call.is_empty()
            || crate::core::entry_command::is_not_a_callsign(call)
            || self.is_modal_context_open(ctx)
        {
            return;
        }
        ctx.input_mut(|i| i.events.retain(|event| !is_space(event)));
        self.contest.focus_exchange_requested = true;
    }

    /// Raport do ustawienia wymiany na właściwych miejscach: z formularza albo zwyczajowy.
    fn received_report(&self) -> &str {
        let report = self.entry.rst_rcvd.trim();
        if fits(ExchangeField::Rst, report) {
            report
        } else if ["CW", "RTTY"].contains(&self.entry.mode.as_str())
            || self.entry.mode.starts_with("PSK")
        {
            "599"
        } else {
            "59"
        }
    }

    /// Propozycja z historii dla znaku, który jest teraz w polu.
    pub(crate) fn history_fill(&self) -> Option<&Fill> {
        let fill = self.contest.history.fill.as_ref()?;
        let call = self.entry.callsign.trim();
        fill.call.eq_ignore_ascii_case(call).then_some(fill)
    }

    /// Wymiana w polu jest dokładnie tą z historii.
    fn exchange_is_from_history(&self) -> bool {
        self.history_fill().is_some_and(|fill| {
            !fill.proposal.text.is_empty() && fill.proposal.text == self.entry.exchange
        })
    }

    /// Wymiana z historii, a stacji z pola jeszcze nic nie nadano.
    pub(crate) fn is_only_expected(&self) -> bool {
        let call = self.entry.callsign.trim();
        self.exchange_is_from_history() && !self.contest.history.sent_to.eq_ignore_ascii_case(call)
    }

    /// Po zmianie znaku usuwa to, co wpisała historia poprzedniego; tekst operatora zostaje.
    pub(crate) fn forget_history_of_other_call(&mut self, call: &str) {
        let Some(fill) = &self.contest.history.fill else {
            return;
        };
        if fill.call != call {
            if fill.proposal.text == self.entry.exchange {
                self.entry.exchange.clear();
            }
            self.contest.history.fill = None;
        }
    }

    /// Szuka w tle znaków pasujących do wpisanej wymiany; naraz trwa najwyżej jedno szukanie.
    fn refresh_reverse_search(&mut self, fields: &[ExchangeField]) {
        let fragment = self.entry.callsign.trim().to_uppercase();
        let query = if self.exchange_is_from_history() {
            None
        } else {
            let cut = cut_numbers::used_in(&self.entry.mode);
            reverse_query(fields, &self.entry.exchange, &fragment, cut)
                .map(|typed| (typed, fragment))
        };
        let history = &mut self.contest.history;
        if history.search.query == query || history.search.running.is_some() {
            return;
        }
        history.search.query.clone_from(&query);
        let (Some((typed, fragment)), Some(data)) = (query, history.data.clone()) else {
            history.search.matches.clear();
            return;
        };
        let (saved, fields) = (history.saved.clone(), fields.to_vec());
        let work = move |_: &Progress| {
            let saved = call_history::from_rows(&saved);
            let mut found: Vec<Match> = Vec::new();
            for source in [&saved, &data.own, &data.file] {
                for new in reverse_search(source, &fields, &typed, &fragment, MAX_MATCHES) {
                    if found.len() < MAX_MATCHES && !found.iter().any(|m| m.call == new.call) {
                        found.push(new);
                    }
                }
            }
            found
        };
        let (sender, receiver) = sync_channel(1);
        let wake = self.repaint_waker();
        let spawned = std::thread::Builder::new()
            .name("call-history-search".to_string())
            .spawn(move || {
                if sender.send(work(&Progress::default())).is_ok() {
                    wake();
                }
            });
        match spawned {
            Ok(_) => self.contest.history.search.running = Some(receiver),
            Err(e) => log::warn!("reverse search could not start: {e}"),
        }
    }

    /// Pod polem wymiany: skąd jest wymiana, podpowiedzi, różnica i znaki pasujące do wpisu.
    pub(crate) fn render_exchange_history(&mut self, ui: &mut egui::Ui, fields: &[ExchangeField]) {
        let lang = self.gui.appearance.language;
        let palette = ui.palette();
        let mut lines: Vec<(String, egui::Color32)> = Vec::new();
        if let Some(fill) = self.history_fill() {
            if self.exchange_is_from_history() {
                let text = tr(origin_key(&fill.proposal.used), lang);
                lines.push((format!("🕘 {text}"), palette.accent));
            } else {
                let cut = cut_numbers::used_in(&self.entry.mode);
                let differences = fill.proposal.differences(fields, &self.entry.exchange, cut);
                if !differences.is_empty() {
                    let known: Vec<String> = differences
                        .iter()
                        .map(|(fact, _)| fact_text(fact, lang))
                        .collect();
                    let text = Msg::new(key::CALL_HISTORY_DIFFERS).arg("list", known.join(", "));
                    lines.push((format!("≠ {}", text.text(lang)), palette.warning));
                }
            }
            let hints = fill.proposal.hints.iter().map(|f| fact_text(f, lang));
            let details = fill.details.iter().map(|(n, v)| format!("{n}: {v}"));
            let hints: Vec<String> = hints.chain(details).collect();
            if !hints.is_empty() {
                let text = Msg::new(key::CALL_HISTORY_HINTS).arg("list", hints.join(" · "));
                lines.push((format!("💡 {}", text.text(lang)), palette.text_muted));
            }
        }
        let spoken: Vec<&str> = lines.iter().map(|(text, _)| text.as_str()).collect();
        a11y::status_region(
            ui.ctx(),
            egui::Id::new("contest_exchange_history_status"),
            Live::Polite,
            &spoken.join(". "),
        );
        for (text, color) in &lines {
            ui.label(egui::RichText::new(text).color(*color));
        }

        self.refresh_reverse_search(fields);
        let matches = &self.contest.history.search.matches;
        if matches.is_empty() || self.contest.history.search.query.is_none() {
            return;
        }
        let mut picked = None;
        ui.label(tr(key::CALL_HISTORY_MATCHES, lang));
        ui.horizontal_wrapped(|ui| {
            for found in matches {
                let button = ui.small_button(egui::RichText::new(&found.call).monospace());
                if button.on_hover_text(found.values.join(" ")).clicked() {
                    picked = Some(found.call.clone());
                }
            }
        });
        if let Some(call) = picked {
            self.entry.callsign = call;
            self.on_callsign_changed();
            self.contest.focus_exchange_requested = true;
        }
    }

    /// Sekcja Call History w oknie zawodów: plik, podsumowanie, wczytanie i zapis.
    pub(crate) fn render_call_history_section(&mut self, ui: &mut egui::Ui) {
        let lang = self.gui.appearance.language;
        egui::CollapsingHeader::new(tr(key::CALL_HISTORY_TITLE, lang))
            .id_salt("contest_call_history")
            .show(ui, |ui| self.render_call_history(ui, lang));
    }

    fn render_call_history(&mut self, ui: &mut egui::Ui, lang: Language) {
        let palette = ui.palette();
        let history = &self.contest.history;
        let contest = cabrillo_id_for(&self.contest.name);
        let has_file = self.config.call_history_files.contains_key(&contest);
        match &history.data {
            None if history.key.is_none() => {
                ui.label(tr(key::CALL_HISTORY_NEEDS_SESSION, lang));
            }
            None => {}
            Some(data) => {
                let own = Msg::new(key::CALL_HISTORY_OWN).arg("count", data.own.len());
                ui.label(own.text(lang));
                let file = if data.file.is_empty() {
                    tr(key::CALL_HISTORY_NO_FILE, lang).to_string()
                } else {
                    let text = Msg::new(key::CALL_HISTORY_FILE).arg("count", data.file.len());
                    text.text(lang)
                };
                ui.label(file);
            }
        }
        match &history.report {
            Some(Ok(report)) => render_report(ui, report, &contest, &palette, lang),
            Some(Err(e)) => {
                let text = Msg::new(key::CALL_HISTORY_ERR).arg("reason", read_error_text(e, lang));
                ui.colored_label(palette.danger, format!("⚠ {}", text.text(lang)));
            }
            None => {}
        }

        let importing = history.importing.as_ref().map(|job| job.progress.percent());
        let loading = history.loading.as_ref().map(|job| job.progress.percent());
        if let Some(percent) = importing.or(loading) {
            let text = Msg::new(key::CALL_HISTORY_LOADING).arg("percent", percent);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(text.text(lang));
                if importing.is_some() && ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                    self.contest.history.importing = None;
                }
            });
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
        ui.horizontal_wrapped(|ui| {
            let load = ui.add_enabled(
                importing.is_none(),
                egui::Button::new(tr(key::CALL_HISTORY_LOAD, lang)),
            );
            if load
                .on_hover_text(tr(key::CALL_HISTORY_LOAD_HINT, lang))
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("Call History", &["txt", "csv", "ch"])
                    .add_filter("*", &["*"])
                    .pick_file()
            {
                self.import_call_history(path);
            }
            if has_file && ui.button(tr(key::CALL_HISTORY_DETACH, lang)).clicked() {
                self.detach_call_history();
            }
            if ui.button(tr(key::CALL_HISTORY_EXPORT, lang)).clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("Call History", &["txt"])
                    .set_file_name(format!("{contest}.txt"))
                    .save_file()
            {
                self.export_call_history(path);
            }
        });
    }
}

/// Kolumna, której wartość jest już pokazana jako pole wymiany tych zawodów.
fn is_exchange_column(name: &str, fields: &[ExchangeField]) -> bool {
    use ExchangeField as F;
    let has = |wanted: &[ExchangeField]| fields.iter().any(|f| wanted.contains(f));
    match name {
        "Loc1" => has(&[F::Grid]),
        "Sect" => has(&[F::Section]),
        "State" => has(&[F::State, F::OptionalState, F::StateOrZone, F::StateOrPower]),
        "CqZone" => has(&[F::Zone, F::StateOrZone]),
        "ITUZone" => has(&[F::ItuZone, F::ZoneOrHq]),
        "Power" => has(&[F::Power, F::StateOrPower]),
        "Name" => has(&[F::Name]),
        "Exch1" => has(&[
            F::Age,
            F::Year,
            F::Iota,
            F::Hq,
            F::Category,
            F::District,
            F::Voivodeship,
            F::SerialOrVoivodeship,
            F::EaProvinceOrSerial,
            F::CantonOrSerial,
        ]),
        _ => false,
    }
}

fn origin_key(used: &[Fact]) -> Key {
    let from = |origin| used.iter().any(|f| f.origin == origin);
    match (from(Origin::OwnLog), from(Origin::File)) {
        (true, true) => key::CALL_HISTORY_FROM_BOTH,
        (true, false) => key::CALL_HISTORY_FROM_LOG,
        _ => key::CALL_HISTORY_FROM_FILE,
    }
}

fn fact_text(fact: &Fact, lang: Language) -> String {
    let field = exchange_field_label(fact.field, lang);
    let place = if fact.other_place {
        format!(" ({})", tr(key::CALL_HISTORY_OTHER_PLACE, lang))
    } else {
        String::new()
    };
    format!("{field}: {}{place}", fact.value)
}

fn read_error_text(error: &ReadError, lang: Language) -> String {
    let limits = Limits::default();
    match error {
        ReadError::Io(e) => e.to_string(),
        ReadError::TooBig => Msg::new(key::CALL_HISTORY_ERR_BIG)
            .arg("mb", limits.bytes / 1024 / 1024)
            .text(lang),
        ReadError::TooManyLines => Msg::new(key::CALL_HISTORY_ERR_LINES)
            .arg("count", limits.lines)
            .text(lang),
        ReadError::Empty => tr(key::CALL_HISTORY_ERR_EMPTY, lang).to_string(),
        ReadError::Cancelled => tr(key::BTN_CANCEL, lang).to_string(),
    }
}

/// Podsumowanie wczytania: wszystko, czego program nie wziął z pliku wprost.
fn render_report(
    ui: &mut egui::Ui,
    report: &Report,
    contest: &str,
    palette: &Palette,
    lang: Language,
) {
    let count = |k, n: usize| Msg::new(k).arg("count", n).text(lang);
    let names = |k, names: &[String]| Msg::new(k).arg("names", names.join(", ")).text(lang);
    let mut notes = Vec::new();
    if report.windows_1252 {
        notes.push(tr(key::CALL_HISTORY_WINDOWS_1252, lang).to_string());
    }
    if report.duplicates > 0 {
        notes.push(count(key::CALL_HISTORY_DUPLICATES, report.duplicates));
    }
    if !report.unknown_columns.is_empty() {
        notes.push(names(key::CALL_HISTORY_COLUMNS, &report.unknown_columns));
    }
    if !report.unknown_directives.is_empty() {
        let k = key::CALL_HISTORY_DIRECTIVES;
        notes.push(names(k, &report.unknown_directives));
    }
    for note in notes {
        ui.label(format!("ℹ {note}"));
    }
    let known: Vec<String> = RULES
        .iter()
        .map(|rule| contest_label(&cabrillo_id_for(rule.name)))
        .collect();
    let labels: Vec<String> = report.labels.iter().map(|l| contest_label(l)).collect();
    if !labels.contains(&contest_label(contest)) && labels.iter().any(|l| known.contains(l)) {
        let text = names(key::CALL_HISTORY_OTHER_CONTEST, &report.labels);
        ui.colored_label(palette.warning, format!("⚠ {text}"));
    }
    if report.skipped > 0 {
        let text = count(key::CALL_HISTORY_SKIPPED, report.skipped);
        egui::CollapsingHeader::new(format!("⚠ {text}"))
            .id_salt("call_history_skipped")
            .show(ui, |ui| {
                let row = ui.text_style_height(&egui::TextStyle::Body);
                let lines = &report.skipped_lines;
                egui::ScrollArea::vertical().max_height(120.0).show_rows(
                    ui,
                    row,
                    lines.len(),
                    |ui, range| {
                        for (line, reason) in &lines[range] {
                            let reason = tr(skip_reason_key(*reason), lang);
                            let text = Msg::new(key::CALL_HISTORY_SKIPPED_LINE)
                                .arg("line", line)
                                .arg("reason", reason);
                            ui.label(text.text(lang));
                        }
                    },
                );
            });
    }
}

const fn skip_reason_key(reason: SkipReason) -> Key {
    match reason {
        SkipReason::TooLong => key::CALL_HISTORY_SKIP_LONG,
        SkipReason::NoCall => key::CALL_HISTORY_SKIP_NO_CALL,
        SkipReason::NotACall => key::CALL_HISTORY_SKIP_NOT_A_CALL,
    }
}
