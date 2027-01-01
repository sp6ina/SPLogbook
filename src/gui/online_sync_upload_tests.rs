// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kolejka wysyłki z okna programu (`v1.6.0` #4, `4B`). Wykonawca nie jest tu uruchamiany, więc
//! nic nie wychodzi do sieci.

use super::qso_form_test_app;
use crate::cloud::upload_checkpoint::{BatchState, OutcomeSnapshot, PlanState};
use crate::cloud::upload_plan::{
    BatchOutcome, JournalId, SelectionPolicy, UploadPlan, UploadTarget,
};
use crate::core::database::Journal;
use crate::core::database::upload_checkpoint::CheckpointError;
use crate::core::database::upload_queue::{Enqueue, QueueAction, ServiceQueue};
use crate::core::database::{DbHandle, LogDatabase};
use crate::core::i18n::{Language, key, tr};
use crate::core::ingest::QsoOrigin;
use crate::core::qso::QsoRecord;
use crate::core::upload_outcome::{
    REASON_FILE, REASON_HTTPS, REASON_INTERRUPTED, REASON_JOURNAL, REASON_OLD_QUEUE,
    REASON_RESTORED, SendOutcome,
};
use crate::core::upload_state::upload_status;
use crate::gui::a11y::audit::A11yTree;
use crate::gui::app::SpLogApp;
use crate::gui::online_sync_upload::*;
use crate::gui::state::SyncTab;
use eframe::egui;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const NOW: u64 = 1_798_200_000;

fn app() -> SpLogApp {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    app
}

fn qso(call: &str, minute: usize) -> QsoRecord {
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = "20261225".into();
    qso.time_on = format!("12{minute:02}00");
    qso
}

fn add(app: &SpLogApp, count: usize) -> Vec<i64> {
    let journal = app.active_journal.id.clone();
    on_db(app, move |db| {
        (0..count)
            .map(|n| {
                let mut qso = qso(&format!("SP{n}AAA"), n);
                qso.journal_id = Some(journal.clone());
                db.insert_qso(&qso).unwrap()
            })
            .collect()
    })
}

fn on_db<T: Send + 'static>(
    app: &SpLogApp,
    f: impl FnOnce(&LogDatabase) -> T + Send + 'static,
) -> T {
    app.services.db.write_blocking(move |db| Ok(f(db))).unwrap()
}

fn queue(app: &SpLogApp, target: UploadTarget) -> ServiceQueue {
    on_db(app, move |db| {
        db.upload_queue_summary()
            .unwrap()
            .remove(target.as_str())
            .unwrap_or_default()
    })
}

/// Odbiera skutki prac w tle, aż `ready`.
fn wait(app: &mut SpLogApp, what: &str, ready: impl Fn(&SpLogApp) -> bool) {
    let start = Instant::now();
    loop {
        app.poll_upload_events();
        app.poll_online_sync_logs();
        if ready(app) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "timeout: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn frame(ctx: &egui::Context, app: &mut SpLogApp) -> A11yTree {
    ctx.enable_accesskit();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1600.0, 1000.0),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        crate::gui::online_sync::render_online_sync_window(app, ui.ctx());
        app.render_status_bar(ui);
    });
    output.textures_delta.clear();
    A11yTree::from_update(&output.platform_output.accesskit_update.unwrap())
}

#[test]
fn v160_4b_a_button_queues_every_unsent_qso_of_the_active_journal() {
    let mut app = app();
    let ids = add(&app, 5);
    let other = on_db(&app, |db| {
        db.create_journal(&Journal {
            id: "OTHER".into(),
            name: "Other".into(),
            station_callsign: "SP6INA".into(),
            operator: String::new(),
            my_gridsquare: String::new(),
            my_pga: String::new(),
            description: String::new(),
            is_default: false,
        })
        .unwrap();
        let mut foreign = qso("DL1XX", 30);
        foreign.journal_id = Some("OTHER".into());
        db.insert_qso(&foreign).unwrap()
    });
    for target in [UploadTarget::Lotw, UploadTarget::Eqsl] {
        start_upload(&mut app, target, Language::En);
        wait(&mut app, "queued", |app| {
            app.online
                .online_sync_logs
                .iter()
                .any(|line| line.starts_with(target.label()) && line.contains("5 QSOs"))
        });
        assert_eq!(queue(&app, target).waiting, 5);
        // Drugie kliknięcie niczego nie dubluje i mówi to wprost.
        start_upload(&mut app, target, Language::En);
        wait(&mut app, "nothing", |app| {
            app.online
                .online_sync_logs
                .iter()
                .any(|line| line.contains(target.label()) && line.contains("Nothing to upload"))
        });
        assert_eq!(queue(&app, target).waiting, 5);
    }
    let queued = on_db(&app, |db| {
        db.upload_queue_items(UploadTarget::Lotw, 50).unwrap()
    });
    assert!(queued.iter().all(|item| item.qso_id != other));
    assert_eq!(queued.len(), ids.len());
}

/// Serwis bez zapisanej historii: pytanie, a odpowiedź jest pamiętana.
#[test]
fn v160_4b_the_first_upload_asks_what_to_do_with_old_qsos() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app();
    app.paths.config_file_path = dir.path().join("station_config.json");
    let ids = add(&app, 3);
    let old = on_db(&app, {
        let journal = app.active_journal.id.clone();
        move |db| {
            let mut old = qso("OK1OLD", 1);
            old.qso_date = "20200101".into();
            old.journal_id = Some(journal);
            db.insert_qso(&old).unwrap()
        }
    });
    let target = UploadTarget::Qrz;
    start_upload(&mut app, target, Language::En);
    wait(&mut app, "question", |app| {
        app.online.first_upload.is_some()
    });
    assert_eq!(app.online.first_upload.as_ref().unwrap().unsent, 4);
    assert_eq!(queue(&app, target).total(), 0, "nothing before the answer");
    let ctx = egui::Context::default();
    frame(&ctx, &mut app);
    let tree = frame(&ctx, &mut app);
    assert!(tree.has_label("Send all (4)"));

    // Anuluj: nic się nie zmienia, następnym razem pytanie wraca.
    answer_first_upload(&mut app, FirstUploadChoice::Cancel);
    assert_eq!(app.config.upload_history_decided.len(), 0);
    start_upload(&mut app, target, Language::En);
    wait(&mut app, "question", |app| {
        app.online.first_upload.is_some()
    });

    // Zła data nie zamyka pytania.
    app.online.first_upload.as_mut().unwrap().date = "2020".into();
    answer_first_upload(&mut app, FirstUploadChoice::TreatOlderAsSent);
    assert!(app.online.first_upload.is_some());
    app.online.first_upload.as_mut().unwrap().date = "2026-01-01".into();
    answer_first_upload(&mut app, FirstUploadChoice::TreatOlderAsSent);
    wait(&mut app, "queued", |app| queue(app, target).waiting == 3);
    let (old_status, new_status) = on_db(&app, move |db| {
        let status = |id| {
            let qso = db.get_qso_by_id(id).unwrap().unwrap();
            upload_status(&qso, target).map(str::to_string)
        };
        (status(old), status(ids[0]))
    });
    assert_eq!(old_status.as_deref(), Some("Y"));
    assert_eq!(new_status, None);
    assert_eq!(app.config.upload_history_decided, ["DEFAULT/qrz"]);
    let saved = std::fs::read_to_string(&app.paths.config_file_path).unwrap();
    assert!(saved.contains("DEFAULT/qrz"));
}

#[test]
fn v160_4b_history_date_is_a_real_day() {
    assert_eq!(history_date("2026-02-28").as_deref(), Some("20260228"));
    for bad in ["", "2026", "20260230", "202602281", "abc"] {
        assert_eq!(history_date(bad), None, "{bad}");
    }
}

/// QSO i pozycje w kolejkach to jeden zapis; działa tylko dla serwisów z włączonym
/// przełącznikiem i podanym loginem.
#[test]
fn v160_4b_a_logged_qso_enters_the_queues_that_are_switched_on() {
    let mut app = app();
    app.config.live_auto_upload_qrz = true;
    app.config.live_auto_upload_hamqth = true;
    app.config.live_auto_upload_lotw = true;
    app.config.qrz_api_key = "TEST_SECRET_DO_NOT_USE".into();
    app.config.lotw_tqsl_path = "/nonexistent/tqsl".into();
    app.config.lotw_station_name = "HOME".into();
    app.apply_upload_settings();
    let before = crate::cloud::scheduler::now_unix();
    let mut first = qso("SP1AAA", 1);
    first.journal_id = Some(app.active_journal.id.clone());
    let mut second = first.clone();
    second.callsign = "SP2BBB".into();
    for qso in [first, second] {
        app.services.ingestor.ingest(qso, QsoOrigin::Form).unwrap();
    }
    assert_eq!(queue(&app, UploadTarget::Qrz).waiting, 2);
    assert_eq!(queue(&app, UploadTarget::HamQth).total(), 0, "no login");
    assert_eq!(
        queue(&app, UploadTarget::ClubLog).total(),
        0,
        "switched off"
    );
    // LoTW zbiera: oba QSO wychodzą w tej samej chwili.
    let lotw = queue(&app, UploadTarget::Lotw);
    assert_eq!((lotw.collecting, lotw.waiting), (2, 0));
    assert!(lotw.next_at.unwrap() >= before + 3600);
    let due: std::collections::HashSet<_> = on_db(&app, |db| {
        let items = db.upload_queue_items(UploadTarget::Lotw, 9).unwrap();
        items.iter().map(|item| item.note.at).collect()
    });
    assert_eq!(due.len(), 1);

    // API nie wysyła samo, a wyłączony przełącznik działa od razu.
    let mut api = qso("SP3CCC", 3);
    api.journal_id = Some(app.active_journal.id.clone());
    app.services
        .ingestor
        .ingest(api, QsoOrigin::RestApi)
        .unwrap();
    app.config.live_auto_upload_qrz = false;
    app.apply_upload_settings();
    let mut late = qso("SP4DDD", 4);
    late.journal_id = Some(app.active_journal.id.clone());
    app.services.ingestor.ingest(late, QsoOrigin::Form).unwrap();
    assert_eq!(queue(&app, UploadTarget::Qrz).waiting, 2);
}

/// Każdy przełącznik „wysyłaj zaraz” jest osobny i domyślnie wyłączony.
#[test]
fn v160_4b_live_switches_are_off_by_default_and_old_ones_keep_working() {
    let config = crate::core::station::AppConfig::default();
    assert!(
        ![
            config.live_auto_upload_lotw,
            config.live_auto_upload_eqsl,
            config.live_auto_upload_clublog,
            config.live_auto_upload_qrz,
            config.live_auto_upload_hamqth,
            config.live_auto_upload_hrdlog,
            config.live_auto_upload_cloudlog,
        ]
        .contains(&true)
    );
    // Plik sprzed `4B` nie zna nowych pól.
    let mut old = serde_json::to_value(&config).unwrap();
    let fields = old.as_object_mut().unwrap();
    for name in [
        "live_auto_upload_lotw",
        "live_auto_upload_eqsl",
        "live_auto_upload_hamqth",
        "live_auto_upload_hrdlog",
        "live_auto_upload_cloudlog",
        "lotw_collect_minutes",
        "upload_history_decided",
    ] {
        fields.remove(name).unwrap();
    }
    fields.insert("live_auto_upload_qrz".into(), true.into());
    let read: crate::core::station::AppConfig = serde_json::from_value(old).unwrap();
    assert!(read.live_auto_upload_qrz && !read.live_auto_upload_lotw);
    assert_eq!(read.lotw_collect_minutes, 60);
}

/// Okno kolejki: powód słowami, decyzje na pozycji, wstrzymanie, a pasek stanu tylko wtedy,
/// gdy jest co rozstrzygnąć.
#[test]
fn v160_4b_the_queue_window_shows_what_needs_a_decision() {
    let mut app = app();
    let ids = add(&app, 3);
    let ctx = egui::Context::default();
    app.online.active_tab = SyncTab::Queue;
    app.online.show_online_sync_window = true;
    frame(&ctx, &mut app);
    let tree = frame(&ctx, &mut app);
    assert!(
        !tree.has_label("⚠ Uploads: 1"),
        "a quiet queue says nothing"
    );

    let target = UploadTarget::HamQth;
    let summary = on_db(&app, {
        let ids = ids.clone();
        move |db| {
            for id in &ids {
                db.enqueue_upload(*id, target, Enqueue::Now).unwrap();
            }
            let take = |db: &LogDatabase| {
                db.take_upload_attempt(target, 1, NOW, &|_| String::new())
                    .unwrap()
                    .unwrap()
            };
            let attempt = take(db);
            let refused = SendOutcome::Rejected("HTTP 400: bad band".into());
            db.finish_upload_attempt(&attempt.plan_id, &attempt.all(&refused), NOW)
                .unwrap();
            take(db);
            db.recover_upload_queue(NOW).unwrap();
            db.upload_queue_summary().unwrap()
        }
    });
    app.services.uploads.publish(summary);
    app.online.queue_open = Some(target);
    frame(&ctx, &mut app);
    wait(&mut app, "list", |app| {
        app.online.queue_list.items.len() == 3
    });
    let tree = frame(&ctx, &mut app);
    for label in [
        "⚠ Uploads: 2",
        "HTTP 400: bad band",
        "The program closed before the service answered.",
        "Send again",
        "Treat as sent",
        "Remove from the queue",
        "Check in the service",
    ] {
        assert!(tree.has_label(label), "{label}");
    }

    decide_items(&app, target, None, QueueAction::TreatAsSent);
    wait(&mut app, "decided", |app| {
        app.services.uploads.decisions() == 0
    });
    assert_eq!(queue(&app, target).total(), 1);
    cancel_waiting(&app, target);
    wait(&mut app, "cancelled", |app| queue(app, target).total() == 0);
    let marked = on_db(&app, move |db| {
        ids.iter()
            .filter(|id| {
                let qso = db.get_qso_by_id(**id).unwrap().unwrap();
                upload_status(&qso, target) == Some("Y")
            })
            .count()
    });
    assert_eq!(marked, 2);
}

/// Zmienione dane logowania wznawiają wstrzymany serwis; inne ustawienia nie.
#[test]
fn v160_4b_new_credentials_resume_a_suspended_service() {
    let mut app = app();
    let ids = add(&app, 1);
    let target = UploadTarget::HrdLog;
    let summary = on_db(&app, move |db| {
        db.enqueue_upload(ids[0], target, Enqueue::Now).unwrap();
        let attempt = db
            .take_upload_attempt(target, 1, NOW, &|_| String::new())
            .unwrap()
            .unwrap();
        let refused = SendOutcome::Suspend("HTTP 403".into());
        db.finish_upload_attempt(&attempt.plan_id, &attempt.all(&refused), NOW)
            .unwrap();
        db.upload_queue_summary().unwrap()
    });
    app.services.uploads.publish(summary);
    assert_eq!(app.services.uploads.decisions(), 1);
    app.config.qrz_api_key = "TEST_SECRET_DO_NOT_USE".into();
    app.apply_upload_settings();
    assert!(queue(&app, target).suspended.is_some());
    app.config.hrdlog_upload_code = "TEST_SECRET_DO_NOT_USE_2".into();
    app.apply_upload_settings();
    wait(&mut app, "resumed", |app| {
        queue(app, target).suspended.is_none()
    });
}

/// Błąd G i przeniesienie starego pliku: rozpoznane QSO w kolejce, nierozpoznane wymienione.
#[test]
fn v160_4b_the_old_queue_file_moves_into_the_database_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("upload_queue.json");
    let app = app();
    let ids = add(&app, 3);
    let job = |service: &str, status: &str, qso: &QsoRecord| {
        serde_json::json!({
            "id": 1, "service": service, "status": status, "attempts": 0, "last_error": null,
            "created_at": 1, "next_attempt_at": 1,
            "adif": crate::core::adif::export_adif(std::slice::from_ref(qso)),
        })
    };
    let jobs = [
        job("Qrz", "Pending", &qso("SP0AAA", 0)),
        job("Qrz", "InFlight", &qso("SP1AAA", 1)),
        job("ClubLog", "Done", &qso("SP2AAA", 2)),
        job("Qrz", "Pending", &qso("SP9GONE", 9)),
    ];
    let text = serde_json::json!({ "jobs": jobs, "next_id": 9 }).to_string();
    std::fs::write(&path, &text).unwrap();
    let said = migrate_old_queue(&app.services.db, &path, Language::En);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].1 && said[0].0.contains("3 QSOs"), "{said:?}");
    assert!(!said[1].1 && said[1].0.contains("SP9GONE"), "{said:?}");
    let qrz = queue(&app, UploadTarget::Qrz);
    assert_eq!((qrz.waiting, qrz.unknown), (1, 1));
    let status = on_db(&app, move |db| {
        let qso = db.get_qso_by_id(ids[2]).unwrap().unwrap();
        upload_status(&qso, UploadTarget::ClubLog).map(str::to_string)
    });
    assert_eq!(status.as_deref(), Some("Y"));
    assert!(!path.exists());
    let kept = dir.path().join("upload_queue.json.imported");
    assert_eq!(std::fs::read_to_string(kept).unwrap(), text);
    assert_eq!(
        migrate_old_queue(&app.services.db, &path, Language::En).len(),
        0
    );

    std::fs::write(&path, &text[..40]).unwrap();
    let said = migrate_old_queue(&app.services.db, &path, Language::En);
    assert!(!said[0].1 && said[0].0.contains("upload_queue.json"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text[..40]);
    assert_eq!(queue(&app, UploadTarget::Qrz).total(), 2);
}

// F-07: plany przerwane przed `4B` (checkpointy F20-R1).

const F07_JOURNAL: &str = "F07_A";

/// Baza w pamięci z `count` syntetycznymi QSO w jednym dzienniku.
fn f07_db(count: usize) -> LogDatabase {
    let db = LogDatabase::open_in_memory().expect("in-memory database");
    db.create_journal(&Journal {
        id: F07_JOURNAL.to_string(),
        name: "F07".to_string(),
        station_callsign: "TSTSTN".to_string(),
        operator: "TSTOP".to_string(),
        my_gridsquare: "JO90AA".to_string(),
        my_pga: String::new(),
        description: "synthetic F-07 fixture".to_string(),
        is_default: true,
    })
    .expect("journal");
    let qsos: Vec<QsoRecord> = (0..count)
        .map(|index| {
            let mut qso = QsoRecord::new(format!("TST{index:03}"), "20m", "CW");
            qso.journal_id = Some(F07_JOURNAL.to_string());
            qso.qso_date = format!("202601{:02}", index + 1);
            qso.time_on = "120000".to_string();
            qso
        })
        .collect();
    db.batch_insert_qsos(&qsos).expect("insert");
    db
}

fn f07_plan(db: &LogDatabase, attempt: &str, batch_size: usize) -> UploadPlan {
    let journal = JournalId::new(F07_JOURNAL).expect("journal id");
    let records = db
        .select_upload_candidates_for_journal(&journal, UploadTarget::Lotw)
        .expect("candidates");
    UploadPlan::build(
        UploadTarget::Lotw,
        journal,
        SelectionPolicy::PendingOnly,
        attempt,
        1_700_000_000,
        records,
        batch_size,
    )
    .expect("plan")
}

/// Paczka przyjęta przez usługę i zatwierdzona lokalnie (`Completed`).
fn f07_commit(db: &LogDatabase, plan_id: &str, ordinal: usize, now: u64) {
    db.prepare_upload_batch(plan_id, ordinal, "payload-digest", now)
        .expect("prepare");
    db.start_upload_batch(plan_id, ordinal, now + 1)
        .expect("start");
    let count = db.load_batch(plan_id, ordinal).expect("batch").record_count;
    db.record_upload_batch_outcome(
        plan_id,
        ordinal,
        OutcomeSnapshot::from_outcome(&BatchOutcome::Accepted, count),
        now + 2,
    )
    .expect("accepted");
    let batch = db
        .commit_batch_acceptance_with_dates(plan_id, ordinal, now + 3)
        .expect("commit");
    assert_eq!(batch.state, BatchState::Completed);
}

/// Paczka 1 z 3 zatwierdzona przed przerwaniem: po restarcie lista pokazuje plan, a wznowienie
/// przenosi do kolejki wyłącznie QSO z paczek 2 i 3 — paczka 1 nie jest duplikowana.
#[test]
fn f07_resume_queues_only_batches_two_and_three_after_a_restart() {
    let db = f07_db(6);
    let plan = f07_plan(&db, "attempt-f07", 2);
    assert_eq!(plan.batch_count(), 3);
    db.open_or_create_upload_checkpoint(&plan)
        .expect("checkpoint");
    f07_commit(&db, plan.plan_id(), 0, 1_700_000_010);

    // Restart: recovery jest lokalne i niczego nie wysyła.
    db.recover_upload_checkpoints(1_700_000_100)
        .expect("recovery");
    let listed = db.interrupted_upload_plans().expect("list");
    assert_eq!(listed.len(), 1);
    let item = &listed[0];
    assert_eq!(item.plan.plan_id, plan.plan_id());
    assert_eq!((item.completed_batches, item.completed_records), (1, 2));
    assert_eq!((item.remaining_batches, item.remaining_records), (2, 4));
    assert_eq!(item.manual_batches, 0);

    let moved = move_plan_to_queue(&db, plan.plan_id(), 1_700_000_200).unwrap();
    let expected = MovedPlan {
        target: UploadTarget::Lotw,
        waiting: 4,
        uncertain: 0,
    };
    assert_eq!(moved, expected);
    let mut queued: Vec<i64> = db
        .upload_queue_items(UploadTarget::Lotw, 50)
        .unwrap()
        .iter()
        .map(|item| item.qso_id)
        .collect();
    queued.sort_unstable();
    let mut expected = plan.record_ids()[2..].to_vec();
    expected.sort_unstable();
    assert_eq!(queued, expected, "batches 2 and 3 only");
    let after = db.load_upload_checkpoint_set(plan.plan_id()).unwrap();
    assert_eq!(after.plan.state, PlanState::Cancelled);
    // Paczka 1 zachowuje datę zakończenia z pierwszej wysyłki.
    assert_eq!(after.batches[0].completed_at, Some(1_700_000_013));
    assert_eq!(db.interrupted_upload_plans().unwrap().len(), 0);
    assert!(
        move_plan_to_queue(&db, plan.plan_id(), 1_700_000_300).is_err(),
        "a finished plan cannot be resumed"
    );

    // Kolejka wysyła je raz i oznacza wszystkie sześć.
    let attempt = db
        .take_upload_attempt(UploadTarget::Lotw, 500, NOW, &|_| String::new())
        .unwrap()
        .unwrap();
    db.finish_upload_attempt(&attempt.plan_id, &attempt.all(&SendOutcome::Accepted), NOW)
        .unwrap();
    let journal = JournalId::new(F07_JOURNAL).unwrap();
    let left = db
        .select_upload_candidates_for_journal(&journal, UploadTarget::Lotw)
        .unwrap();
    assert_eq!(left.len(), 0);
}

/// QSO z pozostałych paczek wysłał w międzyczasie inny plan: wznowienie jest
/// odrzucane (byłby duplikat), a odrzucenie planu usuwa go z listy.
#[test]
fn f07_resume_is_refused_when_another_plan_already_sent_the_remaining_qsos() {
    let db = f07_db(6);
    let first = f07_plan(&db, "attempt-first", 2);
    db.open_or_create_upload_checkpoint(&first).expect("first");
    f07_commit(&db, first.plan_id(), 0, 1_700_000_010);

    let second = f07_plan(&db, "attempt-second", 2);
    assert_ne!(second.plan_id(), first.plan_id());
    assert_eq!(second.total_records(), 4);
    db.open_or_create_upload_checkpoint(&second)
        .expect("second");
    f07_commit(&db, second.plan_id(), 0, 1_700_000_020);
    f07_commit(&db, second.plan_id(), 1, 1_700_000_030);

    assert_eq!(
        move_plan_to_queue(&db, first.plan_id(), 1_700_000_035),
        Err(CheckpointError::RecordsAlreadySent {
            plan_id: first.plan_id().to_string(),
            count: 4,
        })
    );
    assert!(db.upload_queue_summary().unwrap().is_empty());
    let listed = db.interrupted_upload_plans().expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].plan.plan_id, first.plan_id());

    db.cancel_upload_plan(first.plan_id(), 1_700_000_040)
        .expect("discard");
    assert_eq!(db.interrupted_upload_plans().expect("list").len(), 0);
    assert!(matches!(
        db.restore_interrupted_upload_plan(first.plan_id()),
        Err(CheckpointError::PlanConflict { .. })
    ));
}

/// Plan, który nigdy nie wystartował, wraca ze stałym rozmiarem paczki usługi;
/// paczka o niepewnym wyniku jest liczona osobno i nie jest wznawiana.
#[test]
fn f07_restored_plan_keeps_the_service_batch_size_and_counts_uncertain_batches() {
    let db = f07_db(3);
    let plan = f07_plan(&db, "attempt-single", UploadTarget::Lotw.batch_size());
    assert_eq!(plan.batch_count(), 1);
    db.open_or_create_upload_checkpoint(&plan)
        .expect("checkpoint");
    let listed = db.interrupted_upload_plans().expect("list");
    assert_eq!(listed[0].remaining_batches, 1);
    let (restored, _) = db
        .restore_interrupted_upload_plan(plan.plan_id())
        .expect("restore");
    assert_eq!(restored.batch_size(), UploadTarget::Lotw.batch_size());
    assert_eq!(restored.plan_id(), plan.plan_id());
    assert_eq!(restored.record_ids(), plan.record_ids());
    assert_eq!(restored.attempt_id(), "attempt-single");

    // Paczka w locie przy przerwaniu → Unknown po restarcie: nie ma czego wznawiać.
    db.prepare_upload_batch(plan.plan_id(), 0, "payload-digest", 1_700_000_010)
        .expect("prepare");
    db.start_upload_batch(plan.plan_id(), 0, 1_700_000_011)
        .expect("start");
    db.recover_upload_checkpoints(1_700_000_100)
        .expect("recovery");
    assert_eq!(db.interrupted_upload_plans().expect("list").len(), 0);
    assert_eq!(
        db.restore_interrupted_upload_plan(plan.plan_id()),
        Err(CheckpointError::NothingToResume {
            plan_id: plan.plan_id().to_string()
        })
    );
}

/// F-04: przy trwającej wysyłce jej przycisk jest zablokowany, a „Anuluj” usuwa resztę kolejki.
#[test]
fn qw_f04_a_running_upload_blocks_its_button_and_cancel_empties_the_queue() {
    let mut app = app();
    let ids = add(&app, 4);
    app.online.show_online_sync_window = true;
    app.online.active_tab = SyncTab::Lotw;
    let target = UploadTarget::Lotw;
    let summary = on_db(&app, move |db| {
        for id in ids {
            db.enqueue_upload(id, target, Enqueue::Now).unwrap();
        }
        db.upload_queue_summary().unwrap()
    });
    app.services.uploads.publish(summary);
    let ctx = egui::Context::default();
    frame(&ctx, &mut app);
    let tree = frame(&ctx, &mut app);
    let button = format!("📤 {}", tr(key::SYNC_LOTW_TQSL, Language::En));
    assert!(tree.is_disabled(&button));
    assert!(tree.has_label("Sent: 0/4"));
    cancel_waiting(&app, target);
    wait(&mut app, "cancelled", |app| {
        app.services.uploads.view().progress(target).is_none()
    });
    let tree = frame(&ctx, &mut app);
    assert!(!tree.is_disabled(&button));
    assert_eq!(queue(&app, target).total(), 0);
}

#[test]
fn v160_4b_program_reasons_are_translated_and_service_words_are_not() {
    let own = [
        REASON_INTERRUPTED,
        REASON_OLD_QUEUE,
        REASON_RESTORED,
        REASON_HTTPS,
        REASON_FILE,
        REASON_JOURNAL,
    ];
    for lang in Language::ALL {
        for reason in own {
            assert!(!reason_text(reason, lang).starts_with('@'), "{reason}");
        }
        assert_eq!(reason_text("HTTP 400: bad", lang), "HTTP 400: bad");
    }
    // Zapis do bazy przez uchwyt musi być możliwy z wątku okna.
    let db = DbHandle::new(Arc::new(Mutex::new(f07_db(1))));
    let mut logs = Vec::new();
    recover_queue(&db, &mut logs, Language::En, NOW);
    assert_eq!(logs.len(), 0);
}

/// Paczka o niepewnym wyniku nie znika razem ze wznowionym planem: czeka na decyzję w kolejce.
#[test]
fn v160_7b_resuming_a_plan_keeps_its_uncertain_batches_in_sight() {
    let db = f07_db(6);
    let plan = f07_plan(&db, "attempt-7b", 2);
    db.open_or_create_upload_checkpoint(&plan).unwrap();
    f07_commit(&db, plan.plan_id(), 0, 1_700_000_010);
    db.prepare_upload_batch(plan.plan_id(), 1, "payload-digest", 1_700_000_020)
        .unwrap();
    db.start_upload_batch(plan.plan_id(), 1, 1_700_000_021)
        .unwrap();
    db.recover_upload_checkpoints(1_700_000_100).unwrap();
    assert_eq!(db.interrupted_upload_plans().unwrap()[0].manual_batches, 1);

    let moved = move_plan_to_queue(&db, plan.plan_id(), 1_700_000_200).unwrap();
    assert_eq!((moved.waiting, moved.uncertain), (2, 2));
    let queue = &db.upload_queue_summary().unwrap()[UploadTarget::Lotw.as_str()];
    assert_eq!((queue.waiting, queue.unknown), (2, 2));
    let items = db.upload_queue_items(UploadTarget::Lotw, 50).unwrap();
    for item in &items {
        let uncertain = plan.record_ids()[2..4].contains(&item.qso_id);
        let reason = uncertain.then_some(REASON_INTERRUPTED);
        assert_eq!(item.note.why.as_deref(), reason);
    }
}

/// Wznowienie i lista planów nie czekają na bazę w wątku okna.
#[test]
fn v160_7b_plan_actions_do_not_hold_the_window() {
    use crate::gui::online_sync::{InterruptedPlanAction, handle_interrupted_plan_action};
    let mut app = app();
    let db = app.services.log_db.clone();
    let (locked, wait_for) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _guard = db.lock().unwrap();
        locked.send(()).unwrap();
        std::thread::sleep(Duration::from_secs(2));
    });
    wait_for.recv().unwrap();
    let start = Instant::now();
    for action in [
        InterruptedPlanAction::Resume("q-none".into()),
        InterruptedPlanAction::Refresh,
        InterruptedPlanAction::ConfirmDiscard("q-none".into()),
    ] {
        handle_interrupted_plan_action(&mut app, action, Language::En);
    }
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(app.online.plans_busy);
    holder.join().unwrap();
    wait(&mut app, "plans", |app| !app.online.plans_busy);
    let said = app.online.online_sync_logs.join("\n");
    assert_eq!(
        said.lines().filter(|line| line.contains("q-none")).count(),
        1,
        "one action at a time: {said}"
    );
}

/// Po zmianie dziennika okno nie pokazuje ani nie nadpisuje QSO z poprzedniego.
#[test]
fn v160_7b_the_queue_list_belongs_to_the_active_journal() {
    use crate::gui::state::online_sync::{QueueList, SyncEffect};
    let mut app = app();
    let ids = add(&app, 1);
    let journal = app.active_journal.id.clone();
    on_db(&app, move |db| {
        db.write_upload_status(UploadTarget::Qrz, &ids, "Y", Some(NOW))
            .unwrap();
        let before = db.get_qso_by_id(ids[0]).unwrap().unwrap();
        let mut after = before.clone();
        after.rst_sent = "559".into();
        db.update_qso(ids[0], &after).unwrap();
        db.note_change_after_upload(&before, &after).unwrap();
    });
    app.online.show_online_sync_window = true;
    app.online.active_tab = SyncTab::Queue;
    let ctx = egui::Context::default();
    frame(&ctx, &mut app);
    wait(&mut app, "list", |app| {
        app.online.queue_list.overwrite.len() == 1
    });
    app.active_journal.id = "OTHER".into();
    frame(&ctx, &mut app);
    assert_eq!(app.online.queue_list.overwrite.len(), 0);
    // Spóźniona odpowiedź o poprzednim dzienniku też niczego nie pokazuje.
    let late = QueueList {
        journal,
        changed: std::iter::once(("qrz", 1)).collect(),
        ..QueueList::default()
    };
    app.online
        .sync_effect_tx
        .send(SyncEffect::QueueListed(late))
        .unwrap();
    app.poll_online_sync_logs();
    assert_eq!(app.online.queue_list.changed.len(), 0);
}
