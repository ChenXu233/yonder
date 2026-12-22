//! Collaborative annotation controller wrapper (owned by tools workstream).
//!
//! Wraps `StreamControlHandle`'s built-in `annotation_*` state machine. The
//! shared handle owns wire requests, host acknowledgements and committed
//! history; this wrapper owns one local registration token (`owner`), the
//! touch tool/style selection and the in-progress local ink preview that the
//! handle keeps private until a stroke is confirmed.

use farwing_client_core::features::stream_control::controller::handle::StreamControlHandle;
pub use farwing_client_core::features::stream_control::controller::handle::annotation::{
    Point, Stroke, Style,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Minimum normalized distance from the last sent pen point before another
/// point is appended (`0.0015` of the screen edge).
pub const PEN_THINNING_DISTANCE: f32 = 0.0015;

const MIN_WIDTH: f32 = 1.0;
const MAX_WIDTH: f32 = 32.0;
const MAX_PREVIEW_POINTS: usize = 32_768;
/// Base normalized hit radius around a stroke when erasing (touch sized),
/// plus half the stroke's own normalized width.
const ERASER_BASE_TOLERANCE: f32 = 0.008;
const DEFAULT_FALLBACK_WIDTH_PX: f32 = 1920.0;

static NEXT_OWNER: AtomicU64 = AtomicU64::new(0xA000_0000_0000_0001);

/// Active drawing tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawMode {
    Pen,
    Line,
    Rect,
    Ellipse,
    Eraser,
}

impl DrawMode {
    pub const ALL: [Self; 5] = [
        Self::Pen,
        Self::Line,
        Self::Rect,
        Self::Ellipse,
        Self::Eraser,
    ];

    /// Short label in Simplified Chinese.
    pub fn label(self) -> &'static str {
        match self {
            Self::Pen => "画笔",
            Self::Line => "直线",
            Self::Rect => "方框",
            Self::Ellipse => "椭圆",
            Self::Eraser => "橡皮",
        }
    }

    fn is_shape(self) -> bool {
        matches!(self, Self::Line | Self::Rect | Self::Ellipse)
    }
}

impl Default for DrawMode {
    fn default() -> Self {
        Self::Pen
    }
}

/// Snapshot of the shared annotation state plus local style and selection.
#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationUiState {
    pub supported: bool,
    pub enabled: bool,
    pub toggling: bool,
    pub busy: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub color_argb: u32,
    pub width: f32,
    pub mode: DrawMode,
    pub error: Option<String>,
}

struct Local {
    mode: DrawMode,
    argb: u32,
    width: f32,
    error: Option<String>,
    drawing: bool,
    screen_id: i32,
    start: Option<Point>,
    current_end: Option<Point>,
    last_sent: Option<Point>,
    preview: Vec<Point>,
    generation: u64,
}

impl Local {
    fn new(generation: u64) -> Self {
        let style = Style::default();
        Self {
            mode: DrawMode::default(),
            argb: style.argb,
            width: style.width,
            error: None,
            drawing: false,
            screen_id: 0,
            start: None,
            current_end: None,
            last_sent: None,
            preview: Vec::new(),
            generation,
        }
    }

    fn clear_gesture(&mut self) {
        self.drawing = false;
        self.start = None;
        self.current_end = None;
        self.last_sent = None;
        self.preview.clear();
    }
}

struct Shared {
    handle: StreamControlHandle,
    owner: u64,
    local: Mutex<Local>,
}

impl Drop for Shared {
    fn drop(&mut self) {
        // Mirror desktop's `Drop for AnnotationUi`: leaving the last owner
        // finishes its strokes and turns annotation off on the host.
        self.handle.annotation_leave(self.owner);
    }
}

/// Cloneable handle to one annotation tool instance. Clones share gesture
/// state; `annotation_leave` runs when the last clone is dropped.
#[derive(Clone)]
pub struct AnnotationTool {
    inner: Arc<Shared>,
}

impl AnnotationTool {
    /// Creates a tool with a process-unique `owner` token, registered on the
    /// handle like desktop's `AnnotationUi::new`. (`owner` is local-only:
    /// `annotation_*` never sends it over the wire.)
    pub fn new(handle: StreamControlHandle) -> Self {
        let owner = NEXT_OWNER.fetch_add(1, Ordering::Relaxed);
        handle.annotation_register(owner);
        let generation = handle.annotation_snapshot().generation;
        Self {
            inner: Arc::new(Shared {
                handle,
                owner,
                local: Mutex::new(Local::new(generation)),
            }),
        }
    }

    pub fn handle(&self) -> &StreamControlHandle {
        &self.inner.handle
    }

    /// The local-only owner id used for this tool's registration.
    pub fn owner(&self) -> u64 {
        self.inner.owner
    }

    fn lock_local(&self) -> MutexGuard<'_, Local> {
        self.inner
            .local
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Sync local gesture state with the shared snapshot (clears in-progress
    /// preview when the host resets the overlay or turns it off).
    fn sync_local(
        &self,
        local: &mut Local,
        snap: &farwing_client_core::features::stream_control::controller::handle::annotation::Snapshot,
        handle_error: Option<String>,
    ) {
        if let Some(err) = handle_error {
            local.error = Some(err);
        }
        if local.generation != snap.generation || (!snap.enabled && local.drawing) {
            local.clear_gesture();
            local.generation = snap.generation;
        }
    }

    pub fn snapshot(&self) -> AnnotationUiState {
        let snap = self.handle().annotation_snapshot();
        let handle_error = self.handle().annotation_take_error();
        let mut local = self.lock_local();
        self.sync_local(&mut local, &snap, handle_error);
        AnnotationUiState {
            supported: snap.supported,
            enabled: snap.enabled,
            toggling: snap.toggling,
            busy: snap.busy,
            can_undo: snap.can_undo,
            can_redo: snap.can_redo,
            color_argb: local.argb,
            width: local.width,
            mode: local.mode,
            error: local.error.clone(),
        }
    }

    /// Consumes and returns the latched error, if any.
    pub fn take_error(&self) -> Option<String> {
        let mut local = self.lock_local();
        if let Some(err) = local.error.take() {
            return Some(err);
        }
        drop(local);
        self.handle().annotation_take_error()
    }

    pub fn set_mode(&self, mode: DrawMode) {
        let changed = {
            let local = self.lock_local();
            local.mode != mode
        };
        if changed {
            self.cancel_stroke();
            self.lock_local().mode = mode;
        }
    }

    /// Sets stroke color (`0xAARRGGBB`) and width in logical pixels, clamped
    /// to `1.0..=32.0`. Non-finite widths are ignored.
    pub fn set_style(&self, argb: u32, width: f32) {
        let mut local = self.lock_local();
        local.argb = argb;
        if width.is_finite() {
            local.width = width.clamp(MIN_WIDTH, MAX_WIDTH);
        }
    }

    /// Turns host annotation on or off. Enabling registers this owner first
    /// (idempotent); disabling mirrors desktop's end button and calls
    /// `annotation_toggle(false)` while keeping this tool registered so it
    /// can be re-enabled later. Dropping the tool calls `annotation_leave`.
    pub fn set_enabled(&self, enabled: bool) -> Result<(), String> {
        self.cancel_stroke();
        if enabled {
            self.handle().annotation_register(self.inner.owner);
        }
        let result = self.handle().annotation_toggle(enabled);
        match result {
            Ok(()) => {
                self.lock_local().error = None;
                Ok(())
            }
            Err(e) => {
                let msg = e.to_string();
                self.lock_local().error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    /// Drives the shared annotation state machine; call once per frame.
    pub fn tick(&self) {
        self.handle().annotation_tick();
        let snap = self.handle().annotation_snapshot();
        let handle_error = self.handle().annotation_take_error();
        let mut local = self.lock_local();
        self.sync_local(&mut local, &snap, handle_error);
    }

    /// Starts a stroke or shape at normalized coordinates (`0..=1`). If a
    /// previous gesture is still open it is finished first (desktop parity
    /// for a second finger touching down).
    pub fn begin(&self, screen_id: i32, x: f32, y: f32) -> Result<(), String> {
        let pt = norm_point(x, y)?;
        if self.is_drawing() {
            self.finish();
        }
        let (mode, style) = {
            let local = self.lock_local();
            (
                local.mode,
                Style {
                    argb: local.argb,
                    width: local.width,
                },
            )
        };

        if mode == DrawMode::Eraser {
            let snap = self.handle().annotation_snapshot();
            if !snap.enabled || snap.toggling {
                return Err("标注未开启或正在切换".to_owned());
            }
            {
                let mut local = self.lock_local();
                local.drawing = true;
                local.screen_id = screen_id;
                local.start = Some(pt);
                local.current_end = Some(pt);
                local.last_sent = Some(pt);
                local.preview.clear();
                local.error = None;
                local.generation = snap.generation;
            }
            return self.erase_at(screen_id, pt.x, pt.y);
        }

        let result = if mode == DrawMode::Pen {
            self.handle()
                .annotation_begin(self.inner.owner, screen_id, vec![pt], style)
        } else {
            self.handle()
                .annotation_shape_begin(self.inner.owner, screen_id, vec![pt], style)
        };

        match result {
            Ok(()) => {
                let generation = self.handle().annotation_snapshot().generation;
                let mut local = self.lock_local();
                local.drawing = true;
                local.screen_id = screen_id;
                local.start = Some(pt);
                local.current_end = Some(pt);
                local.last_sent = Some(pt);
                local.preview = if mode == DrawMode::Pen {
                    vec![pt]
                } else {
                    build_shape_points(mode, pt, pt)
                };
                local.error = None;
                local.generation = generation;
                Ok(())
            }
            Err(e) => {
                let msg = e.to_string();
                self.lock_local().error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    /// Feeds a normalized pointer move into the active gesture. Pen moves
    /// closer than `PEN_THINNING_DISTANCE` to the last sent point only update
    /// the final endpoint; shapes rebuild their point list and update the
    /// live shape; the eraser hit-tests at the pointer.
    pub fn update(&self, x: f32, y: f32) -> Result<(), String> {
        let pt = norm_point(x, y)?;
        let Some((mode, screen_id, start, last_sent, generation)) = ({
            let local = self.lock_local();
            if local.drawing {
                Some((
                    local.mode,
                    local.screen_id,
                    local.start,
                    local.last_sent,
                    local.generation,
                ))
            } else {
                None
            }
        }) else {
            return Ok(());
        };

        let snap = self.handle().annotation_snapshot();
        if !snap.enabled || snap.generation != generation {
            let mut local = self.lock_local();
            local.clear_gesture();
            local.generation = snap.generation;
            return Ok(());
        }
        if snap.toggling {
            return Ok(());
        }

        match mode {
            DrawMode::Pen => {
                let should_send =
                    last_sent.is_none_or(|last| point_distance(last, pt) >= PEN_THINNING_DISTANCE);
                let mut local = self.lock_local();
                local.current_end = Some(pt);
                if should_send {
                    self.handle().annotation_append(self.inner.owner, pt);
                    local.last_sent = Some(pt);
                    if local.preview.len() < MAX_PREVIEW_POINTS {
                        local.preview.push(pt);
                    }
                }
                Ok(())
            }
            DrawMode::Line | DrawMode::Rect | DrawMode::Ellipse => {
                let pts = build_shape_points(mode, start.unwrap_or(pt), pt);
                match self
                    .handle()
                    .annotation_shape_update(self.inner.owner, pts.clone())
                {
                    Ok(()) => {
                        let mut local = self.lock_local();
                        local.current_end = Some(pt);
                        local.preview = pts;
                        Ok(())
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        self.lock_local().error = Some(msg.clone());
                        Err(msg)
                    }
                }
            }
            DrawMode::Eraser => self.erase_at(screen_id, pt.x, pt.y),
        }
    }

    /// Commits the active gesture: finishes a pen stroke, or ends a shape
    /// with `commit = true` after updating its final geometry. Clears local
    /// preview immediately.
    pub fn finish(&self) {
        let gesture = {
            let mut local = self.lock_local();
            if !local.drawing {
                None
            } else {
                let mode = local.mode;
                let start = local.start.take();
                let end = local.current_end.take();
                local.clear_gesture();
                Some((mode, start, end))
            }
        };
        let Some((mode, start, end)) = gesture else {
            return;
        };
        match mode {
            DrawMode::Pen => {
                // Mirror desktop's release: send the exact release point
                // (even when the last moves were thinned) before finishing.
                if let Some(end) = end {
                    self.handle().annotation_append(self.inner.owner, end);
                }
                self.handle().annotation_finish(self.inner.owner);
            }
            DrawMode::Line | DrawMode::Rect | DrawMode::Ellipse => {
                let ok = match (start, end) {
                    (Some(start), Some(end)) => {
                        let pts = build_shape_points(mode, start, end);
                        match self.handle().annotation_shape_update(self.inner.owner, pts) {
                            Ok(()) => true,
                            Err(e) => {
                                self.lock_local().error = Some(e.to_string());
                                false
                            }
                        }
                    }
                    _ => false,
                };
                self.handle().annotation_shape_end(self.inner.owner, ok);
            }
            DrawMode::Eraser => {}
        }
    }

    /// Cancels local in-progress state cleanly, mirroring desktop's pointer
    /// cancel path (`Escape` / `PointerGone` / tool switch): a live shape is
    /// ended with `commit = false` (discarded on the host), while a pen
    /// stroke is finished (the shared handle has no pen-discard op, so
    /// finishing is the only way to free `drawing` for the next stroke).
    pub fn cancel_stroke(&self) {
        let mode = {
            let mut local = self.lock_local();
            if !local.drawing {
                local.clear_gesture();
                None
            } else {
                let mode = local.mode;
                local.clear_gesture();
                Some(mode)
            }
        };
        match mode {
            Some(DrawMode::Pen) => self.handle().annotation_finish(self.inner.owner),
            Some(DrawMode::Line | DrawMode::Rect | DrawMode::Ellipse) => {
                self.handle().annotation_shape_end(self.inner.owner, false);
            }
            _ => {}
        }
    }

    pub fn is_drawing(&self) -> bool {
        self.lock_local().drawing
    }

    /// Local in-progress points on `screen_id` for live ink feedback while
    /// the finger is down (committed strokes come from `annotation_strokes`).
    pub fn preview_points(&self, screen_id: i32) -> Vec<Point> {
        let local = self.lock_local();
        if local.drawing && local.screen_id == screen_id && local.mode != DrawMode::Eraser {
            local.preview.clone()
        } else {
            Vec::new()
        }
    }

    pub fn undo(&self) -> Result<(), String> {
        self.history_result(self.handle().annotation_undo())
    }

    pub fn redo(&self) -> Result<(), String> {
        self.history_result(self.handle().annotation_redo())
    }

    pub fn clear(&self) -> Result<(), String> {
        self.history_result(self.handle().annotation_clear())
    }

    fn history_result(&self, result: anyhow::Result<()>) -> Result<(), String> {
        match result {
            Ok(()) => {
                self.lock_local().error = None;
                Ok(())
            }
            Err(e) => {
                let msg = e.to_string();
                self.lock_local().error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    /// Erases the topmost stroke on `screen_id` whose ink passes within a
    /// touch-friendly threshold of normalized `(x, y)`. Returns `Ok(())`
    /// silently when nothing is hit or while the annotation editor is busy
    /// (one erase in flight at a time), so dragging the eraser never spams
    /// errors.
    pub fn erase_at(&self, screen_id: i32, x: f32, y: f32) -> Result<(), String> {
        if !x.is_finite() || !y.is_finite() {
            return Ok(());
        }
        let p = Point {
            x: x.clamp(0.0, 1.0),
            y: y.clamp(0.0, 1.0),
        };
        let snap = self.handle().annotation_snapshot();
        if !snap.enabled || snap.toggling || snap.uncertain || snap.busy {
            return Ok(());
        }
        // Desktop hit-tests `6.0 + style.width * line_scale * 0.5` in rendered
        // pixels; in normalized units on a screen of `phys_w` px at `dpi`
        // scale, `line_scale / phys_w` is `dpi/100 / phys_w`. We use a
        // finger-sized base margin in place of the mouse's 6 pt.
        let (phys_w, dpi_scale) = {
            let full = self.handle().snapshot();
            let screen = full.screens.iter().find(|s| s.id == screen_id);
            let w = screen.map_or(DEFAULT_FALLBACK_WIDTH_PX, |s| s.width.max(1) as f32);
            let dpi = screen.map_or(100, |s| s.display.current_dpi);
            let dpi = if dpi == 0 { 100 } else { dpi };
            (w, dpi as f32 / 100.0)
        };

        let strokes = self.handle().annotation_strokes(screen_id);
        for stroke in strokes.iter().rev() {
            let tolerance = ERASER_BASE_TOLERANCE + 0.5 * stroke.style.width * dpi_scale / phys_w;
            if stroke_hit(stroke, p, tolerance) {
                return match self.handle().annotation_erase(stroke.id) {
                    Ok(()) => Ok(()),
                    Err(e) => {
                        if self.handle().annotation_snapshot().busy {
                            Ok(())
                        } else {
                            let msg = e.to_string();
                            self.lock_local().error = Some(msg.clone());
                            Err(msg)
                        }
                    }
                };
            }
        }
        Ok(())
    }
}

fn point_distance(a: Point, b: Point) -> f32 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    (dx * dx + dy * dy).sqrt()
}

fn norm_point(x: f32, y: f32) -> Result<Point, String> {
    if !x.is_finite() || !y.is_finite() {
        return Err("标注坐标无效".to_owned());
    }
    Ok(Point {
        x: x.clamp(0.0, 1.0),
        y: y.clamp(0.0, 1.0),
    })
}

fn clean_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Normalizes screen position `pos` inside `rect` to `0..=1` on both axes.
/// Returns `None` if `rect` is empty/non-finite or `pos` is outside `rect`.
pub fn to_remote_point(rect: egui::Rect, pos: egui::Pos2) -> Option<Point> {
    if !(rect.width() > 0.0 && rect.height() > 0.0)
        || !rect.width().is_finite()
        || !rect.height().is_finite()
        || !pos.x.is_finite()
        || !pos.y.is_finite()
        || !rect.contains(pos)
    {
        return None;
    }
    Some(Point {
        x: ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
        y: ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0),
    })
}

/// Maps normalized points back to positions in screen rectangle `rect`.
pub fn stroke_screen_points(rect: egui::Rect, points: &[Point]) -> Vec<egui::Pos2> {
    points
        .iter()
        .map(|p| {
            egui::pos2(
                rect.left() + p.x * rect.width(),
                rect.top() + p.y * rect.height(),
            )
        })
        .collect()
}

/// Builds a shape's point list from normalized drag endpoints using desktop's
/// exact convention (`src/application/viewer/annotation.rs` `shape`):
/// - Line: `[a, b]` with every vertex repeated 3 times (6 points);
/// - Rect: `[a, (b.x, a.y), b, (a.x, b.y), a]` triplicated (15 points);
/// - Ellipse: 97 points `0..=96` around the ellipse inscribed in the `a..b`
///   box (not triplicated), closed.
pub fn build_shape_points(mode: DrawMode, start: Point, end: Point) -> Vec<Point> {
    let a = Point {
        x: clean_unit(start.x),
        y: clean_unit(start.y),
    };
    let b = Point {
        x: clean_unit(end.x),
        y: clean_unit(end.y),
    };
    match mode {
        DrawMode::Rect => {
            let corners = [a, Point { x: b.x, y: a.y }, b, Point { x: a.x, y: b.y }, a];
            corners.iter().flat_map(|p| [*p, *p, *p]).collect()
        }
        DrawMode::Ellipse => {
            let cx = a.x + (b.x - a.x) * 0.5;
            let cy = a.y + (b.y - a.y) * 0.5;
            let rx = (b.x - a.x) * 0.5;
            let ry = (b.y - a.y) * 0.5;
            (0..=96)
                .map(|i| {
                    let t = i as f32 / 96.0 * std::f32::consts::TAU;
                    Point {
                        x: clean_unit(cx + t.cos() * rx),
                        y: clean_unit(cy + t.sin() * ry),
                    }
                })
                .collect()
        }
        _ => {
            // Line (and non-shape fallback): `[a, b]` triplicated.
            let corners = [a, b];
            corners.iter().flat_map(|p| [*p, *p, *p]).collect()
        }
    }
}

/// Euclidean distance (in normalized `0..=1` units) from point `p` to the
/// closed segment `a..=b`. Safe on zero-length segments.
pub fn point_segment_distance(p: Point, a: Point, b: Point) -> f32 {
    let vx = b.x - a.x;
    let vy = b.y - a.y;
    let len_sq = vx * vx + vy * vy;
    if len_sq <= f32::EPSILON {
        return point_distance(p, a);
    }
    let t = (((p.x - a.x) * vx + (p.y - a.y) * vy) / len_sq).clamp(0.0, 1.0);
    let closest = Point {
        x: a.x + vx * t,
        y: a.y + vy * t,
    };
    point_distance(p, closest)
}

/// Whether normalized point `p` is within `tolerance` (normalized units) of
/// `stroke`. Single-point strokes hit as a dot of radius `tolerance`.
pub fn stroke_hit(stroke: &Stroke, p: Point, tolerance: f32) -> bool {
    let Some(&first) = stroke.points.first() else {
        return false;
    };
    if stroke.points.len() == 1 {
        return point_distance(first, p) <= tolerance;
    }
    stroke
        .points
        .windows(2)
        .any(|pair| point_segment_distance(p, pair[0], pair[1]) <= tolerance)
}

#[cfg(test)]
mod tests {
    use super::*;
    use farwing_client_core::diagnostics::performance::PerformanceMonitor;
    use farwing_client_core::features::stream_control::controller::handle::{
        ControlEndpoints, OutgoingControlMessage,
    };
    use farwing_client_core::features::stream_control::wire;
    use farwing_client_core::media::{ConnectionMediaOptions, LocalDisplayInfo};
    use farwing_client_core::protocol::annotation::{self as ann, Op};
    use farwing_client_core::protocol::peer::{self, channel, feature};

    #[test]
    fn to_remote_point_and_back_roundtrip() {
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 100.0));
        let center = to_remote_point(rect, egui::pos2(110.0, 70.0)).unwrap();
        assert!((center.x - 0.5).abs() < 1e-6 && (center.y - 0.5).abs() < 1e-6);
        let top_left = to_remote_point(rect, rect.min).unwrap();
        assert_eq!(top_left, Point { x: 0.0, y: 0.0 });
        let bottom_right = to_remote_point(rect, rect.max).unwrap();
        assert_eq!(bottom_right, Point { x: 1.0, y: 1.0 });

        assert!(to_remote_point(rect, egui::pos2(9.99, 50.0)).is_none());
        assert!(to_remote_point(rect, egui::pos2(110.0, 120.01)).is_none());
        assert!(to_remote_point(rect, egui::pos2(f32::NAN, 50.0)).is_none());

        let zero_w = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(0.0, 100.0));
        assert!(to_remote_point(zero_w, egui::pos2(0.0, 50.0)).is_none());
        let neg_h = egui::Rect::from_min_max(egui::pos2(0.0, 10.0), egui::pos2(50.0, 10.0));
        assert!(to_remote_point(neg_h, egui::pos2(20.0, 10.0)).is_none());

        let points = [
            Point { x: 0.0, y: 0.25 },
            Point { x: 0.5, y: 0.5 },
            Point { x: 1.0, y: 0.75 },
        ];
        let screen = stroke_screen_points(rect, &points);
        for (orig, px) in points.iter().zip(screen.iter()) {
            let back = to_remote_point(rect, *px).unwrap();
            assert!((orig.x - back.x).abs() < 1e-6 && (orig.y - back.y).abs() < 1e-6);
        }
    }

    #[test]
    fn shape_points_mirror_desktop_convention() {
        let a = Point { x: 0.2, y: 0.3 };
        let b = Point { x: 0.8, y: 0.9 };

        let line = build_shape_points(DrawMode::Line, a, b);
        assert_eq!(line, vec![a, a, a, b, b, b]);

        let rect = build_shape_points(DrawMode::Rect, a, b);
        assert_eq!(rect.len(), 15);
        let expected_corners = [a, Point { x: b.x, y: a.y }, b, Point { x: a.x, y: b.y }, a];
        for (chunk, expected) in rect.chunks(3).zip(expected_corners.iter()) {
            assert_eq!(chunk, [*expected, *expected, *expected]);
        }

        // Desktop computes `shape` in screen pixels, then normalizes; the
        // ellipse formula is affine so normalized math must match it.
        let rect_px = egui::Rect::from_min_size(egui::pos2(40.0, 50.0), egui::vec2(800.0, 600.0));
        let a_px = stroke_screen_points(rect_px, &[a])[0];
        let b_px = stroke_screen_points(rect_px, &[b])[0];
        let center = a_px + (b_px - a_px) * 0.5;
        let radii = (b_px - a_px) * 0.5;
        let desktop_pts: Vec<Point> = (0..=96)
            .map(|i| {
                let t = i as f32 / 96.0 * std::f32::consts::TAU;
                let p = center + egui::vec2(t.cos() * radii.x, t.sin() * radii.y);
                to_remote_point(rect_px, p).unwrap()
            })
            .collect();
        let ellipse = build_shape_points(DrawMode::Ellipse, a, b);
        assert_eq!(ellipse.len(), 97);
        for (got, want) in ellipse.iter().zip(desktop_pts.iter()) {
            assert!((got.x - want.x).abs() < 1e-5 && (got.y - want.y).abs() < 1e-5);
        }

        for mode in DrawMode::ALL {
            for (s, e) in [(Point { x: 0.0, y: 0.0 }, Point { x: 1.0, y: 1.0 }), (b, a)] {
                for p in build_shape_points(mode, s, e) {
                    assert!(p.x.is_finite() && (0.0..=1.0).contains(&p.x));
                    assert!(p.y.is_finite() && (0.0..=1.0).contains(&p.y));
                }
            }
        }
    }

    #[test]
    fn segment_distance_and_stroke_hit() {
        let a = Point { x: 0.2, y: 0.5 };
        let b = Point { x: 0.8, y: 0.5 };
        let above = Point { x: 0.5, y: 0.56 };
        assert!((point_segment_distance(above, a, b) - 0.06).abs() < 1e-6);
        // Beyond the end point: distance clamps to endpoint b.
        let beyond = Point { x: 0.9, y: 0.5 };
        assert!((point_segment_distance(beyond, a, b) - 0.1).abs() < 1e-5);
        // Degenerate zero-length segment is safe and exact.
        assert!((point_segment_distance(beyond, a, a) - 0.7).abs() < 1e-5);

        let stroke = Stroke {
            id: 1,
            screen: 7,
            points: vec![a, b],
            style: Style::default(),
        };
        assert!(stroke_hit(&stroke, above, 0.07));
        assert!(!stroke_hit(&stroke, above, 0.05));
        let dot = Stroke {
            points: vec![a],
            ..stroke.clone()
        };
        assert!(stroke_hit(&dot, Point { x: 0.205, y: 0.5 }, 0.01));
        assert!(!stroke_hit(&dot, Point { x: 0.22, y: 0.5 }, 0.01));
        let empty = Stroke {
            points: Vec::new(),
            ..stroke
        };
        assert!(!stroke_hit(&empty, a, 1.0));
    }

    struct Session {
        handle: StreamControlHandle,
        outgoing: tokio::sync::mpsc::UnboundedReceiver<OutgoingControlMessage>,
        _replies: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    }

    fn session(supported: bool) -> Session {
        let profile = ConnectionMediaOptions::default()
            .resolve(LocalDisplayInfo::FALLBACK)
            .unwrap();
        let (handle, outgoing, replies) = StreamControlHandle::new(
            profile,
            PerformanceMonitor::new(""),
            ControlEndpoints::watching(),
            peer::hello(&[]),
        );
        handle.set_data_channel_open(channel::CONTROL, true);
        handle.set_data_channel_open(channel::SESSION, true);
        handle.set_transport_connected(true);
        let features: &[&str] = if supported {
            &[feature::ANNOTATION]
        } else {
            &[]
        };
        let host_hello = peer::hello(features);
        handle
            .handle_protocol_message(&peer::hello_response(&host_hello, 7))
            .unwrap();
        handle
            .handle_protocol_message(&wire::push(wire::SessionBody::Displays(wire::Displays {
                revision: 1,
                active: 7,
                displays: vec![
                    wire::Display {
                        id: 7,
                        width: 1920,
                        height: 1080,
                        track: 0,
                        primary: true,
                        scale: 100,
                        ..Default::default()
                    },
                    wire::Display {
                        id: 8,
                        width: 1280,
                        height: 720,
                        track: 1,
                        scale: 100,
                        ..Default::default()
                    },
                ],
            })))
            .unwrap();
        Session {
            handle,
            outgoing,
            _replies: replies,
        }
    }

    fn pump_acks(s: &mut Session) -> Vec<Op> {
        let mut ops = Vec::new();
        for _ in 0..64 {
            s.handle.annotation_tick();
            let mut drained = 0usize;
            while let Ok(msg) = s.outgoing.try_recv() {
                drained += 1;
                let Ok((header, _)) = peer::decode(&msg.payload) else {
                    continue;
                };
                match header.frame_type() {
                    Some(peer::FrameType::Annotation) => {
                        let received = ann::decode(&msg.payload)
                            .unwrap()
                            .expect("annotation frame");
                        if let Ok(body) = &received.body
                            && let Some(op) = &body.op
                        {
                            ops.push(op.clone());
                        }
                        s.handle
                            .handle_protocol_message(&ann::response(received.request_id, Ok(())))
                            .unwrap();
                    }
                    Some(peer::FrameType::Session) => {
                        // SESSION stream/turn requests also share outgoing;
                        // ACK them like a host so nothing stays pending.
                        if let Some(received) = wire::decode(&msg.payload).unwrap() {
                            s.handle
                                .handle_protocol_message(&wire::answer(received.request_id, Ok(())))
                                .unwrap();
                        }
                    }
                    _ => {}
                }
            }
            if drained == 0 {
                break;
            }
        }
        ops
    }

    async fn enabled_tool(supported: bool) -> (Session, AnnotationTool) {
        let mut s = session(supported);
        let tool = AnnotationTool::new(s.handle.clone());
        if supported {
            tool.set_enabled(true).unwrap();
            let ops = pump_acks(&mut s);
            assert!(ops.iter().any(|op| matches!(op, Op::Show(true))));
            assert!(tool.snapshot().enabled && !tool.snapshot().toggling);
        }
        (s, tool)
    }

    #[tokio::test]
    async fn style_and_mode_and_unsupported_host() {
        let s = session(true);
        let tool = AnnotationTool::new(s.handle.clone());
        let st = tool.snapshot();
        assert!(st.supported);
        assert!(!st.enabled);
        assert_eq!(st.mode, DrawMode::Pen);

        tool.set_style(0xFF44DD77, 100.0);
        assert_eq!(tool.snapshot().width, 32.0);
        tool.set_style(0xFF4488FF, 0.1);
        assert_eq!(tool.snapshot().width, 1.0);
        tool.set_style(0xFF4488FF, f32::NAN);
        assert_eq!(tool.snapshot().width, 1.0);
        tool.set_style(0xFF112233, 5.0);
        assert_eq!(tool.snapshot().color_argb, 0xFF112233);
        assert_eq!(tool.snapshot().width, 5.0);

        // Two distinct tools have distinct owners and share handle state.
        let other = AnnotationTool::new(s.handle.clone());
        assert_ne!(tool.owner(), other.owner());

        // Unsupported host: enable fails with a latched, take-once error.
        let mut bare = session(false);
        let bare_tool = AnnotationTool::new(bare.handle.clone());
        assert!(!bare_tool.snapshot().supported);
        assert!(bare_tool.set_enabled(true).is_err());
        assert!(bare_tool.snapshot().error.is_some());
        assert!(bare_tool.take_error().is_some());
        assert!(bare_tool.take_error().is_none());
        pump_acks(&mut bare);
    }

    #[tokio::test]
    async fn pen_begin_update_finish_thinning_and_history() {
        let (mut s, tool) = enabled_tool(true).await;
        tool.set_mode(DrawMode::Pen);
        tool.set_style(0xFFFF4444, 4.0);

        tool.begin(7, 0.2, 0.2).unwrap();
        assert!(tool.is_drawing());
        assert_eq!(tool.preview_points(7).len(), 1);
        assert!(tool.preview_points(8).is_empty());

        // Move smaller than 0.0015 is thinned from sent points and preview.
        tool.update(0.2005, 0.2005).unwrap();
        assert_eq!(tool.preview_points(7).len(), 1);
        // Larger moves go through; preview stays local-only until commit.
        for i in 1..=20 {
            tool.update(0.2 + i as f32 * 0.01, 0.2 + i as f32 * 0.01)
                .unwrap();
        }
        assert!(tool.preview_points(7).len() > 10);
        assert!(s.handle.annotation_strokes(7).is_empty());

        tool.finish();
        assert!(!tool.is_drawing());
        assert!(tool.preview_points(7).is_empty());
        let ops = pump_acks(&mut s);
        assert!(ops.iter().any(|op| matches!(op, Op::Draw(_))));
        let strokes = s.handle.annotation_strokes(7);
        assert_eq!(strokes.len(), 1);
        assert_eq!(
            strokes[0].style,
            Style {
                argb: 0xFFFF4444,
                width: 4.0
            }
        );
        // Exact final endpoint reached despite thinning.
        let last = *strokes[0].points.last().unwrap();
        assert!((last.x - 0.4).abs() < 1e-5 && (last.y - 0.4).abs() < 1e-5);

        // Undo and redo through the host-acknowledged state machine.
        assert!(tool.snapshot().can_undo);
        tool.undo().unwrap();
        pump_acks(&mut s);
        assert!(s.handle.annotation_strokes(7).is_empty());
        assert!(tool.snapshot().can_redo);
        tool.redo().unwrap();
        pump_acks(&mut s);
        assert_eq!(s.handle.annotation_strokes(7).len(), 1);

        tool.clear().unwrap();
        pump_acks(&mut s);
        assert!(s.handle.annotation_strokes(7).is_empty());
    }

    #[tokio::test]
    async fn shapes_commit_on_finish_and_discard_on_cancel() {
        let (mut s, tool) = enabled_tool(true).await;
        for (mode, expected_len) in [
            (DrawMode::Line, 6usize),
            (DrawMode::Rect, 15),
            (DrawMode::Ellipse, 97),
        ] {
            let before = s.handle.annotation_strokes(7).len();
            tool.set_mode(mode);
            tool.begin(7, 0.1, 0.2).unwrap();
            tool.update(0.5, 0.6).unwrap();
            assert!(tool.is_drawing());
            assert_eq!(tool.preview_points(7).len(), expected_len);

            // Live shape updates go out as `Put` previews, not committed ink yet.
            let preview_ops = pump_acks(&mut s);
            assert!(preview_ops.iter().any(|op| matches!(op, Op::Put(_))));
            assert_eq!(s.handle.annotation_strokes(7).len(), before);

            tool.finish();
            assert!(!tool.is_drawing());
            pump_acks(&mut s);
            assert!(!s.handle.annotation_snapshot().busy, "idle after finish");
            let strokes = s.handle.annotation_strokes(7);
            assert_eq!(strokes.len(), before + 1);
            assert_eq!(strokes.last().unwrap().points.len(), expected_len);

            // Next one cancelled via cancel_stroke -> discarded.
            tool.begin(7, 0.2, 0.2).unwrap();
            tool.update(0.7, 0.8).unwrap();
            pump_acks(&mut s);
            tool.cancel_stroke();
            assert!(!tool.is_drawing());
            pump_acks(&mut s);
            assert!(!s.handle.annotation_snapshot().busy, "idle after cancel");
            assert_eq!(s.handle.annotation_strokes(7).len(), before + 1);
        }
    }

    #[tokio::test]
    async fn eraser_erases_topmost_only_on_target_screen_and_skips_busy() {
        let (mut s, tool) = enabled_tool(true).await;
        // Stroke A near (0.2, 0.5) on screen 7.
        tool.begin(7, 0.15, 0.5).unwrap();
        tool.update(0.25, 0.5).unwrap();
        tool.finish();
        pump_acks(&mut s);
        // Overlapping stroke B on screen 7 (topmost = later id).
        tool.begin(7, 0.18, 0.5).unwrap();
        tool.update(0.32, 0.5).unwrap();
        tool.finish();
        pump_acks(&mut s);
        // Stroke C on screen 8 at overlapping coordinates.
        tool.begin(8, 0.15, 0.5).unwrap();
        tool.update(0.25, 0.5).unwrap();
        tool.finish();
        pump_acks(&mut s);

        assert_eq!(s.handle.annotation_strokes(7).len(), 2);
        assert_eq!(s.handle.annotation_strokes(8).len(), 1);
        let strokes7 = s.handle.annotation_strokes(7);
        let top_id = strokes7.last().unwrap().id;

        tool.erase_at(7, 0.25, 0.5).unwrap();
        let ops = pump_acks(&mut s);
        assert!(ops.iter().any(|op| matches!(op, Op::Erase(_))));
        let after = s.handle.annotation_strokes(7);
        assert_eq!(after.len(), 1);
        assert!(after.iter().all(|st| st.id != top_id));
        assert_eq!(s.handle.annotation_strokes(8).len(), 1);

        // Miss is silent Ok.
        tool.erase_at(7, 0.99, 0.99).unwrap();
        pump_acks(&mut s);
        assert_eq!(s.handle.annotation_strokes(7).len(), 1);

        // While busy (a stroke in flight), erase_at silently skips.
        tool.set_mode(DrawMode::Pen);
        tool.begin(7, 0.6, 0.6).unwrap();
        tool.finish();
        assert!(tool.snapshot().busy);
        tool.erase_at(7, 0.25, 0.5).unwrap();
        pump_acks(&mut s);

        // Eraser mode through begin/update/finish gesture also works.
        tool.set_mode(DrawMode::Eraser);
        tool.begin(8, 0.2, 0.5).unwrap();
        tool.update(0.22, 0.5).unwrap();
        tool.finish();
        assert!(!tool.is_drawing());
        pump_acks(&mut s);
        assert!(s.handle.annotation_strokes(8).is_empty());
    }

    #[tokio::test]
    async fn last_drop_leaves_and_disables_owner() {
        let (mut s, tool) = enabled_tool(true).await;
        let clone = tool.clone();
        drop(tool);
        assert!(s.handle.annotation_snapshot().enabled);
        drop(clone);
        // annotation_leave ran and triggered Op::Show(false).
        pump_acks(&mut s);
        assert!(!s.handle.annotation_snapshot().enabled);
    }
}
