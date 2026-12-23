//! Pure-`std` core for the Android accessibility bridge (`W-14` P4).
//!
//! No egui/JNI imports so host tests and `rustc --test -D warnings` verify all
//! invariants directly. JNI/Java glue lives in `src/a11y.rs` and
//! `java/A11yOverlayView.java`:
//! - Virtual node ids are stable positive `i32` derived from an egui `Id` hash
//!   with linear probing, persisted across frames.
//! - Java's `AccessibilityNodeProvider` reads one immutable snapshot swapped by
//!   `updateNodes(json)` on the Rust thread; `nodes_digest` gates JNI updates so
//!   unchanged frames never cross JNI.
//! - Java `performAction` only enqueues framed action lines; Rust parses with
//!   `parse_action_line` on its main/UI loop. Text payloads travel hex-encoded so
//!   tabs/newlines never corrupt framing.
//! - Ordinary `ACTION_CLICK` never injects synthetic `PointerButton`; Rust records
//!   into `ClickLatch` and shared widgets consume via single-shot `take`.

#![allow(dead_code)]

use std::collections::{HashMap, HashSet};

/// Base for custom `AccessibilityNodeInfo` action ids. Framework action ids
/// (`android.R.id.accessibilityActionClick` = 16 etc.) are well below `0x100000`.
pub const CUSTOM_ACTION_BASE: i32 = 0x100001;
/// Upper bound on queued accessibility clicks to keep memory bounded.
pub const MAX_PENDING_CLICKS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum A11yRole {
    Button,
    TextField,
    Toggle,
    CheckBox,
    Text,
    Heading,
    Tab,
    Link,
    Slider,
    Image,
}

impl A11yRole {
    pub const ALL: [Self; 10] = [
        Self::Button,
        Self::TextField,
        Self::Toggle,
        Self::CheckBox,
        Self::Text,
        Self::Heading,
        Self::Tab,
        Self::Link,
        Self::Slider,
        Self::Image,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::Button => "button",
            Self::TextField => "edit",
            Self::Toggle => "toggle",
            Self::CheckBox => "check",
            Self::Text => "text",
            Self::Heading => "heading",
            Self::Tab => "tab",
            Self::Link => "link",
            Self::Slider => "slider",
            Self::Image => "image",
        }
    }
}

/// Custom gestures replaced by explicit one-shot actions (never hold-and-release
/// across a single accessibility callback).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomAction {
    ZoomIn,
    ZoomOut,
    ZoomReset,
    LeftClick,
    RightClick,
    DoubleClick,
    Keyboard,
    Escape,
    Tab,
    PanLeft,
    PanRight,
    PanUp,
    PanDown,
}

impl CustomAction {
    pub const ALL: [Self; 13] = [
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ZoomReset,
        Self::LeftClick,
        Self::RightClick,
        Self::DoubleClick,
        Self::Keyboard,
        Self::Escape,
        Self::Tab,
        Self::PanLeft,
        Self::PanRight,
        Self::PanUp,
        Self::PanDown,
    ];

    pub const fn action_id(self) -> i32 {
        CUSTOM_ACTION_BASE + (self as i32)
    }

    pub fn from_action_id(id: i32) -> Option<Self> {
        if id < CUSTOM_ACTION_BASE {
            return None;
        }
        Self::ALL.get((id - CUSTOM_ACTION_BASE) as usize).copied()
    }
}

fn next_positive_id(v: i32) -> i32 {
    if v >= i32::MAX - 1 { 1 } else { v + 1 }
}

/// Maps stable egui `Id::value()` hashes to positive `i32` virtual ids.
#[derive(Default, Debug)]
pub struct VirtualIdAllocator {
    key_to_vid: HashMap<u64, i32>,
    vid_to_key: HashMap<i32, u64>,
}

impl VirtualIdAllocator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn virtual_id_for(&mut self, key_hash: u64) -> i32 {
        if let Some(&vid) = self.key_to_vid.get(&key_hash) {
            return vid;
        }
        let mut z = key_hash.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let mut vid = ((z as u32) & 0x7FFF_FFFF) as i32;
        if vid == 0 {
            vid = 1;
        }
        while let Some(existing_key) = self.vid_to_key.get(&vid) {
            if *existing_key == key_hash {
                self.key_to_vid.insert(key_hash, vid);
                return vid;
            }
            vid = next_positive_id(vid);
        }
        self.key_to_vid.insert(key_hash, vid);
        self.vid_to_key.insert(vid, key_hash);
        vid
    }

    /// Forget ids no longer present so mappings cannot grow unbounded.
    pub fn retain_live(&mut self, live_keys: &HashSet<u64>) {
        self.key_to_vid.retain(|k, _| live_keys.contains(k));
        self.vid_to_key.retain(|_, k| live_keys.contains(k));
    }

    pub fn len(&self) -> usize {
        self.key_to_vid.len()
    }
}

/// One virtual accessibility node in screen physical pixel bounds.
/// When `password` is true, `text` is never serialized (masked to empty) so a
/// caller mistake cannot leak a password into TalkBack.
#[derive(Clone, Debug, PartialEq)]
pub struct A11yNode {
    pub vid: i32,
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub label: String,
    pub text: String,
    pub role: A11yRole,
    pub enabled: bool,
    pub checked: Option<bool>,
    pub selected: bool,
    pub password: bool,
    pub clickable: bool,
    pub custom_actions: Vec<i32>,
}

impl A11yNode {
    pub fn masked_text(&self) -> &str {
        if self.password { "" } else { &self.text }
    }

    fn flags(&self) -> u32 {
        u32::from(self.enabled)
            | (u32::from(self.selected) << 1)
            | (u32::from(self.password) << 2)
            | (u32::from(self.clickable) << 3)
            | match self.checked {
                None => 0,
                Some(false) => 1 << 4,
                Some(true) => (1 << 4) | (1 << 5),
            }
    }
}

fn fnv1a64_step(state: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *state ^= u64::from(b);
        *state = state.wrapping_mul(0x0000_0100_0000_01B3);
    }
}

/// Deterministic digest over the exact payload `encode_nodes_json` emits.
pub fn nodes_digest(nodes: &[A11yNode]) -> u64 {
    let mut sorted: Vec<&A11yNode> = nodes.iter().collect();
    sorted.sort_by_key(|n| n.vid);
    let mut hash = 0xCBF2_9CE4_8422_2325u64;
    for n in sorted {
        fnv1a64_step(&mut hash, &n.vid.to_le_bytes());
        for v in [n.left, n.top, n.right, n.bottom] {
            fnv1a64_step(&mut hash, &v.to_bits().to_le_bytes());
        }
        for s in [n.label.as_str(), n.masked_text(), n.role.code()] {
            fnv1a64_step(&mut hash, s.as_bytes());
            fnv1a64_step(&mut hash, &[0]);
        }
        fnv1a64_step(&mut hash, &n.flags().to_le_bytes());
        fnv1a64_step(&mut hash, &(n.custom_actions.len() as u32).to_le_bytes());
        for &a in &n.custom_actions {
            fnv1a64_step(&mut hash, &a.to_le_bytes());
        }
        fnv1a64_step(&mut hash, &[0xFF]);
    }
    hash
}

pub fn escape_json_string(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
}

/// Compact JSON array consumed once by `A11yOverlayView.updateNodes(String)`.
/// Bounds are rounded to 2 decimals; password text is always `""`.
pub fn encode_nodes_json(nodes: &[A11yNode]) -> String {
    let mut sorted: Vec<&A11yNode> = nodes.iter().collect();
    sorted.sort_by_key(|n| n.vid);
    let mut out = String::from("[");
    for (i, n) in sorted.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"id\":{},\"l\":{:.2},\"t\":{:.2},\"r\":{:.2},\"b\":{:.2},\"role\":\"{}\",\"flags\":{},\"chk\":{},\"label\":\"",
            n.vid,
            n.left,
            n.top,
            n.right,
            n.bottom,
            n.role.code(),
            n.flags(),
            match n.checked {
                None => -1,
                Some(false) => 0,
                Some(true) => 1,
            }
        ));
        escape_json_string(&n.label, &mut out);
        out.push_str("\",\"text\":\"");
        escape_json_string(n.masked_text(), &mut out);
        out.push_str("\",\"act\":[");
        for (j, &a) in n.custom_actions.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            out.push_str(&a.to_string());
        }
        out.push_str("]}");
    }
    out.push(']');
    out
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0F) as usize] as char);
    }
    s
}

pub fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    fn nib(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        out.push((nib(chunk[0])? << 4) | nib(chunk[1])?);
    }
    Some(out)
}

/// Framed action received from Java's `performAction`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum A11yAction {
    Click(i32),
    LongClick(i32),
    Focus(i32),
    SetText(i32, String),
    Custom(i32, CustomAction),
}

/// Format: `"c\t<vid>"`, `"lc\t<vid>"`, `"f\t<vid>"`, `"t\t<vid>\t<hex>"`,
/// `"a\t<vid>\t<customActionId>"`. Returns `None` on any malformed input.
pub fn parse_action_line(line: &str) -> Option<A11yAction> {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let mut parts = trimmed.split('\t');
    let op = parts.next()?;
    let vid_str = parts.next()?;
    if !vid_str.chars().all(|c| c.is_ascii_digit()) || vid_str.is_empty() || vid_str.len() > 10 {
        return None;
    }
    let vid: i32 = vid_str.parse().ok()?;
    if vid <= 0 {
        return None;
    }
    match op {
        "c" => {
            if parts.next().is_some() {
                return None;
            }
            Some(A11yAction::Click(vid))
        }
        "lc" => {
            if parts.next().is_some() {
                return None;
            }
            Some(A11yAction::LongClick(vid))
        }
        "f" => {
            if parts.next().is_some() {
                return None;
            }
            Some(A11yAction::Focus(vid))
        }
        "t" => {
            let hex = parts.next()?;
            if parts.next().is_some() {
                return None;
            }
            let bytes = hex_decode(hex)?;
            let text = String::from_utf8(bytes).ok()?;
            Some(A11yAction::SetText(vid, text))
        }
        "a" => {
            let aid_str = parts.next()?;
            if parts.next().is_some() {
                return None;
            }
            if !aid_str.chars().all(|c| c.is_ascii_digit())
                || aid_str.is_empty()
                || aid_str.len() > 10
            {
                return None;
            }
            let aid: i32 = aid_str.parse().ok()?;
            Some(A11yAction::Custom(vid, CustomAction::from_action_id(aid)?))
        }
        _ => None,
    }
}

/// Pending `ACTION_CLICK` queue keyed by egui `Id` hash (`Id::value()`).
#[derive(Default, Debug)]
pub struct ClickLatch {
    pending: Vec<u64>,
}

impl ClickLatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn queue(&mut self, key_hash: u64) {
        if self.pending.len() < MAX_PENDING_CLICKS {
            self.pending.push(key_hash);
        }
    }

    /// Single consumption: one click per `take` call, FIFO for repeated taps.
    pub fn take(&mut self, key_hash: u64) -> bool {
        if let Some(pos) = self.pending.iter().position(|&k| k == key_hash) {
            self.pending.remove(pos);
            true
        } else {
            false
        }
    }

    /// Drop clicks for widgets that are no longer on screen.
    pub fn retain_live(&mut self, live_keys: &HashSet<u64>) {
        self.pending.retain(|k| live_keys.contains(k));
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

/// TalkBack touch exploration isolates local widget browsing from remote touch
/// forwarding unless the user explicitly opts into passing touches through.
pub fn should_isolate_touch(
    a11y_enabled: bool,
    touch_exploration_enabled: bool,
    allow_remote_touch_with_a11y: bool,
) -> bool {
    a11y_enabled && touch_exploration_enabled && !allow_remote_touch_with_a11y
}

/// Pure filter applied at the very start of `MotionEvent` handling in
/// `android_input.rs` (NativeActivity's `AInputQueue` runs before Java
/// `View.onTouchEvent`, so filtering only in Java is too late). Physical mice
/// are never isolated by TalkBack touch exploration.
pub fn motion_should_forward(touch_isolated: bool, is_mouse_source: bool) -> bool {
    !touch_isolated || is_mouse_source
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IsolationTransition {
    None,
    /// Entering isolation: caller must release remote inputs and emit PointerGone once.
    Entered,
    /// Leaving isolation back to normal touch control.
    Exited,
}

#[derive(Default, Debug)]
pub struct IsolationTracker {
    isolated: bool,
}

impl IsolationTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_isolated(&self) -> bool {
        self.isolated
    }

    pub fn update(&mut self, now_isolated: bool) -> IsolationTransition {
        match (self.isolated, now_isolated) {
            (false, true) => {
                self.isolated = true;
                IsolationTransition::Entered
            }
            (true, false) => {
                self.isolated = false;
                IsolationTransition::Exited
            }
            _ => IsolationTransition::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_node(vid: i32, label: &str) -> A11yNode {
        A11yNode {
            vid,
            left: 10.0,
            top: 20.0,
            right: 110.0,
            bottom: 68.0,
            label: label.to_owned(),
            text: String::new(),
            role: A11yRole::Button,
            enabled: true,
            checked: None,
            selected: false,
            password: false,
            clickable: true,
            custom_actions: Vec::new(),
        }
    }

    #[test]
    fn role_codes_and_custom_action_ids_are_stable_and_unique() {
        assert_eq!(CUSTOM_ACTION_BASE, 0x100001);
        let mut ids = HashSet::new();
        for a in CustomAction::ALL {
            assert_eq!(CustomAction::from_action_id(a.action_id()), Some(a));
            assert!(a.action_id() >= CUSTOM_ACTION_BASE);
            assert!(ids.insert(a.action_id()));
        }
        assert_eq!(CustomAction::from_action_id(16), None);
        assert_eq!(CustomAction::from_action_id(-1), None);
        assert_eq!(CustomAction::from_action_id(CUSTOM_ACTION_BASE + 99), None);
        assert_eq!(CustomAction::from_action_id(i32::MAX), None);
        let role_codes: HashSet<_> = A11yRole::ALL.iter().map(|r| r.code()).collect();
        assert_eq!(role_codes.len(), A11yRole::ALL.len());
    }

    #[test]
    fn virtual_ids_are_positive_stable_order_independent_and_collision_safe() {
        let mut alloc = VirtualIdAllocator::new();
        let a = alloc.virtual_id_for(100);
        let b = alloc.virtual_id_for(200);
        assert!(a > 0 && b > 0 && a != b);
        // Re-query in reverse order must return identical ids.
        assert_eq!(alloc.virtual_id_for(200), b);
        assert_eq!(alloc.virtual_id_for(100), a);
        assert_eq!(alloc.virtual_id_for(0), alloc.virtual_id_for(0));
        assert!(alloc.virtual_id_for(0) > 0);
        assert!(alloc.virtual_id_for(u64::MAX) > 0);

        // Collision resolution via internal map injection.
        let mut alloc2 = VirtualIdAllocator::new();
        let v1 = alloc2.virtual_id_for(1);
        alloc2.vid_to_key.insert(v1.wrapping_add(1).max(1), 999_999);
        alloc2.key_to_vid.insert(999_999, v1.wrapping_add(1).max(1));
        let v2 = alloc2.virtual_id_for(2);
        assert!(v2 > 0);
        assert_ne!(v2, alloc2.virtual_id_for(999_999));
    }

    #[test]
    fn allocator_retain_live_bounds_memory_without_changing_kept_ids() {
        let mut alloc = VirtualIdAllocator::new();
        let keep = alloc.virtual_id_for(42);
        let _drop_me = alloc.virtual_id_for(43);
        let mut live = HashSet::new();
        live.insert(42u64);
        alloc.retain_live(&live);
        assert_eq!(alloc.len(), 1);
        assert_eq!(alloc.virtual_id_for(42), keep);
        let new_id = alloc.virtual_id_for(44);
        assert_ne!(new_id, keep);
        assert_eq!(alloc.len(), 2);
    }

    #[test]
    fn next_positive_id_wraps_without_overflow_or_zero() {
        assert_eq!(next_positive_id(i32::MAX - 2), i32::MAX - 1);
        assert_eq!(next_positive_id(i32::MAX - 1), 1);
        assert_eq!(next_positive_id(i32::MAX), 1);
    }

    #[test]
    fn digest_is_order_independent_and_sensitive_to_all_visual_props() {
        let a = sample_node(2, "连接");
        let b = sample_node(1, "取消");
        let d1 = nodes_digest(&[a.clone(), b.clone()]);
        let d2 = nodes_digest(&[b, a.clone()]);
        assert_eq!(d1, d2);

        let mut changed = a.clone();
        changed.label = "别的标签".into();
        assert_ne!(
            nodes_digest(&[changed]),
            nodes_digest(std::slice::from_ref(&a))
        );
        changed = a.clone();
        changed.left += 1.0;
        assert_ne!(
            nodes_digest(&[changed]),
            nodes_digest(std::slice::from_ref(&a))
        );
        changed = a.clone();
        changed.checked = Some(false);
        assert_ne!(
            nodes_digest(&[changed]),
            nodes_digest(std::slice::from_ref(&a))
        );
        changed = a.clone();
        changed
            .custom_actions
            .push(CustomAction::ZoomIn.action_id());
        assert_ne!(
            nodes_digest(&[changed]),
            nodes_digest(std::slice::from_ref(&a))
        );
        assert_ne!(nodes_digest(&[a.clone()],), nodes_digest(&[]));
    }

    #[test]
    fn password_text_is_never_leaked_in_json_or_digest() {
        let mut n = sample_node(7, "密码");
        n.password = true;
        n.text = "SuperSecret123!".to_owned();
        n.role = A11yRole::TextField;
        let json = encode_nodes_json(std::slice::from_ref(&n));
        assert!(!json.contains("SuperSecret"));
        assert!(json.contains("\"text\":\"\""));
        assert!(json.contains("\"flags\":13")); // enabled(1) + password(4) + clickable(8)

        // Digest also ignores plaintext difference when password=true.
        let mut m = n.clone();
        m.text = "DifferentSecret456".to_owned();
        assert_eq!(nodes_digest(&[n]), nodes_digest(&[m]));
    }

    #[test]
    fn json_encoding_round_trips_escapes_and_unicode() {
        let mut n = sample_node(5, "显示\"密码\"\n第二行\\路径\t[1]");
        n.text = "值🦀".to_owned();
        n.checked = Some(true);
        n.selected = true;
        n.role = A11yRole::CheckBox;
        n.custom_actions = vec![
            CustomAction::ZoomIn.action_id(),
            CustomAction::Escape.action_id(),
        ];
        let json = encode_nodes_json(&[n.clone()]);
        assert!(json.starts_with('[') && json.ends_with(']'));
        assert!(json.contains("\\\""));
        assert!(json.contains("\\n"));
        assert!(!json.contains('\n'));

        let v = parse_test_json(&json);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].0, 5);
        assert_eq!(v[0].1, n.label);
        assert_eq!(v[0].2, "值🦀");
        assert_eq!(
            v[0].3,
            vec![
                CustomAction::ZoomIn.action_id(),
                CustomAction::Escape.action_id()
            ]
        );
    }

    /// Minimal strict-enough reader for our encoder output, to prove emitted
    /// JSON strings decode back to exact inputs.
    fn parse_test_json(s: &str) -> Vec<(i32, String, String, Vec<i32>)> {
        let b = s.as_bytes();
        let mut i = 0;
        fn ws(b: &[u8], i: &mut usize) {
            while *i < b.len() && b[*i].is_ascii_whitespace() {
                *i += 1;
            }
        }
        fn expect(b: &[u8], i: &mut usize, c: u8) {
            ws(b, i);
            assert_eq!(b.get(*i), Some(&c), "expected byte {} at {}", c as char, i);
            *i += 1;
        }
        fn string(b: &[u8], i: &mut usize) -> String {
            ws(b, i);
            expect(b, i, b'"');
            let mut out = String::new();
            loop {
                let c = b[*i];
                *i += 1;
                if c == b'"' {
                    break;
                }
                if c == b'\\' {
                    let e = b[*i];
                    *i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'b' => out.push('\u{08}'),
                        b'f' => out.push('\u{0C}'),
                        _ => panic!("unexpected escape"),
                    }
                } else {
                    let start = *i - 1;
                    let len = utf8_len(c);
                    *i = start + len;
                    out.push_str(std::str::from_utf8(&b[start..*i]).unwrap());
                }
            }
            out
        }
        fn utf8_len(first: u8) -> usize {
            if first < 0x80 {
                1
            } else if first >> 5 == 0b110 {
                2
            } else if first >> 4 == 0b1110 {
                3
            } else {
                4
            }
        }
        let mut out = Vec::new();
        expect(b, &mut i, b'[');
        ws(b, &mut i);
        if b[i] == b']' {
            return out;
        }
        loop {
            expect(b, &mut i, b'{');
            let mut vid = 0;
            let mut label = String::new();
            let mut text = String::new();
            let mut acts = Vec::new();
            loop {
                let k = string(b, &mut i);
                expect(b, &mut i, b':');
                match k.as_str() {
                    "id" => {
                        let start = i;
                        while b[i].is_ascii_digit() || b[i] == b'-' {
                            i += 1;
                        }
                        vid = std::str::from_utf8(&b[start..i]).unwrap().parse().unwrap();
                    }
                    "l" | "t" | "r" | "b" | "flags" | "chk" => {
                        while b[i] != b',' && b[i] != b'}' {
                            i += 1;
                        }
                    }
                    "role" => {
                        let _ = string(b, &mut i);
                    }
                    "label" => label = string(b, &mut i),
                    "text" => text = string(b, &mut i),
                    "act" => {
                        expect(b, &mut i, b'[');
                        ws(b, &mut i);
                        if b[i] != b']' {
                            loop {
                                let start = i;
                                while b[i].is_ascii_digit() {
                                    i += 1;
                                }
                                acts.push(
                                    std::str::from_utf8(&b[start..i]).unwrap().parse().unwrap(),
                                );
                                ws(b, &mut i);
                                if b[i] == b',' {
                                    i += 1;
                                } else {
                                    break;
                                }
                            }
                        }
                        expect(b, &mut i, b']');
                    }
                    other => panic!("unknown key {other}"),
                }
                ws(b, &mut i);
                if b[i] == b',' {
                    i += 1;
                } else {
                    break;
                }
            }
            expect(b, &mut i, b'}');
            out.push((vid, label, text, acts));
            ws(b, &mut i);
            if b[i] == b',' {
                i += 1;
            } else {
                break;
            }
        }
        expect(b, &mut i, b']');
        out
    }

    #[test]
    fn hex_round_trips_utf8_tabs_and_newlines() {
        let sample = "中文密码\t第一行\n第二行🦀";
        let h = hex_encode(sample.as_bytes());
        assert!(h.is_ascii() && !h.contains('\t') && !h.contains('\n'));
        assert_eq!(hex_decode(&h).unwrap(), sample.as_bytes());
        assert_eq!(hex_decode("0"), None);
        assert_eq!(hex_decode("zz"), None);
        assert_eq!(hex_decode("aG"), None);
    }

    #[test]
    fn action_line_parser_accepts_valid_and_rejects_malformed_without_panic() {
        assert_eq!(parse_action_line("c\t42"), Some(A11yAction::Click(42)));
        assert_eq!(
            parse_action_line("lc\t42\r\n"),
            Some(A11yAction::LongClick(42))
        );
        assert_eq!(parse_action_line("f\t7"), Some(A11yAction::Focus(7)));

        let text = "新文本\n带\tTab🦀";
        let line = format!("t\t9\t{}", hex_encode(text.as_bytes()));
        assert_eq!(
            parse_action_line(&line),
            Some(A11yAction::SetText(9, text.to_owned()))
        );

        let aid = CustomAction::ZoomReset.action_id();
        assert_eq!(
            parse_action_line(&format!("a\t9\t{aid}")),
            Some(A11yAction::Custom(9, CustomAction::ZoomReset))
        );

        let bad = [
            "",
            "c",
            "c\t",
            "c\t0",
            "c\t-3",
            "c\t+3",
            "c\tabc",
            "c\t42\textra",
            "c\t99999999999999999999",
            "unknown\t3",
            "a\t3\t16",
            "a\t3\t999999999999",
            "t\t3\tzz",
            "t\t3\tabc",
            "t\t3\tff",
            "t\t3",
        ];
        for s in bad {
            assert_eq!(parse_action_line(s), None, "should reject {s:?}");
        }
    }

    #[test]
    fn action_parser_never_panics_on_mutations_and_truncations() {
        let seeds = [
            "c\t123".to_owned(),
            "t\t55\t".to_owned() + &hex_encode("中文\nabc".as_bytes()),
            "a\t99\t1048577".to_owned(),
            "f\t1".to_owned(),
        ];
        let alphabet: &[char] = &[
            'c', 't', 'a', '\t', '\n', '0', '9', '-', 'x', 'g', ' ', '\r',
        ];
        for s in &seeds {
            for (idx, _) in s.char_indices() {
                let _ = parse_action_line(&s[..idx]);
            }
            for pos in 0..s.len() {
                for &ch in alphabet {
                    let mut bytes = s.clone().into_bytes();
                    if pos < bytes.len() {
                        bytes[pos] = ch as u8;
                    }
                    if let Ok(m) = String::from_utf8(bytes) {
                        let _ = parse_action_line(&m);
                    }
                }
            }
        }
    }

    #[test]
    fn click_latch_is_single_consumption_fifo_and_cleans_stale() {
        let mut latch = ClickLatch::new();
        assert!(!latch.take(1));
        latch.queue(10);
        latch.queue(20);
        latch.queue(10); // double activation of 10 queues two
        assert_eq!(latch.len(), 3);
        assert!(latch.take(10));
        assert!(latch.take(10));
        assert!(!latch.take(10));
        assert!(latch.take(20));
        assert!(latch.is_empty());

        latch.queue(1);
        latch.queue(2);
        latch.queue(3);
        let mut live = HashSet::new();
        live.insert(2);
        latch.retain_live(&live);
        assert_eq!(latch.len(), 1);
        assert!(!latch.take(1));
        assert!(latch.take(2));
        latch.queue(99);
        latch.clear();
        assert!(latch.is_empty());
    }

    #[test]
    fn click_latch_bounded_by_max_pending() {
        let mut latch = ClickLatch::new();
        for _ in 0..(MAX_PENDING_CLICKS + 50) {
            latch.queue(1);
        }
        assert_eq!(latch.len(), MAX_PENDING_CLICKS);
    }

    #[test]
    fn touch_isolation_truth_table_and_motion_filter() {
        for a11y in [false, true] {
            for explore in [false, true] {
                for allow in [false, true] {
                    let expect = a11y && explore && !allow;
                    assert_eq!(should_isolate_touch(a11y, explore, allow), expect);
                    assert_eq!(motion_should_forward(expect, false), !expect);
                    // Physical mice always pass even during touch exploration isolation.
                    assert!(motion_should_forward(expect, true));
                }
            }
        }
    }

    #[test]
    fn isolation_tracker_emits_enter_once_and_exit_once() {
        let mut tracker = IsolationTracker::new();
        assert!(!tracker.is_isolated());
        assert_eq!(tracker.update(false), IsolationTransition::None);
        assert_eq!(tracker.update(true), IsolationTransition::Entered);
        assert!(tracker.is_isolated());
        assert_eq!(tracker.update(true), IsolationTransition::None);
        assert_eq!(tracker.update(true), IsolationTransition::None);
        assert_eq!(tracker.update(false), IsolationTransition::Exited);
        assert!(!tracker.is_isolated());
        assert_eq!(tracker.update(false), IsolationTransition::None);
        assert_eq!(tracker.update(true), IsolationTransition::Entered);
    }
}
