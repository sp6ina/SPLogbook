// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno migracji: pytanie, postęp, błąd, zamknięcie w trakcie i druga instancja (`3.2`).

use super::*;
use crate::core::backup::SessionMarker;
use crate::core::database::migration_watch::first_version_log;
use crate::gui::a11y::audit::A11yTree;
use crate::gui::app::{AppDeps, AppInit, ShutdownPolicy};
use std::sync::Mutex;

struct Screen {
    window: StartupWindow,
    ctx: egui::Context,
    path: PathBuf,
    _dir: tempfile::TempDir,
}

struct Frame {
    tree: A11yTree,
    text: String,
    commands: Vec<egui::ViewportCommand>,
}

fn build(path: &Path) -> BuildApp {
    let path = path.to_path_buf();
    Box::new(move |_, db, session| {
        let init = AppInit {
            config: AppConfig::default(),
            config_file_path: path.with_file_name("station_config.json"),
            active_db_path: path,
            shutdown_policy: ShutdownPolicy::None,
        };
        let deps = AppDeps {
            log_db: Arc::new(Mutex::new(db)),
            prefix_matcher: Arc::new(crate::core::prefix::PrefixMatcher::empty()),
            scp_engine: Arc::new(Mutex::new(crate::core::scp::ScpEngine::new())),
        };
        let mut app = SpLogApp::for_tests(init, deps);
        app.start_held_session(session);
        app
    })
}

fn english(mut config: AppConfig) -> AppConfig {
    config.current_language = "en".into();
    config
}

impl Screen {
    fn new(qsos: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = first_version_log(dir.path(), qsos);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let pending = LogDatabase::pending_migration(&path).unwrap();
        let config = english(AppConfig::default());
        let window = StartupWindow::new(&ctx, path.clone(), pending, &config, build(&path));
        Self {
            window,
            ctx,
            path,
            _dir: dir,
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>, close: bool) -> Frame {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            events,
            ..Default::default()
        };
        if close {
            let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            root.events.push(egui::ViewportEvent::Close);
        }
        let mut output = self.ctx.run_ui(input, |ui| self.window.show(ui));
        output.textures_delta.clear();
        let update = output.platform_output.accesskit_update.take().unwrap();
        let text = format!("{update:?}");
        Frame {
            tree: A11yTree::from_update(&update),
            text,
            commands: output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .clone(),
        }
    }

    fn click(&mut self, name: &str) -> Frame {
        let events = self.frame(Vec::new(), false).tree.click_events(name);
        self.frame(events, false)
    }

    /// Klatki, dopóki trwa migracja.
    fn settle(&mut self) -> Frame {
        let start = Instant::now();
        loop {
            let frame = self.frame(Vec::new(), false);
            if !matches!(self.window.phase, Phase::Running(_)) {
                return frame;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "still migrating");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn version(&self) -> i64 {
        LogDatabase::pending_migration(&self.path).map_or_else(
            || crate::core::database::LATEST_SCHEMA_VERSION,
            |pending| pending.from,
        )
    }

    /// Migracja nie przejdzie ostatniego kroku, dopóki istnieje ten wyzwalacz.
    fn block_last_step(&self, blocked: bool) {
        let sql = if blocked {
            "CREATE TRIGGER no_space BEFORE INSERT ON schema_version WHEN NEW.version = 12 \
             BEGIN SELECT RAISE(ABORT, 'no space left'); END;"
        } else {
            "DROP TRIGGER no_space;"
        };
        crate::core::database::migration_watch::raw_sql(&self.path, sql);
    }
}

/// Nic się nie zmienia, dopóki operator nie zdecyduje; „Zamknij bez zmian” zostawia plik.
#[test]
fn v160_5b_the_migration_waits_for_the_operator() {
    let mut screen = Screen::new(3);
    let before = std::fs::read(&screen.path).unwrap();
    for _ in 0..3 {
        let frame = screen.frame(Vec::new(), false);
        assert_eq!(frame.tree.unnamed_controls(), Vec::<String>::new());
        assert!(frame.text.contains("Steps: 11"), "{}", frame.text);
    }
    let closed = screen.click("Close without changes");
    assert!(closed.commands.contains(&egui::ViewportCommand::Close));
    assert_eq!(std::fs::read(&screen.path).unwrap(), before);
    assert!(!SessionMarker::path_for(&screen.path).exists());
}

/// Po migracji w tym samym oknie działa program z wszystkimi QSO i z sesją przejętą przed
/// migracją: druga instancja nie dostaje jej ani przez chwilę.
#[test]
fn v160_5b_the_program_opens_in_the_same_window_after_the_migration() {
    let mut screen = Screen::new(5);
    screen.click("Update");
    let held = || SessionMarker::acquire(&screen.path).unwrap();
    assert!(matches!(held(), SessionStart::HeldByAnotherInstance));
    let path = screen.path.clone();
    screen.settle();
    let held = SessionMarker::acquire(&path).unwrap();
    assert!(matches!(held, SessionStart::HeldByAnotherInstance));
    let Phase::App(app) = &mut screen.window.phase else {
        panic!("no program");
    };
    let count = app
        .services
        .db
        .read_blocking(LogDatabase::count_all)
        .unwrap();
    assert_eq!(count, 5);
    assert!(app.runtime.backup.session_marker.is_some());
}

/// Druga instancja trzyma dziennik: migracja się nie zaczyna, a po jej zamknięciu działa.
#[test]
fn v160_5b_a_log_open_elsewhere_is_not_migrated() {
    let mut screen = Screen::new(3);
    let Ok(SessionStart::Acquired { marker, .. }) = SessionMarker::acquire(&screen.path) else {
        panic!("the first instance");
    };
    let refused = screen.click("Update");
    let refused = format!("{}{}", refused.text, screen.frame(Vec::new(), false).text);
    assert!(refused.contains("another running SPLogbook"), "{refused}");
    assert_eq!(screen.version(), 1);
    marker.release().unwrap();
    screen.click("Update");
    screen.settle();
    assert!(matches!(screen.window.phase, Phase::App(_)));
}

/// Błąd mówi co się stało, gdzie jest kopia i co można zrobić. Baza tymczasowa powstaje tylko
/// po wybraniu jej przez operatora, a ponowienie kończy migrację.
#[test]
fn v160_5b_a_failed_migration_is_shown_and_never_switches_the_log_silently() {
    let mut screen = Screen::new(4);
    screen.block_last_step(true);
    screen.click("Update");
    screen.settle();
    let frame = screen.frame(Vec::new(), false);
    assert!(matches!(screen.window.phase, Phase::Failed(_)));
    for expected in ["no space left", "pre-migration", "temporary database"] {
        assert!(frame.text.contains(expected), "{expected}: {}", frame.text);
    }
    assert_eq!(frame.tree.unnamed_controls(), Vec::<String>::new());
    assert_eq!(screen.version(), 11);

    screen.block_last_step(false);
    screen.click("Try again");
    screen.settle();
    assert!(matches!(screen.window.phase, Phase::App(_)));
    assert_eq!(screen.version(), 12);

    let mut screen = Screen::new(4);
    screen.block_last_step(true);
    screen.click("Update");
    screen.settle();
    screen.click("Work with a temporary database");
    let Phase::App(app) = &screen.window.phase else {
        panic!("no program");
    };
    let count = app.services.db.read_blocking(LogDatabase::count_all);
    assert_eq!(count.unwrap(), 0);
    assert_eq!(screen.version(), 11, "the log on the disk is left alone");
}

/// Zamknięcie okna w trakcie nie urywa kroku: okno czeka na wątek, potem się zamyka, a baza
/// przechodzi migrację przy następnym starcie.
#[test]
fn v160_5b_closing_during_the_migration_waits_for_the_step() {
    let mut screen = Screen::new(4000);
    screen.click("Update");
    let mut frame = screen.frame(Vec::new(), true);
    let mut waited = false;
    let start = Instant::now();
    while !matches!(screen.window.phase, Phase::Closed) {
        waited |= frame.commands.contains(&egui::ViewportCommand::CancelClose);
        assert!(!frame.commands.contains(&egui::ViewportCommand::Close));
        assert!(start.elapsed() < Duration::from_secs(60), "still closing");
        std::thread::sleep(Duration::from_millis(2));
        frame = screen.frame(Vec::new(), false);
    }
    assert!(waited);
    assert!(frame.commands.contains(&egui::ViewportCommand::Close));
    assert!(!SessionMarker::path_for(&screen.path).exists());
    let left = screen.version();
    assert!((1..=12).contains(&left));
    drop(LogDatabase::open(&screen.path).unwrap());
    assert_eq!(screen.version(), 12);
}

/// Opakowanie przekazuje programowi każdą metodę `eframe::App`, którą program ma.
#[test]
fn v160_5b_the_window_forwards_every_app_method() {
    let methods = |source: &str, name: &str| -> Vec<String> {
        let start = source
            .find(&format!("impl eframe::App for {name} {{"))
            .unwrap();
        let body = &source[start..];
        let body = &body[..body.find("\n}").unwrap()];
        body.lines()
            .filter_map(|line| line.strip_prefix("    fn "))
            .map(|line| line.split('(').next().unwrap().to_string())
            .collect()
    };
    let source = |path: &str| std::fs::read_to_string(path).unwrap().replace('\r', "");
    let app = methods(&source("src/gui/app.rs"), "SpLogApp");
    assert!(app.len() >= 2, "{app:?}");
    assert_eq!(
        methods(&source("src/gui/startup_window.rs"), "StartupWindow"),
        app
    );
}

#[test]
fn v160_6_no_text_is_cut_in_the_migration_question() {
    let mut screen = Screen::new(3);
    let faults = crate::gui::text_fit::cut_in_every_language("migration", |lang, ui| {
        screen.window.lang = lang;
        screen.window.show(ui);
    });
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
}

/// `G-14-MED-02`: drugie uruchomienie mówi w języku z ustawień, dlaczego nie otwiera okna.
#[test]
fn v160_7b_a_second_start_says_that_the_program_is_running() {
    let mut said = Vec::new();
    for lang in Language::ALL {
        tell_already_running(lang, |title, text| {
            assert!(title.contains("SPLogbook") && text.contains("SPLogbook"));
            said.push((title.to_string(), text.to_string()));
        });
    }
    assert_eq!(said.len(), Language::ALL.len(), "always told, once");
    let different: std::collections::HashSet<_> = said.iter().collect();
    assert_eq!(different.len(), said.len(), "in every language");
}
