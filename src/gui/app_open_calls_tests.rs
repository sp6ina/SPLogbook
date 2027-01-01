// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Różnica między znakiem w ustawieniach a znakiem dziennika zastana przy starcie (`v1.6.0`,
//! `5B.1`): stare QSO bez własnego znaku czekają na odpowiedź operatora.

use super::*;
use crate::core::database::upload_queue::Enqueue;
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::log_check::Fault;
use crate::core::open_calls::OpenCall;
use crate::core::upload_plan::UploadTarget;
use crate::gui::a11y::audit::{A11yTree, capture};
use crate::gui::journal_manager::JournalRequest;
use crate::gui::open_call_window::Question;
use egui::{Event, Modifiers};
use std::time::{Duration, Instant};

/// Program z dziennikiem w pliku, więc można go zamknąć i uruchomić jeszcze raz.
struct Window {
    ctx: egui::Context,
    app: SpLogApp,
    dir: tempfile::TempDir,
}

fn old_qso(journal: &str, call: &str, date: &str) -> QsoRecord {
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = date.into();
    qso.time_on = "120000".into();
    qso.journal_id = Some(journal.into());
    qso
}

fn journal(id: &str, call: &str) -> Journal {
    Journal {
        id: id.into(),
        name: format!("Dziennik {id}"),
        station_callsign: call.into(),
        is_default: false,
        ..Journal::default()
    }
}

fn set_call(db: &LogDatabase, call: &str) {
    let mut home = db.get_journal("DEFAULT").unwrap().unwrap();
    home.station_callsign = call.into();
    db.update_journal(&home).unwrap();
}

fn app(dir: &std::path::Path, config: crate::core::station::AppConfig) -> SpLogApp {
    let path = dir.join("log.db");
    let init = AppInit {
        config,
        config_file_path: dir.join("station_config.json"),
        active_db_path: path.clone(),
        shutdown_policy: ShutdownPolicy::None,
    };
    let deps = AppDeps {
        log_db: Arc::new(Mutex::new(LogDatabase::open(&path).unwrap())),
        prefix_matcher: Arc::new(crate::core::prefix::PrefixMatcher::empty()),
        scp_engine: Arc::new(Mutex::new(crate::core::scp::ScpEngine::new())),
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app
}

impl Window {
    /// Start programu `v1.6.0` po `v1.5.0`: dziennik przygotowany przez `prepare`, w ustawieniach
    /// znak `settings`.
    fn start(settings: &str, prepare: impl FnOnce(&LogDatabase)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        prepare(&LogDatabase::open(dir.path().join("log.db")).unwrap());
        let mut config = crate::core::station::AppConfig::default();
        config.station.callsign = settings.into();
        config.is_configured = true;
        Self {
            ctx: egui::Context::default(),
            app: app(dir.path(), config),
            dir,
        }
    }

    /// Dziennik `DEFAULT` ze znakiem `SP6IN` i dwoma starymi QSO; w ustawieniach `SP6INA`.
    fn with_two_old_qsos() -> (Self, [i64; 2]) {
        let mut ids = [0; 2];
        let window = Self::start("SP6INA", |db| {
            set_call(db, "SP6IN");
            ids = [("SP1AAA", "20250102"), ("SP2BBB", "20261225")]
                .map(|(call, date)| db.insert_qso(&old_qso("DEFAULT", call, date)).unwrap());
        });
        (window, ids)
    }

    /// Zamyka program i uruchamia go z konfiguracją z pliku. Bez `saved` program został
    /// przerwany, zanim zapisał ustawienia przy zamykaniu.
    fn restart(self, saved: bool) -> Self {
        let Self { mut app, dir, .. } = self;
        if saved {
            app.save_station_config();
        }
        drop(app);
        let read = std::fs::read(dir.path().join("station_config.json")).unwrap();
        Self {
            ctx: egui::Context::default(),
            app: self::app(dir.path(), serde_json::from_slice(&read).unwrap()),
            dir,
        }
    }

    fn db<T: Send + 'static>(&self, f: impl FnOnce(&LogDatabase) -> T + Send + 'static) -> T {
        let db = &self.app.services.db;
        db.write_blocking(move |db| Ok(f(db))).unwrap()
    }

    fn draw(&mut self, events: Vec<Event>) -> A11yTree {
        let app = &mut self.app;
        capture(&self.ctx, events, |ui| {
            app.render_journal_manager(ui.ctx());
            app.render_log_check(ui.ctx());
            app.render_open_call(ui.ctx());
        })
    }

    /// Klatki, aż praca w tle się skończy.
    fn settle(&mut self) {
        let start = Instant::now();
        let mut quiet = 0;
        while quiet < 3 {
            self.draw(Vec::new());
            self.app.poll_station();
            self.app.poll_journals();
            self.app.poll_log_check();
            self.app.poll_open_calls(&self.ctx);
            let dialogs = &self.app.gui.dialogs;
            let idle = dialogs.journal_work.is_idle()
                && dialogs.open_calls.is_idle()
                && dialogs.log_check_work.is_idle();
            quiet = if idle { quiet + 1 } else { 0 };
            assert!(start.elapsed() < Duration::from_secs(20), "journals: busy");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn press(&mut self, key: egui::Key) {
        self.draw(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        self.settle();
    }

    fn click(&mut self, name: &str) {
        self.draw(Vec::new());
        let events = self.draw(Vec::new()).click_events(name);
        self.draw(events);
        self.settle();
    }

    fn all(&mut self, call: &str) {
        let name = Msg::new(key::OPEN_CALL_ALL).arg("call", call);
        self.click(&name.text(self.app.gui.appearance.language));
    }

    fn click_key(&mut self, name: Key) {
        self.click(tr(name, self.app.gui.appearance.language));
    }

    fn question(&self) -> Option<Question> {
        self.app.open_question().map(|(_, question)| question)
    }

    fn own(&self, id: i64) -> Option<String> {
        self.db(move |db| db.get_qso_by_id(id).unwrap().unwrap().station_callsign)
    }

    fn row_call(&self, id: &'static str) -> String {
        self.db(move |db| db.get_journal(id).unwrap().unwrap().station_callsign)
    }

    /// Zapisuje QSO tak jak formularz.
    fn new_qso(&mut self, call: &str) -> Option<String> {
        let mut qso = old_qso(&self.app.active_journal.id, call, "20261227");
        qso.time_on = "150000".into();
        let stored = self
            .app
            .ingest_qso(qso, crate::core::ingest::QsoOrigin::Form);
        stored.unwrap().qso.station_callsign
    }
}

fn some(call: &str) -> Option<String> {
    call.to_string().into()
}

/// Punkt 1: różnica zastana przy starcie nie wpisuje znaku do żadnego QSO.
#[test]
fn v160_5b1_a_difference_found_at_start_stamps_nothing() {
    let (mut window, ids) = Window::with_two_old_qsos();
    window.settle();
    assert_eq!(ids.map(|id| window.own(id)), [None, None]);
    assert_eq!(window.row_call("DEFAULT"), "SP6IN");
}

/// Punkt 2: pytanie mówi, ile QSO, z jakich dat i jakie są dwa znaki, a każda odpowiedź wpisuje
/// dokładnie wybrany znak. Dziennik dostaje znak z ustawień, bo nim program teraz pracuje.
#[test]
fn v160_5b1_the_answer_decides_about_the_old_qsos() {
    for chosen in ["SP6IN", "SP6INA"] {
        let (mut window, ids) = Window::with_two_old_qsos();
        window.settle();
        let question = window.question().unwrap();
        assert_eq!(question.count, 2);
        assert_eq!(
            (&*question.first, &*question.last),
            ("20250102", "20261225")
        );
        assert_eq!(question.journal_call, "SP6IN");
        assert_eq!(question.settings_call, "SP6INA");
        assert!(window.app.any_modal_open());

        window.all(chosen);
        assert_eq!(ids.map(|id| window.own(id)), [some(chosen), some(chosen)]);
        assert_eq!(window.row_call("DEFAULT"), "SP6INA");
        assert_eq!(window.question(), None);
        assert_eq!(window.app.config.open_calls, Some(Vec::new()));

        let mut window = window.restart(false);
        window.settle();
        assert_eq!(window.question(), None);
        assert_eq!(ids.map(|id| window.own(id)), [some(chosen), some(chosen)]);
    }
}

/// Punkt 2: przycisk z fokusem, `Esc` i zamknięcie okna niczego nie zmieniają; pytanie wraca przy
/// następnym starcie, a nie w tej samej sesji.
#[test]
fn v160_5b1_later_changes_nothing_and_asks_again_after_a_restart() {
    type Close = fn(&mut Window);
    let ways: [(&str, Close); 3] = [
        ("Enter on the focused button", |w| w.press(egui::Key::Enter)),
        ("Esc", |w| w.app.close_top_modal()),
        ("button", |w| w.click_key(key::OPEN_CALL_LATER)),
    ];
    for (way, close) in ways {
        let (mut window, ids) = Window::with_two_old_qsos();
        window.settle();
        let before = window.question();
        assert!(before.is_some(), "{way}");
        close(&mut window);
        window.settle();
        assert_eq!(window.question(), None, "{way}");
        assert!(!window.app.any_modal_open(), "{way}");

        let mut window = window.restart(true);
        window.settle();
        assert_eq!(window.question(), before, "{way}");
        assert_eq!(ids.map(|id| window.own(id)), [None, None], "{way}");
        assert_eq!(window.row_call("DEFAULT"), "SP6IN", "{way}");
    }
}

/// Punkt 2: QSO można najpierw obejrzeć w oknie „Kontrola dziennika” i stamtąd odpowiedzieć.
#[test]
fn v160_5b1_the_log_check_shows_the_qsos_and_the_question() {
    let (mut window, ids) = Window::with_two_old_qsos();
    window.settle();
    window.click_key(key::OPEN_CALL_LOOK);
    assert_eq!(window.question(), None);
    let dialog = &window.app.gui.dialogs.log_check;
    assert!(dialog.is_open);
    assert_eq!(dialog.shown, Some(Fault::NoOwnCall));
    let check = dialog.check.as_ref().unwrap();
    assert_eq!(check.group(Fault::NoOwnCall).len(), 2);
    assert!(!dialog.pick(Fault::NoOwnCall).has(0));

    window.click_key(key::OPEN_CALL_DECIDE);
    assert!(window.question().is_some());
    window.all("SP6IN");
    assert_eq!(ids.map(|id| window.own(id)), [some("SP6IN"), some("SP6IN")]);
    let dialog = &window.app.gui.dialogs.log_check;
    assert_eq!(dialog.undecided, None);
    assert_eq!(dialog.check.as_ref().unwrap().group(Fault::NoOwnCall), []);
}

/// Punkt 3: bez QSO bez znaku dziennik dostaje dane stacji od razu i bez pytania, także wtedy, gdy
/// wszystkie uzupełniła naprawa w „Kontroli dziennika”.
#[test]
fn v160_5b1_without_such_qsos_nothing_is_asked() {
    let mut window = Window::start("SP6INA", |db| {
        set_call(db, "SP6IN");
        let mut qso = old_qso("DEFAULT", "SP1AAA", "20250102");
        qso.station_callsign = some("SP6IN");
        db.insert_qso(&qso).unwrap();
    });
    window.settle();
    assert_eq!(window.question(), None);
    assert_eq!(window.row_call("DEFAULT"), "SP6INA");
    assert_eq!(window.app.config.open_calls, Some(Vec::new()));
    assert_eq!(window.app.active_journal.station_callsign, "SP6INA");

    let (mut window, ids) = Window::with_two_old_qsos();
    window.settle();
    window.click_key(key::OPEN_CALL_LOOK);
    window
        .app
        .gui
        .dialogs
        .log_check
        .pick_all(Fault::NoOwnCall, true);
    let repair = crate::gui::log_check_window::CheckRequest::Repair;
    window.app.run_check_request(repair);
    window.settle();
    assert_eq!(
        ids.map(|id| window.own(id)),
        [some("SP6INA"), some("SP6INA")]
    );
    assert_eq!(window.app.config.open_calls, Some(Vec::new()));
    assert_eq!(window.row_call("DEFAULT"), "SP6INA");
}

/// Dziennik bez znaku (nowy `DEFAULT`) zostaje jak dotąd: pierwszy znak jest dla nowych QSO.
#[test]
fn v160_5b1_a_journal_without_a_call_is_not_asked_about() {
    let mut id = 0;
    let mut window = Window::start("SP6INA", |db| {
        id = db
            .insert_qso(&old_qso("DEFAULT", "SP1AAA", "20250102"))
            .unwrap();
    });
    window.settle();
    assert_eq!(window.question(), None);
    assert_eq!(window.own(id), None);
    assert_eq!(window.row_call("DEFAULT"), "SP6INA");
}

/// Punkt 4: nowe QSO mają znak z ustawień, a w kolejce czekają tylko stare; okno kolejki mówi, na
/// co, i otwiera pytanie.
#[test]
fn v160_5b1_new_qsos_go_out_while_the_old_ones_wait() {
    let (mut window, ids) = Window::with_two_old_qsos();
    window.settle();
    window.click_key(key::OPEN_CALL_LATER);
    assert_eq!(window.new_qso("SP3CCC"), some("SP6INA"));
    let taken = window.db(move |db| {
        let new = db.get_all_qsos_for_journal("DEFAULT").unwrap();
        let new = new.iter().find(|qso| qso.callsign == "SP3CCC").unwrap().id;
        for id in ids.into_iter().chain(new) {
            db.enqueue_upload(id, UploadTarget::Eqsl, Enqueue::Now)
                .unwrap();
        }
        let attempt = db.take_upload_attempt(UploadTarget::Eqsl, 10, 1, &|_| String::new());
        (attempt.unwrap().unwrap().ids(), new)
    });
    assert_eq!(taken.0, [taken.1.unwrap()]);

    let summary = window.db(|db| db.upload_queue_summary().unwrap());
    window.app.services.uploads.publish(summary);
    assert_eq!(window.app.services.uploads.decisions(), 1);
    let lang = window.app.gui.appearance.language;
    let ctx = egui::Context::default();
    let tab = |app: &mut SpLogApp, events| {
        capture(&ctx, events, |ui| {
            crate::gui::upload_queue_view::render(app, ui);
        })
    };
    tab(&mut window.app, Vec::new());
    let tree = tab(&mut window.app, Vec::new());
    let held = Msg::new(key::QUEUE_HELD).arg("count", 2).text(lang);
    assert!(tree.has_label(&format!("⚠ {held}")));
    assert!(tree.has_label(tr(key::QUEUE_STATE_HELD, lang)));
    let click = tree.click_events(tr(key::OPEN_CALL_DECIDE, lang));
    tab(&mut window.app, click);
    window.settle();
    assert_eq!(window.question().unwrap().count, 2);
}

/// Punkt 4: po odpowiedzi kolejka rusza od razu, a nie przy następnym budzeniu za godzinę.
#[test]
fn v160_5b1_the_queue_moves_right_after_the_answer() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let (mut window, ids) = Window::with_two_old_qsos();
    window.settle();
    window.db(move |db| {
        for id in ids {
            db.enqueue_upload(id, UploadTarget::Eqsl, Enqueue::Now)
                .unwrap();
        }
    });
    // Bez danych logowania wykonawca tylko odświeża stan kolejki i z niczym się nie łączy.
    window.app.services.uploads.start();
    let wait_for = |window: &Window, held: usize, waiting: usize| {
        let start = Instant::now();
        loop {
            let queue = window.app.services.uploads.view().of(UploadTarget::Eqsl);
            if (queue.held, queue.waiting) == (held, waiting) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "{queue:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait_for(&window, 2, 0);
    window.all("SP6IN");
    wait_for(&window, 0, 2);
}

/// Punkt 5: zmiana znaku, przełączenie dziennika i okno dzienników w czasie, gdy pytanie czeka,
/// nie zmieniają starych QSO, a odpowiedź działa potem tak samo.
#[test]
fn v160_5b1_no_order_of_steps_goes_around_the_question() {
    type Step = fn(&mut Window);
    let steps: [(&str, Step); 5] = [
        ("settings", |w| {
            w.app.config.station.callsign = "SP9XYZ".into();
        }),
        ("settings back to the logbook call", |w| {
            w.app.config.station.callsign = "SP6IN".into();
        }),
        ("switch", |w| {
            let club = w.db(|db| db.get_journal("CLUB").unwrap().unwrap());
            w.app.switch_active_journal(club);
            w.settle();
            assert_eq!(w.app.config.station.callsign, "SP6KLB");
            let home = w.db(|db| db.get_journal("DEFAULT").unwrap().unwrap());
            w.app.switch_active_journal(home);
        }),
        ("change and switch in one frame", |w| {
            w.app.config.station.callsign = "SP9XYZ".into();
            let club = w.db(|db| db.get_journal("CLUB").unwrap().unwrap());
            w.app.switch_active_journal(club);
        }),
        ("window", |w| {
            let mut home = w.db(|db| db.get_journal("DEFAULT").unwrap().unwrap());
            home.station_callsign = "SP9XYZ".into();
            w.app.run_journal_request(JournalRequest::Save(home));
            w.settle();
            // Okno dzienników nie zapisało zmiany, tylko pokazało pytanie.
            assert!(w.question().is_some());
            w.app.close_top_modal();
        }),
    ];
    for (name, step) in steps {
        for restart in [false, true] {
            let (mut window, ids) = Window::with_two_old_qsos();
            window.db(|db| db.create_journal(&journal("CLUB", "SP6KLB")).unwrap());
            window.settle();
            window.click_key(key::OPEN_CALL_LATER);
            step(&mut window);
            window.settle();
            if restart {
                window = window.restart(name != "change and switch in one frame");
                window.settle();
            }
            let what = format!("{name}, restart: {restart}");
            assert_eq!(ids.map(|id| window.own(id)), [None, None], "{what}");
            assert_eq!(window.row_call("DEFAULT"), "SP6IN", "{what}");
            let settings = window.app.config.station.callsign.clone();
            assert_eq!(window.new_qso("SP3CCC"), some(&settings), "{what}");

            window.app.ask_about_open_call(Some("DEFAULT"));
            window.settle();
            let question = window.question().expect(&what);
            assert_eq!(question.journal_call, "SP6IN", "{what}");
            assert_eq!(question.settings_call, "SP6INA", "{what}");
            window.all("SP6INA");
            assert_eq!(
                ids.map(|id| window.own(id)),
                [some("SP6INA"), some("SP6INA")],
                "{what}"
            );
            let row = window.row_call("DEFAULT");
            let wanted = match name {
                "switch" | "window" => "SP6INA",
                "settings back to the logbook call" => "SP6IN",
                _ => "SP9XYZ",
            };
            assert_eq!(row, wanted, "{what}");
        }
    }
}

/// Punkt 5: zmiana znaku w czasie pracy działa jak w `5B`: bez pytania stare QSO zachowują znak,
/// którym je zrobiono.
#[test]
fn v160_5b1_a_change_during_work_is_not_a_question() {
    let mut id = 0;
    let mut window = Window::start("SP6INA", |db| {
        set_call(db, "SP6INA");
        id = db
            .insert_qso(&old_qso("DEFAULT", "SP1AAA", "20250102"))
            .unwrap();
    });
    window.settle();
    window.app.config.station.callsign = "SP9XYZ".into();
    window.settle();
    assert_eq!(window.question(), None);
    assert_eq!(window.own(id), some("SP6INA"));
    assert_eq!(window.row_call("DEFAULT"), "SP9XYZ");
}

/// Punkt 6: program zamknięty w trakcie wpisywania odpowiedzi albo w trakcie zmiany znaku pyta o
/// resztę QSO, zamiast zgadywać.
#[test]
fn v160_5b1_an_interrupted_answer_is_asked_again() {
    // Pierwsza porcja odpowiedzi zapisana, reszta nie.
    let (mut window, ids) = Window::with_two_old_qsos();
    window.settle();
    window.db(move |db| {
        let next = db.give_own_call_ahead("DEFAULT", "SP6INA", 0, ids[0]);
        assert_eq!(next.unwrap(), None);
    });
    let mut window = window.restart(true);
    window.settle();
    assert_eq!(ids.map(|id| window.own(id)), [some("SP6INA"), None]);
    let question = window.question().unwrap();
    assert_eq!((question.count, &*question.first), (1, "20261225"));

    // Zmiana znaku w czasie pracy: ustawienia zapisane, dziennik jeszcze nie.
    let mut id = 0;
    let mut window = Window::start("SP9XYZ", |db| {
        set_call(db, "SP6INA");
        db.insert_qso(&old_qso("DEFAULT", "SP1AAA", "20250102"))
            .unwrap();
        db.keep_own_call_ahead("DEFAULT", 0).unwrap();
        id = db
            .insert_qso(&old_qso("DEFAULT", "SP2BBB", "20261225"))
            .unwrap();
    });
    window.settle();
    assert_eq!(window.question().unwrap().count, 1);
    assert_eq!(window.own(id), None);
}

/// Punkt 6: QSO, które przyszły, gdy operator odpowiadał, nie są objęte odpowiedzią.
#[test]
fn v160_5b1_qsos_added_during_the_answer_are_asked_about() {
    let (mut window, ids) = Window::with_two_old_qsos();
    window.settle();
    let late = window.db(|db| {
        db.insert_qso(&old_qso("DEFAULT", "SP9ZZZ", "20240506"))
            .unwrap()
    });
    window.all("SP6IN");
    assert_eq!(ids.map(|id| window.own(id)), [some("SP6IN"), some("SP6IN")]);
    assert_eq!(window.own(late), None);
    assert_eq!(window.row_call("DEFAULT"), "SP6IN");
    let question = window.question().unwrap();
    assert_eq!((question.count, &*question.first), (1, "20240506"));
}

/// Punkt 7: `v1.5.0` nie zapamiętywało dziennika wybranego w palecie, więc ta sama różnica może
/// dotyczyć nieaktywnego dziennika.
#[test]
fn v160_5b1_an_inactive_journal_is_asked_about_too() {
    let mut id = 0;
    let mut window = Window::start("SP6KLB/P", |db| {
        set_call(db, "SP6INA");
        db.create_journal(&journal("CLUB", "SP6KLB")).unwrap();
        id = db
            .insert_qso(&old_qso("CLUB", "SP1AAA", "20250102"))
            .unwrap();
    });
    window.settle();
    // Aktywny dziennik nie ma QSO bez znaku, więc program pyta tylko o klubowy.
    assert_eq!(window.row_call("DEFAULT"), "SP6KLB/P");
    let question = window.question().unwrap();
    assert_eq!(question.journal, "Dziennik CLUB (CLUB)");
    assert_eq!(question.journal_call, "SP6KLB");
    assert_eq!(question.settings_call, "SP6KLB/P");
    assert_eq!(window.own(id), None);
    window.all("SP6KLB/P");
    assert_eq!(window.own(id), some("SP6KLB/P"));
    assert_eq!(window.row_call("CLUB"), "SP6KLB/P");
    assert_eq!(window.app.config.station.callsign, "SP6KLB/P");
}

/// Punkt 7: dziennik opuszczony w czasie, gdy pytanie czeka, pamięta je po przerwaniu programu.
#[test]
fn v160_5b1_a_left_journal_keeps_its_question() {
    let (mut window, ids) = Window::with_two_old_qsos();
    window.db(|db| db.create_journal(&journal("CLUB", "SP6KLB")).unwrap());
    window.settle();
    window.click_key(key::OPEN_CALL_LATER);
    let club = window.db(|db| db.get_journal("CLUB").unwrap().unwrap());
    window.app.switch_active_journal(club);
    // Przerwany: zapisane jest tylko to, co program zapisał sam.
    let mut window = window.restart(false);
    window.settle();
    assert_eq!(window.app.active_journal.id, "CLUB");
    let question = window.question().unwrap();
    assert_eq!((question.count, &*question.settings_call), (2, "SP6INA"));
    window.all("SP6IN");
    assert_eq!(ids.map(|id| window.own(id)), [some("SP6IN"), some("SP6IN")]);
    // Dziennik pracował ostatnio znakiem z ustawień.
    assert_eq!(window.row_call("DEFAULT"), "SP6INA");
    assert_eq!(window.app.config.station.callsign, "SP6KLB");
}

/// Punkt 4: QSO zapisane do opuszczonego dziennika (na przykład przez REST API) też nie dostaje
/// znaku, o który program pyta.
#[test]
fn v160_5b1_a_new_qso_in_a_left_journal_gets_the_settings_call() {
    let (mut window, _) = Window::with_two_old_qsos();
    window.db(|db| db.create_journal(&journal("CLUB", "SP6KLB")).unwrap());
    window.settle();
    window.click_key(key::OPEN_CALL_LATER);
    let club = window.db(|db| db.get_journal("CLUB").unwrap().unwrap());
    window.app.switch_active_journal(club);
    let mut qso = old_qso("DEFAULT", "SP3CCC", "20261227");
    qso.time_on = "150000".into();
    let origin = crate::core::ingest::QsoOrigin::Form;
    let stored = window.app.ingest_qso(qso, origin).unwrap();
    assert_eq!(stored.qso.station_callsign, some("SP6INA"));
    assert_eq!(window.new_qso("SP4DDD"), some("SP6KLB"));
}

/// Przywrócona kopia może mieć znak sprzed poprawki: to też różnica zastana.
#[test]
fn v160_5b1_a_restored_log_is_asked_about() {
    let mut window = Window::start("SP6INA", |db| set_call(db, "SP6INA"));
    window.settle();
    let copy = window.dir.path().join("copy.db");
    let id = {
        let db = LogDatabase::open(&copy).unwrap();
        set_call(&db, "SP6IN");
        db.insert_qso(&old_qso("DEFAULT", "SP1AAA", "20250102"))
            .unwrap()
    };
    let swapped = window.app.with_log_slot(|db| {
        *db = LogDatabase::open(&copy).unwrap();
    });
    // Jeszcze zanim ruszą zadania wysyłki.
    assert!(window.app.services.db.open_calls().contains("DEFAULT"));
    app_backup::resume_after_swap(swapped.unwrap().1);
    window.app.reload_replaced_log();
    window.settle();
    assert_eq!(window.question().unwrap().count, 1);
    assert_eq!(window.own(id), None);
}

/// Konfiguracja wczytana awaryjnie nie jest wolą operatora: program nie pyta sam i nie podaje jej
/// znaku jako drugiej odpowiedzi.
#[test]
fn v160_5b1_recovered_settings_are_not_an_answer() {
    let (mut window, ids) = Window::with_two_old_qsos();
    window.app.paths.config_auto_save_disabled = true;
    window.app.config.open_calls = None;
    window.app.find_open_calls("");
    window.settle();
    assert_eq!(window.question(), None);
    window.app.ask_about_open_call(None);
    window.settle();
    assert_eq!(window.question().unwrap().settings_call, "");
    window.all("SP6IN");
    assert_eq!(ids.map(|id| window.own(id)), [some("SP6IN"), some("SP6IN")]);
    assert_eq!(window.row_call("DEFAULT"), "SP6IN");
}

/// Po zapisaniu ustawień wczytanych awaryjnie różnica jest już znana i program pyta.
#[test]
fn v160_5b1_saving_recovered_settings_brings_the_question() {
    let (mut window, ids) = Window::with_two_old_qsos();
    window.app.paths.config_auto_save_disabled = true;
    window.app.config.open_calls = None;
    window.app.find_open_calls("");
    window.settle();
    assert_eq!(window.question(), None);
    // Operator zapisał ustawienia: od teraz różnica jest znana i program pyta.
    window.app.save_station_config_after_recovery();
    window.settle();
    assert_eq!(window.question().unwrap().settings_call, "SP6INA");
    assert_eq!(ids.map(|id| window.own(id)), [None, None]);
}

/// Pytanie nie przerywa pracy: czeka, aż operator zamknie okno, skończy wpisywać znak i nadawać.
#[test]
fn v160_5b1_the_question_waits_for_a_quiet_moment() {
    type Busy = fn(&mut SpLogApp, bool);
    let busy: [(&str, Busy); 3] = [
        ("window", |app, on| app.gui.chrome.show_about_window = on),
        ("entry", |app, on| {
            app.entry.callsign = if on { "SP1" } else { "" }.into();
        }),
        ("transmitting", |app, on| app.cat.rig_state.ptt = on),
    ];
    for (name, set) in busy {
        let (mut window, _) = Window::with_two_old_qsos();
        set(&mut window.app, true);
        window.settle();
        assert_eq!(window.question(), None, "{name}");
        set(&mut window.app, false);
        window.settle();
        assert!(window.question().is_some(), "{name}");
    }
}

/// Pierwsza klatka nie liczy QSO w dzienniku.
#[test]
fn v160_5b1_the_first_frame_does_not_count() {
    let (mut window, _) = Window::with_two_old_qsos();
    window.app.poll_open_calls(&window.ctx);
    assert!(window.app.gui.dialogs.open_calls.is_idle());
    window.draw(Vec::new());
    window.app.poll_open_calls(&window.ctx);
    assert!(!window.app.gui.dialogs.open_calls.is_idle());
}

/// Każda kontrolka ma nazwę, a czytnik ekranu czyta pytanie sam, w każdym języku.
#[test]
fn v160_5b1_the_question_is_accessible_in_every_language() {
    let (mut window, _) = Window::with_two_old_qsos();
    window.settle();
    for lang in Language::ALL {
        window.app.gui.appearance.language = lang;
        window.draw(Vec::new());
        let tree = window.draw(Vec::new());
        assert_eq!(tree.unnamed_controls(), Vec::<String>::new(), "{lang:?}");
        let spoken = tree.live_regions();
        let said = spoken.iter().any(|(_, _, text)| {
            text.contains('2') && text.contains("2025-01-02") && text.contains("2026-12-25")
        });
        assert!(said, "{lang:?}: {spoken:?}");
        for call in ["SP6IN", "SP6INA"] {
            let all = Msg::new(key::OPEN_CALL_ALL).arg("call", call).text(lang);
            assert!(tree.has_label(&all), "{lang:?}: {all}");
        }
    }
}

/// Stara konfiguracja bez listy wczytuje się, a zapisana lista wraca bez zmian.
#[test]
fn v160_5b1_the_list_is_in_the_settings_file() {
    let old: crate::core::station::AppConfig = serde_json::from_str("{}").unwrap();
    assert_eq!(old.open_calls, None);
    let mut config = crate::core::station::AppConfig::default();
    assert!(
        !serde_json::to_string(&config)
            .unwrap()
            .contains("open_calls")
    );
    config.open_calls = Some(vec![OpenCall {
        journal_id: "DEFAULT".into(),
        settings_call: "SP6INA".into(),
        current_call: "SP9XYZ".into(),
    }]);
    let read = serde_json::to_string(&config).unwrap();
    let read: crate::core::station::AppConfig = serde_json::from_str(&read).unwrap();
    assert_eq!(read.open_calls, config.open_calls);
}

#[test]
fn v160_6_no_text_is_cut_in_the_question_about_the_callsign() {
    let (mut window, _) = Window::with_two_old_qsos();
    window.settle();
    let app = &mut window.app;
    let faults = crate::gui::text_fit::cut_in_every_language("callsign", |lang, ui| {
        app.gui.appearance.language = lang;
        app.render_open_call(ui.ctx());
    });
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
}

/// Pytanie nazywa pierwszy dziennik w języku programu.
#[test]
fn v160_6_1_the_question_names_the_first_journal_in_the_language_of_the_program() {
    let (mut window, _) = Window::with_two_old_qsos();
    window.app.gui.appearance.language = Language::En;
    window.settle();
    assert_eq!(window.question().unwrap().journal, "Main log (DEFAULT)");
}
