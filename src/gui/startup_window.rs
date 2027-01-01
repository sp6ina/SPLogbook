// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno migracji bazy przy starcie (`v1.6.0`, `3.2`, M). To samo okno, w którym potem działa
//! program: baza przechodzi migrację w osobnym wątku, a [`SpLogApp`] powstaje dopiero na gotowej
//! bazie. Baza bez migracji w ogóle tu nie trafia.

use crate::core::backup::{SessionMarker, SessionStart};
use crate::core::database::LogDatabase;
use crate::core::database::migration_watch::{MigrationStage, MigrationWatch, PendingMigration};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::station::AppConfig;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::state::AppearanceState;
use crate::gui::theme::{AppliedTheme, ThemeExt};
use eframe::egui;
use egui::accesskit::Live;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Sesja dziennika przejęta przed migracją i oddawana programowi: druga instancja widzi
/// blokadę przez cały ten czas.
#[derive(Debug)]
pub struct HeldSession {
    pub marker: SessionMarker,
    /// Poprzednia sesja nie zamknęła się poprawnie.
    pub previous_left_open: bool,
}

impl HeldSession {
    /// Zamknięcie bez uruchomienia programu. Ślad po wcześniejszej awarii zostaje dla
    /// następnego startu.
    fn close(self) {
        if self.previous_left_open {
            return;
        }
        if let Err(e) = self.marker.release() {
            log::warn!("cannot release the log session: {e}");
        }
    }
}

/// Tworzy program na gotowej bazie.
pub type BuildApp = Box<dyn FnOnce(&egui::Context, LogDatabase, Option<HeldSession>) -> SpLogApp>;

struct Running {
    watch: Arc<MigrationWatch>,
    worker: JoinHandle<Result<LogDatabase, Failure>>,
    since: Instant,
    /// Operator zamknął okno: krok w toku się cofa, potem program się kończy.
    closing: bool,
}

struct Failure {
    err: String,
    copy: Option<PathBuf>,
}

enum Phase {
    Ask {
        held_elsewhere: bool,
    },
    Running(Running),
    Failed(Failure),
    App(Box<SpLogApp>),
    /// Okno się zamyka.
    Closed,
}

/// Drugie uruchomienie programu: mówi, że SPLogbook już działa, i nic nie otwiera.
pub fn tell_already_running(lang: Language, show: impl FnOnce(&str, &str)) {
    show(
        tr(key::STARTUP_ALREADY_RUNNING_TITLE, lang),
        tr(key::STARTUP_ALREADY_RUNNING_BODY, lang),
    );
}

pub struct StartupWindow {
    path: PathBuf,
    pending: PendingMigration,
    lang: Language,
    /// Wygląd z konfiguracji operatora, zanim powstanie program.
    look: AppliedTheme,
    phase: Phase,
    session: Option<HeldSession>,
    build: Option<BuildApp>,
    /// Główny przycisk ekranu dostaje fokus raz.
    focused: bool,
}

enum Choice {
    Start,
    Close,
    Temporary,
}

impl StartupWindow {
    pub fn new(
        ctx: &egui::Context,
        path: PathBuf,
        pending: PendingMigration,
        config: &AppConfig,
        build: BuildApp,
    ) -> Self {
        let look = AppearanceState::from_config(config);
        ctx.set_fonts(crate::gui::app::app_fonts::font_definitions(
            &config.font_family,
        ));
        Self {
            path,
            pending,
            lang: look.language,
            look: AppliedTheme::with_custom(
                look.theme_preset,
                config.font_scale,
                config.theme_custom,
            ),
            phase: Phase::Ask {
                held_elsewhere: false,
            },
            session: None,
            build: Some(build),
            focused: false,
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        self.focused = false;
        if self.session.is_none() {
            match SessionMarker::acquire(&self.path) {
                Ok(SessionStart::Acquired {
                    marker,
                    previous_left_open,
                }) => {
                    self.session = Some(HeldSession {
                        marker,
                        previous_left_open,
                    });
                }
                Ok(SessionStart::HeldByAnotherInstance) => {
                    self.phase = Phase::Ask {
                        held_elsewhere: true,
                    };
                    return;
                }
                // Jak przy zwykłym starcie: katalog bez zapisu znacznika nie blokuje dziennika.
                Err(e) => log::warn!("session marker for {}: {e}", self.path.display()),
            }
        }
        let watch = Arc::new(MigrationWatch::default());
        let (path, seen, ctx) = (self.path.clone(), watch.clone(), ctx.clone());
        let worker = crate::gui::app::app_backup::spawn_worker("log-migration", move || {
            let opened = LogDatabase::open_watched(&path, &seen).map_err(|e| Failure {
                err: e.to_string(),
                copy: seen.copy(),
            });
            ctx.request_repaint();
            opened
        });
        let worker = match worker {
            Ok(worker) => worker,
            Err(e) => {
                self.phase = Phase::Failed(Failure {
                    err: e.to_string(),
                    copy: None,
                });
                return;
            }
        };
        self.phase = Phase::Running(Running {
            watch,
            worker,
            since: Instant::now(),
            closing: false,
        });
    }

    /// Odbiera wynik wątku migracji.
    fn poll(&mut self, ctx: &egui::Context) {
        let asked_to_close = ctx.input(|i| i.viewport().close_requested());
        let Phase::Running(run) = &mut self.phase else {
            return;
        };
        if asked_to_close {
            run.closing = true;
        }
        if run.closing {
            // Przerwanie działa tylko na instrukcję w toku, więc jest powtarzane.
            run.watch.stop();
        }
        if !run.worker.is_finished() {
            if asked_to_close {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let Phase::Running(run) = std::mem::replace(&mut self.phase, Phase::Closed) else {
            return;
        };
        let opened = run.worker.join().unwrap_or_else(|_| {
            Err(Failure {
                err: "the migration thread stopped".to_string(),
                copy: run.watch.copy(),
            })
        });
        if run.closing {
            drop(opened);
            self.close(ctx);
            return;
        }
        match opened {
            Ok(db) => {
                let session = self.session.take();
                self.open_app(ctx, db, session);
            }
            Err(failure) => {
                log::error!("log database migration: {}", failure.err);
                self.phase = Phase::Failed(failure);
            }
        }
    }

    fn open_app(&mut self, ctx: &egui::Context, db: LogDatabase, session: Option<HeldSession>) {
        if let Some(build) = self.build.take() {
            self.phase = Phase::App(Box::new(build(ctx, db, session)));
            ctx.request_repaint();
        }
    }

    fn close(&mut self, ctx: &egui::Context) {
        self.phase = Phase::Closed;
        if let Some(session) = self.session.take() {
            session.close();
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn act(&mut self, ctx: &egui::Context, choice: &Choice) {
        match choice {
            Choice::Start => self.start(ctx),
            Choice::Close => self.close(ctx),
            Choice::Temporary => match LogDatabase::open_in_memory() {
                Ok(db) => {
                    // Baza w pamięci nie jest tym dziennikiem: jego sesja się kończy.
                    if let Some(session) = self.session.take() {
                        session.close();
                    }
                    self.open_app(ctx, db, None);
                }
                Err(e) => {
                    self.phase = Phase::Failed(Failure {
                        err: e.to_string(),
                        copy: None,
                    });
                }
            },
        }
    }

    /// Klatka okna, zanim program jest gotowy.
    fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let look = &self.look;
        crate::gui::theme::ensure_applied_custom(
            &ctx,
            look.preset,
            look.font_scale(),
            &look.custom,
            &look.spots,
        );
        self.poll(&ctx);
        let focus = !std::mem::replace(&mut self.focused, true);
        let choice = egui::CentralPanel::default()
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .show(ui, |ui| self.content(ui, focus))
                    .inner
            })
            .inner;
        if let Some(choice) = choice {
            self.act(&ctx, &choice);
            ctx.request_repaint();
        }
    }

    fn content(&self, ui: &mut egui::Ui, focus: bool) -> Option<Choice> {
        let lang = self.lang;
        ui.set_max_width(720.0);
        ui.add_space(24.0);
        let title = match &self.phase {
            Phase::Failed(_) => key::MIGRATION_FAILED_TITLE,
            _ => key::MIGRATION_TITLE,
        };
        ui.heading(tr(title, lang));
        ui.add_space(8.0);
        ui.label(
            Msg::new(key::MIGRATION_FILE)
                .arg("path", self.path.display())
                .arg("size", megabytes(self.pending.bytes))
                .text(lang),
        );
        ui.add_space(8.0);
        match &self.phase {
            Phase::Ask { held_elsewhere } => self.ask(ui, *held_elsewhere, focus),
            Phase::Running(run) => {
                progress(ui, run, lang);
                None
            }
            Phase::Failed(failure) => failed(ui, failure, focus, lang),
            Phase::App(_) | Phase::Closed => None,
        }
    }

    fn ask(&self, ui: &mut egui::Ui, held_elsewhere: bool, focus: bool) -> Option<Choice> {
        let lang = self.lang;
        ui.label(
            Msg::new(key::MIGRATION_INTRO)
                .arg("steps", self.pending.steps())
                .text(lang),
        );
        ui.add_space(4.0);
        ui.label(tr(key::MIGRATION_OLD_PROGRAM, lang));
        if held_elsewhere {
            let text = format!("⚠ {}", tr(key::MIGRATION_OTHER_INSTANCE, lang));
            ui.add_space(8.0);
            let shown = ui.colored_label(ui.palette().danger, &text);
            a11y::live_text(&shown, Live::Assertive, &text);
        }
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            let start = ui.button(tr(key::MIGRATION_START, lang));
            if focus {
                start.request_focus();
            }
            let close = ui.button(tr(key::MIGRATION_CANCEL, lang));
            if start.clicked() {
                Some(Choice::Start)
            } else {
                close.clicked().then_some(Choice::Close)
            }
        })
        .inner
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_048_576.0)
}

fn copy_line(ui: &mut egui::Ui, copy: Option<&Path>, lang: Language) {
    if let Some(copy) = copy {
        let text = Msg::new(key::MIGRATION_COPY_AT).arg("path", copy.display());
        ui.add(egui::Label::new(text.text(lang)).selectable(true).wrap());
    }
}

fn stage_text(stage: MigrationStage, lang: Language) -> String {
    match stage {
        MigrationStage::Checking => tr(key::MIGRATION_CHECKING, lang).to_string(),
        MigrationStage::Copying(_) => tr(key::MIGRATION_COPYING, lang).to_string(),
        MigrationStage::CheckingCopy => tr(key::MIGRATION_CHECKING_COPY, lang).to_string(),
        MigrationStage::Step { number, of } => Msg::new(key::MIGRATION_STEP)
            .arg("n", number)
            .arg("of", of)
            .text(lang),
        MigrationStage::Finishing => tr(key::MIGRATION_FINISHING, lang).to_string(),
    }
}

fn progress(ui: &mut egui::Ui, run: &Running, lang: Language) {
    let stage = run.watch.stage();
    let text = if run.closing {
        tr(key::MIGRATION_CLOSING, lang).to_string()
    } else {
        stage_text(stage, lang)
    };
    ui.horizontal(|ui| {
        ui.spinner();
        let shown = ui.label(egui::RichText::new(&text).strong());
        a11y::live_text(&shown, Live::Polite, &text);
    });
    // Tylko kopiowanie zna swój koniec. Kroki migracji nie mówią, ile im zostało.
    if let MigrationStage::Copying(done) = stage
        && !run.closing
    {
        ui.add(
            egui::ProgressBar::new(done)
                .desired_width(420.0)
                .show_percentage(),
        );
    }
    let secs = run.since.elapsed().as_secs();
    let time = format!("{}:{:02}", secs / 60, secs % 60);
    ui.label(
        Msg::new(key::MIGRATION_ELAPSED)
            .arg("time", time)
            .text(lang),
    );
    ui.add_space(8.0);
    copy_line(ui, run.watch.copy().as_deref(), lang);
}

fn failed(ui: &mut egui::Ui, failure: &Failure, focus: bool, lang: Language) -> Option<Choice> {
    let text = Msg::new(key::MIGRATION_FAILED).arg("err", &failure.err);
    let text = format!("⚠ {}", text.text(lang));
    let shown = ui.colored_label(ui.palette().danger, &text);
    a11y::live_text(&shown, Live::Assertive, &text);
    ui.add_space(4.0);
    ui.label(tr(key::MIGRATION_FAILED_SAFE, lang));
    copy_line(ui, failure.copy.as_deref(), lang);
    ui.add_space(16.0);
    let mut choice = None;
    ui.horizontal(|ui| {
        let retry = ui.button(tr(key::MIGRATION_RETRY, lang));
        if focus {
            retry.request_focus();
        }
        if retry.clicked() {
            choice = Some(Choice::Start);
        }
        if ui.button(tr(key::MIGRATION_CLOSE, lang)).clicked() {
            choice = Some(Choice::Close);
        }
    });
    ui.add_space(24.0);
    ui.label(tr(key::MIGRATION_TEMPORARY_WARNING, lang));
    if ui.button(tr(key::MIGRATION_TEMPORARY, lang)).clicked() {
        choice = Some(Choice::Temporary);
    }
    choice
}

impl eframe::App for StartupWindow {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        match &mut self.phase {
            Phase::App(app) => eframe::App::ui(app.as_mut(), ui, frame),
            _ => self.show(ui),
        }
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        match std::mem::replace(&mut self.phase, Phase::Closed) {
            Phase::App(mut app) => {
                app.on_exit(gl);
                self.phase = Phase::App(app);
            }
            // System zamknął okno bez pytania: krok cofa się, zanim proces zniknie.
            Phase::Running(run) => {
                while !run.worker.is_finished() {
                    run.watch.stop();
                    std::thread::sleep(Duration::from_millis(10));
                }
                drop(run.worker.join());
            }
            Phase::Ask { .. } | Phase::Failed(_) | Phase::Closed => {}
        }
        if let Some(session) = self.session.take() {
            session.close();
        }
    }
}

#[cfg(test)]
#[path = "startup_window_tests.rs"]
mod tests;
