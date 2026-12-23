//! Soft-keyboard bridge for local egui text fields on Android.
//!
//! Local form fields use a small transparent `EditText` inside the main
//! Activity window (no Dialog and no custom bar). Its `inputType` is plain
//! `TYPE_CLASS_TEXT` so third-party IMEs and clipboard paste always work and
//! OEM secure keyboards never hijack the field. egui handles the text events
//! itself, including preedit underlines, selection, masking and scrolling.
//!
//! Events from Java arrive as newline-delimited strings with Base64 text
//! payloads; parsing and conversion are pure functions tested on the host.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use egui::{Event, ImeEvent, Key, Modifiers};
use std::ops::Range;

use crate::intent::Native;

const LONG_TOUCH_KEY: &str = "yonder_field_long_touch";
const RECT_KEY_SALT: &str = "yonder_field_rect";

fn rect_key(id: egui::Id) -> egui::Id {
    id.with(RECT_KEY_SALT)
}

/// Record a local TextEdit's rectangle (for anchoring the paste bubble) and
/// its long-press gesture. Called by each local field's draw site.
pub fn note_response(ctx: &egui::Context, response: &egui::Response) {
    ctx.data_mut(|d| d.insert_temp(rect_key(response.id), response.rect));
    if response.long_touched() || response.secondary_clicked() {
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(LONG_TOUCH_KEY), Some(response.id)));
        ctx.request_repaint();
    }
}

/// Message decoded from the Java FieldIme line protocol.
#[derive(Clone, Debug, PartialEq)]
enum FieldMsg {
    Closed,
    BackClosed,
    Enter,
    Backspace,
    DeleteSurrounding {
        before: usize,
        after: usize,
    },
    Commit(String),
    Paste(String),
    Preedit {
        text: String,
        active: Option<Range<usize>>,
    },
    PreeditClear,
    NamedKey(Key),
}

fn single_line(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

fn decode_b64(s: &str) -> Option<String> {
    let bytes = B64.decode(s).ok()?;
    String::from_utf8(bytes).ok()
}

fn parse_message(line: &str) -> Option<FieldMsg> {
    let line = line.trim_end_matches('\r');
    match line {
        "closed" => return Some(FieldMsg::Closed),
        "back_closed" => return Some(FieldMsg::BackClosed),
        "enter" => return Some(FieldMsg::Enter),
        "pre_clear" => return Some(FieldMsg::PreeditClear),
        _ => {}
    }
    if let Some(rest) = line.strip_prefix("text:") {
        let text = decode_b64(rest)?;
        return Some(FieldMsg::Commit(single_line(&text)));
    }
    if let Some(rest) = line.strip_prefix("paste:") {
        let text = decode_b64(rest)?;
        return Some(FieldMsg::Paste(text));
    }
    if let Some(rest) = line.strip_prefix("pre:") {
        // Base64 never contains ':', so splitting from the right is exact.
        let (head, end_s) = rest.rsplit_once(':')?;
        let (b64_text, start_s) = head.rsplit_once(':')?;
        let start: isize = start_s.parse().ok()?;
        let end: isize = end_s.parse().ok()?;
        let text = single_line(&decode_b64(b64_text)?);
        let len = text.chars().count();
        let active = if start >= 0 && end >= start && (end as usize) <= len {
            Some((start as usize)..(end as usize))
        } else {
            None
        };
        return Some(FieldMsg::Preedit { text, active });
    }
    if let Some(rest) = line.strip_prefix("del:") {
        let (b_s, a_s) = rest.split_once(':')?;
        let before: usize = b_s.parse().ok()?;
        let after: usize = a_s.parse().ok()?;
        if before == 1 && after == 0 {
            return Some(FieldMsg::Backspace);
        }
        return Some(FieldMsg::DeleteSurrounding {
            before: before.min(4096),
            after: after.min(4096),
        });
    }
    if let Some(name) = line.strip_prefix("key:") {
        let key = match name {
            "ArrowLeft" => Key::ArrowLeft,
            "ArrowRight" => Key::ArrowRight,
            "ArrowUp" => Key::ArrowUp,
            "ArrowDown" => Key::ArrowDown,
            "Home" => Key::Home,
            "End" => Key::End,
            _ => return None,
        };
        return Some(FieldMsg::NamedKey(key));
    }
    None
}

fn key_press(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn msg_to_event(msg: &FieldMsg) -> Option<Event> {
    match msg {
        FieldMsg::Closed | FieldMsg::BackClosed => None,
        FieldMsg::Enter => Some(key_press(Key::Enter, Modifiers::NONE)),
        FieldMsg::Backspace => Some(key_press(Key::Backspace, Modifiers::NONE)),
        FieldMsg::DeleteSurrounding { before, after } => {
            if *before == 0 && *after == 0 {
                None
            } else {
                Some(Event::Ime(ImeEvent::DeleteSurrounding {
                    before_chars: *before,
                    after_chars: *after,
                }))
            }
        }
        FieldMsg::Commit(text) => {
            if text.is_empty() {
                None
            } else {
                Some(Event::Ime(ImeEvent::Commit(text.clone())))
            }
        }
        FieldMsg::Paste(text) => {
            if text.is_empty() {
                None
            } else {
                Some(Event::Paste(text.clone()))
            }
        }
        FieldMsg::Preedit { text, active } => Some(Event::Ime(ImeEvent::Preedit {
            text: text.clone(),
            active_range_chars: active.clone(),
        })),
        FieldMsg::PreeditClear => Some(Event::Ime(ImeEvent::Commit(String::new()))),
        FieldMsg::NamedKey(key) => Some(key_press(*key, Modifiers::NONE)),
    }
}

/// Why the local IME session closed during a polled batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseReason {
    None,
    Focus,
    Back,
}

/// Batches a raw newline-joined poll string into egui events.
/// Returns `(events, close_reason)` — events before "closed"/"back_closed" are kept,
/// anything after a close notification belongs to an already dead session.
fn events_from_batch(raw: &str) -> (Vec<Event>, CloseReason) {
    let mut events = Vec::new();
    for line in raw.lines() {
        if line.is_empty() {
            continue;
        }
        let Some(msg) = parse_message(line) else {
            continue;
        };
        match msg {
            FieldMsg::Closed => return (events, CloseReason::Focus),
            FieldMsg::BackClosed => return (events, CloseReason::Back),
            _ => {
                if let Some(ev) = msg_to_event(&msg) {
                    events.push(ev);
                }
            }
        }
    }
    (events, CloseReason::None)
}

/// Shrink a rectangle's bottom edge by `inset_points`, keeping a minimum
/// usable height of `120` points. Pure helper shared by layout and tests.
pub fn inset_bottom_rect(rect: egui::Rect, inset_points: f32) -> egui::Rect {
    let mut out = rect;
    if inset_points > 0.0 {
        out.max.y = (out.max.y - inset_points).max(out.min.y + 120.0);
    }
    out
}
/// Owns the Java bridge and per-field IME session state.
pub struct LocalIme {
    #[cfg(target_os = "android")]
    bridge: Option<android_bridge::Bridge>,
    active: Option<egui::Id>,
    paste_for: Option<egui::Id>,
    pending: Vec<Event>,
    last_cursor_px: (f32, f32),
    consumed_back: bool,
}

impl Default for LocalIme {
    fn default() -> Self {
        Self {
            #[cfg(target_os = "android")]
            bridge: None,
            active: None,
            paste_for: None,
            pending: Vec::new(),
            last_cursor_px: (0.0, 0.0),
            consumed_back: false,
        }
    }
}

impl LocalIme {
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Whether this frame's `poll_input` already handled a Back that closed the
    /// soft keyboard, so page Back handling must not navigate a second time.
    pub fn consumed_back_this_frame(&self) -> bool {
        self.consumed_back
    }

    #[cfg(test)]
    pub(crate) fn set_consumed_back_for_test(&mut self, value: bool) {
        self.consumed_back = value;
    }

    /// Whether the soft keyboard is currently visible (not merely focused once).
    pub fn keyboard_visible(&self) -> bool {
        #[cfg(target_os = "android")]
        {
            self.bridge.as_ref().is_some_and(|b| b.ime_visible())
        }
        #[cfg(not(target_os = "android"))]
        {
            self.is_active()
        }
    }

    /// Pixels of keyboard occlusion at the bottom of the window (0 when the
    /// window was already resized above the keyboard by Android).
    pub fn occlusion_points(&self, ctx: &egui::Context) -> f32 {
        if self.active.is_none() {
            return 0.0;
        }
        #[cfg(target_os = "android")]
        if let Some(bridge) = &self.bridge {
            let px = bridge.occlusion_bottom_px().max(0) as f32;
            let ppp = ctx.pixels_per_point().max(0.01);
            return px / ppp;
        }
        let _ = ctx;
        0.0
    }

    /// Start-of-UI pass: deliver Java IME messages into egui's input events
    /// before TextEdit widgets run so they are consumed in this same pass.
    pub fn poll_input(&mut self, ctx: &egui::Context, native: Native, remote_editor_open: bool) {
        self.consumed_back = false;
        if self.active.is_some() && !self.pending.is_empty() {
            let pending = std::mem::take(&mut self.pending);
            ctx.input_mut(|i| i.events.extend(pending));
        } else if self.active.is_none() {
            self.pending.clear();
        }

        if self.active.is_some() && remote_editor_open {
            self.stop(native, ctx, true);
            return;
        }

        #[cfg(target_os = "android")]
        if self.active.is_some() {
            if let Some(bridge) = &self.bridge {
                let raw = bridge.poll();
                if !raw.is_empty() {
                    let (events, close_reason) = events_from_batch(&raw);
                    if !events.is_empty() {
                        ctx.input_mut(|i| i.events.extend(events));
                    }
                    match close_reason {
                        CloseReason::None => {}
                        CloseReason::Focus => {
                            self.stop(native, ctx, true);
                            return;
                        }
                        CloseReason::Back => {
                            self.consumed_back = true;
                            self.stop(native, ctx, true);
                            return;
                        }
                    }
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(25));
        }
        #[cfg(not(target_os = "android"))]
        let _ = (native, ctx);
    }

    /// End-of-UI pass (after screens drew): read egui's IMEOutput cursor
    /// rect to position the Java anchor, show/hide keyboard on focus change,
    /// and render the long-press paste bubble.
    pub fn finish_frame(&mut self, ctx: &egui::Context, native: Native, remote_editor_open: bool) {
        let ime = if remote_editor_open {
            None
        } else {
            ctx.output(|o| o.ime.clone())
        };

        #[cfg(target_os = "android")]
        {
            if let Some(ime) = &ime {
                if let Some(focus) = ctx.memory(|m| m.focused()) {
                    if self.bridge.is_none() {
                        self.bridge = android_bridge::Bridge::new(native);
                    }
                    if let Some(bridge) = &self.bridge {
                        let ppp = ctx.pixels_per_point();
                        let cx = ime.cursor_rect.left() * ppp;
                        let cy = ime.cursor_rect.center().y * ppp;
                        let is_new = self.active != Some(focus);
                        let moved = (cx - self.last_cursor_px.0).abs() > 0.5
                            || (cy - self.last_cursor_px.1).abs() > 0.5;
                        if is_new || moved {
                            bridge.focus(cx, cy, is_new);
                            self.last_cursor_px = (cx, cy);
                        }
                        self.active = Some(focus);
                    } else {
                        self.active = None;
                    }
                } else {
                    self.stop(native, ctx, false);
                }
            } else if self.active.is_some() {
                self.stop(native, ctx, false);
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            if let Some(focus) = ctx.memory(|m| m.focused()) {
                self.active = focus_opt_is_text(&ime).map(|_| focus);
            } else {
                self.active = None;
            }
            let _ = (native, remote_editor_open);
        }

        // Long-press paste bubble: 粘贴 and 全选 only, no permanent bar.
        let long_touch = ctx
            .data_mut(|d| d.remove_temp::<Option<egui::Id>>(egui::Id::new(LONG_TOUCH_KEY)))
            .flatten();
        let mut just_opened = false;
        if let Some(lt_id) = long_touch {
            self.paste_for = Some(lt_id);
            ctx.memory_mut(|m| m.request_focus(lt_id));
            just_opened = true;
            ctx.request_repaint();
        }
        if let Some(bid) = self.paste_for {
            if self.active != Some(bid) && !just_opened {
                self.paste_for = None;
            }
        }
        if let Some(bid) = self.paste_for {
            self.show_paste_bubble(ctx, bid, just_opened);
        }
    }

    fn show_paste_bubble(&mut self, ctx: &egui::Context, bid: egui::Id, just_opened: bool) {
        let Some(rect) = ctx.data_mut(|d| d.get_temp::<egui::Rect>(rect_key(bid))) else {
            self.paste_for = None;
            return;
        };
        let bottom_inset = self.occlusion_points(ctx);
        let visible = egui::Rect::from_min_max(
            egui::pos2(0.0, 0.0),
            egui::pos2(
                ctx.content_rect().max.x,
                (ctx.content_rect().max.y - bottom_inset).max(160.0),
            ),
        );
        let anchor = egui::pos2(rect.left(), (rect.top() - 8.0).max(4.0));
        let out = egui::Area::new(egui::Id::new("field-paste-bubble"))
            .order(egui::Order::Foreground)
            .constrain_to(visible)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(anchor)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .fill(egui::Color32::from_rgb(31, 37, 47))
                    .corner_radius(10.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let paste = ui.add(
                                egui::Button::new(
                                    egui::RichText::new("粘贴")
                                        .size(14.0)
                                        .color(egui::Color32::from_rgb(130, 220, 213)),
                                )
                                .frame(false)
                                .min_size(egui::vec2(48.0, 36.0)),
                            );
                            let all = ui.add(
                                egui::Button::new(
                                    egui::RichText::new("全选")
                                        .size(14.0)
                                        .color(egui::Color32::from_rgb(200, 208, 220)),
                                )
                                .frame(false)
                                .min_size(egui::vec2(48.0, 36.0)),
                            );
                            (paste.clicked(), all.clicked())
                        })
                        .inner
                    })
                    .inner
            });
        let (paste_clicked, all_clicked) = out.inner;
        if paste_clicked || all_clicked {
            ctx.memory_mut(|m| m.request_focus(bid));
            if paste_clicked {
                #[cfg(target_os = "android")]
                if let Some(bridge) = &self.bridge {
                    let text = bridge.clipboard_text();
                    if !text.is_empty() {
                        self.pending.push(Event::Paste(text));
                    }
                }
            }
            if all_clicked {
                self.pending.push(key_press(
                    Key::A,
                    Modifiers {
                        command: true,
                        ctrl: true,
                        ..Modifiers::NONE
                    },
                ));
            }
            self.paste_for = None;
            ctx.request_repaint();
        } else if !just_opened && !out.response.hovered() {
            // Close when the user taps anywhere else (pointer press outside bubble).
            let pressed_outside = ctx.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e, Event::PointerButton { pressed: true, .. }))
                    && i.pointer
                        .interact_pos()
                        .is_none_or(|p| !out.response.rect.contains(p))
            });
            if pressed_outside {
                self.paste_for = None;
            }
        }
    }

    fn stop(&mut self, _native: Native, ctx: &egui::Context, surrender_focus: bool) {
        #[cfg(target_os = "android")]
        if let Some(bridge) = &self.bridge {
            bridge.blur();
        }
        if let Some(old) = self.active.take() {
            if surrender_focus {
                ctx.memory_mut(|m| m.surrender_focus(old));
            }
        }
        self.paste_for = None;
        self.pending.clear();
        ctx.request_repaint();
    }

    /// Called from Android Back handling to dismiss IME without leaving page.
    pub fn cancel(&mut self, native: Native, ctx: &egui::Context) {
        self.stop(native, ctx, true);
    }
}

#[cfg(not(target_os = "android"))]
fn focus_opt_is_text(ime: &Option<egui::output::IMEOutput>) -> Option<()> {
    ime.as_ref().map(|_| ())
}

impl Drop for LocalIme {
    fn drop(&mut self) {
        #[cfg(target_os = "android")]
        if let Some(bridge) = self.bridge.take() {
            bridge.close();
        }
    }
}

#[cfg(target_os = "android")]
mod android_bridge {
    use super::*;
    use jni::JavaVM;
    use jni::jni_sig;
    use jni::jni_str;
    use jni::objects::{Global, JClass, JObject, JString, JValue};
    use jni::refs::Reference as _;

    pub struct Bridge {
        vm: JavaVM,
        object: Global<JObject<'static>>,
        // Keep the dex class loader strongly referenced so classes stay loaded.
        _loader: Global<JObject<'static>>,
    }

    impl Bridge {
        pub fn new(native: Native) -> Option<Self> {
            if native.vm.is_null() || native.activity.is_null() {
                return None;
            }
            let vm = unsafe { JavaVM::from_raw(native.vm.cast()) };
            let (loader, instance) = vm
                .attach_current_thread(|env| -> jni::errors::Result<_> {
                    let activity = unsafe { JObject::from_raw(env, native.activity.cast()) };
                    let dex = env.byte_array_from_slice(include_bytes!(concat!(
                        env!("OUT_DIR"),
                        "/classes.dex"
                    )))?;
                    let bytes = env
                        .call_static_method(
                            jni_str!("java/nio/ByteBuffer"),
                            jni_str!("wrap"),
                            jni_sig!("([B)Ljava/nio/ByteBuffer;"),
                            &[JValue::Object(&dex)],
                        )?
                        .l()?;
                    let parent = env
                        .call_method(
                            &activity,
                            jni_str!("getClassLoader"),
                            jni_sig!("()Ljava/lang/ClassLoader;"),
                            &[],
                        )?
                        .l()?;
                    let loader = env.new_object(
                        jni_str!("dalvik/system/InMemoryDexClassLoader"),
                        jni_sig!("(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V"),
                        &[JValue::Object(&bytes), JValue::Object(&parent)],
                    )?;
                    let name = env.new_string(concat!(env!("ANDROID_PACKAGE"), ".FieldIme"))?;
                    let class_obj = env
                        .call_method(
                            &loader,
                            jni_str!("loadClass"),
                            jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                            &[JValue::Object(&name)],
                        )?
                        .l()?;
                    let class = env.cast_local::<JClass>(class_obj)?;
                    let instance = env.new_object(
                        &class,
                        jni_sig!("(Landroid/app/Activity;)V"),
                        &[JValue::Object(&activity)],
                    )?;
                    let loader_g = env.new_global_ref(&loader)?;
                    let instance_g = env.new_global_ref(instance)?;
                    Ok((loader_g, instance_g))
                })
                .map_err(|e| {
                    log::warn!("create FieldIme bridge failed: {e}");
                    e
                })
                .ok()?;
            Some(Self {
                vm,
                object: instance,
                _loader: loader,
            })
        }

        fn clear_exc(env: &mut jni::Env<'_>) {
            if env.exception_check() {
                env.exception_clear();
            }
        }

        fn clear_jni(&self) {
            let _ = self.vm.attach_current_thread(
                |env: &mut jni::Env<'_>| -> jni::errors::Result<()> {
                    Self::clear_exc(env);
                    Ok(())
                },
            );
        }

        pub fn poll(&self) -> String {
            self.vm
                .attach_current_thread(|env| -> jni::errors::Result<String> {
                    let value = env
                        .call_method(
                            self.object.as_obj(),
                            jni_str!("poll"),
                            jni_sig!("()Ljava/lang/String;"),
                            &[],
                        )?
                        .l()?;
                    if value.is_null() {
                        return Ok(String::new());
                    }
                    Ok(env.cast_local::<JString>(value)?.try_to_string(env)?)
                })
                .unwrap_or_else(|e| {
                    log::warn!("FieldIme.poll failed: {e}");
                    String::new()
                })
        }

        pub fn focus(&self, cx: f32, cy: f32, new_session: bool) {
            let res = self
                .vm
                .attach_current_thread(|env| -> jni::errors::Result<()> {
                    env.call_method(
                        self.object.as_obj(),
                        jni_str!("focus"),
                        jni_sig!("(FFZ)V"),
                        &[
                            JValue::Float(cx),
                            JValue::Float(cy),
                            JValue::Bool(new_session.into()),
                        ],
                    )?;
                    Ok(())
                });
            if res.is_err() {
                self.clear_jni();
            }
        }

        pub fn blur(&self) {
            let res = self
                .vm
                .attach_current_thread(|env| -> jni::errors::Result<()> {
                    env.call_method(self.object.as_obj(), jni_str!("blur"), jni_sig!("()V"), &[])?;
                    Ok(())
                });
            if res.is_err() {
                self.clear_jni();
            }
        }

        pub fn close(&self) {
            let res = self
                .vm
                .attach_current_thread(|env| -> jni::errors::Result<()> {
                    env.call_method(
                        self.object.as_obj(),
                        jni_str!("close"),
                        jni_sig!("()V"),
                        &[],
                    )?;
                    Ok(())
                });
            if res.is_err() {
                self.clear_jni();
            }
        }

        pub fn occlusion_bottom_px(&self) -> i32 {
            self.vm
                .attach_current_thread(|env| -> jni::errors::Result<i32> {
                    Ok(env
                        .call_method(
                            self.object.as_obj(),
                            jni_str!("occlusionBottomPx"),
                            jni_sig!("()I"),
                            &[],
                        )?
                        .i()?)
                })
                .unwrap_or(0)
        }

        pub fn ime_visible(&self) -> bool {
            self.vm
                .attach_current_thread(|env| -> jni::errors::Result<bool> {
                    Ok(env
                        .call_method(
                            self.object.as_obj(),
                            jni_str!("imeVisible"),
                            jni_sig!("()Z"),
                            &[],
                        )?
                        .z()?)
                })
                .unwrap_or(false)
        }

        pub fn clipboard_text(&self) -> String {
            self.vm
                .attach_current_thread(|env| -> jni::errors::Result<String> {
                    let value = env
                        .call_method(
                            self.object.as_obj(),
                            jni_str!("clipboardText"),
                            jni_sig!("()Ljava/lang/String;"),
                            &[],
                        )?
                        .l()?;
                    if value.is_null() {
                        return Ok(String::new());
                    }
                    Ok(env.cast_local::<JString>(value)?.try_to_string(env)?)
                })
                .unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &str) -> String {
        B64.encode(s.as_bytes())
    }

    #[test]
    fn parses_chinese_and_emoji_preedit_and_commit() {
        let raw = format!("pre:{}:1:2\ntext:{}\n", b64("你好"), b64("世界🌏"));
        let (events, close) = events_from_batch(&raw);
        assert_eq!(close, CloseReason::None);
        assert_eq!(events.len(), 2);
        assert!(
            matches!(&events[0], Event::Ime(ImeEvent::Preedit { text, active_range_chars: Some(r) }) if text == "你好" && *r == (1..2))
        );
        assert!(matches!(&events[1], Event::Ime(ImeEvent::Commit(t)) if t == "世界🌏"));
    }

    #[test]
    fn out_of_range_active_range_is_dropped_not_panicking() {
        let raw = format!("pre:{}:0:999\n", b64("ni"));
        let (events, _) = events_from_batch(&raw);
        assert!(matches!(
            &events[0],
            Event::Ime(ImeEvent::Preedit {
                active_range_chars: None,
                ..
            })
        ));
    }

    #[test]
    fn close_keeps_prior_commits_and_drops_later_lines() {
        let raw = format!("text:{}\nclosed\ntext:{}\n", b64("a"), b64("b"));
        let (events, close) = events_from_batch(&raw);
        assert_eq!(close, CloseReason::Focus);
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0], Event::Ime(ImeEvent::Commit(t)) if t == "a"));

        let raw = format!("text:{}\nback_closed\nenter\ntext:{}\n", b64("x"), b64("y"));
        let (events, close) = events_from_batch(&raw);
        assert_eq!(close, CloseReason::Back);
        assert_eq!(events.len(), 1, "back_closed emits no key event of its own");
        assert!(matches!(&events[0], Event::Ime(ImeEvent::Commit(t)) if t == "x"));
    }

    #[test]
    fn default_local_ime_reports_no_consumed_back_or_keyboard() {
        let ime = LocalIme::default();
        assert!(!ime.consumed_back_this_frame());
        assert!(!ime.keyboard_visible());
        assert!(!ime.is_active());
    }

    #[test]
    fn delete_and_enter_and_paste_map_to_expected_events() {
        let (events, _) =
            events_from_batch(&format!("del:1:0\ndel:2:1\nenter\npaste:{}\n", b64("x\ny")));
        assert!(matches!(
            events[0],
            Event::Key {
                key: Key::Backspace,
                pressed: true,
                ..
            }
        ));
        assert!(matches!(
            events[1],
            Event::Ime(ImeEvent::DeleteSurrounding {
                before_chars: 2,
                after_chars: 1
            })
        ));
        assert!(matches!(
            events[2],
            Event::Key {
                key: Key::Enter,
                pressed: true,
                ..
            }
        ));
        assert!(matches!(&events[3], Event::Paste(t) if t == "x\ny"));
    }

    #[test]
    fn inset_bottom_rect_keeps_min_height_and_is_noop_at_zero() {
        let r = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(400.0, 600.0));
        assert_eq!(inset_bottom_rect(r, 0.0), r);
        assert_eq!(inset_bottom_rect(r, 200.0).max.y, 400.0);
        assert_eq!(inset_bottom_rect(r, 900.0).max.y, 120.0);
    }

    #[test]
    fn malformed_lines_are_ignored() {
        let (events, close) = events_from_batch("pre:not-base64:0:1\ndel:abc\nkey:F99\nunknown\n");
        assert!(events.is_empty());
        assert_eq!(close, CloseReason::None);
    }
}
