// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno „Kontrola dziennika”: podgląd, wybór, naprawa z kopią bazy i cofnięcie (`v1.6.0`, `5B`).

use super::change_history::{assert_equal_to_a_rebuild, start};
use super::*;
use crate::core::i18n::{Language, key, tr};
use crate::core::log_check::Fault;
use crate::gui::a11y::audit::A11yTree;
use crate::gui::app::app_log_check::check_csv;
use crate::gui::log_check_window::{CheckRequest, exceeds_history};
use std::time::{Duration, Instant};

const EN: Language = Language::En;

struct Window {
    app: SpLogApp,
    ctx: egui::Context,
    dir: tempfile::TempDir,
    ids: Vec<i64>,
}

fn qso(n: usize, change: impl FnOnce(&mut QsoRecord)) -> QsoRecord {
    let mut qso = QsoRecord {
        qso_date: "20261224".into(),
        time_on: format!("1200{n:02}"),
        dxcc: Some([269, 230, 291][n % 3]),
        station_callsign: Some("SP6INA".into()),
        operator: Some("SP6INA".into()),
        my_gridsquare: Some("JO80".into()),
        my_sig: Some("PGA".into()),
        my_sig_info: Some("KL01".into()),
        ..QsoRecord::new(format!("SP{n}AAA"), "40m", "CW")
    };
    change(&mut qso);
    qso
}

fn settle(app: &mut SpLogApp) {
    let start = Instant::now();
    while !app.gui.dialogs.log_check_work.is_idle() {
        app.poll_log_check();
        assert!(start.elapsed() < Duration::from_secs(30), "log check: busy");
        std::thread::sleep(Duration::from_millis(1));
    }
}

impl Window {
    /// Sześć QSO: zmyślona częstotliwość, wątpliwa, spoza pasma, dwa `V` i jedno bez usterki.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut app = start(dir.path());
        app.config.station.callsign = "SP6INA".into();
        app.config.station.operator = "SP6INA".into();
        let qsos = [
            qso(0, |q| q.freq = Some(14.025)),
            qso(1, |q| {
                (q.band, q.mode, q.freq) = ("20m".into(), "SSB".into(), Some(14.025));
            }),
            qso(2, |q| q.freq = Some(14.2)),
            qso(3, |q| q.lotw_qsl_rcvd = "V".into()),
            qso(4, |q| {
                q.lotw_qsl_rcvd = "V".into();
                q.freq = Some(14.025);
                q.lotw_qsl_sent = "Y".into();
            }),
            qso(5, |q| q.freq = Some(7.012)),
        ];
        let ids = app
            .services
            .db
            .write_blocking(move |db| qsos.iter().map(|qso| db.insert_qso(qso)).collect())
            .unwrap();
        app.reload_qsos();
        super::change_history::settle(&mut app);
        let mut window = Self {
            app,
            ctx: egui::Context::default(),
            dir,
            ids,
        };
        window.app.open_log_check();
        settle(&mut window.app);
        window
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> A11yTree {
        self.ctx.enable_accesskit();
        let size = egui::vec2(1400.0, 1600.0);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        let mut output = self.ctx.run_ui(input, |ui| app.render_log_check(ui.ctx()));
        output.textures_delta.clear();
        A11yTree::from_update(&output.platform_output.accesskit_update.unwrap())
    }

    fn shown(&mut self) -> A11yTree {
        for _ in 0..3 {
            self.frame(Vec::new());
        }
        self.frame(Vec::new())
    }

    fn click(&mut self, name: &str) {
        let events = self.shown().click_events(name);
        self.frame(events);
        settle(&mut self.app);
    }

    fn press(&mut self, key: egui::Key) {
        self.shown();
        self.frame(s17g_key_tap(key, egui::Modifiers::NONE));
        settle(&mut self.app);
    }

    fn stored(&self) -> Vec<QsoRecord> {
        let ids = self.ids.clone();
        let read = self.app.services.db.read_blocking(move |db| {
            ids.iter()
                .map(|id| db.get_qso_by_id(*id).map(Option::unwrap))
                .collect()
        });
        read.unwrap()
    }

    fn backups(&self) -> usize {
        std::fs::read_dir(self.dir.path().join("backups")).map_or(0, Iterator::count)
    }
}

/// Kryterium 3 Bramki `#5` i niezmiennik 3: podgląd niczego nie zmienia, `Enter` w pytaniu też
/// nie, naprawa robi najpierw kopię, a po ponownym uruchomieniu cofa się w całości.
#[test]
fn v160_5b_a_repair_is_shown_first_and_undone_after_a_restart() {
    let mut window = Window::new();
    let before = window.stored();
    let tree = window.shown();
    assert_eq!(tree.unnamed_controls(), Vec::<String>::new());
    let texts = tree.label_texts().join("\n");
    // Zaznaczone są tylko pewne naprawy: QSO 0, 3 i 4 (dwie usterki, wysłane do LoTW).
    assert!(
        texts.contains("QSOs selected: 3. Already sent to services: 1;"),
        "{texts}"
    );
    let names = tree
        .names_with_role(egui::accesskit::Role::CheckBox)
        .join("\n");
    assert!(
        names.contains("SP0AAA · 20261224 120000 · 40m CW: 14.025 MHz → (empty)"),
        "{names}"
    );
    assert_eq!(window.stored(), before);

    window.click(tr(key::LOG_CHECK_REPAIR, EN));
    let texts = window.shown().label_texts().join("\n");
    assert!(texts.contains("then change 3 QSOs"), "{texts}");
    window.press(egui::Key::Enter);
    assert_eq!(window.app.gui.dialogs.log_check.question, None);
    assert_eq!((window.stored(), window.backups()), (before.clone(), 0));

    window.click(tr(key::LOG_CHECK_REPAIR, EN));
    window.click(tr(key::LOG_CHECK_CONFIRM_GO, EN));
    let after = window.stored();
    assert_eq!(window.backups(), 1);
    assert_eq!((after[0].freq, after[4].freq), (None, None));
    assert_eq!(after[4].lotw_qsl_rcvd, "Y");
    for n in [1, 2, 5] {
        assert_eq!(after[n], before[n], "QSO {n} was not ticked");
    }
    let report = window.app.gui.dialogs.log_check.report.clone().unwrap();
    assert_eq!(
        (report.changed, report.left, report.skipped.len()),
        (3, 0, 0)
    );
    assert_equal_to_a_rebuild(&mut window.app);

    let Window { app, ctx, dir, ids } = window;
    drop(app);
    let mut app = start(dir.path());
    // `Ctrl+Z` po naprawie pyta o całą naprawę, a nie cofa czegoś starszego.
    app.perform_undo();
    let mut window = Window { app, ctx, dir, ids };
    assert!(window.app.gui.dialogs.log_check.question.is_some());
    window.press(egui::Key::Enter);
    assert_eq!(window.stored(), after);
    window.app.perform_undo();
    window.click(tr(key::LOG_CHECK_UNDO_GO, EN));
    let content = |qsos: Vec<QsoRecord>| -> Vec<QsoRecord> {
        let clean = |q: QsoRecord| QsoRecord {
            extra_fields: Vec::new(),
            ..q
        };
        qsos.into_iter().map(clean).collect()
    };
    assert_eq!(content(window.stored()), content(before));
    assert_equal_to_a_rebuild(&mut window.app);
}

/// Pasmo z częstotliwości zamiast usunięcia, pojedyncze zaznaczenie i lista CSV.
#[test]
fn v160_5b_single_qsos_and_the_band_can_be_chosen() {
    let mut window = Window::new();
    let dialog = &mut window.app.gui.dialogs.log_check;
    let check = dialog.check.clone().unwrap();
    dialog.pick_all(Fault::InventedOtherBand, false);
    dialog.pick_all(Fault::LotwConfirmation, false);
    assert_eq!(dialog.summary().qsos, 0);
    dialog.choose_band(true);
    dialog.toggle(Fault::OutsideBand, 0);
    dialog.toggle(Fault::LotwConfirmation, 1);
    assert_eq!(dialog.summary().qsos, 2);
    let picked = |fault, n| dialog.pick(fault).has(n);
    let csv = check_csv(&check, EN, true, &picked);
    let line = csv.lines().find(|line| line.contains("SP2AAA")).unwrap();
    assert!(
        line.ends_with(";SP2AAA;20261224;120002;40m;CW;40m;20m;X"),
        "{line}"
    );
    let rows: usize = Fault::ALL.iter().map(|f| check.group(*f).len()).sum();
    assert_eq!(csv.lines().count(), rows + 1);
    window.app.run_check_request(CheckRequest::Repair);
    settle(&mut window.app);
    let after = window.stored();
    assert_eq!((after[2].band.as_str(), after[2].freq), ("20m", Some(14.2)));
    assert_eq!(after[0].freq, Some(14.025));
}

/// Bez kopii bazy nie ma naprawy.
#[test]
fn v160_5b_a_failed_backup_changes_nothing() {
    let mut window = Window::new();
    let before = window.stored();
    std::fs::write(window.dir.path().join("backups"), "not a folder").unwrap();
    window.app.run_check_request(CheckRequest::Repair);
    settle(&mut window.app);
    let report = window.app.gui.dialogs.log_check.report.clone().unwrap();
    assert!(report.error.is_some());
    assert_eq!((report.changed, report.left), (0, 3));
    assert_eq!(window.stored(), before);
}

/// „Przerwij” zostawia opisany stan, a okno nie czeka na zajętą bazę.
#[test]
fn v160_5b_a_stopped_repair_says_what_is_left() {
    let mut window = Window::new();
    let db = window.app.services.log_db.clone();
    let (locked, wait) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _guard = db.lock().unwrap();
        locked.send(()).unwrap();
        std::thread::sleep(Duration::from_secs(2));
    });
    wait.recv().unwrap();
    let started = Instant::now();
    window.app.run_check_request(CheckRequest::Repair);
    window.frame(Vec::new());
    window.app.run_check_request(CheckRequest::Stop);
    window.frame(Vec::new());
    assert!(started.elapsed() < Duration::from_secs(1));
    holder.join().unwrap();
    settle(&mut window.app);
    let report = window.app.gui.dialogs.log_check.report.clone().unwrap();
    assert_eq!(report.changed + report.left, 3);
    assert_eq!(report.error, None);
}

/// Ostrzeżenie o historii pojawia się dopiero, gdy naprawa się w niej nie zmieści.
#[test]
fn v160_5b_a_repair_larger_than_the_history_is_announced() {
    assert!(!exceeds_history(20_000));
    assert!(exceeds_history(20_001));
}

#[test]
fn v160_6_no_text_is_cut_in_the_result_of_the_log_check() {
    let mut window = Window::new();
    let app = &mut window.app;
    let faults = crate::gui::text_fit::cut_in_every_language("log check", |lang, ui| {
        app.gui.appearance.language = lang;
        app.render_log_check(ui.ctx());
    });
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
}

/// `Ctrl+Z` zaraz po naprawie, gdy trwa jeszcze ponowna kontrola: pytanie czeka, a nie ginie.
#[test]
fn v160_7b_an_undo_right_after_a_repair_is_not_forgotten() {
    let mut window = Window::new();
    window.click(tr(key::LOG_CHECK_REPAIR, EN));
    let events = window
        .shown()
        .click_events(tr(key::LOG_CHECK_CONFIRM_GO, EN));
    window.frame(events);
    let start = Instant::now();
    // Naprawa skończona, ponowna kontrola właśnie ruszyła.
    while window.app.gui.dialogs.log_check.report.is_none() {
        window.app.poll_log_check();
        assert!(start.elapsed() < Duration::from_secs(30));
    }
    assert!(!window.app.gui.dialogs.log_check_work.is_idle());
    window.app.perform_undo();
    settle(&mut window.app);
    assert_eq!(
        window.app.gui.dialogs.log_check.question,
        Some(crate::gui::log_check_window::Question::Undo)
    );
}

/// Dane stacji zmienione po podglądzie: naprawa nie wpisuje starych, tylko sprawdza od nowa.
#[test]
fn v160_7b_a_repair_never_writes_former_station_data() {
    let mut window = Window::new();
    let id = window.ids[5];
    let written = window.app.services.db.write_blocking(move |db| {
        let mut qso = db.get_qso_by_id(id)?.unwrap();
        qso.my_gridsquare = None;
        db.update_qso(id, &qso)
    });
    written.unwrap();
    window.app.config.station.gridsquare = "JO80".into();
    window
        .app
        .run_check_request(CheckRequest::Check("DEFAULT".into()));
    settle(&mut window.app);
    let dialog = &mut window.app.gui.dialogs.log_check;
    dialog.pick_all(Fault::NoOwnGrid, true);
    assert!(dialog.summary().qsos > 0);
    window.app.config.station.gridsquare = "KO02".into();
    window.app.run_check_request(CheckRequest::Repair);
    settle(&mut window.app);
    assert_ne!(window.stored()[5].my_gridsquare.as_deref(), Some("JO80"));
    let own = window.app.gui.dialogs.log_check.check.as_ref().unwrap();
    assert_eq!(own.own.grid, "KO02", "the preview shows new data");
}

/// `D-04-LOW-12`: po przejściu do innego dziennika okno nie proponuje cofnięcia naprawy
/// poprzedniego.
#[test]
fn v160_7c_a_repair_of_another_log_is_not_offered_to_undo() {
    let mut window = Window::new();
    window.click(tr(key::LOG_CHECK_REPAIR, EN));
    window.click(tr(key::LOG_CHECK_CONFIRM_GO, EN));
    settle(&mut window.app);
    assert_ne!(window.app.gui.dialogs.log_check.runs.len(), 0);
    window.app.look_at_open_call("OTHER");
    assert_eq!(window.app.gui.dialogs.log_check.runs.len(), 0);
    settle(&mut window.app);
    assert_eq!(window.app.gui.dialogs.log_check.runs.len(), 0);
}
