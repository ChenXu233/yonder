//! W-14 P1 host integration tests: SAF controller flow, bounded discard cleanup,
//! completion/cancel notices, OpenTransferList routing and Back layering.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use farwing_client_core::features::file_transfer::controller::Transport;
use farwing_client_core::features::file_transfer::state::TaskState;

use crate::ControllerApp;
use crate::files_page::{self, FilesTab};
use crate::notices::{NoticeAction, NoticeCode, NoticeLevel};
use crate::saf_plan::DiscardReason;
use crate::saf_upload;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fw-w14-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::canonicalize(&dir).unwrap_or(dir)
}

fn jesc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn result_json(
    req: &str,
    status: &str,
    error_code: &str,
    skipped: u64,
    failed: u64,
    files: &[(PathBuf, &str)],
) -> String {
    let fitems: Vec<String> = files
        .iter()
        .map(|(p, name)| {
            format!(
                "{{\"path\":\"{}\",\"name\":\"{}\",\"size\":4}}",
                jesc(&p.to_string_lossy()),
                jesc(name)
            )
        })
        .collect();
    format!(
        "{{\"requestId\":\"{}\",\"status\":\"{}\",\"errorCode\":\"{}\",\"skipped\":{},\"failed\":{},\"files\":[{}]}}",
        jesc(req),
        status,
        error_code,
        skipped,
        failed,
        fitems.join(",")
    )
}

fn write_staged(batch_dir: &Path, item: &str, name: &str) -> PathBuf {
    let d = batch_dir.join(item);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join(name);
    std::fs::write(&f, b"data").unwrap();
    f
}

fn make_remote_fm(root: &Path) -> crate::file_transfer::FileManager {
    let wire = Arc::new(Transport::default());
    wire.capabilities(true);
    wire.permit(true);
    let mgr = crate::file_transfer::FileManager::new(wire, root.to_path_buf(), false);
    mgr.disable_supervisor_for_test();
    mgr.set_test_remote_entries(Vec::new(), "/remote/target".to_owned());
    mgr
}

#[test]
fn saf_unavailable_and_launch_failure_push_nonfatal_notice_and_keep_local_fallback() {
    assert!(!saf_upload::picker_available());
    assert!(saf_upload::start_open_documents("req1", Path::new("/tmp/x"), "*/*", true).is_err());

    let root = scratch("saf-unavail");
    let mut app = ControllerApp::load(Some(root.clone()));
    // Case 1: unsupported transport / no permission -> non-red Warning + local fallback intact.
    let wire = Arc::new(Transport::default());
    let fm = crate::file_transfer::FileManager::new(wire, root.clone(), false);
    fm.disable_supervisor_for_test();
    let local_file = root.join("local.bin");
    std::fs::write(&local_file, b"123").unwrap();
    app.file_manager = Some(fm.clone());
    app.start_saf_upload();
    assert!(app.saf_pending.is_none());
    {
        let items = app.notices.visible_items();
        let n = items
            .iter()
            .find(|n| {
                n.code == NoticeCode::SafUploadTargetInvalid
                    || n.code == NoticeCode::SafPickerUnavailable
            })
            .expect("SAF unavailable notice visible");
        assert_ne!(
            n.level,
            NoticeLevel::Error,
            "SAF fallback notice is non-fatal non-red"
        );
        assert!(n.detail.is_some());
    }
    // Local browsing and upload still work.
    assert!(
        fm.local_listing_at(&root)
            .unwrap()
            .iter()
            .any(|e| e.name == "local.bin")
    );
    assert!(
        fm.upload(local_file.clone(), "/remote/ok".to_owned())
            .is_some()
    );

    // Case 2: picker unavailable / BridgeActivity undeclared / startOpenDocuments false.
    let mgr = make_remote_fm(&root);
    app.file_manager = Some(mgr.clone());
    let before_count = mgr.snapshot().tasks.len();
    let launched = app.launch_saf_with(|_, _| Err("BridgeActivity not declared".to_owned()));
    assert!(!launched);
    assert!(app.saf_pending.is_none());
    {
        let items = app.notices.visible_items();
        let n = items
            .iter()
            .find(|n| n.code == NoticeCode::SafPickerUnavailable)
            .expect("launch failure notice visible");
        assert_eq!(n.level, NoticeLevel::Warning);
        assert!(
            n.detail
                .as_deref()
                .is_some_and(|d| d.contains("BridgeActivity not declared"))
        );
    }
    // Staging root has no leftover failed batch dir and local upload fallback still works.
    let staging = mgr.staging_root();
    let leftover = std::fs::read_dir(&staging).map(|r| r.count()).unwrap_or(0);
    assert_eq!(leftover, 0, "failed launch cleaned its empty batch dir");
    assert!(
        mgr.upload(local_file, "/remote/target".to_owned())
            .is_some()
    );
    assert_eq!(mgr.snapshot().tasks.len(), before_count + 1);

    app.close_session();
    drop(app);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn saf_upload_and_discard_paths_never_cross_contaminate_or_escape() {
    let root = scratch("saf-discard");
    let mut app = ControllerApp::load(Some(root.clone()));
    let mgr = make_remote_fm(&root);
    app.file_manager = Some(mgr.clone());
    app.session_device_id = Some("dev-A".to_owned());
    app.session_generation = 10;

    // Happy path: launch -> staged result -> real parse_picker_result -> upload_staged_files.
    assert!(app.launch_saf_with(|_, _| Ok(())));
    let p0 = app.saf_pending.clone().expect("pending set after launch");
    assert_eq!(p0.remote_dir, "/remote/target");
    assert_eq!(p0.owner_device, "dev-A");
    assert_eq!(
        p0.batch_dir,
        saf_upload::batch_dir_for(&mgr.staging_root(), &p0.request_id)
    );
    assert!(p0.batch_dir.starts_with(mgr.staging_root()));
    let fa = write_staged(&p0.batch_dir, "java-batch/item0", "a.txt");
    let fb = write_staged(&p0.batch_dir, "java-batch/item1", "b.txt");
    let line = result_json(
        &p0.request_id,
        "ok",
        "",
        0,
        0,
        &[(fa, "a.txt"), (fb, "b.txt")],
    );
    app.poll_saf_results_from(vec![line]);
    assert!(
        app.saf_pending.is_none(),
        "pending cleared on upload so duplicates cannot re-enqueue"
    );
    assert_eq!(mgr.task_summary().active, 2, "two staged uploads enqueued");
    assert!(
        p0.batch_dir.exists(),
        "batch dir kept while staged uploads active"
    );

    // Duplicate result for same request now discarded without re-uploading and WITHOUT deleting active batch.
    let dup =
        crate::saf_plan::parse_picker_result(&result_json(&p0.request_id, "ok", "", 0, 0, &[]))
            .unwrap();
    let out_dup = app.consume_saf_result(dup);
    assert!(matches!(
        out_dup,
        saf_upload::SafConsumeOutcome::Discarded { .. }
    ));
    assert_eq!(
        mgr.task_summary().total,
        2,
        "duplicate delivery never double-enqueues"
    );
    assert!(
        p0.batch_dir.exists(),
        "active batch dir not deleted by late duplicate"
    );

    // 1) Remote dir changed after picker launch -> Discard, no upload, dir cleaned, SafTargetDiscarded notice.
    assert!(app.launch_saf_with(|_, _| Ok(())));
    let p1 = app.saf_pending.clone().unwrap();
    let f1 = write_staged(&p1.batch_dir, "item", "one.txt");
    mgr.set_test_remote_entries(Vec::new(), "/remote/changed".to_owned());
    let res1 = crate::saf_plan::parse_picker_result(&result_json(
        &p1.request_id,
        "ok",
        "",
        0,
        0,
        std::slice::from_ref(&(f1, "one.txt")),
    ))
    .unwrap();
    let out1 = app.consume_saf_result(res1);
    assert_eq!(
        out1,
        saf_upload::SafConsumeOutcome::Discarded {
            reason: DiscardReason::RemoteDirChanged
        }
    );
    assert!(app.saf_pending.is_none());
    assert!(
        !p1.batch_dir.exists(),
        "discarded target-changed batch dir cleaned"
    );
    assert_eq!(
        mgr.task_summary().total,
        2,
        "changed-dir selection never uploaded"
    );
    assert!(
        app.notices
            .visible_items()
            .iter()
            .any(|n| n.code == NoticeCode::SafTargetDiscarded)
    );

    // 2) Late stale requestId: current pending must NOT be cleared and its batch dir untouched;
    //    malicious `../` requestId also cannot escape `.saf-staging`.
    mgr.set_test_remote_entries(Vec::new(), "/remote/changed".to_owned());
    assert!(app.launch_saf_with(|_, _| Ok(())));
    let p2 = app.saf_pending.clone().unwrap();
    let current_count = mgr.task_summary().total;
    for bogus_req in [p0.request_id.clone(), "../outside-escape".to_owned()] {
        let res =
            crate::saf_plan::parse_picker_result(&result_json(&bogus_req, "ok", "", 0, 0, &[]))
                .unwrap();
        let out = app.consume_saf_result(res);
        assert_eq!(
            out,
            saf_upload::SafConsumeOutcome::Discarded {
                reason: DiscardReason::StaleRequestId
            }
        );
        assert_eq!(
            app.saf_pending.as_ref().map(|p| p.request_id.as_str()),
            Some(p2.request_id.as_str()),
            "stale result must not clear current pending"
        );
        assert!(
            p2.batch_dir.exists(),
            "stale result must never delete current pending batch dir"
        );
        assert_eq!(mgr.task_summary().total, current_count);
    }
    assert!(
        mgr.local_root().exists(),
        "outside-escape request never touched local_root"
    );

    // 3) Owner device switch -> Discard OwnerChanged.
    let f2 = write_staged(&p2.batch_dir, "item", "two.txt");
    app.session_device_id = Some("dev-B".to_owned());
    let res2 = crate::saf_plan::parse_picker_result(&result_json(
        &p2.request_id,
        "ok",
        "",
        0,
        0,
        std::slice::from_ref(&(f2, "two.txt")),
    ))
    .unwrap();
    let out2 = app.consume_saf_result(res2);
    assert_eq!(
        out2,
        saf_upload::SafConsumeOutcome::Discarded {
            reason: DiscardReason::OwnerChanged
        }
    );
    assert!(!p2.batch_dir.exists());
    assert_eq!(mgr.task_summary().total, current_count);

    // 4) User cancelled picker -> silent (no new SAF warning notices) and cleans batch dir.
    assert!(app.launch_saf_with(|_, _| Ok(())));
    let pc = app.saf_pending.clone().unwrap();
    let n_notices_before = app.notices.visible_items().len();
    let cancel_json = result_json(&pc.request_id, "cancelled", "user_back", 0, 0, &[]);
    app.poll_saf_results_from(vec![cancel_json]);
    assert!(app.saf_pending.is_none());
    assert!(!pc.batch_dir.exists());
    assert_eq!(
        app.notices.visible_items().len(),
        n_notices_before,
        "user cancel of SAF picker is silent"
    );

    // 5) Generation change clears pending and cleans its untracked dir on poll.
    assert!(app.launch_saf_with(|_, _| Ok(())));
    let pg = app.saf_pending.clone().unwrap();
    app.session_generation += 1;
    app.poll_saf_and_transfer_events();
    assert!(
        app.saf_pending.is_none(),
        "gen mismatch clears stale pending"
    );
    assert!(!pg.batch_dir.exists());

    // 6) Partial/errorCode with valid subset: uploads valid file and pushes non-red Warning for skipped/failed.
    app.session_device_id = Some("dev-A".to_owned());
    mgr.set_test_remote_entries(Vec::new(), "/remote/target".to_owned());
    assert!(app.launch_saf_with(|_, _| Ok(())));
    let pp = app.saf_pending.clone().unwrap();
    let fp = write_staged(&pp.batch_dir, "item", "ok.txt");
    let partial_json = result_json(
        &pp.request_id,
        "partial",
        "uri_unreadable",
        5,
        1,
        std::slice::from_ref(&(fp, "ok.txt")),
    );
    app.poll_saf_results_from(vec![partial_json]);
    assert_eq!(
        mgr.task_summary().total,
        current_count + 1,
        "only valid partial file uploaded"
    );
    assert!(
        pp.batch_dir.exists(),
        "partial batch dir kept while uploaded partial task active"
    );

    app.close_session();
    drop(app);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn partial_batch_dir_retained_while_partial_upload_task_active() {
    let root = scratch("saf-partial-keep");
    let mut app = ControllerApp::load(Some(root.clone()));
    let mgr = make_remote_fm(&root);
    app.file_manager = Some(mgr.clone());
    app.session_device_id = Some("dev-A".to_owned());
    app.session_generation = 1;

    assert!(app.launch_saf_with(|_, _| Ok(())));
    let p = app.saf_pending.clone().unwrap();
    let f1 = write_staged(&p.batch_dir, "i1", "keep1.txt");
    let res = crate::saf_plan::parse_picker_result(&result_json(
        &p.request_id,
        "partial",
        "uri_unreadable",
        3,
        2,
        &[(f1, "keep1.txt")],
    ))
    .unwrap();
    let out = app.consume_saf_result(res);
    assert_eq!(
        out,
        saf_upload::SafConsumeOutcome::Enqueued {
            count: 1,
            rejected: 0
        }
    );
    assert!(
        p.batch_dir.exists(),
        "batch dir retained while uploaded task still active"
    );
    assert!(
        app.notices.visible_items().iter().any(
            |n| n.code == NoticeCode::SafSelectionIncomplete && n.level == NoticeLevel::Warning
        )
    );
    // Cancel task -> Cancelled is non-retryable -> batch cleaned once drained/cancelled.
    let keys: Vec<String> = mgr.snapshot().tasks.iter().map(|t| t.key.clone()).collect();
    mgr.cancel(&keys[0]);
    app.poll_saf_and_transfer_events();
    assert!(
        !p.batch_dir.exists(),
        "batch dir cleaned once cancelled task idle"
    );
    app.close_session();
    drop(app);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn finished_events_emit_once_and_cancelled_never_raises_failure_notice() {
    let root = scratch("fin-notices");
    let mut app = ControllerApp::load(Some(root.clone()));
    let mgr = make_remote_fm(&root);
    app.file_manager = Some(mgr.clone());
    app.session_generation = 4;

    let local = root.join("f.txt");
    std::fs::write(&local, b"data").unwrap();
    let k_done = mgr.upload(local.clone(), "/remote/a".to_owned()).unwrap();
    let k_cancel = mgr.upload_many(vec![local.clone()], "/remote/b".to_owned())[0].clone();
    let k_fail = {
        let mut p = root.join("f2.txt");
        std::fs::write(&p, b"data2").unwrap();
        p = std::fs::canonicalize(&p).unwrap_or(p);
        mgr.upload(p, "/remote/c".to_owned()).unwrap()
    };

    mgr.set_test_task_state_for_back(&k_done, TaskState::Done);
    app.poll_saf_and_transfer_events();
    let done_count = app
        .notices
        .visible_items()
        .iter()
        .filter(|n| n.code == NoticeCode::TransferFinished)
        .count();
    assert_eq!(done_count, 1, "Done emits one TransferFinished");
    let fin = app
        .notices
        .visible_items()
        .into_iter()
        .find(|n| n.code == NoticeCode::TransferFinished)
        .cloned()
        .unwrap();
    assert_eq!(fin.level, NoticeLevel::Info);
    assert_eq!(fin.action, Some(NoticeAction::OpenTransferList));
    assert_eq!(fin.session_gen, 4);

    // Drain again -> no duplicate TransferFinished.
    app.poll_saf_and_transfer_events();
    assert_eq!(
        app.notices
            .visible_items()
            .iter()
            .filter(|n| n.code == NoticeCode::TransferFinished)
            .count(),
        1
    );

    // Cancelled task -> silent, no TransferFailedNotice.
    mgr.cancel(&k_cancel);
    app.poll_saf_and_transfer_events();
    app.poll_saf_and_transfer_events();
    assert!(
        !app.notices
            .visible_items()
            .iter()
            .any(|n| n.code == NoticeCode::TransferFailedNotice),
        "Cancelled task never pushes TransferFailedNotice"
    );

    // Failed task -> TransferFailedNotice with detail error and OpenTransferList action.
    {
        let mut guard = mgr.snapshot();
        let _ = &mut guard;
    }
    mgr.set_test_task_state_for_back(&k_fail, TaskState::Failed);
    // inject error text via direct error field? set_test_task_state_for_back keeps prior error; push detail name fallback ok.
    app.poll_saf_and_transfer_events();
    let fails: Vec<_> = app
        .notices
        .visible_items()
        .into_iter()
        .filter(|n| n.code == NoticeCode::TransferFailedNotice)
        .collect();
    assert_eq!(
        fails.len(),
        1,
        "Failed task emits exactly one TransferFailedNotice"
    );
    assert_eq!(fails[0].action, Some(NoticeAction::OpenTransferList));
    assert_eq!(fails[0].level, NoticeLevel::Error);
    assert!(fails[0].detail.is_some());

    app.close_session();
    drop(app);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn open_transfer_list_and_viewer_jump_open_tasks_tab_and_keep_session() {
    let root = scratch("open-tasks");
    let mut app = ControllerApp::load(Some(root.clone()));
    let mgr = make_remote_fm(&root);
    app.file_manager = Some(mgr.clone());
    app.session_device_id = Some("dev-A".to_owned());
    app.session_generation = 77;
    app.screen = crate::Screen::Viewer;
    app.files_page_state.tab = FilesTab::Local;

    app.open_files_tasks_tab();
    assert_eq!(app.screen, crate::Screen::Files);
    assert_eq!(app.files_page_state.tab, FilesTab::Tasks);
    assert_eq!(
        app.session_device_id.as_deref(),
        Some("dev-A"),
        "session not closed"
    );
    assert_eq!(app.session_generation, 77, "session generation untouched");

    // Switch away then use notice action OpenTransferList -> lands on Tasks tab again.
    app.files_page_state.tab = FilesTab::Remote;
    app.execute_notice_action(NoticeAction::OpenTransferList);
    assert_eq!(app.screen, crate::Screen::Files);
    assert_eq!(app.files_page_state.tab, FilesTab::Tasks);
    assert_eq!(app.session_generation, 77);

    // Back with cancel_confirm / file_menu open closes layer first and keeps screen == Files.
    app.files_page_state.tab = FilesTab::Tasks;
    app.files_page_state
        .arm_cancel_confirm("tk".to_owned(), "n".to_owned(), Instant::now());
    assert!(app.files_page_state.has_open_layer());
    let ctx = egui::Context::default();
    crate::ui::theme::configure(&ctx);
    app.perform_back(&ctx);
    assert_eq!(
        app.screen,
        crate::Screen::Files,
        "Back closed confirm, did not leave Files"
    );
    assert!(app.files_page_state.cancel_confirm.is_none());

    app.files_page_state.file_menu = Some(files_page::FileMenuState {
        path: "/r/a".to_owned(),
        name: "a".to_owned(),
        is_remote: true,
        opened_at: Instant::now(),
    });
    assert!(app.files_page_state.has_open_layer());
    app.perform_back(&ctx);
    assert_eq!(
        app.screen,
        crate::Screen::Files,
        "Back closed file menu, did not leave Files"
    );
    assert!(app.files_page_state.file_menu.is_none());

    app.close_session();
    drop(app);
    let _ = std::fs::remove_dir_all(&root);
}
