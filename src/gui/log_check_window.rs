// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno „Kontrola dziennika”: grupy usterek, podgląd „jest → będzie”, wybór i wynik. Samo niczego
//! nie czyta ani nie zapisuje: oddaje [`CheckRequest`], a pracę wykonuje w tle `app_log_check.rs`.

use crate::core::database::delta::HISTORY_KEEP_ROWS;
use crate::core::database::journals::shown_journal_name;
use crate::core::database::log_repair::{Fix, Progress, RepairRun, SkipReason, Skipped};
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::log_check::{Fault, LogCheck, Repairs};
use crate::gui::a11y;
use crate::gui::theme::{ThemeExt, primary_button, secondary_button};
use eframe::egui;
use egui::accesskit::Live;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

const WINDOW_ID: &str = "log_check_window";
/// Ile pominiętych QSO wymienić; reszta jest policzona.
const SHOWN_SKIPPED: usize = 50;

/// Wybór w jednej grupie: wszystkie albo żadne, poza wymienionymi.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pick {
    pub all: bool,
    /// Pozycje w grupie zaznaczone inaczej niż `all`.
    pub except: HashSet<usize>,
}

impl Pick {
    #[must_use]
    pub fn has(&self, n: usize) -> bool {
        self.all != self.except.contains(&n)
    }

    fn toggle(&mut self, n: usize) {
        if !self.except.remove(&n) {
            self.except.insert(n);
        }
    }
}

/// Co się stanie po naciśnięciu „Napraw”.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub qsos: usize,
    /// Ile z nich ma już serwis, a zmieni się ich treść.
    pub sent: usize,
}

/// Praca w tle pokazana w oknie.
#[derive(Debug, Clone)]
pub struct Work {
    pub label: Key,
    pub progress: Arc<Progress>,
}

/// Wynik naprawy albo cofnięcia.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub undo: bool,
    pub changed: usize,
    /// Ile QSO zostało po przerwaniu.
    pub left: usize,
    pub skipped: Vec<Skipped>,
    /// Nazwa kopii bazy sprzed naprawy.
    pub backup: Option<String>,
    pub error: Option<Msg>,
}

/// Pytanie przed zapisem; domyślny przycisk niczego nie zmienia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    Repair,
    Undo,
}

/// Polecenie z okna.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckRequest {
    Check(String),
    Stop,
    Repair,
    Undo,
    /// Pytanie, jakim znakiem zrobiono QSO bez własnego.
    Decide,
    SaveCsv,
    /// Otwiera edycję QSO.
    Edit(i64),
    /// Pokazuje QSO w tabeli dziennika.
    Show {
        id: i64,
        call: String,
    },
}

#[derive(Debug, Default)]
pub struct LogCheckDialog {
    pub is_open: bool,
    /// Sprawdzany dziennik.
    pub journal: String,
    pub journals: Vec<(String, String)>,
    pub check: Option<Arc<LogCheck>>,
    picks: Vec<Pick>,
    /// Dla częstotliwości spoza pasma: ustawić pasmo zamiast usuwać częstotliwość.
    pub set_band: bool,
    pub shown: Option<Fault>,
    summary: Summary,
    pub work: Option<Work>,
    pub runs: Vec<RepairRun>,
    pub report: Option<Report>,
    pub question: Option<Question>,
    focus_question: bool,
    pub notice: Option<Msg>,
    /// Ile QSO sprawdzanego dziennika czeka na odpowiedź, jakim znakiem je zrobiono.
    pub undecided: Option<usize>,
    /// Grupa do pokazania po sprawdzeniu, jeżeli nie jest pusta.
    pub wanted: Option<Fault>,
}

/// Nazwa grupy i wyjaśnienie, skąd się wzięła.
#[must_use]
pub fn fault_keys(fault: Fault) -> (Key, Key) {
    match fault {
        Fault::InventedOtherBand => (
            key::LOG_CHECK_INVENTED_OTHER_BAND,
            key::LOG_CHECK_WHY_INVENTED_OTHER_BAND,
        ),
        Fault::InventedOtherMode => (
            key::LOG_CHECK_INVENTED_OTHER_MODE,
            key::LOG_CHECK_WHY_INVENTED_OTHER_MODE,
        ),
        Fault::InventedPossible => (
            key::LOG_CHECK_INVENTED_POSSIBLE,
            key::LOG_CHECK_WHY_INVENTED_POSSIBLE,
        ),
        Fault::OutsideBand => (key::LOG_CHECK_OUTSIDE_BAND, key::LOG_CHECK_WHY_OUTSIDE_BAND),
        Fault::PaperConfirmation => (key::LOG_CHECK_PAPER, key::LOG_CHECK_WHY_CONFIRMATION),
        Fault::LotwConfirmation => (key::LOG_CHECK_LOTW, key::LOG_CHECK_WHY_CONFIRMATION),
        Fault::EqslConfirmation => (key::LOG_CHECK_EQSL, key::LOG_CHECK_WHY_CONFIRMATION),
        Fault::NoOwnCall => (key::LOG_CHECK_NO_CALL, key::LOG_CHECK_WHY_OWN),
        Fault::NoOperator => (key::LOG_CHECK_NO_OPERATOR, key::LOG_CHECK_WHY_OWN),
        Fault::NoOwnGrid => (key::LOG_CHECK_NO_GRID, key::LOG_CHECK_WHY_OWN),
        Fault::NoOwnPga => (key::LOG_CHECK_NO_PGA, key::LOG_CHECK_WHY_OWN),
        Fault::NoBand => (key::LOG_CHECK_NO_BAND, key::LOG_CHECK_WHY_BY_HAND),
        Fault::NoMode => (key::LOG_CHECK_NO_MODE, key::LOG_CHECK_WHY_BY_HAND),
        Fault::BadDate => (key::LOG_CHECK_BAD_DATE, key::LOG_CHECK_WHY_BY_HAND),
        Fault::Js8Report => (key::LOG_CHECK_JS8, key::LOG_CHECK_WHY_JS8),
        Fault::HomeCountry => (key::LOG_CHECK_HOME_COUNTRY, key::LOG_CHECK_WHY_HOME_COUNTRY),
    }
}

#[must_use]
pub fn skip_text(reason: SkipReason, lang: Language) -> &'static str {
    tr(
        match reason {
            SkipReason::Changed => key::LOG_CHECK_SKIP_CHANGED,
            SkipReason::Missing => key::LOG_CHECK_SKIP_MISSING,
            SkipReason::SameQso => key::LOG_CHECK_SKIP_SAME,
        },
        lang,
    )
}

/// Czas naprawy do pokazania (UTC).
#[must_use]
pub fn run_time(run: &RepairRun) -> String {
    jiff::Timestamp::from_second(run.at_utc)
        .map(|at| at.strftime("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_default()
}

impl LogCheckDialog {
    /// Nowy wynik: zaznaczone są tylko pewne naprawy.
    pub fn set_check(&mut self, check: LogCheck) {
        self.picks = Fault::ALL
            .iter()
            .map(|fault| Pick {
                all: fault.is_certain(),
                except: HashSet::new(),
            })
            .collect();
        let wanted = self.wanted.take();
        self.shown = wanted
            .into_iter()
            .chain(Fault::ALL)
            .find(|fault| !check.group(*fault).is_empty());
        self.check = Some(Arc::new(check));
        self.question = None;
        self.count();
    }

    pub fn forget_check(&mut self) {
        self.check = None;
        self.shown = None;
        self.question = None;
        self.summary = Summary::default();
    }

    #[must_use]
    pub fn pick(&self, fault: Fault) -> &Pick {
        &self.picks[fault as usize]
    }

    /// Zaznacza całą grupę albo zdejmuje z niej zaznaczenie.
    pub fn pick_all(&mut self, fault: Fault, all: bool) {
        self.picks[fault as usize] = Pick {
            all,
            except: HashSet::new(),
        };
        self.count();
    }

    pub fn toggle(&mut self, fault: Fault, n: usize) {
        self.picks[fault as usize].toggle(n);
        self.count();
    }

    pub fn choose_band(&mut self, set_band: bool) {
        self.set_band = set_band;
        self.count();
    }

    #[must_use]
    pub fn summary(&self) -> Summary {
        self.summary
    }

    /// Naprawy każdego QSO z [`LogCheck::rows`]; jedno QSO może mieć kilka usterek.
    fn repairs(&self, check: &LogCheck) -> Vec<Repairs> {
        let mut repairs = vec![Repairs::default(); check.rows.len()];
        for fault in Fault::ALL.into_iter().filter(|f| check.can_repair(*f)) {
            let pick = self.pick(fault);
            for (n, found) in check.group(fault).iter().enumerate() {
                let row = found.row as usize;
                let known_band = check.rows[row].real_band.is_some();
                let possible = fault != Fault::OutsideBand || !self.set_band || known_band;
                if pick.has(n) && possible {
                    repairs[row].add(fault, self.set_band);
                    if fault == Fault::HomeCountry && check.rows[row].own_zones {
                        repairs[row].keep_zones();
                    }
                }
            }
        }
        repairs
    }

    fn count(&mut self) {
        let Some(check) = &self.check else {
            return;
        };
        let mut summary = Summary::default();
        for (row, repairs) in check.rows.iter().zip(self.repairs(check)) {
            summary.qsos += usize::from(!repairs.is_empty());
            summary.sent += usize::from(row.sent && repairs.change_content());
        }
        self.summary = summary;
    }

    /// Zaznaczone naprawy w kolejności podglądu.
    #[must_use]
    pub fn fixes(&self) -> Vec<Fix> {
        let Some(check) = &self.check else {
            return Vec::new();
        };
        let rows = check.rows.iter().zip(self.repairs(check));
        rows.filter(|(_, repairs)| !repairs.is_empty())
            .map(|(row, repairs)| Fix {
                id: row.id,
                seen: row.seen,
                repairs,
            })
            .collect()
    }

    /// `Esc`: najpierw zamyka pytanie, potem okno. `true`, gdy było co zamknąć w oknie.
    pub fn step_back(&mut self) -> bool {
        self.question.take().is_some()
    }

    pub fn ask(&mut self, question: Question) {
        self.question = Some(question);
        self.focus_question = true;
    }

    pub fn render(
        &mut self,
        ctx: &egui::Context,
        lang: Language,
        active: &str,
    ) -> Option<CheckRequest> {
        if !self.is_open {
            return None;
        }
        let mut request = None;
        let mut open = true;
        let title = tr(key::LOG_CHECK_TITLE, lang);
        egui::Window::new(title)
            .id(egui::Id::new(WINDOW_ID))
            .open(&mut open)
            .default_size([860.0, 620.0])
            .min_size([520.0, 360.0])
            .resizable(true)
            .show(ctx, |ui| {
                self.render_top(ui, lang, &mut request);
                ui.separator();
                self.render_report(ui, lang);
                if self.question.is_some() {
                    self.render_question(ui, lang, &mut request);
                    return;
                }
                if let Some(check) = self.check.clone() {
                    self.render_groups(ui, lang, &check);
                    self.render_actions(ui, lang, &mut request);
                    ui.separator();
                    self.render_list(ui, lang, &check, active, &mut request);
                } else {
                    self.render_undo(ui, lang);
                }
            });
        a11y::name_window_title_bar(ctx, egui::Id::new(WINDOW_ID), title);
        if !open {
            self.is_open = false;
            self.question = None;
        }
        request
    }

    fn render_top(
        &mut self,
        ui: &mut egui::Ui,
        lang: Language,
        request: &mut Option<CheckRequest>,
    ) {
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(tr(key::LOG_CHECK_JOURNAL, lang));
            let name = |id: &str| {
                let known = self.journals.iter().find(|(known, _)| known == id);
                known.map_or_else(
                    || id.to_string(),
                    |(id, name)| format!("{} ({id})", shown_journal_name(id, name, lang)),
                )
            };
            let before = self.journal.clone();
            let shown = name(&before);
            ui.add_enabled_ui(self.work.is_none(), |ui| {
                let combo = egui::ComboBox::from_id_salt("log_check_journal")
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for (id, _) in &self.journals {
                            ui.selectable_value(&mut self.journal, id.clone(), name(id));
                        }
                    });
                a11y::labelled(combo.response, &label);
                let check = self::primary(ui, tr(key::LOG_CHECK_RUN, lang));
                if check.clicked() {
                    *request = Some(CheckRequest::Check(self.journal.clone()));
                }
            });
            if self.journal != before {
                self.forget_check();
                self.report = None;
                self.runs.clear();
                *request = Some(CheckRequest::Check(self.journal.clone()));
            }
        });
        if let Some(work) = &self.work {
            let done = work.progress.done.load(Ordering::Relaxed);
            let total = work.progress.total.load(Ordering::Relaxed);
            let part = if total == 0 {
                0.0
            } else {
                done as f32 / total as f32
            };
            let text = Msg::new(work.label)
                .arg("done", done)
                .arg("total", total)
                .text(lang);
            ui.horizontal(|ui| {
                let bar = egui::ProgressBar::new(part).desired_width(280.0);
                a11y::named(ui.add(bar), &text);
                ui.label(&text);
                if ui.button(tr(key::LOG_CHECK_STOP, lang)).clicked() {
                    *request = Some(CheckRequest::Stop);
                }
            });
        }
        if let Some(notice) = &self.notice {
            announce(ui, Live::Polite, egui::RichText::new(notice.text(lang)));
        }
        if let Some(count) = self.undecided {
            ui.horizontal_wrapped(|ui| {
                let warning = ui.palette().warning;
                let text = Msg::new(key::OPEN_CALL_NOTICE).arg("count", count);
                ui.colored_label(warning, format!("⚠ {}", text.text(lang)));
                if ui.button(tr(key::OPEN_CALL_DECIDE, lang)).clicked() {
                    *request = Some(CheckRequest::Decide);
                }
            });
        }
    }

    fn render_groups(&mut self, ui: &mut egui::Ui, lang: Language, check: &LogCheck) {
        let count = Msg::new(key::LOG_CHECK_TOTAL).arg("count", check.total);
        ui.label(count.text(lang));
        if check.rows.is_empty() {
            ui.strong(tr(key::LOG_CHECK_NONE, lang));
            return;
        }
        let mut picked = None;
        egui::ScrollArea::vertical()
            .id_salt("log_check_groups")
            .max_height((ui.available_height() * 0.45).max(140.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                egui::Grid::new("log_check_grid")
                    .striped(true)
                    .num_columns(4)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        for head in [
                            key::LOG_CHECK_COL_FAULT,
                            key::LOG_CHECK_COL_COUNT,
                            key::LOG_CHECK_COL_FIX,
                        ] {
                            ui.strong(tr(head, lang));
                        }
                        ui.end_row();
                        for fault in Fault::ALL {
                            let group = check.group(fault);
                            if group.is_empty() {
                                continue;
                            }
                            let name = tr(fault_keys(fault).0, lang);
                            if check.can_repair(fault) {
                                let pick = self.pick(fault);
                                let mut all = pick.all && pick.except.is_empty();
                                let some = !pick.except.is_empty();
                                let tick = egui::Checkbox::new(&mut all, name).indeterminate(some);
                                if ui.add(tick).changed() {
                                    picked = Some((fault, all));
                                }
                            } else {
                                ui.label(name);
                            }
                            ui.label(group.len().to_string());
                            ui.label(self.proposal(check, fault, lang));
                            let label = tr(key::LOG_CHECK_SHOW, lang);
                            let shown = ui.selectable_label(self.shown == Some(fault), label);
                            if a11y::named(shown, &format!("{label}: {name}")).clicked() {
                                self.shown = Some(fault);
                            }
                            ui.end_row();
                        }
                    });
            });
        if let Some((fault, all)) = picked {
            self.pick_all(fault, all);
            self.shown = Some(fault);
        }
    }

    fn proposal(&self, check: &LogCheck, fault: Fault, lang: Language) -> String {
        let own = check.own.value(fault);
        let name = match fault {
            fault if fault.only_by_hand() => key::LOG_CHECK_FIX_BY_HAND,
            fault if !check.can_repair(fault) => key::LOG_CHECK_FIX_NO_VALUE,
            fault if fault.is_confirmation() => key::LOG_CHECK_FIX_CONFIRM,
            Fault::HomeCountry => key::LOG_CHECK_FIX_COUNTRY,
            Fault::OutsideBand if self.set_band => key::LOG_CHECK_FIX_BAND,
            Fault::OutsideBand | Fault::InventedOtherBand | Fault::InventedOtherMode => {
                key::LOG_CHECK_FIX_CLEAR
            }
            _ => {
                return Msg::new(key::LOG_CHECK_FIX_OWN)
                    .arg("value", own)
                    .text(lang);
            }
        };
        tr(name, lang).to_string()
    }

    fn render_actions(
        &mut self,
        ui: &mut egui::Ui,
        lang: Language,
        request: &mut Option<CheckRequest>,
    ) {
        ui.add_space(4.0);
        ui.label(
            Msg::new(key::LOG_CHECK_SUMMARY)
                .arg("count", self.summary.qsos)
                .arg("sent", self.summary.sent)
                .text(lang),
        );
        ui.horizontal_wrapped(|ui| {
            let idle = self.work.is_none();
            ui.add_enabled_ui(idle && self.summary.qsos > 0, |ui| {
                if self::primary(ui, tr(key::LOG_CHECK_REPAIR, lang)).clicked() {
                    self.ask(Question::Repair);
                }
            });
            let csv = egui::Button::new(tr(key::LOG_CHECK_CSV, lang));
            let rows = self.check.as_ref().is_some_and(|c| !c.rows.is_empty());
            if ui.add_enabled(idle && rows, csv).clicked() {
                *request = Some(CheckRequest::SaveCsv);
            }
        });
        self.render_undo(ui, lang);
    }

    fn render_undo(&mut self, ui: &mut egui::Ui, lang: Language) {
        let Some(run) = self.runs.first() else {
            return;
        };
        let time = run_time(run);
        if !run.whole {
            let gone = Msg::new(key::LOG_CHECK_UNDO_GONE).arg("time", time);
            ui.label(gone.text(lang));
            return;
        }
        if run.half_undone {
            ui.label(tr(key::LOG_CHECK_UNDO_HALF, lang));
        }
        let label = Msg::new(key::LOG_CHECK_UNDO)
            .arg("time", time)
            .arg("count", run.count)
            .text(lang);
        let button = egui::Button::new(label);
        if ui.add_enabled(self.work.is_none(), button).clicked() {
            self.ask(Question::Undo);
        }
    }

    fn render_question(
        &mut self,
        ui: &mut egui::Ui,
        lang: Language,
        request: &mut Option<CheckRequest>,
    ) {
        let Some(question) = self.question else {
            return;
        };
        let (count, text, go) = match question {
            Question::Repair => (
                self.summary.qsos,
                key::LOG_CHECK_CONFIRM,
                key::LOG_CHECK_CONFIRM_GO,
            ),
            Question::Undo => (
                self.runs.first().map_or(0, |run| run.count),
                key::LOG_CHECK_UNDO_CONFIRM,
                key::LOG_CHECK_UNDO_GO,
            ),
        };
        let palette = ui.palette();
        let text = Msg::new(text).arg("count", count).text(lang);
        announce(ui, Live::Assertive, egui::RichText::new(text).strong());
        if question == Question::Repair {
            if self.summary.sent > 0 {
                let sent = Msg::new(key::LOG_CHECK_CONFIRM_SENT).arg("sent", self.summary.sent);
                ui.label(sent.text(lang));
            }
            if exceeds_history(count) {
                let warning = Msg::new(key::LOG_CHECK_CONFIRM_LARGE)
                    .arg("limit", HISTORY_KEEP_ROWS)
                    .text(lang);
                ui.colored_label(palette.warning, format!("⚠ {warning}"));
            }
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            let cancel = self::secondary(ui, tr(key::BTN_CANCEL, lang));
            if std::mem::take(&mut self.focus_question) {
                cancel.request_focus();
            }
            if cancel.clicked() {
                self.question = None;
            }
            if self::primary(ui, tr(go, lang)).clicked() {
                self.question = None;
                *request = Some(match question {
                    Question::Repair => CheckRequest::Repair,
                    Question::Undo => CheckRequest::Undo,
                });
            }
        });
    }

    fn render_report(&self, ui: &mut egui::Ui, lang: Language) {
        let Some(report) = &self.report else {
            return;
        };
        let palette = ui.palette();
        if let Some(error) = &report.error {
            let text = egui::RichText::new(format!("⚠ {}", error.text(lang))).color(palette.danger);
            announce(ui, Live::Assertive, text);
        }
        let done = if report.undo {
            key::LOG_CHECK_REPORT_UNDO
        } else {
            key::LOG_CHECK_REPORT
        };
        let text = Msg::new(done)
            .arg("changed", report.changed)
            .arg("skipped", report.skipped.len())
            .arg("left", report.left)
            .text(lang);
        announce(ui, Live::Polite, egui::RichText::new(text).strong());
        if let Some(backup) = &report.backup {
            ui.label(
                Msg::new(key::LOG_CHECK_REPORT_BACKUP)
                    .arg("name", backup)
                    .text(lang),
            );
        }
        if !report.skipped.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("log_check_skipped")
                .max_height(96.0)
                .show(ui, |ui| {
                    for skipped in report.skipped.iter().take(SHOWN_SKIPPED) {
                        let what = if skipped.text.is_empty() {
                            format!("#{}", skipped.id)
                        } else {
                            skipped.text.clone()
                        };
                        ui.label(format!("{what} — {}", skip_text(skipped.reason, lang)));
                    }
                    let more = report.skipped.len().saturating_sub(SHOWN_SKIPPED);
                    if more > 0 {
                        ui.label(
                            Msg::new(key::HISTORY_MORE_ROWS)
                                .arg("count", more)
                                .text(lang),
                        );
                    }
                });
        }
        ui.separator();
    }

    fn render_list(
        &mut self,
        ui: &mut egui::Ui,
        lang: Language,
        check: &LogCheck,
        active: &str,
        request: &mut Option<CheckRequest>,
    ) {
        let Some(fault) = self.shown else {
            return;
        };
        let (name, why) = fault_keys(fault);
        ui.strong(tr(name, lang));
        ui.label(tr(why, lang));
        if fault.is_confirmation() {
            let list: Vec<String> = check
                .gains
                .iter()
                .map(|gain| format!("{} {} → {}", gain.award, gain.before, gain.after))
                .collect();
            ui.label(if list.is_empty() {
                tr(key::LOG_CHECK_NO_GAIN, lang).to_string()
            } else {
                Msg::new(key::LOG_CHECK_GAIN)
                    .arg("list", list.join(", "))
                    .text(lang)
            });
        }
        if fault == Fault::OutsideBand {
            ui.horizontal_wrapped(|ui| {
                for (set_band, text) in [
                    (false, key::LOG_CHECK_FIX_CLEAR),
                    (true, key::LOG_CHECK_FIX_BAND),
                ] {
                    if ui
                        .radio(self.set_band == set_band, tr(text, lang))
                        .clicked()
                    {
                        self.choose_band(set_band);
                    }
                }
            });
        }
        let here = check.journal_id == active;
        if !here {
            ui.label(tr(key::LOG_CHECK_OTHER_JOURNAL, lang));
        }
        let group = check.group(fault);
        let height = ui.spacing().interact_size.y;
        let mut toggled = None;
        egui::ScrollArea::vertical()
            .id_salt(("log_check_list", fault as u32))
            .auto_shrink([false, false])
            .show_rows(ui, height, group.len(), |ui, shown| {
                for n in shown {
                    let found = &group[n];
                    let row = &check.rows[found.row as usize];
                    let what = format!(
                        "{} · {} {} · {} {}",
                        row.call, row.date, row.time, row.band, row.mode
                    );
                    ui.horizontal(|ui| {
                        if let Some((now, then)) = check.change(fault, found, self.set_band) {
                            let or_empty = |text: String| {
                                if text.is_empty() {
                                    tr(key::LOG_CHECK_EMPTY, lang).to_string()
                                } else {
                                    text
                                }
                            };
                            let change = format!("{} → {}", or_empty(now), or_empty(then));
                            let mut ticked = self.pick(fault).has(n);
                            let text = format!("{what}: {change}");
                            if ui.checkbox(&mut ticked, text).changed() {
                                toggled = Some(n);
                            }
                        } else {
                            let freq = row.freq.map(|mhz| format!(" · {mhz} MHz"));
                            ui.label(format!("{what}{}", freq.unwrap_or_default()));
                        }
                        for (label, go) in [
                            (key::LOG_CHECK_EDIT, CheckRequest::Edit(row.id)),
                            (
                                key::LOG_CHECK_SHOW_IN_LOG,
                                CheckRequest::Show {
                                    id: row.id,
                                    call: row.call.to_string(),
                                },
                            ),
                        ] {
                            let label = tr(label, lang);
                            let button = ui.add_enabled(here, egui::Button::new(label).small());
                            if a11y::named_with(button, || format!("{label}: {what}")).clicked() {
                                *request = Some(go);
                            }
                        }
                    });
                }
            });
        if let Some(n) = toggled {
            self.toggle(fault, n);
        }
    }
}

fn primary(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let palette = ui.palette();
    ui.add(primary_button(&palette, text))
}

fn secondary(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let palette = ui.palette();
    ui.add(secondary_button(&palette, text))
}

/// Tekst, który czytnik ekranu czyta sam.
fn announce(ui: &mut egui::Ui, live: Live, text: egui::RichText) {
    let spoken = text.text().to_string();
    a11y::live_text(&ui.label(text), live, &spoken);
}

/// Czy naprawa tylu QSO nie zmieści się w historii, którą program zachowuje po zamknięciu.
#[must_use]
pub fn exceeds_history(count: usize) -> bool {
    i64::try_from(count).map_or(true, |count| count > HISTORY_KEEP_ROWS)
}
