//! W-14 P4 TalkBack accessibility bridge: pure routing/filtering logic plus a
//! thin JNI wrapper around `cool.cnb.yonder.A11yOverlayView`.
//!
//! Pure helpers live at the top without `cfg` so host tests exercise the exact
//! production rules. JNI methods exist on all platforms (`A11yBridge` methods
//! are no-op stubs off Android) so non-test reachability and `dead_code` stay
//! clean on both `cargo check` and `cargo apk build`.

use std::collections::VecDeque;
use std::time::Instant;

use crate::a11y_core::CustomAction;

/// Per-virtual-node routing entry used when draining `pollActions` lines.
#[derive(Clone, Debug)]
pub struct A11yTarget {
    pub key_hash: u64,
    pub native_key: Option<String>,
    pub custom_actions: Vec<i32>,
    pub is_picture: bool,
}

/// Convert widget point bounds into Android screen physical-pixel bounds.
/// `[left, top, right, bottom]`, clamped so `right >= left` and `bottom >= top`.
pub fn bounds_to_screen_px(rect: [f32; 4], ppp: f32, origin_px: [f32; 2]) -> [f32; 4] {
    let scale = if ppp.is_finite() && ppp > 0.0 {
        ppp
    } else {
        1.0
    };
    let ox = if origin_px[0].is_finite() {
        origin_px[0]
    } else {
        0.0
    };
    let oy = if origin_px[1].is_finite() {
        origin_px[1]
    } else {
        0.0
    };
    let l = rect[0] * scale + ox;
    let t = rect[1] * scale + oy;
    let r = rect[2] * scale + ox;
    let b = rect[3] * scale + oy;
    let (l, r) = if l <= r { (l, r) } else { (r, l) };
    let (t, b) = if t <= b { (t, b) } else { (b, t) };
    [l, t, r, b]
}

/// Strip the widget-type suffix word from any label so TalkBack does not
/// announce redundant widget type names; falls back to `fallback` when empty.
pub fn sanitize_a11y_label(raw: &str, fallback: &str) -> String {
    let cleaned = raw.replace("按钮", "");
    let trimmed = cleaned.trim();
    if !trimmed.is_empty() {
        return trimmed.to_owned();
    }
    let fb = fallback.replace("按钮", "");
    let fb_trim = fb.trim();
    if fb_trim.is_empty() {
        "Action".to_owned()
    } else {
        fb_trim.to_owned()
    }
}

/// Static label for `setCustomActionLabels` (Keyboard uses the show label there).
pub fn static_custom_action_label(lang: crate::i18n::Lang, action: CustomAction) -> &'static str {
    crate::ui::viewer::a11y_custom_action_label(lang, action, false)
}

/// 13 tab-separated `"<customActionId>\t<label>"` rows for Java `setCustomActionLabels`.
pub fn custom_action_entries(lang: crate::i18n::Lang) -> Vec<String> {
    CustomAction::ALL
        .iter()
        .copied()
        .map(|a| format!("{}\t{}", a.action_id(), static_custom_action_label(lang, a)))
        .collect()
}

/// Input-side remote action gate: requires Holding + granted + not input-blocked + no modal.
pub fn remote_input_actions_allowed(
    control_present: bool,
    holding: bool,
    granted: bool,
    input_blocked: bool,
    modal_open: bool,
) -> bool {
    control_present && holding && granted && !input_blocked && !modal_open
}

/// Per-action availability for picture custom actions and panel gating.
pub fn custom_action_availability(
    action: CustomAction,
    in_viewer: bool,
    remote_input_ok: bool,
    zoomed: bool,
) -> bool {
    match action {
        CustomAction::ZoomIn
        | CustomAction::ZoomOut
        | CustomAction::ZoomReset
        | CustomAction::Keyboard => in_viewer,
        CustomAction::PanLeft
        | CustomAction::PanRight
        | CustomAction::PanUp
        | CustomAction::PanDown => in_viewer && zoomed,
        CustomAction::LeftClick
        | CustomAction::RightClick
        | CustomAction::DoubleClick
        | CustomAction::Escape
        | CustomAction::Tab => in_viewer && remote_input_ok,
    }
}

/// Filtered custom action ids attached to the picture virtual node.
pub fn picture_custom_action_ids(in_viewer: bool, remote_input_ok: bool, zoomed: bool) -> Vec<i32> {
    CustomAction::ALL
        .iter()
        .copied()
        .filter(|&a| custom_action_availability(a, in_viewer, remote_input_ok, zoomed))
        .map(CustomAction::action_id)
        .collect()
}

/// Pure decision for pushing snapshots to Java: dedup by digest while enabled;
/// when disabled, push empty once iff a non-empty tree was previously pushed.
pub fn should_push_nodes(
    a11y_enabled: bool,
    last_digest: Option<u64>,
    digest: u64,
    pushed_nonempty: bool,
) -> bool {
    if a11y_enabled {
        last_digest != Some(digest)
    } else {
        pushed_nonempty
    }
}

/// Skip virtual nodes that duplicate a currently visible native `EditText` or
/// have no positive area.
pub fn should_skip_virtual_node(is_native_visible_field: bool, has_positive_area: bool) -> bool {
    is_native_visible_field || !has_positive_area
}

/// Complete down+up click pair on `button` at the current remote cursor.
pub fn single_click_batch(button: u32) -> Vec<crate::ui::gesture::Action> {
    use crate::ui::gesture::Action;
    vec![
        Action::Button { button, down: true },
        Action::Button {
            button,
            down: false,
        },
    ]
}

/// Delayed batches for the second click of a double-click. Only complete
/// down+up pairs are queued, so clearing never leaves a held remote button.
#[derive(Default, Debug)]
pub struct PendingTimedActions {
    queue: VecDeque<(Instant, Vec<crate::ui::gesture::Action>)>,
}

impl PendingTimedActions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn schedule(&mut self, at: Instant, actions: Vec<crate::ui::gesture::Action>) {
        // Keep sorted by due time so pop_due pops all due batches in time order.
        let pos = self
            .queue
            .iter()
            .position(|(t, _)| *t > at)
            .unwrap_or(self.queue.len());
        self.queue.insert(pos, (at, actions));
    }

    pub fn pop_due(&mut self, now: Instant) -> Vec<Vec<crate::ui::gesture::Action>> {
        let mut out = Vec::new();
        while let Some((due, _)) = self.queue.front() {
            if *due <= now {
                if let Some((_, batch)) = self.queue.pop_front() {
                    out.push(batch);
                }
            } else {
                break;
            }
        }
        out
    }

    pub fn next_due(&self) -> Option<Instant> {
        self.queue.front().map(|(t, _)| *t)
    }

    pub fn clear(&mut self) {
        self.queue.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.queue.len()
    }
}

// ---------------------------------------------------------------------------
// Android JNI bridge (single cached JClass so static flags are never split)
// ---------------------------------------------------------------------------

#[cfg(target_os = "android")]
mod imp {
    use super::*;
    use jni::objects::{Global, JClass, JObject, JObjectArray, JString, JValue};
    use jni::{JavaVM, jni_sig, jni_str};

    static A11Y_CLASS: std::sync::OnceLock<Global<JClass<'static>>> = std::sync::OnceLock::new();
    static A11Y_LOADER: std::sync::OnceLock<Global<JObject<'static>>> = std::sync::OnceLock::new();

    fn clear_jni_exception(env: &mut jni::Env<'_>) {
        if env.exception_check() {
            env.exception_clear();
        }
    }

    fn a11y_view_class(
        env: &mut jni::Env<'_>,
        activity: &JObject<'_>,
    ) -> jni::errors::Result<&'static Global<JClass<'static>>> {
        if let Some(g) = A11Y_CLASS.get() {
            return Ok(g);
        }
        let name = env.new_string(concat!(env!("ANDROID_PACKAGE"), ".A11yOverlayView"))?;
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
                let loader_g: &'static Global<JObject<'static>> = if let Some(g) = A11Y_LOADER.get()
                {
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
                    let _ = A11Y_LOADER.set(lg);
                    A11Y_LOADER.get().expect("a11y loader cached")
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
        let _ = A11Y_CLASS.set(class_g);
        Ok(A11Y_CLASS.get().expect("a11y class cached"))
    }

    pub struct A11yBridge {
        vm: Option<JavaVM>,
        view: Option<Global<JObject<'static>>>,
        attached_to_content: bool,
        last_attach_attempt: Option<Instant>,
        last_origin_px: [f32; 2],
    }

    impl A11yBridge {
        pub(crate) fn new() -> Self {
            Self {
                vm: None,
                view: None,
                attached_to_content: false,
                last_attach_attempt: None,
                last_origin_px: [0.0, 0.0],
            }
        }

        fn with_env<R>(
            &self,
            f: impl FnOnce(&mut jni::Env<'_>) -> jni::errors::Result<R>,
        ) -> Option<R> {
            let vm = self.vm.as_ref()?;
            vm.attach_current_thread(|env| f(env)).ok()
        }

        pub(crate) fn ensure_attached(&mut self, vm_ptr: *mut std::ffi::c_void) -> bool {
            if self.attached_to_content && self.view.is_some() {
                return true;
            }
            let now = Instant::now();
            if self
                .last_attach_attempt
                .is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(1000))
            {
                return false;
            }
            self.last_attach_attempt = Some(now);

            if self.view.is_none() {
                let created = crate::intent::with_activity(
                    vm_ptr,
                    |env, activity| -> jni::errors::Result<(JavaVM, Global<JObject<'static>>)> {
                        let vm = env.get_java_vm()?;
                        let cls = a11y_view_class(env, activity)?;
                        let obj = env.new_object(
                            cls,
                            jni_sig!("(Landroid/app/Activity;)V"),
                            &[JValue::Object(activity)],
                        )?;
                        let g = env.new_global_ref(&obj)?;
                        Ok((vm, g))
                    },
                );
                if let Some((vm, g)) = created {
                    self.vm = Some(vm);
                    self.view = Some(g);
                } else {
                    log::warn!("a11y overlay view creation deferred (no activity)");
                    return false;
                }
            }

            let attached = self
                .view
                .as_ref()
                .and_then(|view| {
                    self.with_env(|env| {
                        env.call_method(
                            view.as_obj(),
                            jni_str!("attachToContent"),
                            jni_sig!("()Z"),
                            &[],
                        )?
                        .z()
                    })
                })
                .unwrap_or(false);
            if attached {
                self.attached_to_content = true;
            } else {
                log::warn!("a11y overlay attachToContent returned false; will retry");
            }
            attached
        }

        pub(crate) fn is_accessibility_enabled(&self) -> bool {
            let Some(cls) = A11Y_CLASS.get() else {
                return false;
            };
            self.with_env(|env| {
                env.call_static_method(
                    cls,
                    jni_str!("isAccessibilityEnabled"),
                    jni_sig!("()Z"),
                    &[],
                )?
                .z()
            })
            .unwrap_or(false)
        }

        pub(crate) fn is_touch_exploration_enabled(&self) -> bool {
            let Some(cls) = A11Y_CLASS.get() else {
                return false;
            };
            self.with_env(|env| {
                env.call_static_method(
                    cls,
                    jni_str!("isTouchExplorationEnabled"),
                    jni_sig!("()Z"),
                    &[],
                )?
                .z()
            })
            .unwrap_or(false)
        }

        pub(crate) fn poll_actions(&self) -> Vec<String> {
            let Some(view) = self.view.as_ref() else {
                return Vec::new();
            };
            let out = self.with_env(|env| {
                let obj = env
                    .call_method(
                        view.as_obj(),
                        jni_str!("pollActions"),
                        jni_sig!("()[Ljava/lang/String;"),
                        &[],
                    )?
                    .l()?;
                if obj.is_null() {
                    return Ok(Vec::new());
                }
                let arr = env.cast_local::<JObjectArray>(obj)?;
                let len = arr.len(env)?.min(512);
                let mut lines = Vec::with_capacity(len);
                for i in 0..len {
                    let line =
                        env.with_local_frame(16, |env| -> jni::errors::Result<Option<String>> {
                            let elem = arr.get_element(env, i)?;
                            if elem.is_null() {
                                return Ok(None);
                            }
                            let js = env.cast_local::<JString>(elem)?;
                            let s: String = js.try_to_string(env)?;
                            Ok(Some(s))
                        });
                    match line {
                        Ok(Some(s)) => lines.push(s),
                        Ok(None) => {}
                        Err(_) => clear_jni_exception(env),
                    }
                }
                Ok(lines)
            });
            out.unwrap_or_default()
        }

        pub(crate) fn update_nodes(&self, json: &str) {
            let Some(view) = self.view.as_ref() else {
                return;
            };
            let res = self.with_env(|env| {
                let jstr = env.new_string(json)?;
                env.call_method(
                    view.as_obj(),
                    jni_str!("updateNodes"),
                    jni_sig!("(Ljava/lang/String;)V"),
                    &[JValue::Object(&jstr)],
                )?;
                Ok(())
            });
            let _ = res;
        }

        pub(crate) fn set_custom_action_labels(&self, entries: &[String]) {
            let Some(view) = self.view.as_ref() else {
                return;
            };
            let res = self.with_env(|env| {
                let arr = env.new_object_array(
                    entries.len() as jni::sys::jsize,
                    jni_str!("java/lang/String"),
                    JObject::null(),
                )?;
                for (i, e) in entries.iter().enumerate() {
                    let js = env.new_string(e)?;
                    let jobj: &JObject<'_> = &js;
                    arr.set_element(env, i, jobj)?;
                }
                let arr_obj: &JObject<'_> = &arr;
                env.call_method(
                    view.as_obj(),
                    jni_str!("setCustomActionLabels"),
                    jni_sig!("([Ljava/lang/String;)V"),
                    &[JValue::Object(arr_obj)],
                )?;
                Ok(())
            });
            let _ = res;
        }

        pub(crate) fn announce(&self, text: &str) {
            if text.is_empty() {
                return;
            }
            let Some(view) = self.view.as_ref() else {
                return;
            };
            let res = self.with_env(|env| {
                let jstr = env.new_string(text)?;
                env.call_method(
                    view.as_obj(),
                    jni_str!("announce"),
                    jni_sig!("(Ljava/lang/String;)V"),
                    &[JValue::Object(&jstr)],
                )?;
                Ok(())
            });
            let _ = res;
        }

        pub(crate) fn screen_origin_px(&mut self) -> [f32; 2] {
            let Some(view) = self.view.as_ref() else {
                return self.last_origin_px;
            };
            let got = self.with_env(|env| {
                let arr = env.new_int_array(2)?;
                let arr_obj: &JObject<'_> = &arr;
                env.call_method(
                    view.as_obj(),
                    jni_str!("getLocationOnScreen"),
                    jni_sig!("([I)V"),
                    &[JValue::Object(arr_obj)],
                )?;
                let mut buf = [0i32; 2];
                if arr.len(env)? >= 2 {
                    arr.get_region(env, 0, &mut buf)?;
                    return Ok(Some([buf[0] as f32, buf[1] as f32]));
                }
                Ok(None)
            });
            match got {
                Some(Some(p)) => {
                    self.last_origin_px = p;
                    p
                }
                _ => self.last_origin_px,
            }
        }

        pub(crate) fn detach(&mut self) {
            if let Some(view) = self.view.take() {
                let _ = self.with_env(|env| {
                    env.call_method(view.as_obj(), jni_str!("detach"), jni_sig!("()V"), &[])?;
                    Ok(())
                });
            }
            self.attached_to_content = false;
        }
    }
}

#[cfg(target_os = "android")]
pub use imp::A11yBridge;

#[cfg(not(target_os = "android"))]
pub struct A11yBridge;

#[cfg(not(target_os = "android"))]
impl A11yBridge {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(crate) fn ensure_attached(&mut self, _vm_ptr: *mut std::ffi::c_void) -> bool {
        false
    }

    pub(crate) fn is_accessibility_enabled(&self) -> bool {
        false
    }

    pub(crate) fn is_touch_exploration_enabled(&self) -> bool {
        false
    }

    pub(crate) fn poll_actions(&self) -> Vec<String> {
        Vec::new()
    }

    pub(crate) fn update_nodes(&self, _json: &str) {}

    pub(crate) fn set_custom_action_labels(&self, _entries: &[String]) {}

    pub(crate) fn announce(&self, _text: &str) {}

    pub(crate) fn screen_origin_px(&mut self) -> [f32; 2] {
        [0.0, 0.0]
    }

    pub(crate) fn detach(&mut self) {}
}
