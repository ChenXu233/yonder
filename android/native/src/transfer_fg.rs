//! `dataSync` foreground-service scheduling for file transfers.
//!
//! Pure `std` state machine (`TransferFgController`) over `fgs::{FgBudget,
//! ProgressThrottle}` with an injected `TransferFgBackend` so host tests can
//! verify start/update/stop, throttling, failure fallback, the 5.5 h budget and
//! notification-permission reminders without JNI. The Android backend caches
//! ONE `TransferService` `Class` (and its fallback loader) per process so all
//! static calls hit the same class. Never imported by `src/ui/*`.

use crate::fgs::{
    DEFAULT_BUDGET_MS, FgBudget, MIN_NOTIFY_INTERVAL_MS, ProgressThrottle, clamp_progress,
};

pub const FG_UNAVAILABLE_KEY: &str = "fg-unavailable";
pub const FG_BUDGET_KEY: &str = "transfer-fg-budget";
pub const NOTIF_PERM_OPTIONAL_KEY: &str = "notification-perm-optional";

pub fn fg_channel_name(zh: bool) -> &'static str {
    if zh { "文件传输" } else { "File transfers" }
}

/// Localized `(title, body)` for the foreground-service notification. Never
/// leaks raw error strings or English-only defaults into a Chinese locale.
pub fn fg_notification_texts(
    zh: bool,
    active_count: usize,
    progress: i64,
    max: i64,
) -> (String, String) {
    let count = active_count.max(1);
    if zh {
        let title = format!("正在传输文件（{count} 项）");
        let body = if max > 0 {
            let (p, m, _) = clamp_progress(progress, max);
            let pct = if m > 0 {
                ((i128::from(p) * 100) / i128::from(m)).clamp(0, 100) as i64
            } else {
                0
            };
            format!("任务进度 {p}/{m}（{pct}%），共 {count} 项活动任务")
        } else {
            format!("正在处理 {count} 项文件传输任务")
        };
        (title, body)
    } else {
        let title = format!("Transferring files ({count})");
        let body = if max > 0 {
            let (p, m, _) = clamp_progress(progress, max);
            let pct = if m > 0 {
                ((i128::from(p) * 100) / i128::from(m)).clamp(0, 100) as i64
            } else {
                0
            };
            format!("Progress {p}/{m} ({pct}%), {count} active task(s)")
        } else {
            format!("{count} file transfer task(s) in progress")
        };
        (title, body)
    }
}

pub trait TransferFgBackend {
    fn set_channel_name(&mut self, name: &str);
    fn start(&mut self, title: &str, body: &str, progress: i32, max: i32) -> bool;
    fn update(&mut self, title: &str, body: &str, progress: i32, max: i32) -> bool;
    fn stop(&mut self) -> bool;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransferFgInput {
    pub has_active_tasks: bool,
    pub active_count: usize,
    pub progress: i64,
    pub max: i64,
    pub in_foreground: bool,
    pub session_gen: u64,
    pub notifications_permission_needed: bool,
    pub zh: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransferFgOutcome {
    pub fg_unavailable_active: bool,
    pub budget_stopped: bool,
    pub show_notif_perm_hint: bool,
}

#[derive(Debug)]
pub struct TransferFgController {
    pub service_running: bool,
    budget: FgBudget,
    throttle: ProgressThrottle,
    last_active_count: usize,
    budget_exhausted_latch: bool,
    budget_started: bool,
    prev_has_active: bool,
    last_fg_failed: bool,
    last_start_attempt_ms: Option<u64>,
    prev_in_foreground: bool,
    last_notif_state: Option<(u64, bool)>,
}

impl Default for TransferFgController {
    fn default() -> Self {
        Self::new()
    }
}

impl TransferFgController {
    pub fn new() -> Self {
        Self {
            service_running: false,
            budget: FgBudget::new(0, DEFAULT_BUDGET_MS),
            throttle: ProgressThrottle::new(),
            last_active_count: 0,
            budget_exhausted_latch: false,
            budget_started: false,
            prev_has_active: false,
            last_fg_failed: false,
            last_start_attempt_ms: None,
            prev_in_foreground: true,
            last_notif_state: None,
        }
    }

    pub fn reset(&mut self) {
        self.service_running = false;
        self.budget_exhausted_latch = false;
        self.budget_started = false;
        self.prev_has_active = false;
        self.last_fg_failed = false;
        self.last_active_count = 0;
        self.last_start_attempt_ms = None;
        self.last_notif_state = None;
    }

    pub fn step(
        &mut self,
        now_ms: u64,
        input: &TransferFgInput,
        backend: &mut impl TransferFgBackend,
    ) -> TransferFgOutcome {
        let mut out = TransferFgOutcome::default();

        let foreground_edge = input.in_foreground && !self.prev_in_foreground;
        self.prev_in_foreground = input.in_foreground;
        if foreground_edge {
            self.budget.reset(now_ms);
            self.budget_exhausted_latch = false;
        }

        if !input.has_active_tasks {
            if self.service_running {
                backend.stop();
                self.service_running = false;
            }
            self.last_fg_failed = false;
            self.last_active_count = 0;
            self.prev_has_active = false;
            self.budget_started = false;
            self.last_start_attempt_ms = None;
            self.budget_exhausted_latch = false;
            self.last_notif_state = Some((input.session_gen, false));
            return out;
        }

        if !self.budget_started || !self.prev_has_active {
            self.budget.reset(now_ms);
            self.budget_exhausted_latch = false;
            self.budget_started = true;
        }
        self.prev_has_active = true;

        if !self.budget_exhausted_latch && self.budget.should_proactive_stop(now_ms, true) {
            self.budget_exhausted_latch = true;
            if self.service_running {
                backend.stop();
                self.service_running = false;
            }
            self.last_fg_failed = false;
            self.last_active_count = input.active_count;
            out.budget_stopped = true;
            out.fg_unavailable_active = false;
            return out;
        }
        if self.budget_exhausted_latch {
            if self.service_running {
                backend.stop();
                self.service_running = false;
            }
            self.last_fg_failed = false;
            out.fg_unavailable_active = false;
            return out;
        }

        // Optional POST_NOTIFICATIONS hint: once per session / permission edge,
        // never blocks starting the service or transferring bytes.
        if input.notifications_permission_needed {
            let already = matches!(
                self.last_notif_state,
                Some((hint_gen, true)) if hint_gen == input.session_gen
            );
            if !already {
                out.show_notif_perm_hint = true;
            }
        }
        self.last_notif_state = Some((input.session_gen, input.notifications_permission_needed));

        let (p, m, _) = clamp_progress(input.progress, input.max);
        let p32 = p.clamp(0, i64::from(i32::MAX)) as i32;
        let m32 = m.clamp(0, i64::from(i32::MAX)) as i32;
        let count_changed = input.active_count != self.last_active_count;
        self.last_active_count = input.active_count;

        if self.service_running {
            if self.throttle.should_emit(now_ms, p, m, count_changed) {
                let (title, body) = fg_notification_texts(input.zh, input.active_count, p, m);
                if backend.update(&title, &body, p32, m32) {
                    self.last_fg_failed = false;
                } else {
                    self.service_running = false;
                    self.last_fg_failed = true;
                    self.last_start_attempt_ms = Some(now_ms);
                }
            }
        } else if input.in_foreground {
            // New `start` is ONLY attempted in the foreground. Retries after a
            // failed start are spaced at least `MIN_NOTIFY_INTERVAL_MS` apart.
            let retry_due = self
                .last_start_attempt_ms
                .is_none_or(|last| now_ms.saturating_sub(last) >= MIN_NOTIFY_INTERVAL_MS);
            if retry_due && self.throttle.should_emit(now_ms, p, m, true) {
                self.last_start_attempt_ms = Some(now_ms);
                backend.set_channel_name(fg_channel_name(input.zh));
                let (title, body) = fg_notification_texts(input.zh, input.active_count, p, m);
                if backend.start(&title, &body, p32, m32) {
                    self.service_running = true;
                    self.last_fg_failed = false;
                } else {
                    self.service_running = false;
                    self.last_fg_failed = true;
                }
            }
        }

        out.fg_unavailable_active = input.has_active_tasks && self.last_fg_failed;
        out
    }

    pub fn stop_now(&mut self, backend: &mut impl TransferFgBackend) {
        backend.stop();
        self.reset();
    }
}

/// Apply pure `step` outcomes to the app's `NoticeQueue` (testable without JNI):
/// - `budget_stopped` -> `TransferTimeoutWarning` Warning keyed `"transfer-fg-budget"`,
///   action `OpenTransferList`, upserted under the same key (never stacks).
/// - `fg_unavailable_active` -> condition-synced `TransferFgUnavailable` Warning
///   keyed `"fg-unavailable"`, removed immediately when the condition clears.
/// - `show_notif_perm_hint` -> Info `NotificationPermOptional` keyed
///   `"notification-perm-optional"`, action `RequestNotifications`.
pub fn apply_outcome_to_notices(
    outcome: &TransferFgOutcome,
    queue: &mut crate::notices::NoticeQueue,
    session_gen: u64,
    now: std::time::Instant,
) {
    use crate::notices::{NoticeAction, NoticeCode, NoticeLevel};
    use std::time::Duration;

    if outcome.budget_stopped {
        queue.upsert_at(
            now,
            FG_BUDGET_KEY,
            NoticeLevel::Warning,
            NoticeCode::TransferTimeoutWarning,
            None,
            Some(Duration::from_secs(120)),
            true,
            session_gen,
            Some(NoticeAction::OpenTransferList),
        );
    }
    queue.sync_condition(
        now,
        FG_UNAVAILABLE_KEY,
        outcome.fg_unavailable_active,
        NoticeLevel::Warning,
        NoticeCode::TransferFgUnavailable,
        None,
        None,
        true,
        session_gen,
        Some(NoticeAction::OpenTransferList),
    );
    if outcome.show_notif_perm_hint {
        queue.upsert_at(
            now,
            NOTIF_PERM_OPTIONAL_KEY,
            NoticeLevel::Info,
            NoticeCode::NotificationPermOptional,
            None,
            Some(Duration::from_secs(20)),
            false,
            session_gen,
            Some(NoticeAction::RequestNotifications),
        );
    }
}

pub struct AndroidTransferFgBackend {
    pub vm: *mut std::ffi::c_void,
}

#[cfg(target_os = "android")]
static TRANSFER_SERVICE_CLASS: std::sync::OnceLock<
    jni::objects::Global<jni::objects::JClass<'static>>,
> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
static TRANSFER_SERVICE_LOADER: std::sync::OnceLock<
    jni::objects::Global<jni::objects::JObject<'static>>,
> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
fn clear_jni_exception(env: &mut jni::Env<'_>) {
    if env.exception_check() {
        env.exception_clear();
    }
}

/// Load `TransferService` once and cache its `Global<JClass>`: prefer the
/// Activity's PathClassLoader (root `classes.dex` shares the runtime instance),
/// fall back once to a single process-wide `InMemoryDexClassLoader`.
#[cfg(target_os = "android")]
fn transfer_service_class(
    env: &mut jni::Env<'_>,
    activity: &jni::objects::JObject<'_>,
) -> jni::errors::Result<&'static jni::objects::Global<jni::objects::JClass<'static>>> {
    use jni::objects::{Global, JClass, JObject, JValue};
    use jni::{jni_sig, jni_str};

    if let Some(g) = TRANSFER_SERVICE_CLASS.get() {
        return Ok(g);
    }
    let name = env.new_string(concat!(env!("ANDROID_PACKAGE"), ".TransferService"))?;
    let mut found_class: Option<JClass<'_>> = None;
    if let Ok(loader_val) = env.call_method(
        activity,
        jni_str!("getClassLoader"),
        jni_sig!("()Ljava/lang/ClassLoader;"),
        &[],
    ) && let Ok(loader_obj) = loader_val.l()
        && !loader_obj.is_null()
        && let Ok(found) = env.call_method(
            &loader_obj,
            jni_str!("loadClass"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
            &[JValue::Object(&name)],
        )
        && let Ok(cls_obj) = found.l()
        && !cls_obj.is_null()
        && let Ok(cls) = env.cast_local::<JClass>(cls_obj)
    {
        found_class = Some(cls);
    }
    clear_jni_exception(env);

    let class_local = match found_class {
        Some(c) => c,
        None => {
            let loader_g: &'static Global<JObject<'static>> =
                if let Some(g) = TRANSFER_SERVICE_LOADER.get() {
                    g
                } else {
                    let dex = env.byte_array_from_slice(include_bytes!(concat!(
                        env!("OUT_DIR"),
                        "/classes.dex"
                    )))?;
                    let buffer = env
                        .call_static_method(
                            jni_str!("java/nio/ByteBuffer"),
                            jni_str!("wrap"),
                            jni_sig!("([B)Ljava/nio/ByteBuffer;"),
                            &[JValue::Object(&dex)],
                        )?
                        .l()?;
                    let parent = env
                        .call_method(
                            activity,
                            jni_str!("getClassLoader"),
                            jni_sig!("()Ljava/lang/ClassLoader;"),
                            &[],
                        )?
                        .l()?;
                    let dex_loader = env.new_object(
                        jni_str!("dalvik/system/InMemoryDexClassLoader"),
                        jni_sig!("(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V"),
                        &[JValue::Object(&buffer), JValue::Object(&parent)],
                    )?;
                    let lg: Global<JObject<'static>> = env.new_global_ref(&dex_loader)?;
                    let _ = TRANSFER_SERVICE_LOADER.set(lg);
                    TRANSFER_SERVICE_LOADER.get().expect("loader cached")
                };
            let cls_obj = env
                .call_method(
                    loader_g,
                    jni_str!("loadClass"),
                    jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                    &[JValue::Object(&name)],
                )?
                .l()?;
            env.cast_local::<JClass>(cls_obj)?
        }
    };
    let class_g: Global<JClass<'static>> = env.new_global_ref(&class_local)?;
    let _ = TRANSFER_SERVICE_CLASS.set(class_g);
    Ok(TRANSFER_SERVICE_CLASS.get().expect("service class cached"))
}

#[cfg(target_os = "android")]
fn call_service_static(
    vm_ptr: *mut std::ffi::c_void,
    method: &'static str,
    sig: &'static str,
    title: Option<&str>,
    body: Option<&str>,
    progress: i32,
    max: i32,
    channel: Option<&str>,
) -> bool {
    use jni::objects::{JObject, JValue};
    use jni::{jni_sig, jni_str};

    let res = crate::intent::with_activity(vm_ptr, |env, activity| {
        let call = (|| -> jni::errors::Result<bool> {
            let class_g = transfer_service_class(env, activity)?;
            let title_s = match title {
                Some(t) => Some(env.new_string(t)?),
                None => None,
            };
            let body_s = match body {
                Some(b) => Some(env.new_string(b)?),
                None => None,
            };
            let channel_s = match channel {
                Some(c) => Some(env.new_string(c)?),
                None => None,
            };
            let context: &JObject<'_> = activity;
            match method {
                "setChannelName" => {
                    let ch = channel_s.expect("channel string");
                    env.call_static_method(
                        class_g,
                        jni_str!("setChannelName"),
                        jni_sig!("(Ljava/lang/String;)V"),
                        &[JValue::Object(&ch)],
                    )?;
                    Ok(true)
                }
                "start" | "update" => {
                    let t = title_s.expect("title string");
                    let b = body_s.expect("body string");
                    let mname = if method == "start" {
                        jni_str!("start")
                    } else {
                        jni_str!("update")
                    };
                    Ok(env
                        .call_static_method(
                            class_g,
                            mname,
                            if method == "start" {
                                jni_sig!("(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;II)Z")
                            } else {
                                jni_sig!("(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;II)Z")
                            },
                            &[
                                JValue::Object(context),
                                JValue::Object(&t),
                                JValue::Object(&b),
                                JValue::Int(progress),
                                JValue::Int(max),
                            ],
                        )?
                        .z()?)
                }
                "stop" => Ok(env
                    .call_static_method(
                        class_g,
                        jni_str!("stop"),
                        jni_sig!("(Landroid/content/Context;)Z"),
                        &[JValue::Object(context)],
                    )?
                    .z()?),
                _ => Ok(false),
            }
        })();
        if call.is_err() {
            clear_jni_exception(env);
        }
        let _ = sig;
        call
    });
    res.unwrap_or(false)
}

impl TransferFgBackend for AndroidTransferFgBackend {
    fn set_channel_name(&mut self, name: &str) {
        #[cfg(target_os = "android")]
        {
            let _ = call_service_static(
                self.vm,
                "setChannelName",
                "set",
                None,
                None,
                0,
                0,
                Some(name),
            );
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = (self.vm, name);
        }
    }

    fn start(&mut self, title: &str, body: &str, progress: i32, max: i32) -> bool {
        #[cfg(target_os = "android")]
        {
            call_service_static(
                self.vm,
                "start",
                "start",
                Some(title),
                Some(body),
                progress,
                max,
                None,
            )
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = (self.vm, title, body, progress, max);
            true
        }
    }

    fn update(&mut self, title: &str, body: &str, progress: i32, max: i32) -> bool {
        #[cfg(target_os = "android")]
        {
            call_service_static(
                self.vm,
                "update",
                "update",
                Some(title),
                Some(body),
                progress,
                max,
                None,
            )
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = (self.vm, title, body, progress, max);
            true
        }
    }

    fn stop(&mut self) -> bool {
        #[cfg(target_os = "android")]
        {
            call_service_static(self.vm, "stop", "stop", None, None, 0, 0, None)
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = self.vm;
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Call {
        SetChannel(String),
        Start(i32, i32),
        Update(i32, i32),
        Stop,
    }

    #[derive(Default)]
    struct FakeBackend {
        calls: Vec<Call>,
        fail_start: bool,
        fail_update: bool,
        fail_stop: bool,
    }

    impl FakeBackend {
        fn starts(&self) -> usize {
            self.calls
                .iter()
                .filter(|c| matches!(c, Call::Start(..)))
                .count()
        }
        fn updates(&self) -> usize {
            self.calls
                .iter()
                .filter(|c| matches!(c, Call::Update(..)))
                .count()
        }
        fn stops(&self) -> usize {
            self.calls
                .iter()
                .filter(|c| matches!(c, Call::Stop))
                .count()
        }
    }

    impl TransferFgBackend for FakeBackend {
        fn set_channel_name(&mut self, name: &str) {
            self.calls.push(Call::SetChannel(name.to_owned()));
        }
        fn start(&mut self, _t: &str, _b: &str, p: i32, m: i32) -> bool {
            self.calls.push(Call::Start(p, m));
            !self.fail_start
        }
        fn update(&mut self, _t: &str, _b: &str, p: i32, m: i32) -> bool {
            self.calls.push(Call::Update(p, m));
            !self.fail_update
        }
        fn stop(&mut self) -> bool {
            self.calls.push(Call::Stop);
            !self.fail_stop
        }
    }

    fn input(active: usize, p: i64, m: i64, fg: bool) -> TransferFgInput {
        TransferFgInput {
            has_active_tasks: active > 0,
            active_count: active,
            progress: p,
            max: m,
            in_foreground: fg,
            session_gen: 7,
            notifications_permission_needed: false,
            zh: true,
        }
    }

    #[test]
    fn scenario_1_foreground_start_once_and_progress_throttled_with_force() {
        let mut c = TransferFgController::new();
        let mut b = FakeBackend::default();
        let o = c.step(0, &input(2, 0, 100, true), &mut b);
        assert_eq!(o, TransferFgOutcome::default());
        assert!(c.service_running);
        assert_eq!(b.starts(), 1);
        assert_eq!(
            b.calls[0],
            Call::SetChannel("文件传输".to_owned()),
            "channel name set before start"
        );
        assert_eq!(b.calls[1], Call::Start(0, 100));

        c.step(500, &input(2, 20, 100, true), &mut b);
        assert_eq!(b.updates(), 0, "progress change inside 1s is throttled");
        c.step(1200, &input(2, 40, 100, true), &mut b);
        assert_eq!(b.updates(), 1, "progress change after 1s updates");
        assert_eq!(b.starts(), 1, "running service is not started again");

        c.step(1300, &input(3, 41, 100, true), &mut b);
        assert_eq!(
            b.updates(),
            2,
            "active task count change forces immediate update"
        );
        // English locale channel + text.
        let mut c2 = TransferFgController::new();
        let mut b2 = FakeBackend::default();
        let mut en = input(1, 0, 0, true);
        en.zh = false;
        c2.step(0, &en, &mut b2);
        assert_eq!(b2.calls[0], Call::SetChannel("File transfers".to_owned()));
    }

    #[test]
    fn scenario_2_idle_stops_once_and_is_idempotent() {
        let mut c = TransferFgController::new();
        let mut b = FakeBackend::default();
        c.step(0, &input(1, 0, 10, true), &mut b);
        assert!(c.service_running);
        c.step(100, &input(0, 0, 0, true), &mut b);
        assert!(!c.service_running);
        assert_eq!(b.stops(), 1);
        for t in [200, 300, 2000] {
            let o = c.step(t, &input(0, 0, 0, true), &mut b);
            assert!(!o.fg_unavailable_active);
        }
        assert_eq!(b.stops(), 1, "stop is not spammed once service stopped");
    }

    #[test]
    fn scenario_3_background_never_starts_new_service_but_running_updates() {
        let mut c = TransferFgController::new();
        let mut b = FakeBackend::default();
        c.step(0, &input(2, 0, 100, false), &mut b);
        assert_eq!(b.starts(), 0, "background task must not start FGS");
        assert!(!c.service_running);

        // Already-running service moves to background: updates still allowed.
        c.step(1000, &input(2, 0, 100, true), &mut b);
        assert_eq!(b.starts(), 1);
        b.calls.clear();
        c.step(2500, &input(2, 50, 100, false), &mut b);
        assert_eq!(b.starts(), 0);
        assert_eq!(b.updates(), 1);

        // If update fails in background, no new start is attempted there.
        b.fail_update = true;
        c.step(4000, &input(2, 70, 100, false), &mut b);
        assert!(!c.service_running);
        b.calls.clear();
        c.step(6000, &input(2, 80, 100, false), &mut b);
        assert_eq!(b.starts(), 0);
        assert_eq!(b.updates(), 0);
    }

    #[test]
    fn scenario_4_start_failure_keeps_transfer_and_clears_notice_on_recovery() {
        let mut c = TransferFgController::new();
        let mut b = FakeBackend {
            fail_start: true,
            ..Default::default()
        };
        let o1 = c.step(0, &input(2, 0, 100, true), &mut b);
        assert!(o1.fg_unavailable_active);
        assert!(!c.service_running);
        assert_eq!(b.starts(), 1);

        // Failure does not touch task inputs and retries are rate-limited (no JNI spam).
        let mut cur = input(2, 5, 100, true);
        let o2 = c.step(200, &cur, &mut b);
        assert!(o2.fg_unavailable_active);
        assert_eq!(b.starts(), 1);
        assert_eq!(cur.progress, 5, "scheduler never mutates task progress");

        // Recovery once retry window elapses and backend accepts start.
        b.fail_start = false;
        cur.progress = 10;
        let o3 = c.step(1100, &cur, &mut b);
        assert!(!o3.fg_unavailable_active);
        assert!(c.service_running);
        assert_eq!(b.starts(), 2);

        // Once running, a failed update also surfaces the unavailable condition.
        b.fail_update = true;
        let o4 = c.step(2300, &input(2, 50, 100, true), &mut b);
        assert!(o4.fg_unavailable_active);
        assert!(!c.service_running);
    }

    #[test]
    fn scenario_5_budget_proactive_stop_once_and_foreground_resets_window() {
        let mut c = TransferFgController::new();
        let mut b = FakeBackend::default();
        c.step(0, &input(1, 0, 100, true), &mut b);
        c.step(DEFAULT_BUDGET_MS - 1, &input(1, 1, 100, false), &mut b);
        assert!(c.service_running);
        assert_eq!(b.stops(), 0);

        let o = c.step(DEFAULT_BUDGET_MS, &input(1, 2, 100, false), &mut b);
        assert!(o.budget_stopped);
        assert!(!c.service_running);
        assert_eq!(b.stops(), 1);

        // Background with still-active tasks does NOT restart after budget stop.
        for dt in [10, 5000, 60_000] {
            let o2 = c.step(DEFAULT_BUDGET_MS + dt, &input(1, 3, 100, false), &mut b);
            assert!(!o2.budget_stopped);
            assert_eq!(b.starts(), 1);
        }
        assert_eq!(b.stops(), 1);

        // Returning to foreground resets the rolling window guard.
        let o3 = c.step(DEFAULT_BUDGET_MS + 70_000, &input(1, 4, 100, true), &mut b);
        assert!(!o3.budget_stopped);
        assert_eq!(b.starts(), 2);
        assert!(c.service_running);
    }

    #[test]
    fn scenario_6_notification_permission_hint_once_and_never_blocks_start() {
        let mut c = TransferFgController::new();
        let mut b = FakeBackend::default();
        let mut inp = input(1, 0, 100, true);
        inp.notifications_permission_needed = true;
        let o1 = c.step(0, &inp, &mut b);
        assert!(o1.show_notif_perm_hint);
        assert!(
            c.service_running,
            "permission denial never blocks FGS start"
        );
        assert_eq!(b.starts(), 1);

        for t in [10, 500, 1500, 10_000] {
            let o = c.step(t, &inp, &mut b);
            assert!(!o.show_notif_perm_hint, "same session+state reminds once");
        }
        // Permission state toggles false then true -> remind once more.
        inp.notifications_permission_needed = false;
        assert!(!c.step(11_000, &inp, &mut b).show_notif_perm_hint);
        inp.notifications_permission_needed = true;
        assert!(c.step(11_100, &inp, &mut b).show_notif_perm_hint);
        // New session -> remind again.
        inp.session_gen = 8;
        assert!(c.step(11_200, &inp, &mut b).show_notif_perm_hint);
        // Locale-specific strings never panic and include counts.
        let (t_zh, _) = fg_notification_texts(true, 3, 1, 4);
        assert!(t_zh.contains('3'));
        let (t_en, _) = fg_notification_texts(false, 3, 1, 4);
        assert!(t_en.contains('3'));
    }

    #[test]
    fn progress_values_are_clamped_for_java_ints() {
        let mut c = TransferFgController::new();
        let mut b = FakeBackend::default();
        c.step(0, &input(1, -50, -10, true), &mut b);
        assert_eq!(b.calls[1], Call::Start(0, 0));
        let mut c2 = TransferFgController::new();
        let mut b2 = FakeBackend::default();
        c2.step(0, &input(1, i64::MAX, i64::MAX, true), &mut b2);
        assert_eq!(b2.calls[1], Call::Start(i32::MAX, i32::MAX));
    }
}
