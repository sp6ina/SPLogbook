// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno dzienników i dane stacji zapisywane w aktywnym dzienniku (`v1.6.0`, `5B`).

use super::*;
use crate::core::i18n::Language;
use crate::gui::a11y::audit::{A11yTree, capture};
use crate::gui::journal_manager::{JournalForm, JournalRequest};
use egui::{Event, Key, Modifiers};
use std::time::{Duration, Instant};

struct Window {
    ctx: egui::Context,
    app: SpLogApp,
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

impl Window {
    /// Stacja `SP6INA`; dziennik `CLUB` ma znak `SP6KLB`.
    fn new() -> Self {
        let mut app = qso_form_test_app();
        app.config.station.callsign = "SP6INA".into();
        app.config.station.operator = "SP6INA".into();
        app.config.station.gridsquare = "JO80".into();
        app.config.station.pga_gmina = None;
        let mut window = Self {
            ctx: egui::Context::default(),
            app,
        };
        window.db(|db| db.create_journal(&journal("CLUB", "SP6KLB")).unwrap());
        window.settle();
        window
    }

    fn db<T: Send + 'static>(&self, f: impl FnOnce(&LogDatabase) -> T + Send + 'static) -> T {
        let db = &self.app.services.db;
        db.write_blocking(move |db| Ok(f(db))).unwrap()
    }

    /// Klatki, aż praca w tle się skończy.
    fn settle(&mut self) {
        let start = Instant::now();
        loop {
            let was_idle = self.app.gui.dialogs.journal_work.is_idle();
            self.app.poll_station();
            self.app.poll_journals();
            if was_idle && self.app.gui.dialogs.journal_work.is_idle() {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "journals: busy");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn draw(&mut self, events: Vec<Event>) -> A11yTree {
        let app = &mut self.app;
        capture(&self.ctx, events, |ui| app.render_journal_manager(ui.ctx()))
    }

    fn press(&mut self, key: Key) {
        self.draw(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        self.draw(Vec::new());
    }

    fn open(&mut self) {
        self.app.open_journal_manager();
        self.draw(Vec::new());
    }

    fn form(&mut self) -> &mut JournalForm {
        self.app.gui.dialogs.journal_dialog.form.as_mut().unwrap()
    }

    fn edit(&mut self, id: &str) {
        let lang = self.app.gui.appearance.language;
        let dialog = &mut self.app.gui.dialogs.journal_dialog;
        let journal = dialog.journals.iter().find(|j| j.id == id).unwrap();
        dialog.form = Some(JournalForm::edit(journal, lang));
        self.draw(Vec::new());
        self.draw(Vec::new());
    }

    fn stored(&self, id: &'static str) -> Journal {
        self.db(move |db| db.get_journal(id).unwrap().unwrap())
    }

    /// QSO bez własnego znaku w dzienniku `id`, np. sprzed `5B`.
    fn old_qso(&self, id: &str, call: &str) -> i64 {
        let mut qso = QsoRecord::new(call, "20m", "CW");
        qso.qso_date = "20261225".into();
        qso.time_on = "120000".into();
        qso.journal_id = Some(id.into());
        self.db(move |db| db.insert_qso(&qso).unwrap())
    }

    fn own(&self, id: i64) -> Option<String> {
        self.db(move |db| db.get_qso_by_id(id).unwrap().unwrap().station_callsign)
    }
}

/// Niezmiennik 1 w oknie programu: ustawienia stacji, profil, przełączenie dziennika i okno
/// dzienników zostawiają staremu QSO znak, którym je zrobiono.
#[test]
fn v160_5b_no_way_of_changing_the_station_changes_old_qsos() {
    type Change = fn(&mut Window);
    let ways: [(&str, Change); 4] = [
        ("settings", |w| {
            w.app.config.station.callsign = "SP9XYZ".into();
        }),
        ("profile", |w| {
            let mut profile = w.app.config.station.clone();
            profile.id = "portable".into();
            profile.callsign = "SP9XYZ".into();
            w.app.config.station_profiles.push(profile);
            w.app.activate_station_profile("portable");
        }),
        ("switch", |w| {
            w.app.config.station.callsign = "SP9XYZ".into();
            let club = w.stored("CLUB");
            w.app.switch_active_journal(club);
        }),
        ("window", |w| {
            w.open();
            w.edit("DEFAULT");
            w.form().callsign = "SP9XYZ".into();
            w.press(Key::Enter);
        }),
    ];
    for (way, change) in ways {
        let mut window = Window::new();
        assert_eq!(window.stored("DEFAULT").station_callsign, "SP6INA", "{way}");
        let old = window.old_qso("DEFAULT", "SP1AAA");
        change(&mut window);
        window.settle();
        assert_eq!(window.stored("DEFAULT").station_callsign, "SP9XYZ", "{way}");
        assert_eq!(window.own(old).as_deref(), Some("SP6INA"), "{way}");
        let active = if way == "switch" { "SP6KLB" } else { "SP9XYZ" };
        assert_eq!(window.app.config.station.callsign, active, "{way}");
        assert_eq!(window.app.active_journal.station_callsign, active, "{way}");
    }
}

/// Dziennik wybrany w palecie jest aktywny także po ponownym uruchomieniu.
#[test]
fn v160_5b_a_switch_from_the_palette_is_remembered() {
    let mut window = Window::new();
    let club = window.stored("CLUB");
    window.app.switch_active_journal(club);
    window.settle();
    assert_eq!(window.db(|db| db.get_active_journal().unwrap().id), "CLUB");
}

/// Dane nieaktywnego dziennika zmienione w oknie nie ruszają stacji ani znaku starych QSO.
#[test]
fn v160_5b_another_journal_is_edited_with_the_keyboard() {
    let mut window = Window::new();
    let old = window.old_qso("CLUB", "SP1AAA");
    window.open();
    window.edit("CLUB");
    window.form().callsign = "sp6klb/p".into();
    window.form().grid = "jo81".into();
    window.form().description = "Klub".into();
    window.press(Key::Enter);
    window.settle();
    let saved = window.stored("CLUB");
    assert_eq!(saved.station_callsign, "SP6KLB/P");
    assert_eq!(
        (&*saved.my_gridsquare, &*saved.description),
        ("JO81", "Klub")
    );
    assert!(window.app.gui.dialogs.journal_dialog.form.is_none());
    assert_eq!(window.own(old).as_deref(), Some("SP6KLB"));
    assert_eq!(window.app.config.station.callsign, "SP6INA");

    // `Esc` porzuca zmiany i zostawia okno; drugi `Esc` je zamyka.
    window.edit("CLUB");
    window.form().callsign = "SP1QQQ".into();
    window.app.close_top_modal();
    window.settle();
    assert!(window.app.gui.dialogs.journal_dialog.form.is_none());
    assert!(window.app.gui.dialogs.journal_dialog.is_open);
    assert_eq!(window.stored("CLUB").station_callsign, "SP6KLB/P");
    window.app.close_top_modal();
    assert!(!window.app.gui.dialogs.journal_dialog.is_open);
}

/// Złe dane nie trafiają do bazy, a okno mówi, co poprawić.
#[test]
fn v160_5b_wrong_journal_data_is_refused_in_the_window() {
    type Spoil = fn(&mut JournalForm);
    let mut window = Window::new();
    window.open();
    let cases: [(&str, Spoil); 4] = [
        ("name", |form| form.name = " ".into()),
        ("not a callsign", |form| form.callsign = "TEST".into()),
        ("placeholder", |form| form.callsign = "N0CALL".into()),
        ("locator", |form| form.grid = "ZZ99".into()),
    ];
    for (what, spoil) in cases {
        window.edit("CLUB");
        spoil(window.form());
        window.press(Key::Enter);
        window.settle();
        let dialog = &window.app.gui.dialogs.journal_dialog;
        assert!(dialog.form.is_some(), "{what}");
        assert!(dialog.status_message.is_some(), "{what}");
        assert_eq!(window.stored("CLUB"), journal("CLUB", "SP6KLB"), "{what}");
    }
    // Aktywny dziennik jest stacją, więc musi mieć znak; inny może go nie mieć.
    window.edit("DEFAULT");
    window.form().callsign.clear();
    window.press(Key::Enter);
    window.settle();
    assert_eq!(window.stored("DEFAULT").station_callsign, "SP6INA");
    let mut form = JournalForm::new();
    form.id = "club".into();
    form.name = "Drugi".into();
    assert!(form.journal(&["CLUB".into()]).is_err());
    assert_eq!(form.journal(&[]).unwrap().id, "CLUB");
}

/// Kod dziennika, którego nie przyjęłaby kolejka wysyłki, jest odrzucany od razu.
#[test]
fn v160_7b_a_journal_code_the_queue_cannot_take_is_refused() {
    let mut form = JournalForm::new();
    form.name = "Klub".into();
    for (id, good) in [
        ("K".repeat(64), true),
        ("K".repeat(65), false),
        ("\u{17b}".repeat(33), false),
        ("KL\u{7}UB".into(), false),
    ] {
        form.id = id;
        assert_eq!(form.journal(&[]).is_ok(), good, "{}", form.id);
    }
    // Dziennik, który już ma taki kod, nadal da się poprawić.
    form.id = "K".repeat(65);
    form.existing = true;
    assert!(form.journal(&[]).is_ok());
}

/// Pytanie o usunięcie: liczby i duplikaty przed decyzją, `Enter` niczego nie usuwa, QSO idą do
/// wybranego dziennika.
#[test]
fn v160_5b_deleting_a_journal_asks_first() {
    let mut window = Window::new();
    window.db(|db| db.create_journal(&journal("PORT", "SP6INA/P")).unwrap());
    let old = window.old_qso("PORT", "SP1AAA");
    window.old_qso("DEFAULT", "SP1AAA");
    window.open();
    let ask = |window: &mut Window| {
        let port = window.stored("PORT");
        let request = window.app.gui.dialogs.journal_dialog.ask_to_delete(port);
        window.app.run_journal_request(request);
        window.settle();
        window.draw(Vec::new());
        window.draw(Vec::new())
    };
    let tree = ask(&mut window);
    assert_eq!(tree.unnamed_controls(), Vec::<String>::new());
    let texts = tree.label_texts().join("\n");
    assert!(texts.contains("SP1AAA · 20261225"), "{texts}");
    window.press(Key::Enter);
    window.settle();
    assert!(window.app.gui.dialogs.journal_dialog.removal.is_none());
    assert_eq!(window.stored("PORT").station_callsign, "SP6INA/P");

    ask(&mut window);
    window.app.run_journal_request(JournalRequest::Delete {
        id: "PORT".into(),
        target: "DEFAULT".into(),
    });
    window.settle();
    let dialog = &window.app.gui.dialogs.journal_dialog;
    assert!(dialog.status_message.is_some(), "duplicates stay visible");
    assert_eq!(window.stored("PORT").station_callsign, "SP6INA/P");

    window.app.run_journal_request(JournalRequest::Delete {
        id: "PORT".into(),
        target: "CLUB".into(),
    });
    window.settle();
    let left = |db: &LogDatabase| db.get_qso_by_id(1).map(|_| db.get_journal("PORT").unwrap());
    assert!(window.db(move |db| left(db).unwrap()).is_none());
    assert_eq!(window.own(old).as_deref(), Some("SP6INA/P"));
    let dialog = &window.app.gui.dialogs.journal_dialog;
    assert!(dialog.journals.iter().all(|j| j.id != "PORT"));
}

/// `D-12-MED-11`: trwającego usuwania nie da się przerwać, więc okno tego nie udaje.
#[test]
fn v160_7b_a_running_deletion_cannot_look_cancelled() {
    let mut window = Window::new();
    window.app.gui.appearance.language = crate::core::i18n::Language::En;
    let old = window.old_qso("CLUB", "SP1AAA");
    window.open();
    let club = window.stored("CLUB");
    let request = window.app.gui.dialogs.journal_dialog.ask_to_delete(club);
    window.app.run_journal_request(request);
    window.settle();
    window.draw(Vec::new());
    let text = |key| crate::core::i18n::tr(key, crate::core::i18n::Language::En);
    let tree = window.draw(Vec::new());
    let events = tree.click_events(text(key::JOURNAL_DELETE_CONFIRM));

    let db = window.app.services.log_db.clone();
    let (locked, wait) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _guard = db.lock().unwrap();
        locked.send(()).unwrap();
        released.recv().unwrap();
    });
    wait.recv().unwrap();
    window.draw(events);
    let tree = window.draw(Vec::new());
    assert!(tree.is_disabled(text(key::BTN_CANCEL)));
    assert!(tree.has_label(text(key::JOURNAL_DELETE_RUNNING)));
    assert!(window.app.gui.dialogs.journal_dialog.step_back());
    let dialog = &window.app.gui.dialogs.journal_dialog;
    assert!(dialog.removal.is_some(), "Esc changes nothing");
    release.send(()).unwrap();
    holder.join().unwrap();
    window.settle();
    assert!(window.app.gui.dialogs.journal_dialog.removal.is_none());
    let moved = window.db(move |db| db.get_qso_by_id(old).unwrap().unwrap().journal_id);
    assert_eq!(moved.as_deref(), Some("DEFAULT"));
}

/// `D-12-MED-12`: przełączenie odłożone na koniec zapisu odświeża otwarte okno dzienników.
#[test]
fn v160_7b_a_postponed_switch_refreshes_the_open_window() {
    let mut window = Window::new();
    window.open();
    window.edit("CLUB");
    assert!(!window.form().active);
    window.app.config.station.callsign = "SP6INA/P".into();
    let club = window.stored("CLUB");
    window
        .app
        .run_journal_request(JournalRequest::Activate(club));
    assert_eq!(window.app.active_journal.id, "DEFAULT", "the switch waits");
    window.settle();
    assert_eq!(window.app.active_journal.id, "CLUB");
    assert!(window.form().active, "the form knows it is active now");
    let dialog = &window.app.gui.dialogs.journal_dialog;
    let active = dialog.journals.iter().find(|j| j.is_default);
    assert_eq!(active.map(|j| j.id.as_str()), Some("CLUB"));
}

/// Okno nie czeka na bazę zajętą zmianą dużego dziennika.
#[test]
fn v160_5b_a_long_journal_change_does_not_hold_the_window() {
    let mut window = Window::new();
    window.open();
    window.edit("CLUB");
    window.form().callsign = "SP9XYZ".into();
    let db = window.app.services.log_db.clone();
    let (locked, wait) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _guard = db.lock().unwrap();
        locked.send(()).unwrap();
        std::thread::sleep(Duration::from_secs(2));
    });
    wait.recv().unwrap();
    let started = Instant::now();
    window.press(Key::Enter);
    window.app.config.station.callsign = "SP9XYZ".into();
    for _ in 0..5 {
        window.app.poll_station();
        window.app.poll_journals();
        window.draw(Vec::new());
    }
    let elapsed = started.elapsed();
    holder.join().unwrap();
    assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
    window.settle();
    assert_eq!(window.stored("CLUB").station_callsign, "SP9XYZ");
    assert_eq!(window.stored("DEFAULT").station_callsign, "SP9XYZ");
}

/// Kopia dużego usunięcia jest w pamięci: QSO, które z niej wróci, ma znak sprzed zmiany.
#[test]
fn v160_5b_a_copy_of_deleted_qsos_keeps_the_former_call() {
    let mut window = Window::new();
    let id = window.old_qso("DEFAULT", "SP1AAA");
    let record = window.db(move |db| db.get_qso_by_id(id).unwrap().unwrap());
    let history = &mut window.app.log_view.history;
    history.keep_copy(crate::gui::state::history::LargeDelete {
        target: 1,
        journal_id: "DEFAULT".into(),
        time: String::new(),
        moved: [id].into(),
        records: vec![record],
        skipped: false,
    });
    window.app.config.station.callsign = "SP9XYZ".into();
    window.settle();
    let copy = &window.app.log_view.history.copies[0].records[0];
    assert_eq!(copy.station_callsign.as_deref(), Some("SP6INA"));
}

/// Nazwa nadana przez program zmienia się z językiem, dopóki operator nie wpisze własnej; zapis
/// innych pól jej nie zmienia, a w bazie zostaje ta sama co dotąd.
#[test]
fn v160_6_1_saving_the_journal_keeps_the_name_given_by_the_program() {
    let mut window = Window::new();
    let program = window.stored("DEFAULT").name;
    window.app.gui.appearance.language = Language::Uk;
    window.open();
    window.edit("DEFAULT");
    assert_eq!(window.form().name, "Основний журнал");
    window.form().description = "HF".into();
    window.press(Key::Enter);
    window.settle();
    assert_eq!(window.stored("DEFAULT").description, "HF");
    assert_eq!(window.stored("DEFAULT").name, program);

    window.edit("DEFAULT");
    window.form().name = "Журнал SP6INA".into();
    window.press(Key::Enter);
    window.settle();
    assert_eq!(window.stored("DEFAULT").name, "Журнал SP6INA");
    window.edit("DEFAULT");
    assert_eq!(window.form().name, "Журнал SP6INA");
}

/// Inny dziennik o takiej samej nazwie nazwał operator, więc nazwa zostaje.
#[test]
fn v160_6_1_a_name_typed_by_the_operator_is_never_translated() {
    let mut window = Window::new();
    let program = window.stored("DEFAULT").name;
    let mut club = window.stored("CLUB");
    club.name.clone_from(&program);
    window.db(move |db| db.update_journal(&club).unwrap());
    window.app.gui.appearance.language = Language::En;
    window.open();
    window.edit("CLUB");
    assert_eq!(window.form().name, program);
}
