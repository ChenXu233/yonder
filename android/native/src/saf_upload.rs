//! W-14 P1 SAF picker bridge and pure upload orchestration.
//!
//! Java side (`cool.cnb.yonder.BridgeActivity`) copies selected `content://` URIs
//! to `<stagingBatchDir>/<batchUuid>/<item>/<name>` and queues JSON lines drained
//! by `pollResults()`. Pure decision logic lives in `saf_plan`; this module wires
//! that decision into `FileManager` staging upload, bounded discard cleanup and
//! non-fatal notice feedback, with safe stubs off Android.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use farwing_client_core::features::file_transfer::state::TaskState;

use crate::ControllerApp;
use crate::notices::{NoticeAction, NoticeCode, NoticeLevel, default_ttl};
use crate::saf_plan::{self, DiscardReason, PickerBatchResult, PickerStatus, SafPending};

pub const BRIDGE_CLASS_NAME: &str = "cool.cnb.yonder.BridgeActivity";
pub const PICKER_POLL_INTERVAL: Duration = Duration::from_millis(400);

/// `<staging_root>/<request_id>` (request ids generated here are UUID v4).
pub fn batch_dir_for(staging_root: &Path, request_id: &str) -> PathBuf {
    staging_root.join(request_id)
}

pub fn new_request_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn is_safe_request_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && crate::file_transfer::is_safe_name(id)
        && !id.chars().any(|c| (c as u32) < 32)
}

/// Restricted cleanup of a batch dir: must be a direct child of `staging_root`,
/// non-symlink directory with a safe name, never `staging_root` itself.
pub fn safe_discard_cleanup(staging_root: &Path, dir: &Path) -> bool {
    if !crate::file_transfer::is_safe_batch_cleanup_dir(staging_root, dir) {
        return false;
    }
    std::fs::remove_dir_all(dir).is_ok()
}

/// Returns `Some(<parent>)` only when `dir` sits directly under a folder named
/// `.saf-staging` (path-name check only; caller still runs canonical checks).
pub fn staging_root_for_batch(dir: &Path) -> Option<PathBuf> {
    dir.parent()
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n == saf_plan::STAGING_DIR_NAME)
        })
        .map(Path::to_path_buf)
}

/// Bounded cleanup when no `FileManager` is available (e.g. session closed):
/// still only removes a verified direct child of a `.saf-staging` directory.
pub fn discard_dir_detached(dir: &Path) -> bool {
    match staging_root_for_batch(dir) {
        Some(root) => safe_discard_cleanup(&root, dir),
        None => false,
    }
}

pub(crate) fn lang_for_app() -> crate::i18n::Lang {
    match farwing_client_core::i18n::language() {
        farwing_client_core::i18n::Language::ZhCn => crate::i18n::Lang::Zh,
        farwing_client_core::i18n::Language::En => crate::i18n::Lang::En,
    }
}

// ------------------------------------------------------------- platform JNI

#[cfg(not(target_os = "android"))]
pub fn picker_available() -> bool {
    false
}

#[cfg(not(target_os = "android"))]
pub fn start_open_documents(
    _request_id: &str,
    _batch_dir: &Path,
    _mime: &str,
    _allow_multiple: bool,
) -> Result<(), String> {
    Err(crate::i18n::files::t(lang_for_app())
        .saf_picker_unsupported
        .to_owned())
}

#[cfg(not(target_os = "android"))]
pub fn poll_picker_results() -> Vec<String> {
    Vec::new()
}

#[cfg(target_os = "android")]
fn clear_pending_exception(env: &mut jni::Env<'_>) {
    if env.exception_check() {
        env.exception_clear();
    }
}

/// Load `BridgeActivity` through the live Activity's own PathClassLoader.
///
/// Never creates an `InMemoryDexClassLoader`: the class lives in the APK root
/// `classes.dex` (asserted by `scripts/ci/android_manifest.py`). Resolved fresh
/// per call so an Activity recreated after rotation always supplies its current
/// PathClassLoader (no stale classloader cache). CNFE / any JNI failure clears
/// the pending exception and returns `None` for graceful degradation.
#[cfg(target_os = "android")]
fn load_bridge_class<'local>(
    env: &mut jni::Env<'local>,
    activity: &jni::objects::JObject<'_>,
) -> Option<jni::objects::JClass<'local>> {
    use jni::objects::{JClass, JObject, JValue};
    use jni::{jni_sig, jni_str};

    let found: jni::errors::Result<JObject<'_>> = (|| {
        let loader = env
            .call_method(
                activity,
                jni_str!("getClassLoader"),
                jni_sig!("()Ljava/lang/ClassLoader;"),
                &[] as &[JValue],
            )?
            .l()?;
        if loader.is_null() {
            return Err(jni::errors::Error::NullPtr("classloader null"));
        }
        let name = env.new_string(BRIDGE_CLASS_NAME)?;
        let cls_obj = env
            .call_method(
                &loader,
                jni_str!("loadClass"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                &[JValue::Object(&name)],
            )?
            .l()?;
        if cls_obj.is_null() {
            return Err(jni::errors::Error::NullPtr("BridgeActivity class null"));
        }
        Ok(cls_obj)
    })();
    match found {
        Ok(obj) => match env.cast_local::<JClass>(obj) {
            Ok(cls) => Some(cls),
            Err(_) => {
                clear_pending_exception(env);
                None
            }
        },
        Err(_) => {
            clear_pending_exception(env);
            None
        }
    }
}

#[cfg(target_os = "android")]
fn declared_in_manifest(env: &mut jni::Env<'_>, activity: &jni::objects::JObject<'_>) -> bool {
    use jni::objects::JValue;
    use jni::{jni_sig, jni_str};

    let ok = (|| -> jni::errors::Result<bool> {
        let pm = env
            .call_method(
                activity,
                jni_str!("getPackageManager"),
                jni_sig!("()Landroid/content/pm/PackageManager;"),
                &[],
            )?
            .l()?;
        if pm.is_null() {
            return Ok(false);
        }
        let pkg = env
            .call_method(
                activity,
                jni_str!("getPackageName"),
                jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?;
        if pkg.is_null() {
            return Ok(false);
        }
        let cls_name = env.new_string(BRIDGE_CLASS_NAME)?;
        let comp = env.new_object(
            jni_str!("android/content/ComponentName"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
            &[JValue::Object(&pkg), JValue::Object(&cls_name)],
        )?;
        let info = env
            .call_method(
                &pm,
                jni_str!("getActivityInfo"),
                jni_sig!("(Landroid/content/ComponentName;I)Landroid/content/pm/ActivityInfo;"),
                &[JValue::Object(&comp), JValue::Int(0)],
            )?
            .l()?;
        Ok(!info.is_null())
    })();
    match ok {
        Ok(v) => v,
        Err(_) => {
            clear_pending_exception(env);
            false
        }
    }
}

#[cfg(target_os = "android")]
pub fn picker_available() -> bool {
    let native = crate::intent::installed();
    if native.vm.is_null() {
        return false;
    }
    crate::intent::with_activity(native.vm, |env, activity| -> jni::errors::Result<bool> {
        let loadable = load_bridge_class(env, activity).is_some();
        if !loadable {
            return Ok(false);
        }
        Ok(declared_in_manifest(env, activity))
    })
    .unwrap_or(false)
}

#[cfg(target_os = "android")]
pub fn start_open_documents(
    request_id: &str,
    batch_dir: &Path,
    mime: &str,
    allow_multiple: bool,
) -> Result<(), String> {
    use jni::objects::JValue;
    use jni::{jni_sig, jni_str};

    let lang = lang_for_app();
    let t = crate::i18n::files::t(lang);
    if !is_safe_request_id(request_id) {
        return Err(t.saf_picker_launch_failed.to_owned());
    }
    let native = crate::intent::installed();
    if native.vm.is_null() {
        return Err(t.saf_picker_unsupported.to_owned());
    }
    let batch_str = batch_dir.to_string_lossy().into_owned();
    if batch_str.is_empty() || !batch_dir.is_absolute() {
        return Err(t.err_invalid_uri.to_owned());
    }
    let mime_str = if mime.trim().is_empty() { "*/*" } else { mime };
    let result = crate::intent::with_activity(
        native.vm,
        |env, activity| -> jni::errors::Result<bool> {
            let Some(cls) = load_bridge_class(env, activity) else {
                return Ok(false);
            };
            if !declared_in_manifest(env, activity) {
                return Ok(false);
            }
            let req_js = env.new_string(request_id)?;
            let dir_js = env.new_string(&batch_str)?;
            let mime_js = env.new_string(mime_str)?;
            let call = env.call_static_method(
                &cls,
                jni_str!("startOpenDocuments"),
                jni_sig!(
                    "(Landroid/app/Activity;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Z)Z"
                ),
                &[
                    JValue::Object(activity),
                    JValue::Object(&req_js),
                    JValue::Object(&dir_js),
                    JValue::Object(&mime_js),
                    JValue::Bool(allow_multiple.into()),
                ],
            );
            match call {
                Ok(v) => match v.z() {
                    Ok(b) => Ok(b),
                    Err(_) => {
                        clear_pending_exception(env);
                        Ok(false)
                    }
                },
                Err(_) => {
                    clear_pending_exception(env);
                    Ok(false)
                }
            }
        },
    );
    match result {
        Some(true) => Ok(()),
        Some(false) => Err(t.saf_picker_unsupported.to_owned()),
        None => Err(t.saf_picker_launch_failed.to_owned()),
    }
}

#[cfg(target_os = "android")]
pub fn poll_picker_results() -> Vec<String> {
    use jni::objects::{JObjectArray, JString};
    use jni::{jni_sig, jni_str};

    let native = crate::intent::installed();
    if native.vm.is_null() {
        return Vec::new();
    }
    crate::intent::with_activity(
        native.vm,
        |env, activity| -> jni::errors::Result<Vec<String>> {
            let Some(cls) = load_bridge_class(env, activity) else {
                return Ok(Vec::new());
            };
            let obj = env
                .call_static_method(
                    &cls,
                    jni_str!("pollResults"),
                    jni_sig!("()[Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            if obj.is_null() {
                return Ok(Vec::new());
            }
            let arr = env.cast_local::<JObjectArray>(obj)?;
            let len = arr.len(env)?.min(512);
            let mut out = Vec::with_capacity(len);
            for i in 0..len {
                let line = env.with_local_frame(8, |env| -> jni::errors::Result<Option<String>> {
                    let elem = arr.get_element(env, i)?;
                    if elem.is_null() {
                        return Ok(None);
                    }
                    let js = env.cast_local::<JString>(elem)?;
                    Ok(Some(js.try_to_string(env)?))
                });
                match line {
                    Ok(Some(s)) => out.push(s),
                    Ok(None) => {}
                    Err(_) => {
                        clear_pending_exception(env);
                    }
                }
            }
            Ok(out)
        },
    )
    .unwrap_or_default()
}

// ---------------------------------------------------- controller integration

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SafConsumeOutcome {
    Enqueued { count: usize, rejected: usize },
    Discarded { reason: DiscardReason },
    Ignored,
}

impl ControllerApp {
    fn push_saf_notice(
        &mut self,
        key: &str,
        level: NoticeLevel,
        code: NoticeCode,
        detail: Option<String>,
        action: Option<NoticeAction>,
    ) {
        let now = Instant::now();
        self.notices.upsert_at(
            now,
            key,
            level,
            code,
            detail,
            Some(default_ttl(level)),
            false,
            self.session_generation,
            action,
        );
    }

    pub(crate) fn start_saf_upload(&mut self) {
        self.start_saf_upload_with_mime("*/*");
    }

    pub(crate) fn start_saf_upload_with_mime(&mut self, mime: &str) {
        let lang = lang_for_app();
        let t = crate::i18n::files::t(lang);
        let mime_owned = if mime.trim().is_empty() {
            "*/*".to_owned()
        } else {
            mime.to_owned()
        };
        let _ = self.launch_saf_with(|req_id, batch_dir| {
            if !picker_available() {
                return Err(t.saf_picker_unsupported.to_owned());
            }
            start_open_documents(req_id, batch_dir, &mime_owned, true)
        });
    }

    /// Shared SAF launch flow with injectable starter (host-testable).
    pub(crate) fn launch_saf_with(
        &mut self,
        launch: impl FnOnce(&str, &Path) -> Result<(), String>,
    ) -> bool {
        let lang = lang_for_app();
        let t = crate::i18n::files::t(lang);
        let Some(fm) = self.file_manager.clone() else {
            self.push_saf_notice(
                "saf-picker-unavailable",
                NoticeLevel::Warning,
                NoticeCode::SafPickerUnavailable,
                Some(t.saf_picker_launch_failed.to_owned()),
                None,
            );
            return false;
        };
        let snap = fm.snapshot();
        let target_ok = snap.supported
            && snap.allowed
            && !snap.remote_path.is_empty()
            && snap.remote_path != ":/";
        if !target_ok {
            let detail = if snap.supported && snap.allowed {
                t.dir_upload_unsupported_reason
            } else {
                t.saf_upload_needs_permission
            };
            self.push_saf_notice(
                "saf-upload-target-invalid",
                NoticeLevel::Warning,
                NoticeCode::SafUploadTargetInvalid,
                Some(detail.to_owned()),
                None,
            );
            return false;
        }

        let staging_root = fm.staging_root();
        if std::fs::create_dir_all(&staging_root).is_err() {
            self.push_saf_notice(
                "saf-picker-unavailable",
                NoticeLevel::Warning,
                NoticeCode::SafPickerUnavailable,
                Some(t.err_write_local_failed.to_owned()),
                None,
            );
            return false;
        }
        let request_id = new_request_id();
        let batch_dir = batch_dir_for(&staging_root, &request_id);
        if std::fs::create_dir_all(&batch_dir).is_err() {
            self.push_saf_notice(
                "saf-picker-unavailable",
                NoticeLevel::Warning,
                NoticeCode::SafPickerUnavailable,
                Some(t.err_write_local_failed.to_owned()),
                None,
            );
            return false;
        }

        match launch(&request_id, &batch_dir) {
            Ok(()) => {
                if let Some(old) = self.saf_pending.take() {
                    let _ = fm.discard_staging_batch(&old.batch_dir);
                }
                self.saf_pending_session_gen = self.session_generation;
                self.saf_pending = Some(SafPending {
                    request_id,
                    owner_device: self.session_device_id.clone().unwrap_or_default(),
                    remote_dir: snap.remote_path,
                    batch_dir,
                });
                self.last_saf_poll = Instant::now();
                true
            }
            Err(reason) => {
                let _ = fm.discard_staging_batch(&batch_dir);
                let detail = format!("{reason}。{}：{}", t.local_tab, t.upload_selected_to_remote);
                self.push_saf_notice(
                    "saf-picker-unavailable",
                    NoticeLevel::Warning,
                    NoticeCode::SafPickerUnavailable,
                    Some(detail),
                    None,
                );
                false
            }
        }
    }

    pub(crate) fn poll_saf_and_transfer_events(&mut self) {
        if let Some(p) = self.saf_pending.as_ref()
            && self.saf_pending_session_gen != self.session_generation
        {
            let dir = p.batch_dir.clone();
            self.saf_pending = None;
            if let Some(fm) = self.file_manager.as_ref() {
                let _ = fm.discard_staging_batch(&dir);
            } else {
                discard_dir_detached(&dir);
            }
        }

        let now = Instant::now();
        if now.saturating_duration_since(self.last_saf_poll) >= PICKER_POLL_INTERVAL {
            self.last_saf_poll = now;
            let lines = poll_picker_results();
            if !lines.is_empty() {
                self.poll_saf_results_from(lines);
            }
        }

        let events = self
            .file_manager
            .as_ref()
            .map(|fm| fm.drain_finished_events())
            .unwrap_or_default();
        for ev in events {
            match ev.state {
                TaskState::Done | TaskState::Skipped => {
                    self.notices.push(
                        now,
                        NoticeLevel::Info,
                        NoticeCode::TransferFinished,
                        Some(ev.name.clone()),
                        Some(default_ttl(NoticeLevel::Info)),
                        self.session_generation,
                        Some(NoticeAction::OpenTransferList),
                    );
                }
                TaskState::Failed => {
                    if crate::i18n::files::should_notify_transfer_failed(false) {
                        let detail = match &ev.error {
                            Some(err) => format!("{}: {}", ev.name, err),
                            None => ev.name.clone(),
                        };
                        self.notices.push(
                            now,
                            NoticeLevel::Error,
                            NoticeCode::TransferFailedNotice,
                            Some(detail),
                            Some(default_ttl(NoticeLevel::Error)),
                            self.session_generation,
                            Some(NoticeAction::OpenTransferList),
                        );
                    }
                }
                // User-initiated cancellation is silent (no failure notice).
                TaskState::Cancelled
                | TaskState::Queued
                | TaskState::Running
                | TaskState::Paused => {}
            }
        }
    }

    pub(crate) fn poll_saf_results_from(&mut self, lines: Vec<String>) {
        let lang = lang_for_app();
        let t = crate::i18n::files::t(lang);
        for line in lines.into_iter().take(512) {
            match saf_plan::parse_picker_result(&line) {
                Ok(result) => {
                    let _ = self.consume_saf_result(result);
                }
                Err(err) => {
                    self.push_saf_notice(
                        "saf-selection-incomplete",
                        NoticeLevel::Warning,
                        NoticeCode::SafSelectionIncomplete,
                        Some(format!("{}: {err}", t.saf_selection_interrupted)),
                        None,
                    );
                }
            }
        }
    }

    fn discard_saf_batch_with_manager(
        fm: &crate::file_transfer::FileManager,
        staging_root: &Path,
        dir: &Path,
    ) {
        if fm.discard_staging_batch(dir) {
            return;
        }
        // Only attempt pure fallback if dir does not exist (already removed) —
        // never delete a dir that has live task sources referencing it.
        if !dir.exists() {
            let _ = safe_discard_cleanup(staging_root, dir);
        }
    }

    pub(crate) fn consume_saf_result(&mut self, result: PickerBatchResult) -> SafConsumeOutcome {
        let Some(fm) = self.file_manager.clone() else {
            if let Some(p) = self.saf_pending.take() {
                discard_dir_detached(&p.batch_dir);
            }
            return SafConsumeOutcome::Ignored;
        };

        if self.saf_pending.is_some()
            && self.saf_pending_session_gen != self.session_generation
            && let Some(old) = self.saf_pending.take()
        {
            let _ = fm.discard_staging_batch(&old.batch_dir);
        }

        let lang = lang_for_app();
        let t = crate::i18n::files::t(lang);
        let snap = fm.snapshot();
        let can_use_remote = snap.supported && snap.allowed;
        let current_owner = self.session_device_id.as_deref().unwrap_or("");
        let staging_root = fm.staging_root();
        let local_root = fm.local_root();

        let decision = saf_plan::plan_saf_upload(&saf_plan::SafPlanInput {
            result: &result,
            pending: self.saf_pending.as_ref(),
            current_owner_device: Some(current_owner),
            current_remote_path: &snap.remote_path,
            can_use_remote,
            local_root: &local_root,
        });

        match decision {
            saf_plan::SafUploadDecision::DiscardAndCleanup {
                dir_to_clean,
                reason,
            } => {
                let matches_pending = self
                    .saf_pending
                    .as_ref()
                    .is_some_and(|p| p.request_id == result.request_id);
                if matches_pending {
                    self.saf_pending = None;
                }
                if let Some(dir) = dir_to_clean {
                    Self::discard_saf_batch_with_manager(&fm, &staging_root, &dir);
                } else if matches!(
                    reason,
                    DiscardReason::StaleRequestId | DiscardReason::PendingCleared
                ) {
                    // Late stale result: clean ONLY that stale request's own direct-child
                    // batch dir; never touch the current pending batch dir.
                    let own_dir = batch_dir_for(&staging_root, &result.request_id);
                    Self::discard_saf_batch_with_manager(&fm, &staging_root, &own_dir);
                } else if matches_pending && is_safe_request_id(&result.request_id) {
                    let own_dir = batch_dir_for(&staging_root, &result.request_id);
                    Self::discard_saf_batch_with_manager(&fm, &staging_root, &own_dir);
                }

                match reason {
                    DiscardReason::Cancelled
                    | DiscardReason::PendingCleared
                    | DiscardReason::StaleRequestId => {}
                    DiscardReason::OwnerChanged | DiscardReason::RemoteDirChanged => {
                        self.push_saf_notice(
                            "saf-target-discarded",
                            NoticeLevel::Warning,
                            NoticeCode::SafTargetDiscarded,
                            Some(t.saf_target_changed_discarded.to_owned()),
                            None,
                        );
                    }
                    DiscardReason::Aborted => {
                        let detail = if result.error_code.is_empty() {
                            t.saf_selection_interrupted.to_owned()
                        } else {
                            crate::i18n::files::fmt_error_with_detail(
                                lang,
                                t.saf_selection_interrupted,
                                &result.error_code,
                            )
                        };
                        self.push_saf_notice(
                            "saf-selection-incomplete",
                            NoticeLevel::Info,
                            NoticeCode::SafSelectionIncomplete,
                            Some(detail),
                            None,
                        );
                    }
                    DiscardReason::RemoteNotUsable => {
                        self.push_saf_notice(
                            "saf-selection-incomplete",
                            NoticeLevel::Warning,
                            NoticeCode::SafSelectionIncomplete,
                            Some(t.saf_upload_needs_permission.to_owned()),
                            None,
                        );
                    }
                    DiscardReason::ErrorStatus => {
                        let reason_text = match result.error_code.as_str() {
                            "no_picker" => t.saf_picker_launch_failed,
                            "staging_failed" => t.err_write_local_failed,
                            "" => t.saf_picker_launch_failed,
                            other => crate::i18n::files::error_text(lang, other),
                        };
                        let detail_raw = if result.error_code.is_empty() {
                            t.saf_picker_launch_failed.to_owned()
                        } else {
                            result.error_code.clone()
                        };
                        let detail = crate::i18n::files::fmt_error_with_detail(
                            lang,
                            reason_text,
                            &detail_raw,
                        );
                        self.push_saf_notice(
                            "saf-selection-incomplete",
                            NoticeLevel::Warning,
                            NoticeCode::SafSelectionIncomplete,
                            Some(detail),
                            None,
                        );
                    }
                    DiscardReason::EmptyResult => {
                        // Nothing usable selected; treated like empty/cancelled selection.
                    }
                    DiscardReason::UnsafePath => {
                        self.push_saf_notice(
                            "saf-selection-incomplete",
                            NoticeLevel::Warning,
                            NoticeCode::SafSelectionIncomplete,
                            Some(t.err_invalid_uri.to_owned()),
                            None,
                        );
                    }
                }
                SafConsumeOutcome::Discarded { reason }
            }
            saf_plan::SafUploadDecision::UploadStaged {
                files,
                dir_to_clean_after,
            } => {
                // Take pending BEFORE enqueue so duplicate delivery can never upload twice.
                let pending_batch = self
                    .saf_pending
                    .as_ref()
                    .map(|p| p.batch_dir.clone())
                    .or(dir_to_clean_after.clone())
                    .unwrap_or_default();
                self.saf_pending = None;
                let (keys, rejected) =
                    fm.upload_staged_files(&pending_batch, &snap.remote_path, &files);
                if keys.is_empty()
                    && let Some(d) = dir_to_clean_after.as_ref()
                {
                    Self::discard_saf_batch_with_manager(&fm, &staging_root, d);
                }
                if !rejected.is_empty() {
                    self.push_saf_notice(
                        "saf-selection-incomplete",
                        NoticeLevel::Warning,
                        NoticeCode::SafSelectionIncomplete,
                        Some(rejected.join("；")),
                        None,
                    );
                } else if result.skipped > 0
                    || result.failed > 0
                    || result.status == PickerStatus::Partial
                {
                    let mut parts = Vec::new();
                    if result.skipped > 0 {
                        parts.push(crate::i18n::files::fmt_saf_skipped_over_limit(
                            lang,
                            result.skipped as usize,
                        ));
                    }
                    if result.failed > 0 || result.status == PickerStatus::Partial {
                        let reason_text = if result.error_code.is_empty() {
                            t.state_failed
                        } else {
                            crate::i18n::files::error_text(lang, &result.error_code)
                        };
                        let raw = if result.error_code.is_empty() {
                            format!("{}", result.failed)
                        } else {
                            format!("{} ({})", result.error_code, result.failed)
                        };
                        parts.push(crate::i18n::files::fmt_error_with_detail(
                            lang,
                            reason_text,
                            &raw,
                        ));
                    }
                    self.push_saf_notice(
                        "saf-selection-incomplete",
                        NoticeLevel::Warning,
                        NoticeCode::SafSelectionIncomplete,
                        Some(parts.join("；")),
                        None,
                    );
                }
                SafConsumeOutcome::Enqueued {
                    count: keys.len(),
                    rejected: rejected.len(),
                }
            }
        }
    }
}
