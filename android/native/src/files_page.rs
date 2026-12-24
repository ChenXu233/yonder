//! Touch-friendly file transfer page over an in-session `FileManager`.
//!
//! Wide/portrait-tablet layout (`files_layout_mode`, width >=840dp or width >=720dp
//! and width > height) uses side-by-side dual panes; narrow/portrait uses
//! Remote/Local/Tasks tabs. SAF
//! multi-pick upload is the primary remote upload entry; all-files public
//! browsing stays available under a collapsed advanced section. Business logic
//! branches on `TaskState` enums, never translated `state_text` labels.

use crate::ui::theme::pal;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::file_transfer::{FileManager, FileTaskRow, is_safe_name, remote_parent};
use crate::i18n::files::{self as ft, TaskStatus};
use crate::ui::icons::Icon;
use crate::ui::{controls, settings, theme};
use egui::{Color32, RichText};
use farwing_client_core::features::file_transfer::model::{FileEntry, entry};
use farwing_client_core::features::file_transfer::state::TaskState;
use farwing_client_core::i18n::{self, Language};

pub const DELETE_CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);
pub const CANCEL_CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);
/// 48dp touch targets centered in a 64dp row leave 8dp top/bottom margins, so
/// adjacent `show_rows` rows (`item_spacing.y = 0`) have 16dp vertical clear gap.
pub const FILE_ROW_HEIGHT: f32 = 64.0;
pub const TASK_ROW_HEIGHT: f32 = 128.0;
pub const BOTTOM_BAR_H: f32 = 48.0;
pub const FILES_SUMMARY_BAR_H: f32 = 48.0;

pub const DUAL_BOTTOM_VIEW_TASKS_ID: &str = "files-dual-bottom-view-tasks";
pub const DUAL_BOTTOM_BAR_BG_ID: &str = "files-dual-bottom-bar-bg";
pub const GAP: f32 = 8.0;

pub const CANCEL_TASK_CONFIRM_BUTTON_ID: &str = "file-cancel-task-confirm";
pub const CANCEL_TASK_KEEP_BUTTON_ID: &str = "file-cancel-task-cancel";

pub const FILE_MENU_DOWNLOAD_ID: &str = "file-menu-download";
pub const FILE_MENU_RENAME_ID: &str = "file-menu-rename";
pub const FILE_MENU_DELETE_ID: &str = "file-menu-delete";
pub const FILE_MENU_UPLOAD_ID: &str = "file-menu-upload";
pub const FILE_MENU_CANCEL_ID: &str = "file-menu-cancel";

pub const SAF_UPLOAD_BUTTON_ID: &str = "files-saf-pick-upload";
pub const TAB_REMOTE_ID: &str = "files-tab-remote";
pub const TAB_LOCAL_ID: &str = "files-tab-local";
pub const TAB_TASKS_ID: &str = "files-tab-tasks";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesLayoutMode {
    Dual,
    Tabs,
}

/// Two panes on wide landscape screens; tabs on portrait/narrow screens.
pub fn files_layout_mode(w: f32, h: f32) -> FilesLayoutMode {
    if w >= 840.0 || (w >= 720.0 && w > h) {
        FilesLayoutMode::Dual
    } else {
        FilesLayoutMode::Tabs
    }
}

/// Width/height wrapper used by `show_at` (kept alongside `files_layout_mode`).
pub fn files_layout_mode_for(w: f32, h: f32) -> FilesLayoutMode {
    files_layout_mode(w, h)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilesDualRects {
    pub left: egui::Rect,
    pub right: egui::Rect,
    pub bottom_bar: egui::Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilesTabsRects {
    pub tabs: egui::Rect,
    pub summary: egui::Rect,
    pub content: egui::Rect,
}

/// Dual-pane geometry: `left`/`right` stop above the fixed bottom task bar with
/// exact `gap` separation; `bottom_bar` spans full `body_rect` width at its bottom.
pub fn files_dual_layout_rects(body_rect: egui::Rect, gap: f32) -> FilesDualRects {
    let bar_top = (body_rect.bottom() - BOTTOM_BAR_H).max(body_rect.top());
    let col_bottom = (bar_top - gap).max(body_rect.top());
    let col_w = (body_rect.width() - gap).max(0.0) * 0.5;
    let left = egui::Rect::from_min_max(
        body_rect.left_top(),
        egui::pos2(body_rect.left() + col_w, col_bottom),
    );
    let right = egui::Rect::from_min_max(
        egui::pos2((left.right() + gap).min(body_rect.right()), body_rect.top()),
        egui::pos2(body_rect.right(), col_bottom),
    );
    let bottom_bar = egui::Rect::from_min_max(
        egui::pos2(body_rect.left(), body_rect.bottom() - BOTTOM_BAR_H),
        body_rect.right_bottom(),
    );
    FilesDualRects {
        left,
        right,
        bottom_bar,
    }
}

/// Tabs geometry: 48dp tab bar, `gap`, >=48dp summary bar, `gap`, remaining content.
/// `content.bottom() == body_rect.bottom()` and nothing exceeds `body_rect`.
pub fn files_tabs_layout_rects(body_rect: egui::Rect, gap: f32) -> FilesTabsRects {
    let tabs_bottom = (body_rect.top() + 48.0).min(body_rect.bottom());
    let tabs = egui::Rect::from_min_max(
        body_rect.left_top(),
        egui::pos2(body_rect.right(), tabs_bottom),
    );
    let sum_top = (tabs.bottom() + gap).min(body_rect.bottom());
    let sum_bottom = (sum_top + FILES_SUMMARY_BAR_H).min(body_rect.bottom());
    let summary = egui::Rect::from_min_max(
        egui::pos2(body_rect.left(), sum_top),
        egui::pos2(body_rect.right(), sum_bottom),
    );
    let content_top = (summary.bottom() + gap).min(body_rect.bottom());
    let content = egui::Rect::from_min_max(
        egui::pos2(body_rect.left(), content_top),
        body_rect.right_bottom(),
    );
    FilesTabsRects {
        tabs,
        summary,
        content,
    }
}

/// Bottom task bar inner rects: `(summary_text_rect, view_button_rect)`, both
/// inside `bottom_bar`, non-overlapping with >=8dp horizontal clear gap.
pub fn files_bottom_bar_inner_rects(bottom_bar: egui::Rect) -> (egui::Rect, egui::Rect) {
    let btn_w = 96.0f32.min((bottom_bar.width() - 24.0).max(48.0));
    let btn_left = (bottom_bar.right() - GAP - btn_w).max(bottom_bar.left());
    let btn = egui::Rect::from_min_max(
        egui::pos2(btn_left, bottom_bar.top()),
        egui::pos2(
            (btn_left + btn_w).min(bottom_bar.right()),
            bottom_bar.bottom(),
        ),
    );
    let txt_left = bottom_bar.left() + GAP;
    let txt_right = (btn.left() - GAP).max(txt_left).min(bottom_bar.right());
    let txt = egui::Rect::from_min_max(
        egui::pos2(txt_left, bottom_bar.top()),
        egui::pos2(txt_right, bottom_bar.bottom()),
    );
    (txt, btn)
}

/// Tabs summary bar inner rects: left <=40% width, right remainder, inside bar
/// with >=8dp separation from each other and >=8dp side insets.
pub fn files_summary_text_rects(summary: egui::Rect) -> (egui::Rect, egui::Rect) {
    let inner_w = (summary.width() - 3.0 * GAP).max(0.0);
    let left_w = (inner_w * 0.38).max(0.0);
    let l = summary.left() + GAP;
    let left = egui::Rect::from_min_max(
        egui::pos2(l, summary.top()),
        egui::pos2((l + left_w).min(summary.right()), summary.bottom()),
    );
    let r = (left.right() + GAP).min(summary.right());
    let right = egui::Rect::from_min_max(
        egui::pos2(r, summary.top()),
        egui::pos2(
            (summary.right() - GAP).max(r).min(summary.right()),
            summary.bottom(),
        ),
    );
    (left, right)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FilesTab {
    #[default]
    Remote,
    Local,
    Tasks,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilesPageOwner {
    pub device_id: String,
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeleteConfirm {
    pub paths: Vec<String>,
    pub opened_at: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CancelTaskConfirm {
    pub key: String,
    pub name: String,
    pub opened_at: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMenuState {
    pub path: String,
    pub name: String,
    pub is_remote: bool,
    pub opened_at: Instant,
}

/// Local egui state of the file transfer page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilesPageState {
    pub selected_remote: BTreeSet<String>,
    pub selected_local: BTreeSet<String>,
    pub new_folder_name: String,
    pub show_new_folder: bool,
    pub rename_name: String,
    pub show_rename: bool,
    pub rename_target: String,
    pub delete_confirm: Option<DeleteConfirm>,
    pub owner: Option<FilesPageOwner>,
    pub tab: FilesTab,
    pub right_pane_tasks: bool,
    pub cancel_confirm: Option<CancelTaskConfirm>,
    pub file_menu: Option<FileMenuState>,
    storage_pref_synced: bool,
    initial_remote_requested: bool,
}

impl FilesPageState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn sync_owner(&mut self, owner: Option<FilesPageOwner>) {
        if self.owner != owner {
            self.reset();
            self.owner = owner;
        }
    }

    pub fn has_open_layer(&self) -> bool {
        self.delete_confirm.is_some()
            || self.cancel_confirm.is_some()
            || self.file_menu.is_some()
            || self.show_new_folder
            || self.show_rename
    }

    pub fn back_step(&mut self) -> bool {
        if self.delete_confirm.is_some() {
            self.delete_confirm = None;
            return true;
        }
        if self.cancel_confirm.is_some() {
            self.cancel_confirm = None;
            return true;
        }
        if self.file_menu.is_some() {
            self.file_menu = None;
            return true;
        }
        if self.show_new_folder || self.show_rename {
            self.close_new_folder_form();
            self.close_rename_form();
            return true;
        }
        false
    }

    pub fn arm_delete_confirm(&mut self, now: Instant) {
        self.cancel_confirm = None;
        self.file_menu = None;
        self.delete_confirm = Some(DeleteConfirm {
            paths: self.selected_remote.iter().cloned().collect(),
            opened_at: now,
        });
    }

    pub fn reconcile_delete_confirm(&mut self, now: Instant, can_use_remote: bool) {
        let keep = self
            .delete_confirm
            .as_ref()
            .is_some_and(|p| self.delete_confirm_matches(p, now, can_use_remote));
        if !keep {
            self.delete_confirm = None;
        }
    }

    pub fn arm_cancel_confirm(&mut self, key: String, name: String, now: Instant) {
        self.delete_confirm = None;
        self.file_menu = None;
        self.close_new_folder_form();
        self.close_rename_form();
        self.cancel_confirm = Some(CancelTaskConfirm {
            key,
            name,
            opened_at: now,
        });
    }

    pub fn reconcile_cancel_confirm(&mut self, now: Instant, tasks: &[FileTaskRow]) {
        let keep = self.cancel_confirm.as_ref().is_some_and(|c| {
            now.saturating_duration_since(c.opened_at) < CANCEL_CONFIRM_TIMEOUT
                && tasks
                    .iter()
                    .any(|t| t.key == c.key && !t.finished && t.state != TaskState::Cancelled)
        });
        if !keep {
            self.cancel_confirm = None;
        }
    }

    pub fn open_file_menu(&mut self, menu: FileMenuState) {
        self.delete_confirm = None;
        self.cancel_confirm = None;
        self.file_menu = Some(menu);
    }

    pub fn set_tab(&mut self, tab: FilesTab) {
        if self.tab != tab {
            self.tab = tab;
            self.close_new_folder_form();
            self.close_rename_form();
            self.file_menu = None;
            self.delete_confirm = None;
            self.cancel_confirm = None;
        }
    }

    /// Open the Tasks view in both tab and dual-pane layouts.
    pub fn open_tasks_tab(&mut self) {
        self.tab = FilesTab::Tasks;
        self.right_pane_tasks = true;
        self.file_menu = None;
        self.delete_confirm = None;
        self.cancel_confirm = None;
        self.close_new_folder_form();
        self.close_rename_form();
    }

    fn delete_confirm_matches(
        &self,
        pending: &DeleteConfirm,
        now: Instant,
        can_use_remote: bool,
    ) -> bool {
        can_use_remote
            && now.saturating_duration_since(pending.opened_at) < DELETE_CONFIRM_TIMEOUT
            && self.selected_remote.len() == pending.paths.len()
            && self.selected_remote.iter().eq(pending.paths.iter())
    }

    fn reconcile_selection(&mut self, now: Instant, can_use_remote: bool) {
        if self.show_rename
            && (self.selected_remote.len() != 1
                || !self.selected_remote.contains(&self.rename_target))
        {
            self.close_rename_form();
        }
        self.reconcile_delete_confirm(now, can_use_remote);
    }

    fn on_remote_dir_change(&mut self) {
        self.selected_remote.clear();
        self.delete_confirm = None;
        self.file_menu = None;
        self.close_new_folder_form();
        self.close_rename_form();
    }

    fn close_new_folder_form(&mut self) {
        self.show_new_folder = false;
        self.new_folder_name.clear();
    }

    fn close_rename_form(&mut self) {
        self.show_rename = false;
        self.rename_name.clear();
        self.rename_target.clear();
    }
}

pub(crate) use crate::i18n::files::FilesText;

fn lang_of(lang: Language) -> crate::i18n::Lang {
    match lang {
        Language::ZhCn => crate::i18n::Lang::Zh,
        Language::En => crate::i18n::Lang::En,
    }
}

fn files_lang() -> crate::i18n::Lang {
    lang_of(i18n::language())
}

pub(crate) fn text_for(lang: Language) -> &'static FilesText {
    ft::t(lang_of(lang))
}

fn text() -> &'static FilesText {
    text_for(i18n::language())
}

/// What the caller must apply after [`show`] returns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilesPageAction {
    /// The user tapped the header back button.
    pub back: bool,
    /// Open the system MANAGE_EXTERNAL_STORAGE settings page.
    pub open_all_files_settings: bool,
    /// The user changed the direct public-storage browsing preference.
    pub storage_pref_changed: Option<bool>,
    /// Launch SAF multi-select document picker to upload into current remote dir.
    pub start_saf_upload: bool,
}

fn human_bytes(n: u64) -> String {
    const KB: f64 = 1024.0;
    let value = n as f64;
    if value < KB {
        format!("{n} B")
    } else if value < KB * KB {
        format!("{:.1} KB", value / KB)
    } else if value < KB * KB * KB {
        format!("{:.1} MB", value / (KB * KB))
    } else {
        format!("{:.2} GB", value / (KB * KB * KB))
    }
}

fn task_status_of(row: &FileTaskRow) -> TaskStatus {
    match row.state {
        TaskState::Queued => TaskStatus::Queued,
        TaskState::Running => {
            if row.uploading {
                TaskStatus::Uploading
            } else {
                TaskStatus::Downloading
            }
        }
        TaskState::Paused => TaskStatus::Paused,
        TaskState::Failed => TaskStatus::Failed,
        TaskState::Done => TaskStatus::Done,
        TaskState::Cancelled => TaskStatus::Cancelled,
        TaskState::Skipped => TaskStatus::Skipped,
    }
}

fn state_color(row: &FileTaskRow) -> Color32 {
    match row.state {
        TaskState::Failed => pal().red,
        TaskState::Done | TaskState::Skipped => pal().green,
        TaskState::Cancelled => pal().muted,
        TaskState::Paused => pal().amber,
        TaskState::Queued | TaskState::Running => pal().accent_light,
    }
}

fn toggle_btree(set: &mut BTreeSet<String>, key: &str) {
    if set.contains(key) {
        set.remove(key);
    } else {
        set.insert(key.to_owned());
    }
}

fn small_note(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(theme::SMALL).color(pal().muted)).wrap());
}

/// Pure split of a row into non-overlapping `check` (48x48) and `body` (>=48 high)
/// touch rects separated by `GAP` (8dp) horizontally. Buttons are vertically
/// centered (`cy - 24 .. cy + 24`), leaving 8dp vertical margin in 64dp rows.
pub fn file_row_action_rects(row_rect: egui::Rect) -> (egui::Rect, egui::Rect) {
    let cy = row_rect.center().y;
    let check = egui::Rect::from_center_size(
        egui::pos2(row_rect.left() + 24.0, cy),
        egui::vec2(48.0, 48.0),
    );
    let body_left = check.right() + GAP;
    let body = egui::Rect::from_min_max(
        egui::pos2(body_left, cy - 24.0),
        egui::pos2(row_rect.right().max(body_left + 48.0), cy + 24.0),
    );
    (check, body)
}

/// Name and meta text rects inside `body` (so disjoint from `check` and inside row).
pub fn file_row_text_rects(row_rect: egui::Rect) -> (egui::Rect, egui::Rect) {
    let (_, body) = file_row_action_rects(row_rect);
    let body_w = body.width().max(0.0);
    let name_w = (body_w * 0.68).max(0.0);
    let name = egui::Rect::from_min_size(body.min, egui::vec2(name_w, body.height()));
    let meta_left = (name.right() + 4.0).min(body.right());
    let meta = egui::Rect::from_min_max(egui::pos2(meta_left, body.top()), body.max);
    (name, meta)
}

/// Task row button rects `[primary, cancel, remove]`: >=48x48, exact 8dp gaps,
/// fixed vertical slot, inside `row_rect` (for rows >=164dp wide).
pub fn task_row_action_rects(row_rect: egui::Rect) -> [egui::Rect; 3] {
    let pad = 8.0;
    let inner_w = (row_rect.width() - 2.0 * pad).max(0.0);
    let btn_w = ((inner_w - 2.0 * GAP) / 3.0).min(96.0).max(0.0);
    let x0 = row_rect.left() + pad;
    let btn_y = row_rect.top() + (row_rect.height() - 8.0 - 48.0).max(52.0);
    std::array::from_fn(|i| {
        egui::Rect::from_min_size(
            egui::pos2(x0 + i as f32 * (btn_w + GAP), btn_y),
            egui::vec2(btn_w, 48.0),
        )
    })
}

fn paint_text_in_rect(ui: &egui::Ui, rect: egui::Rect, text: &str, size: f32, color: Color32) {
    if text.is_empty() || rect.width() <= 1.0 || !ui.is_rect_visible(rect) {
        return;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        egui::FontId::proportional(size),
        color,
    );
    job.wrap.max_width = rect.width().max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.halign = egui::Align::LEFT;
    let galley = ui.painter().layout_job(job);
    let pos = egui::pos2(rect.left(), rect.center().y - galley.size().y * 0.5);
    ui.painter().with_clip_rect(rect).galley(pos, galley, color);
}

fn paint_row_bg(ui: &egui::Ui, rect: egui::Rect, selected: bool) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    ui.painter().rect_filled(
        rect.shrink2(egui::vec2(0.0, 2.0)),
        theme::CONTROL_RADIUS,
        if selected {
            pal().selection
        } else {
            pal().sidebar
        },
    );
}

fn checkbox_hit(
    ui: &egui::Ui,
    rect: egui::Rect,
    id: egui::Id,
    label: &str,
    selected: bool,
) -> bool {
    let response = ui.interact(rect, id, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Checkbox,
            ui.is_enabled(),
            label.to_owned(),
        )
    });
    if ui.is_rect_visible(rect) {
        let box_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(22.0, 22.0));
        ui.painter().rect_filled(
            box_rect,
            theme::CONTROL_RADIUS,
            if selected {
                pal().primary_fill
            } else {
                pal().surface
            },
        );
        ui.painter().rect_stroke(
            box_rect,
            theme::CONTROL_RADIUS,
            egui::Stroke::new(
                1.5,
                if selected {
                    pal().primary_fill
                } else {
                    pal().line
                },
            ),
            egui::StrokeKind::Inside,
        );
        if selected {
            let c = box_rect.center();
            let a = egui::pos2(c.x - 5.5, c.y + 0.5);
            let b = egui::pos2(c.x - 1.5, c.y + 4.5);
            let d = egui::pos2(c.x + 6.0, c.y - 4.5);
            let stroke = egui::Stroke::new(2.2, pal().primary_button_text());
            ui.painter().line_segment([a, b], stroke);
            ui.painter().line_segment([b, d], stroke);
        }
    }
    response.clicked()
}

/// Render the full file transfer page.
///
/// The caller wraps `ui` in its page frame (`CentralPanel` + `page_frame_wide`).
pub fn show(
    ui: &mut egui::Ui,
    manager: &FileManager,
    state: &mut FilesPageState,
    owner: Option<FilesPageOwner>,
    all_files_access: bool,
    storage_pref_enabled: bool,
) -> FilesPageAction {
    show_at(
        ui,
        manager,
        state,
        owner,
        all_files_access,
        storage_pref_enabled,
        Instant::now(),
    )
}

pub fn show_at(
    ui: &mut egui::Ui,
    manager: &FileManager,
    state: &mut FilesPageState,
    owner: Option<FilesPageOwner>,
    all_files_access: bool,
    storage_pref_enabled: bool,
    now: Instant,
) -> FilesPageAction {
    state.sync_owner(owner);
    manager.start();
    let mut out = FilesPageAction::default();
    let mut opened_modal_this_frame = false;
    let mut opened_cancel_modal_this_frame = false;
    let mut opened_menu_this_frame = false;

    if !state.storage_pref_synced {
        state.storage_pref_synced = true;
        manager.set_allow_all_storage(storage_pref_enabled);
    }

    {
        let snap = manager.snapshot();
        if !snap.supported {
            state.initial_remote_requested = false;
        } else if snap.allowed && !state.initial_remote_requested {
            state.initial_remote_requested = true;
            manager.open_remote(snap.remote_path.clone());
        }
    }

    let t = text();
    let had_del_before = state.delete_confirm.is_some();
    let had_cancel_before = state.cancel_confirm.is_some();
    let had_menu_before = state.file_menu.is_some();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = GAP;
        let header = settings::header(ui, t.page_title);
        if header.back {
            out.back = true;
        }

        let snapshot = manager.snapshot();
        let can_use_remote = snapshot.supported && snapshot.allowed;

        if !snapshot.supported {
            controls::banner(ui, Icon::Alert, t.banner_files_unsupported, pal().amber);
        } else if !snapshot.allowed {
            controls::banner(ui, Icon::Alert, t.banner_files_forbidden, pal().red);
        }
        if !snapshot.notice.is_empty() {
            controls::banner(ui, Icon::Alert, &snapshot.notice, pal().accent_light);
        }

        state.reconcile_selection(now, can_use_remote);
        state.reconcile_cancel_confirm(now, &snapshot.tasks);

        let gen_id = state.owner.as_ref().map_or(0, |o| o.generation);
        let body_rect = ui.available_rect_before_wrap();
        let body_w = body_rect.width();
        let body_h = body_rect.height().max(120.0);
        let layout_mode = files_layout_mode_for(body_w, body_h);

        match layout_mode {
            FilesLayoutMode::Dual => {
                let rects = files_dual_layout_rects(body_rect, GAP);
                let left_ui = &mut ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rects.left)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                );
                remote_pane(
                    left_ui,
                    manager,
                    state,
                    &snapshot,
                    now,
                    gen_id,
                    can_use_remote,
                    &mut out,
                );

                // Right column: switcher + pane strictly inside `rects.right`.
                let right_switch_rect = egui::Rect::from_min_max(
                    rects.right.left_top(),
                    egui::pos2(
                        rects.right.right(),
                        (rects.right.top() + 48.0).min(rects.right.bottom()),
                    ),
                );
                let rs_ui = &mut ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(right_switch_rect)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                );
                draw_right_switcher(rs_ui, state, right_switch_rect);
                let right_content_top =
                    (right_switch_rect.bottom() + GAP).min(rects.right.bottom());
                let right_content_rect = egui::Rect::from_min_max(
                    egui::pos2(rects.right.left(), right_content_top),
                    rects.right.right_bottom(),
                );
                let rc_ui = &mut ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(right_content_rect)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                );
                if state.right_pane_tasks {
                    tasks_pane(rc_ui, manager, state, &snapshot, now, &mut out);
                } else {
                    local_pane(
                        rc_ui,
                        manager,
                        state,
                        &snapshot,
                        all_files_access,
                        can_use_remote,
                        now,
                        gen_id,
                        &mut out,
                    );
                }

                // Fixed full-width bottom task bar (never scrolls with panes).
                draw_dual_bottom_bar(ui, state, manager, rects.bottom_bar);
                let _ = ui.allocate_rect(body_rect, egui::Sense::hover());
            }
            FilesLayoutMode::Tabs => {
                let rects = files_tabs_layout_rects(body_rect, GAP);
                draw_tab_bar(ui, state, rects.tabs, &mut opened_modal_this_frame);
                draw_tabs_summary_bar(ui, state, &snapshot, rects.summary);
                let c_ui = &mut ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rects.content)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                );
                match state.tab {
                    FilesTab::Remote => {
                        remote_pane(
                            c_ui,
                            manager,
                            state,
                            &snapshot,
                            now,
                            gen_id,
                            can_use_remote,
                            &mut out,
                        );
                    }
                    FilesTab::Local => {
                        local_pane(
                            c_ui,
                            manager,
                            state,
                            &snapshot,
                            all_files_access,
                            can_use_remote,
                            now,
                            gen_id,
                            &mut out,
                        );
                    }
                    FilesTab::Tasks => {
                        tasks_pane(c_ui, manager, state, &snapshot, now, &mut out);
                    }
                }
                let _ = ui.allocate_rect(body_rect, egui::Sense::hover());
            }
        }
    });

    if !had_del_before && state.delete_confirm.is_some() {
        opened_modal_this_frame = true;
    }
    if !had_cancel_before && state.cancel_confirm.is_some() {
        opened_cancel_modal_this_frame = true;
    }
    if !had_menu_before && state.file_menu.is_some() {
        opened_menu_this_frame = true;
    }

    // ------------------------------------------------ modals / menus (once each)
    {
        let snap = manager.snapshot();
        let can_use_remote = snap.supported && snap.allowed;
        state.reconcile_selection(now, can_use_remote);
        state.reconcile_cancel_confirm(now, &snap.tasks);

        if let Some(pending) = state.delete_confirm.clone() {
            let action = delete_confirm_modal(
                ui.ctx(),
                &snap.remote_entries,
                &pending,
                now,
                opened_modal_this_frame,
            );
            match action {
                DeleteModalAction::None => {}
                DeleteModalAction::Cancel => {
                    state.delete_confirm = None;
                }
                DeleteModalAction::Confirm => {
                    if state.delete_confirm_matches(&pending, now, can_use_remote) {
                        let rename_in_paths = !state.rename_target.is_empty()
                            && pending.paths.contains(&state.rename_target);
                        manager.delete_remote(pending.paths);
                        state.selected_remote.clear();
                        state.delete_confirm = None;
                        if rename_in_paths {
                            state.close_rename_form();
                        }
                    } else {
                        state.delete_confirm = None;
                    }
                }
            }
        }

        if state.delete_confirm.is_none()
            && let Some(pending) = state.cancel_confirm.clone()
        {
            let action = cancel_task_modal(ui.ctx(), &pending, now, opened_cancel_modal_this_frame);
            match action {
                CancelModalAction::None => {}
                CancelModalAction::Close => {
                    state.cancel_confirm = None;
                }
                CancelModalAction::Confirm => {
                    let fresh = manager.snapshot();
                    let still_valid = now.saturating_duration_since(pending.opened_at)
                        < CANCEL_CONFIRM_TIMEOUT
                        && fresh.tasks.iter().any(|t| {
                            t.key == pending.key && !t.finished && t.state != TaskState::Cancelled
                        });
                    state.cancel_confirm = None;
                    if still_valid {
                        manager.cancel(&pending.key);
                    }
                }
            }
        }

        if state.delete_confirm.is_none()
            && state.cancel_confirm.is_none()
            && let Some(menu) = state.file_menu.clone()
        {
            let can_use_remote = snap.supported && snap.allowed;
            let remote_is_roots = snap.remote_path.is_empty() || snap.remote_path == ":/";
            let m_action = file_menu_modal(ui.ctx(), &menu, now, opened_menu_this_frame);
            match m_action {
                FileMenuAction::None => {}
                FileMenuAction::Close => {
                    state.file_menu = None;
                }
                FileMenuAction::Download => {
                    let e = FileEntry {
                        entry_type: entry::FILE,
                        name: menu.name.clone(),
                        full_path: menu.path.clone(),
                        ..Default::default()
                    };
                    manager.download(vec![e], PathBuf::from(&snap.local_path));
                    state.file_menu = None;
                }
                FileMenuAction::Rename => {
                    state.selected_remote = BTreeSet::from([menu.path.clone()]);
                    state.rename_name = menu.name.clone();
                    state.rename_target = menu.path.clone();
                    state.close_new_folder_form();
                    state.show_rename = true;
                    state.tab = FilesTab::Remote;
                    state.file_menu = None;
                    crate::native_fields::clear_field_error(
                        ui.ctx(),
                        crate::native_fields::KEY_FILES_RENAME,
                    );
                }
                FileMenuAction::Delete => {
                    state.selected_remote = BTreeSet::from([menu.path.clone()]);
                    state.file_menu = None;
                    state.arm_delete_confirm(now);
                }
                FileMenuAction::UploadHere => {
                    if can_use_remote && !remote_is_roots {
                        let _ = manager.upload(PathBuf::from(&menu.path), snap.remote_path.clone());
                    } else {
                        manager.set_notice(t.notice_upload_needs_subdir.to_owned());
                    }
                    state.file_menu = None;
                }
            }
        }
    }

    let end_snap = manager.snapshot();
    let active = end_snap.tasks.iter().any(|t| !t.finished)
        || end_snap.remote_busy
        || state.cancel_confirm.is_some()
        || state.file_menu.is_some();
    if active {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
    out
}

fn task_summary_line(t: &FilesText, ts: crate::file_transfer::FileTaskSummary) -> String {
    format!(
        "{} {} · {} {} · {} {}",
        t.state_running, ts.active, t.state_done, ts.done, t.state_failed, ts.failed
    )
}

fn draw_dual_bottom_bar(
    ui: &mut egui::Ui,
    state: &mut FilesPageState,
    manager: &FileManager,
    bar: egui::Rect,
) {
    let t = text();
    if ui.is_rect_visible(bar) {
        ui.painter().rect_filled(bar, 0.0, pal().surface);
        ui.painter().line_segment(
            [bar.left_top(), bar.right_top()],
            egui::Stroke::new(1.0, pal().line),
        );
    }
    // Background click rect registered FIRST so the view button below wins overlap.
    let bg_resp = ui.interact(
        bar,
        egui::Id::new(DUAL_BOTTOM_BAR_BG_ID),
        egui::Sense::click(),
    );
    let (txt_rect, btn_rect) = files_bottom_bar_inner_rects(bar);
    let line = task_summary_line(t, manager.task_summary());
    paint_text_in_rect(ui, txt_rect, &line, theme::SMALL, pal().text);
    let btn_resp = modal_button(
        ui,
        btn_rect,
        egui::Id::new(DUAL_BOTTOM_VIEW_TASKS_ID),
        t.task_list,
        pal().sidebar,
        pal().text,
    );
    if btn_resp.clicked() || bg_resp.clicked() {
        state.right_pane_tasks = true;
        ui.ctx().request_repaint();
    }
}

fn draw_tabs_summary_bar(
    ui: &mut egui::Ui,
    state: &FilesPageState,
    snapshot: &crate::file_transfer::FileManagerSnapshot,
    summary: egui::Rect,
) {
    if ui.is_rect_visible(summary) {
        ui.painter()
            .rect_filled(summary, theme::CONTROL_RADIUS, pal().surface);
    }
    let (left_rect, right_rect) = files_summary_text_rects(summary);
    let t = text();
    let left_txt = ft::fmt_selected_summary(
        files_lang(),
        state.selected_remote.len(),
        state.selected_local.len(),
    );
    let target = if snapshot.remote_path.is_empty() || snapshot.remote_path == ":/" {
        t.remote_roots_label
    } else {
        snapshot.remote_path.as_str()
    };
    let right_txt = format!("{}：{}", t.target_path, target);
    paint_text_in_rect(ui, left_rect, &left_txt, theme::SMALL, pal().text);
    paint_text_in_rect(ui, right_rect, &right_txt, theme::SMALL, pal().muted);
}

fn draw_tab_bar(
    ui: &mut egui::Ui,
    state: &mut FilesPageState,
    rect: egui::Rect,
    opened_modal: &mut bool,
) {
    let t = text();
    let btn_w = ((rect.width() - 2.0 * GAP) / 3.0).max(48.0);
    let tabs = [
        (FilesTab::Remote, TAB_REMOTE_ID, t.remote_tab),
        (FilesTab::Local, TAB_LOCAL_ID, t.local_tab),
        (FilesTab::Tasks, TAB_TASKS_ID, t.tasks_tab),
    ];
    for (i, (tab, id_str, label)) in tabs.into_iter().enumerate() {
        let x = rect.left() + i as f32 * (btn_w + GAP);
        let r = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(btn_w, 48.0));
        let (fill, fg) = if state.tab == tab {
            (pal().primary_fill, pal().primary_button_text())
        } else {
            (pal().sidebar, pal().text)
        };
        if modal_button(ui, r, egui::Id::new(id_str), label, fill, fg).clicked() {
            state.set_tab(tab);
            *opened_modal = false;
        }
    }
}

fn draw_right_switcher(ui: &mut egui::Ui, state: &mut FilesPageState, rect: egui::Rect) {
    let t = text();
    let btn_w = ((rect.width() - GAP) * 0.5).max(48.0);
    let specs = [
        (false, TAB_LOCAL_ID, t.local_tab),
        (true, TAB_TASKS_ID, t.tasks_tab),
    ];
    for (i, (is_tasks, id_str, label)) in specs.into_iter().enumerate() {
        let x = rect.left() + i as f32 * (btn_w + GAP);
        let r = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(btn_w, 48.0));
        let selected = state.right_pane_tasks == is_tasks;
        let (fill, fg) = if selected {
            (pal().primary_fill, pal().primary_button_text())
        } else {
            (pal().sidebar, pal().text)
        };
        if modal_button(ui, r, egui::Id::new(id_str), label, fill, fg).clicked() {
            state.right_pane_tasks = is_tasks;
        }
    }
}

fn remote_pane(
    ui: &mut egui::Ui,
    manager: &FileManager,
    state: &mut FilesPageState,
    snapshot: &crate::file_transfer::FileManagerSnapshot,
    now: Instant,
    gen_id: u64,
    can_use_remote: bool,
    out: &mut FilesPageAction,
) {
    let t = text();
    let w = ui.available_width().max(1.0);
    let remote_is_roots = snapshot.remote_path.is_empty() || snapshot.remote_path == ":/";

    ui.shrink_clip_rect(ui.max_rect());
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = GAP;

        // Row 1: up / refresh / current path
        let (r1, _) = ui.allocate_exact_size(egui::vec2(w, 48.0), egui::Sense::hover());
        let up_rect = egui::Rect::from_min_size(r1.min, egui::vec2(64.0, 48.0));
        let ref_rect = egui::Rect::from_min_size(
            egui::pos2(up_rect.right() + GAP, r1.top()),
            egui::vec2(64.0, 48.0),
        );
        if modal_button(
            ui,
            up_rect,
            egui::Id::new("files-remote-up"),
            t.up,
            pal().sidebar,
            pal().text,
        )
        .clicked()
            && !remote_is_roots
        {
            state.on_remote_dir_change();
            manager.open_remote(remote_parent(&snapshot.remote_path));
        }
        if modal_button(
            ui,
            ref_rect,
            egui::Id::new("files-remote-refresh"),
            t.refresh,
            pal().sidebar,
            pal().text,
        )
        .clicked()
        {
            manager.refresh_remote();
        }
        let path_rect = egui::Rect::from_min_max(
            egui::pos2(ref_rect.right() + GAP, r1.top()),
            egui::pos2(r1.right(), r1.bottom()),
        );
        let label = if remote_is_roots {
            t.remote_roots_label
        } else {
            snapshot.remote_path.as_str()
        };
        paint_text_in_rect(ui, path_rect, label, theme::SMALL, pal().muted);

        // Prominent SAF upload primary button.
        let (safr, _) = ui.allocate_exact_size(egui::vec2(w, 48.0), egui::Sense::hover());
        if modal_button(
            ui,
            safr,
            egui::Id::new(SAF_UPLOAD_BUTTON_ID),
            t.pick_files_upload,
            pal().primary_fill,
            pal().primary_button_text(),
        )
        .clicked()
        {
            out.start_saf_upload = true;
        }

        // 2x2 action grid (48dp height, 8dp gaps, non-overlapping fixed rects).
        let col_w = ((w - GAP) * 0.5).max(48.0);
        let row_a_y = ui.cursor().top();
        let grid_a =
            egui::Rect::from_min_size(egui::pos2(ui.cursor().left(), row_a_y), egui::vec2(w, 48.0));
        let _ = ui.allocate_exact_size(egui::vec2(w, 48.0), egui::Sense::hover());
        let left_a = egui::Rect::from_min_size(grid_a.min, egui::vec2(col_w, 48.0));
        let right_a = egui::Rect::from_min_size(
            egui::pos2((grid_a.left() + col_w + GAP).min(grid_a.right()), row_a_y),
            egui::vec2(col_w, 48.0),
        );
        if modal_button(
            ui,
            left_a,
            egui::Id::new("file-new-folder-btn"),
            t.new_folder,
            pal().sidebar,
            pal().text,
        )
        .clicked()
        {
            if state.show_new_folder {
                state.close_new_folder_form();
            } else {
                state.close_rename_form();
                state.show_new_folder = true;
            }
        }
        let one_selected = state.selected_remote.len() == 1;
        if modal_button(
            ui,
            right_a,
            egui::Id::new("file-rename-selected-btn"),
            t.rename_selected,
            pal().sidebar,
            pal().text,
        )
        .clicked()
            && one_selected
        {
            if let Some(path) = state.selected_remote.iter().next().cloned() {
                state.close_new_folder_form();
                state.rename_name = snapshot
                    .remote_entries
                    .iter()
                    .find(|e| e.full_path == path)
                    .map(|e| e.name.clone())
                    .unwrap_or_default();
                state.rename_target = path;
                state.show_rename = true;
            }
        }

        let grid_b_y = ui.cursor().top();
        let _ = ui.allocate_exact_size(egui::vec2(w, 48.0), egui::Sense::hover());
        let grid_b =
            egui::Rect::from_min_size(egui::pos2(grid_a.left(), grid_b_y), egui::vec2(w, 48.0));
        let left_b = egui::Rect::from_min_size(grid_b.min, egui::vec2(col_w, 48.0));
        let right_b = egui::Rect::from_min_size(
            egui::pos2((grid_b.left() + col_w + GAP).min(grid_b.right()), grid_b_y),
            egui::vec2(col_w, 48.0),
        );
        let n_sel = state.selected_remote.len();
        if modal_button(
            ui,
            left_b,
            egui::Id::new("file-delete-selected-btn"),
            text().delete_selected,
            pal().sidebar,
            pal().text,
        )
        .clicked()
            && n_sel > 0
            && can_use_remote
        {
            state.arm_delete_confirm(now);
        }
        let can_dl_sel =
            !state.selected_remote.is_empty() && can_use_remote && !snapshot.local_path.is_empty();
        if modal_button(
            ui,
            right_b,
            egui::Id::new("file-download-selected-btn"),
            t.download_selected_to_local,
            pal().sidebar,
            pal().text,
        )
        .clicked()
            && can_dl_sel
        {
            let chosen: Vec<FileEntry> = snapshot
                .remote_entries
                .iter()
                .filter(|e| state.selected_remote.contains(&e.full_path))
                .cloned()
                .collect();
            manager.download(chosen, PathBuf::from(&snapshot.local_path));
            state.selected_remote.clear();
            state.delete_confirm = None;
            state.close_rename_form();
        }

        state.reconcile_selection(now, can_use_remote);

        if state.show_new_folder {
            show_new_folder_form(
                ui,
                manager,
                state,
                snapshot,
                can_use_remote,
                remote_is_roots,
            );
        }
        if state.show_rename {
            show_rename_form(ui, manager, state, can_use_remote);
        }

        if let Some(err) = &snapshot.remote_error {
            small_note(ui, err);
        }

        // Remaining vertical space for virtualized remote list.
        let list_h = (ui.max_rect().bottom() - ui.cursor().top()).max(0.0);
        if snapshot.remote_busy && snapshot.remote_entries.is_empty() {
            small_note(ui, t.loading_remote_dir);
        } else if snapshot.remote_entries.is_empty() {
            small_note(ui, t.dir_empty_note);
        } else {
            egui::ScrollArea::vertical()
                .id_salt(("files-remote-list", gen_id, snapshot.remote_path.as_str()))
                .max_height(list_h)
                .auto_shrink([false, false])
                .show_rows(
                    ui,
                    FILE_ROW_HEIGHT,
                    snapshot.remote_entries.len(),
                    |ui, range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for i in range {
                            if let Some(e) = snapshot.remote_entries.get(i) {
                                remote_row(
                                    ui,
                                    e,
                                    state,
                                    manager,
                                    can_use_remote,
                                    now,
                                    gen_id,
                                    FILE_ROW_HEIGHT,
                                );
                            }
                        }
                    },
                );
        }
    });
}

fn show_new_folder_form(
    ui: &mut egui::Ui,
    manager: &FileManager,
    state: &mut FilesPageState,
    snapshot: &crate::file_transfer::FileManagerSnapshot,
    can_use_remote: bool,
    remote_is_roots: bool,
) {
    use crate::native_fields as nf;
    let t = text();
    let key = nf::KEY_FILES_NEW_FOLDER;
    let row_width = ui.available_width();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
        let field_w = (row_width - 200.0).max(120.0).min(row_width);
        let field_response = controls::native_field_slot(
            ui,
            key,
            egui::Id::new("file-transfer-new-folder"),
            egui::vec2(field_w, theme::CONTROL_HEIGHT),
            crate::native_fields::NativeFieldKind::FileName,
            t.new_folder_name_hint,
            t.new_folder_name_hint,
            &mut state.new_folder_name,
            false,
            false,
            true,
            true,
            false,
        );
        if field_response.changed() {
            nf::clear_field_error(ui.ctx(), key);
        }
        let draft = state.new_folder_name.trim().to_owned();
        let ok = is_safe_name(&draft)
            && !draft.chars().any(|c| (c as u32) < 32)
            && !remote_is_roots
            && can_use_remote;
        let confirm_ev = nf::take_files_confirm(ui.ctx(), key);
        let ok_btn = ui.add_enabled(ok, egui::Button::new(t.ok).min_size(egui::vec2(48.0, 48.0)));
        if (confirm_ev && ok) || ok_btn.clicked() {
            manager.mkdir_remote(snapshot.remote_path.clone(), draft);
            state.close_new_folder_form();
            nf::clear_field_error(ui.ctx(), key);
            nf::request_hide_ime(ui.ctx());
        } else if confirm_ev && !ok {
            nf::set_field_error(
                ui.ctx(),
                key,
                crate::i18n::files::t(crate::i18n::lang()).invalid_or_unwritable_name,
            );
        }
        if ui
            .button(i18n::messages(i18n::language()).common.cancel)
            .clicked()
        {
            state.close_new_folder_form();
            nf::clear_field_error(ui.ctx(), key);
            nf::request_hide_ime(ui.ctx());
        }
    });
    let ferr = nf::field_error(ui.ctx(), key);
    if !ferr.is_empty() {
        small_note(ui, &ferr);
    }
    if remote_is_roots {
        small_note(ui, t.mkdir_needs_subdir);
    }
}

fn show_rename_form(
    ui: &mut egui::Ui,
    manager: &FileManager,
    state: &mut FilesPageState,
    can_use_remote: bool,
) {
    use crate::native_fields as nf;
    let t = text();
    let key = nf::KEY_FILES_RENAME;
    let row_width = ui.available_width();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
        let field_w = (row_width - 220.0).max(120.0).min(row_width);
        let field_response = controls::native_field_slot(
            ui,
            key,
            egui::Id::new("file-transfer-rename"),
            egui::vec2(field_w, theme::CONTROL_HEIGHT),
            crate::native_fields::NativeFieldKind::FileName,
            t.rename_hint,
            t.rename_name_label,
            &mut state.rename_name,
            false,
            false,
            true,
            true,
            false,
        );
        if field_response.changed() {
            nf::clear_field_error(ui.ctx(), key);
        }
        let draft = state.rename_name.trim().to_owned();
        let ok = is_safe_name(&draft) && !draft.chars().any(|c| (c as u32) < 32) && can_use_remote;
        let confirm_ev = nf::take_files_confirm(ui.ctx(), key);
        let ok_btn = ui.add_enabled(ok, egui::Button::new(t.ok).min_size(egui::vec2(48.0, 48.0)));
        if (confirm_ev && ok) || ok_btn.clicked() {
            manager.rename_remote(state.rename_target.clone(), draft);
            state.close_rename_form();
            state.selected_remote.clear();
            nf::clear_field_error(ui.ctx(), key);
            nf::request_hide_ime(ui.ctx());
        } else if confirm_ev && !ok {
            nf::set_field_error(
                ui.ctx(),
                key,
                crate::i18n::files::t(crate::i18n::lang()).invalid_or_unwritable_name,
            );
        }
        if ui
            .button(i18n::messages(i18n::language()).common.cancel)
            .clicked()
        {
            state.close_rename_form();
            nf::clear_field_error(ui.ctx(), key);
            nf::request_hide_ime(ui.ctx());
        }
    });
    let ferr = nf::field_error(ui.ctx(), key);
    if !ferr.is_empty() {
        small_note(ui, &ferr);
    }
}

fn local_pane(
    ui: &mut egui::Ui,
    manager: &FileManager,
    state: &mut FilesPageState,
    snapshot: &crate::file_transfer::FileManagerSnapshot,
    all_files_access: bool,
    can_use_remote: bool,
    now: Instant,
    gen_id: u64,
    out: &mut FilesPageAction,
) {
    let _ = now;
    let t = text();
    let w = ui.available_width().max(1.0);
    let remote_is_roots = snapshot.remote_path.is_empty() || snapshot.remote_path == ":/";

    ui.shrink_clip_rect(ui.max_rect());
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = GAP;

        let (r1, _) = ui.allocate_exact_size(egui::vec2(w, 48.0), egui::Sense::hover());
        let up_rect = egui::Rect::from_min_size(r1.min, egui::vec2(64.0, 48.0));
        let up_dir = manager.local_up_dir();
        if modal_button(
            ui,
            up_rect,
            egui::Id::new("files-local-up"),
            t.up,
            pal().sidebar,
            pal().text,
        )
        .clicked()
            && let Some(up) = up_dir
        {
            manager.open_local(up);
            state.selected_local.clear();
        }
        let path_rect = egui::Rect::from_min_max(
            egui::pos2(up_rect.right() + GAP, r1.top()),
            egui::pos2(r1.right(), r1.bottom()),
        );
        paint_text_in_rect(
            ui,
            path_rect,
            &snapshot.local_path,
            theme::SMALL,
            pal().muted,
        );

        let col_w = ((w - GAP) * 0.5).max(48.0);
        let (r2, _) = ui.allocate_exact_size(egui::vec2(w, 48.0), egui::Sense::hover());
        let up_btn_rect = egui::Rect::from_min_size(r2.min, egui::vec2(col_w, 48.0));
        let exp_btn_rect = egui::Rect::from_min_size(
            egui::pos2((r2.left() + col_w + GAP).min(r2.right()), r2.top()),
            egui::vec2(col_w, 48.0),
        );
        if modal_button(
            ui,
            up_btn_rect,
            egui::Id::new("file-upload-selected-btn"),
            t.upload_selected_to_remote,
            pal().sidebar,
            pal().text,
        )
        .clicked()
        {
            let can_upload = !state.selected_local.is_empty() && can_use_remote && !remote_is_roots;
            if can_upload {
                let paths: Vec<PathBuf> = snapshot
                    .local_entries
                    .iter()
                    .filter(|e| state.selected_local.contains(&e.full_path))
                    .map(|e| PathBuf::from(&e.full_path))
                    .collect();
                let _ = manager.upload_many(paths, snapshot.remote_path.clone());
                state.selected_local.clear();
            } else {
                manager.set_notice(t.notice_upload_needs_subdir.to_owned());
            }
        }
        if modal_button(
            ui,
            exp_btn_rect,
            egui::Id::new("file-export-selected-btn"),
            t.export_to_downloads_action,
            pal().sidebar,
            pal().text,
        )
        .clicked()
        {
            if state.selected_local.is_empty() {
                manager.set_notice(t.notice_select_export_file.to_owned());
            } else {
                let files: Vec<&FileEntry> = snapshot
                    .local_entries
                    .iter()
                    .filter(|e| {
                        state.selected_local.contains(&e.full_path) && e.entry_type == entry::FILE
                    })
                    .collect();
                if files.is_empty() {
                    manager.set_notice(t.export_files_only.to_owned());
                } else {
                    for e in files {
                        manager.export_local_to_downloads(PathBuf::from(&e.full_path));
                    }
                }
            }
        }

        // Advanced public-storage access: collapsed by default.
        egui::CollapsingHeader::new(
            RichText::new(t.all_files_permission_advanced)
                .size(theme::SMALL)
                .color(pal().text),
        )
        .id_salt(("files-adv-storage", gen_id))
        .default_open(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
            let cw = ui.available_width().max(1.0);
            if !all_files_access {
                let (br, _) = ui.allocate_exact_size(egui::vec2(cw, 48.0), egui::Sense::hover());
                if modal_button(
                    ui,
                    br,
                    egui::Id::new("files-open-all-files-settings"),
                    t.enable_all_files_settings,
                    pal().sidebar,
                    pal().text,
                )
                .clicked()
                {
                    out.open_all_files_settings = true;
                }
            }
            let (cr, _) = ui.allocate_exact_size(egui::vec2(cw, 48.0), egui::Sense::hover());
            let (chk_rect, lbl_rect) = file_row_action_rects(cr);
            let mut allow_all = manager.allow_all_storage();
            let mut clicked = checkbox_hit(
                ui,
                chk_rect,
                egui::Id::new(("files-allow-all-chk", gen_id)),
                t.browse_public_storage_checkbox,
                allow_all,
            );
            let lbl_resp = ui.interact(
                lbl_rect,
                egui::Id::new(("files-allow-all-lbl", gen_id)),
                egui::Sense::click(),
            );
            clicked |= lbl_resp.clicked();
            paint_text_in_rect(
                ui,
                lbl_rect,
                t.browse_public_storage_checkbox,
                theme::SMALL,
                pal().text,
            );
            if clicked {
                allow_all = !allow_all;
                manager.set_allow_all_storage(allow_all);
                out.storage_pref_changed = Some(allow_all);
            }
        });

        let list_h = (ui.max_rect().bottom() - ui.cursor().top()).max(0.0);
        if snapshot.local_entries.is_empty() {
            small_note(ui, t.dir_empty_note);
        } else {
            egui::ScrollArea::vertical()
                .id_salt(("files-local-list", gen_id, snapshot.local_path.as_str()))
                .max_height(list_h)
                .auto_shrink([false, false])
                .show_rows(
                    ui,
                    FILE_ROW_HEIGHT,
                    snapshot.local_entries.len(),
                    |ui, range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for i in range {
                            if let Some(e) = snapshot.local_entries.get(i) {
                                local_row(ui, e, state, manager, now, gen_id, FILE_ROW_HEIGHT);
                            }
                        }
                    },
                );
        }
    });
}

fn tasks_pane(
    ui: &mut egui::Ui,
    manager: &FileManager,
    state: &mut FilesPageState,
    snapshot: &crate::file_transfer::FileManagerSnapshot,
    now: Instant,
    out: &mut FilesPageAction,
) {
    let _ = out;
    let t = text();
    let w = ui.available_width().max(1.0);
    ui.shrink_clip_rect(ui.max_rect());
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = GAP;
        let (hr, _) = ui.allocate_exact_size(egui::vec2(w, 48.0), egui::Sense::hover());
        let btn_w = (w * 0.45).clamp(96.0, 160.0).min(w);
        let title_rect =
            egui::Rect::from_min_size(hr.min, egui::vec2((w - btn_w - GAP).max(0.0), 48.0));
        let btn_rect = egui::Rect::from_min_size(
            egui::pos2(hr.right() - btn_w, hr.top()),
            egui::vec2(btn_w, 48.0),
        );
        paint_text_in_rect(
            ui,
            title_rect,
            t.transfer_tasks_header,
            theme::SECTION,
            pal().text,
        );
        let has_finished = snapshot.tasks.iter().any(|t| t.finished);
        if modal_button(
            ui,
            btn_rect,
            egui::Id::new("files-clear-finished"),
            t.clear_finished,
            pal().sidebar,
            pal().text,
        )
        .clicked()
            && has_finished
        {
            manager.clear_finished();
        }

        let summary = task_summary_line(t, manager.task_summary());
        let (sr, _) = ui.allocate_exact_size(egui::vec2(w, 24.0), egui::Sense::hover());
        paint_text_in_rect(ui, sr, &summary, theme::SMALL, pal().muted);

        let list_h = (ui.max_rect().bottom() - ui.cursor().top()).max(0.0);
        if snapshot.tasks.is_empty() {
            small_note(ui, t.no_transfer_tasks);
        } else {
            let gen_id = state.owner.as_ref().map_or(0, |o| o.generation);
            egui::ScrollArea::vertical()
                .id_salt(("files-tasks-list", gen_id, "tasks"))
                .max_height(list_h)
                .auto_shrink([false, false])
                .show_rows(ui, TASK_ROW_HEIGHT, snapshot.tasks.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for i in range {
                        if let Some(row) = snapshot.tasks.get(i) {
                            task_row(ui, row, manager, state, now, gen_id, TASK_ROW_HEIGHT);
                        }
                    }
                });
        }
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeleteModalAction {
    None,
    Cancel,
    Confirm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CancelModalAction {
    None,
    Close,
    Confirm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileMenuAction {
    None,
    Close,
    Download,
    Rename,
    Delete,
    UploadHere,
}

const DELETE_MODAL_CONTENT_HEIGHT: f32 = 260.0;
const DELETE_MODAL_BUTTON_Y: f32 = 196.0;
const CANCEL_MODAL_CONTENT_HEIGHT: f32 = 216.0;
const CANCEL_MODAL_BUTTON_Y: f32 = 152.0;

fn remote_display_name(path: &str, entries: &[FileEntry]) -> String {
    if let Some(e) = entries.iter().find(|e| e.full_path == path) {
        return e.name.clone();
    }
    let trimmed = path.trim_end_matches(['/', '\\']);
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or("");
    if base.is_empty() {
        path.to_owned()
    } else {
        base.to_owned()
    }
}

fn put_modal_label(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    text: String,
    size: f32,
    color: Color32,
    strong: bool,
) {
    if text.is_empty() {
        return;
    }
    let mut rt = RichText::new(text).size(size).color(color);
    if strong {
        rt = rt
            .strong()
            .family(crate::ui::theme::bold_family_for(ui.ctx()));
    }
    ui.put(
        rect,
        egui::Label::new(rt)
            .truncate()
            .halign(egui::Align::LEFT)
            .selectable(false),
    );
}

fn modal_button(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    id: egui::Id,
    label: &str,
    fill: Color32,
    text_color: Color32,
) -> egui::Response {
    let response = ui.interact(rect, id, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        let bg = if response.is_pointer_button_down_on() {
            fill.gamma_multiply(0.85)
        } else if response.hovered() {
            fill.gamma_multiply(1.12)
        } else {
            fill
        };
        ui.painter().rect_filled(rect, theme::CONTROL_RADIUS, bg);
        ui.painter().rect_stroke(
            rect,
            theme::CONTROL_RADIUS,
            egui::Stroke::new(1.0, pal().line),
            egui::StrokeKind::Inside,
        );
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.to_owned(),
            egui::FontId::proportional(theme::BODY),
            text_color,
        );
        job.wrap.max_width = (rect.width() - 16.0).max(1.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        job.halign = egui::Align::LEFT;
        let galley = ui.painter().layout_job(job);
        let pos = egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter()
            .with_clip_rect(rect)
            .galley(pos, galley, text_color);
    }
    response
}

fn delete_confirm_modal(
    ctx: &egui::Context,
    entries: &[FileEntry],
    pending: &DeleteConfirm,
    now: Instant,
    opened_this_frame: bool,
) -> DeleteModalAction {
    let lang = i18n::language();
    let t = text_for(lang);
    let cancel_label = i18n::messages(lang).common.cancel;
    let screen_w = ctx.content_rect().width();
    let outer_w = (screen_w - 2.0 * theme::PAGE_MARGIN).clamp(280.0, 380.0);
    let content_w = (outer_w - 36.0).max(200.0);
    let frame = egui::Frame::new()
        .fill(pal().surface)
        .stroke(egui::Stroke::new(1.0, pal().line))
        .corner_radius(theme::PANEL_RADIUS)
        .inner_margin(egui::Margin::symmetric(17, 17));

    let modal_resp = egui::Modal::new(egui::Id::new("file-transfer-delete-confirm"))
        .frame(frame)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(content_w, DELETE_MODAL_CONTENT_HEIGHT),
                egui::Sense::hover(),
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                let x = rect.left();
                let w = rect.width();
                let top = rect.top();

                put_modal_label(
                    ui,
                    egui::Rect::from_min_size(egui::pos2(x, top), egui::vec2(w, 32.0)),
                    (t.delete_title)(pending.paths.len()),
                    theme::SECTION,
                    pal().text,
                    true,
                );
                put_modal_label(
                    ui,
                    egui::Rect::from_min_size(egui::pos2(x, top + 38.0), egui::vec2(w, 24.0)),
                    t.delete_consequence.to_owned(),
                    theme::BODY,
                    pal().muted,
                    false,
                );

                let preview_rect =
                    egui::Rect::from_min_size(egui::pos2(x, top + 74.0), egui::vec2(w, 96.0));
                ui.painter()
                    .rect_filled(preview_rect, theme::CONTROL_RADIUS, pal().sidebar);
                for i in 0..3 {
                    if let Some(path) = pending.paths.get(i) {
                        put_modal_label(
                            ui,
                            egui::Rect::from_min_size(
                                egui::pos2(x + 8.0, top + 74.0 + i as f32 * 24.0),
                                egui::vec2((w - 16.0).max(1.0), 24.0),
                            ),
                            remote_display_name(path, entries),
                            theme::SMALL,
                            pal().text,
                            false,
                        );
                    }
                }
                if pending.paths.len() > 3 {
                    put_modal_label(
                        ui,
                        egui::Rect::from_min_size(
                            egui::pos2(x + 8.0, top + 74.0 + 3.0 * 24.0),
                            egui::vec2((w - 16.0).max(1.0), 24.0),
                        ),
                        (t.delete_more)(pending.paths.len() - 3),
                        theme::SMALL,
                        pal().muted,
                        false,
                    );
                }

                let btn_gap = 12.0;
                let btn_w = ((w - btn_gap) / 2.0).max(1.0);
                let cancel_rect = egui::Rect::from_min_size(
                    egui::pos2(x, top + DELETE_MODAL_BUTTON_Y),
                    egui::vec2(btn_w, 48.0),
                );
                let confirm_rect = egui::Rect::from_min_size(
                    egui::pos2(x + btn_w + btn_gap, top + DELETE_MODAL_BUTTON_Y),
                    egui::vec2(btn_w, 48.0),
                );
                let cancel = modal_button(
                    ui,
                    cancel_rect,
                    egui::Id::new("file-delete-cancel"),
                    cancel_label,
                    pal().sidebar,
                    pal().text,
                );
                let confirm = modal_button(
                    ui,
                    confirm_rect,
                    egui::Id::new("file-delete-confirm"),
                    t.delete_confirm,
                    pal().red,
                    pal().primary_button_text(),
                );
                if confirm.clicked() {
                    DeleteModalAction::Confirm
                } else if cancel.clicked() {
                    DeleteModalAction::Cancel
                } else {
                    DeleteModalAction::None
                }
            })
            .inner
        });

    let elapsed = now.saturating_duration_since(pending.opened_at);
    ctx.request_repaint_after(DELETE_CONFIRM_TIMEOUT.saturating_sub(elapsed));
    if !opened_this_frame && modal_resp.backdrop_response.clicked() {
        return DeleteModalAction::Cancel;
    }
    modal_resp.inner
}

fn cancel_task_modal(
    ctx: &egui::Context,
    pending: &CancelTaskConfirm,
    now: Instant,
    opened_this_frame: bool,
) -> CancelModalAction {
    let lang = files_lang();
    let t = ft::t(lang);
    let screen_w = ctx.content_rect().width();
    let outer_w = (screen_w - 2.0 * theme::PAGE_MARGIN).clamp(280.0, 380.0);
    let content_w = (outer_w - 36.0).max(200.0);
    let frame = egui::Frame::new()
        .fill(pal().surface)
        .stroke(egui::Stroke::new(1.0, pal().line))
        .corner_radius(theme::PANEL_RADIUS)
        .inner_margin(egui::Margin::symmetric(17, 17));

    let modal_resp = egui::Modal::new(egui::Id::new("file-transfer-cancel-task-modal"))
        .frame(frame)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(content_w, CANCEL_MODAL_CONTENT_HEIGHT),
                egui::Sense::hover(),
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                let x = rect.left();
                let w = rect.width();
                let top = rect.top();
                put_modal_label(
                    ui,
                    egui::Rect::from_min_size(egui::pos2(x, top), egui::vec2(w, 32.0)),
                    t.cancel_confirm_title.to_owned(),
                    theme::SECTION,
                    pal().text,
                    true,
                );
                put_modal_label(
                    ui,
                    egui::Rect::from_min_size(egui::pos2(x, top + 40.0), egui::vec2(w, 96.0)),
                    ft::cancel_task_body(lang, &pending.name),
                    theme::SMALL,
                    pal().muted,
                    false,
                );

                let btn_gap = GAP;
                let btn_w = ((w - btn_gap) / 2.0).max(48.0);
                let keep_rect = egui::Rect::from_min_size(
                    egui::pos2(x, top + CANCEL_MODAL_BUTTON_Y),
                    egui::vec2(btn_w, 48.0),
                );
                let confirm_rect = egui::Rect::from_min_size(
                    egui::pos2(
                        (x + btn_w + btn_gap).min(rect.right() - btn_w).max(x),
                        top + CANCEL_MODAL_BUTTON_Y,
                    ),
                    egui::vec2(btn_w, 48.0),
                );
                let keep = modal_button(
                    ui,
                    keep_rect,
                    egui::Id::new(CANCEL_TASK_KEEP_BUTTON_ID),
                    t.cancel_keep,
                    pal().sidebar,
                    pal().text,
                );
                let confirm = modal_button(
                    ui,
                    confirm_rect,
                    egui::Id::new(CANCEL_TASK_CONFIRM_BUTTON_ID),
                    t.cancel_confirm_action,
                    pal().red,
                    pal().primary_button_text(),
                );
                if confirm.clicked() {
                    CancelModalAction::Confirm
                } else if keep.clicked() {
                    CancelModalAction::Close
                } else {
                    CancelModalAction::None
                }
            })
            .inner
        });

    let elapsed = now.saturating_duration_since(pending.opened_at);
    ctx.request_repaint_after(CANCEL_CONFIRM_TIMEOUT.saturating_sub(elapsed));
    if !opened_this_frame && modal_resp.backdrop_response.clicked() {
        return CancelModalAction::Close;
    }
    modal_resp.inner
}

fn file_menu_modal(
    ctx: &egui::Context,
    menu: &FileMenuState,
    _now: Instant,
    opened_this_frame: bool,
) -> FileMenuAction {
    let t = ft::t(files_lang());
    let items: Vec<(&str, &str, FileMenuAction)> = if menu.is_remote {
        vec![
            (
                FILE_MENU_DOWNLOAD_ID,
                t.menu_download,
                FileMenuAction::Download,
            ),
            (FILE_MENU_RENAME_ID, t.menu_rename, FileMenuAction::Rename),
            (FILE_MENU_DELETE_ID, t.menu_delete, FileMenuAction::Delete),
            (FILE_MENU_CANCEL_ID, t.menu_cancel, FileMenuAction::Close),
        ]
    } else {
        vec![
            (
                FILE_MENU_UPLOAD_ID,
                t.menu_upload_here,
                FileMenuAction::UploadHere,
            ),
            (FILE_MENU_CANCEL_ID, t.menu_cancel, FileMenuAction::Close),
        ]
    };
    let screen_w = ctx.content_rect().width();
    let outer_w = (screen_w - 2.0 * theme::PAGE_MARGIN).clamp(260.0, 360.0);
    let content_w = (outer_w - 36.0).max(200.0);
    let content_h = 40.0 + items.len() as f32 * 48.0 + (items.len() as f32 - 1.0) * GAP + 8.0;
    let frame = egui::Frame::new()
        .fill(pal().surface)
        .stroke(egui::Stroke::new(1.0, pal().line))
        .corner_radius(theme::PANEL_RADIUS)
        .inner_margin(egui::Margin::symmetric(17, 17));

    let modal_resp = egui::Modal::new(egui::Id::new("file-entry-menu-modal"))
        .frame(frame)
        .show(ctx, |ui| {
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(content_w, content_h), egui::Sense::hover());
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                put_modal_label(
                    ui,
                    egui::Rect::from_min_size(rect.left_top(), egui::vec2(rect.width(), 32.0)),
                    menu.name.clone(),
                    theme::SECTION,
                    pal().text,
                    true,
                );
                let mut chosen = FileMenuAction::None;
                for (i, (id_str, label, action)) in items.iter().enumerate() {
                    let y = rect.top() + 40.0 + i as f32 * (48.0 + GAP);
                    let r = egui::Rect::from_min_size(
                        egui::pos2(rect.left(), y),
                        egui::vec2(rect.width(), 48.0),
                    );
                    if modal_button(
                        ui,
                        r,
                        egui::Id::new(*id_str),
                        label,
                        pal().sidebar,
                        pal().text,
                    )
                    .clicked()
                    {
                        chosen = *action;
                    }
                }
                chosen
            })
            .inner
        });
    if !opened_this_frame && modal_resp.backdrop_response.clicked() {
        return FileMenuAction::Close;
    }
    modal_resp.inner
}

fn remote_row(
    ui: &mut egui::Ui,
    e: &FileEntry,
    state: &mut FilesPageState,
    manager: &FileManager,
    can_use_remote: bool,
    now: Instant,
    gen_id: u64,
    row_h: f32,
) {
    let is_dir = e.entry_type < entry::FILE;
    let key = e.full_path.clone();
    let selected = state.selected_remote.contains(&key);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), row_h),
        egui::Sense::hover(),
    );
    paint_row_bg(ui, rect, selected);
    let (check_rect, body_rect) = file_row_action_rects(rect);
    let check_id = egui::Id::new(("file-check", "remote", gen_id, key.as_str()));
    let body_id = egui::Id::new(("file-body", "remote", gen_id, key.as_str()));

    if checkbox_hit(ui, check_rect, check_id, &e.name, selected) {
        toggle_btree(&mut state.selected_remote, &key);
    }
    let body_resp = ui.interact(body_rect, body_id, egui::Sense::click());
    body_resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), e.name.clone())
    });

    let (name_rect, meta_rect) = file_row_text_rects(rect);
    paint_text_in_rect(ui, name_rect, &e.name, theme::BODY, pal().text);
    let meta = if is_dir {
        text().folder_label.to_owned()
    } else {
        human_bytes(e.size)
    };
    paint_text_in_rect(ui, meta_rect, &meta, theme::TINY, pal().muted);

    if body_resp.clicked() {
        if is_dir {
            if can_use_remote {
                state.on_remote_dir_change();
                manager.open_remote(e.full_path.clone());
            }
        } else {
            state.open_file_menu(FileMenuState {
                path: e.full_path.clone(),
                name: e.name.clone(),
                is_remote: true,
                opened_at: now,
            });
        }
    }
}

fn local_row(
    ui: &mut egui::Ui,
    e: &FileEntry,
    state: &mut FilesPageState,
    manager: &FileManager,
    now: Instant,
    gen_id: u64,
    row_h: f32,
) {
    let is_dir = e.entry_type < entry::FILE;
    let key = e.full_path.clone();
    let selected = state.selected_local.contains(&key);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), row_h),
        egui::Sense::hover(),
    );
    paint_row_bg(ui, rect, selected);
    let (check_rect, body_rect) = file_row_action_rects(rect);
    let check_id = egui::Id::new(("file-check", "local", gen_id, key.as_str()));
    let body_id = egui::Id::new(("file-body", "local", gen_id, key.as_str()));

    if checkbox_hit(ui, check_rect, check_id, &e.name, selected) {
        toggle_btree(&mut state.selected_local, &key);
    }
    let body_resp = ui.interact(body_rect, body_id, egui::Sense::click());
    body_resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), e.name.clone())
    });

    let (name_rect, meta_rect) = file_row_text_rects(rect);
    paint_text_in_rect(ui, name_rect, &e.name, theme::BODY, pal().text);
    let meta = if is_dir {
        text().folder_label.to_owned()
    } else {
        human_bytes(e.size)
    };
    paint_text_in_rect(ui, meta_rect, &meta, theme::TINY, pal().muted);

    if body_resp.clicked() {
        if is_dir {
            manager.open_local(PathBuf::from(&e.full_path));
            state.selected_local.clear();
            state.file_menu = None;
        } else {
            state.open_file_menu(FileMenuState {
                path: e.full_path.clone(),
                name: e.name.clone(),
                is_remote: false,
                opened_at: now,
            });
        }
    }
}

fn task_row(
    ui: &mut egui::Ui,
    row: &FileTaskRow,
    manager: &FileManager,
    state: &mut FilesPageState,
    now: Instant,
    gen_id: u64,
    row_h: f32,
) {
    let t = ft::t(files_lang());
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), row_h),
        egui::Sense::hover(),
    );
    paint_row_bg(ui, rect, false);
    let pad = 8.0;
    let x = rect.left() + pad;
    let w = (rect.width() - 2.0 * pad).max(48.0);

    let arrow = if row.uploading {
        t.upload_arrow
    } else {
        t.download_arrow
    };
    paint_text_in_rect(
        ui,
        egui::Rect::from_min_size(egui::pos2(x, rect.top() + 2.0), egui::vec2(w, 22.0)),
        &format!("{arrow} {}", row.name),
        theme::SMALL,
        pal().text,
    );

    let status_text = ft::task_status_text(files_lang(), task_status_of(row));
    paint_text_in_rect(
        ui,
        egui::Rect::from_min_size(egui::pos2(x, rect.top() + 24.0), egui::vec2(w * 0.45, 22.0)),
        status_text,
        theme::SMALL,
        state_color(row),
    );
    let bytes_text = if row.total_bytes > 0 {
        format!(
            "{} / {}",
            human_bytes(row.done_bytes),
            human_bytes(row.total_bytes)
        )
    } else {
        human_bytes(row.done_bytes)
    };
    paint_text_in_rect(
        ui,
        egui::Rect::from_min_max(
            egui::pos2((x + w * 0.46).min(rect.right()), rect.top() + 24.0),
            egui::pos2(rect.right() - pad, rect.top() + 46.0),
        ),
        &bytes_text,
        theme::TINY,
        pal().muted,
    );

    if row.total_bytes > 0 {
        let frac = (row.done_bytes as f32 / row.total_bytes as f32).clamp(0.0, 1.0);
        let bar_bg =
            egui::Rect::from_min_size(egui::pos2(x, rect.top() + 49.0), egui::vec2(w, 4.0));
        ui.painter().rect_filled(bar_bg, 2.0, pal().line);
        let fill_r = egui::Rect::from_min_size(bar_bg.min, egui::vec2(w * frac, 4.0));
        if fill_r.width() > 0.5 {
            ui.painter().rect_filled(fill_r, 2.0, pal().accent_light);
        }
    }
    if let Some(err) = &row.error {
        paint_text_in_rect(
            ui,
            egui::Rect::from_min_size(egui::pos2(x, rect.top() + 53.0), egui::vec2(w, 17.0)),
            err,
            theme::TINY,
            pal().red,
        );
    }

    // Fixed button row: [primary, cancel, remove] slots with exact 8dp gaps, inside row.
    let slots = task_row_action_rects(rect);
    if !row.finished {
        if row.paused {
            if modal_button(
                ui,
                slots[0],
                egui::Id::new(("file-task-pause", gen_id, row.key.as_str())),
                t.resume,
                pal().sidebar,
                pal().text,
            )
            .clicked()
            {
                manager.resume(&row.key);
            }
        } else if modal_button(
            ui,
            slots[0],
            egui::Id::new(("file-task-pause", gen_id, row.key.as_str())),
            t.pause,
            pal().sidebar,
            pal().text,
        )
        .clicked()
        {
            manager.pause(&row.key);
        }
        if modal_button(
            ui,
            slots[1],
            egui::Id::new(("file-task-cancel", gen_id, row.key.as_str())),
            t.cancel,
            pal().sidebar,
            pal().text,
        )
        .clicked()
        {
            state.arm_cancel_confirm(row.key.clone(), row.name.clone(), now);
        }
        if modal_button(
            ui,
            slots[2],
            egui::Id::new(("file-task-remove", gen_id, row.key.as_str())),
            t.remove,
            pal().sidebar,
            pal().text,
        )
        .clicked()
        {
            manager.remove_task(&row.key);
        }
    } else if modal_button(
        ui,
        slots[0],
        egui::Id::new(("file-task-remove", gen_id, row.key.as_str())),
        t.remove,
        pal().sidebar,
        pal().text,
    )
    .clicked()
    {
        manager.remove_task(&row.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_transfer::FileManager;
    use egui::vec2;
    use farwing_client_core::features::file_transfer::controller::Transport;
    use std::sync::Arc;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fw-page-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn tap(pos: egui::Pos2) -> Vec<egui::Event> {
        let btn = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![
            egui::Event::PointerMoved(pos),
            btn(true),
            btn(false),
            egui::Event::PointerGone,
        ]
    }

    fn collect_shape(s: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| collect_shape(s, out)),
            egui::Shape::Text(t) => out.push((
                t.galley.job.text.clone(),
                t.pos + t.galley.rect.center().to_vec2(),
            )),
            _ => {}
        }
    }

    fn collect_texts(shapes: &[egui::epaint::ClippedShape], out: &mut Vec<(String, egui::Pos2)>) {
        for c in shapes {
            collect_shape(&c.shape, out);
        }
    }

    #[test]
    fn human_bytes_formats_units() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2048), "2.0 KB");
    }

    #[test]
    fn page_renders_on_default_transport_and_banner_states() {
        let dir = scratch("render");
        std::fs::write(dir.join("local.txt"), b"1234").unwrap();
        let wire = Arc::new(Transport::default());
        let mgr = FileManager::new(wire.clone(), dir.clone(), false);
        let ctx = egui::Context::default();
        crate::ui::theme::configure(&ctx);
        let mut state = FilesPageState {
            tab: FilesTab::Local,
            ..Default::default()
        };

        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(411.0, 891.0),
            )),
            ..Default::default()
        };
        let mut action = FilesPageAction::default();
        let mut frame = ctx.run_ui(input.clone(), |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| {
                    action = show(ui, &mgr, &mut state, None, false, false);
                });
        });
        frame.textures_delta.clear();
        assert!(!action.back);
        assert!(!action.open_all_files_settings);
        assert!(action.storage_pref_changed.is_none());
        assert!(!frame.shapes.is_empty());

        // Unsupported banner and local entry are drawn in text shapes.
        let mut texts = Vec::new();
        collect_texts(&frame.shapes, &mut texts);
        assert!(texts.iter().any(|(t, _)| t.contains("被控端未协商 files")));
        assert!(texts.iter().any(|(t, _)| t.contains("local.txt")));

        // Once peer declares files capability but permission is revoked.
        wire.capabilities(true);
        wire.permit(false);
        let mut frame2 = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| {
                    let _ = show(ui, &mgr, &mut state, None, false, false);
                });
        });
        frame2.textures_delta.clear();
        texts.clear();
        collect_texts(&frame2.shapes, &mut texts);
        assert!(texts.iter().any(|(t, _)| t.contains("没有 files 权限")));

        mgr.shutdown();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clicking_back_returns_back_action() {
        let dir = scratch("back");
        let mgr = FileManager::new(Arc::new(Transport::default()), dir.clone(), false);
        let ctx = egui::Context::default();
        crate::ui::theme::configure(&ctx);
        let mut state = FilesPageState::default();
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(411.0, 891.0),
            )),
            ..Default::default()
        };
        let mut frame = ctx.run_ui(input.clone(), |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| {
                    let _ = show(ui, &mgr, &mut state, None, true, false);
                });
        });
        frame.textures_delta.clear();
        let mut texts = Vec::new();
        collect_texts(&frame.shapes, &mut texts);
        let back_pos = texts
            .iter()
            .find(|(t, _)| t == "返回")
            .map(|(_, p)| *p)
            .expect("back label drawn");

        input.events = tap(back_pos);
        let mut clicked = FilesPageAction::default();
        let mut frame2 = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| {
                    clicked = show(ui, &mgr, &mut state, None, true, false);
                });
        });
        frame2.textures_delta.clear();
        assert!(clicked.back, "tapping 返回 should emit back=true");

        mgr.shutdown();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn owner(device: &str, generation: u64) -> Option<FilesPageOwner> {
        Some(FilesPageOwner {
            device_id: device.to_owned(),
            generation,
        })
    }

    fn dirty_state(owner_val: Option<FilesPageOwner>) -> FilesPageState {
        FilesPageState {
            selected_remote: BTreeSet::from(["C:\\a\\one.txt".to_owned(), "/b/two.txt".to_owned()]),
            selected_local: BTreeSet::from(["local/a.txt".to_owned()]),
            new_folder_name: "新建草稿".to_owned(),
            show_new_folder: true,
            rename_name: "重命名草稿".to_owned(),
            show_rename: true,
            rename_target: "C:\\a\\one.txt".to_owned(),
            delete_confirm: Some(DeleteConfirm {
                paths: vec!["C:\\a\\one.txt".to_owned(), "/b/two.txt".to_owned()],
                opened_at: Instant::now(),
            }),
            owner: owner_val,
            storage_pref_synced: true,
            initial_remote_requested: true,
            ..Default::default()
        }
    }

    fn w06_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        crate::ui::theme::configure(&ctx);
        ctx
    }

    fn remote_mgr(name: &str) -> (PathBuf, FileManager) {
        let dir = scratch(name);
        let wire = Arc::new(Transport::default());
        wire.capabilities(true);
        wire.permit(true);
        let mgr = FileManager::new(wire, dir.clone(), false);
        (dir, mgr)
    }

    fn cleanup_mgr(mgr: &FileManager, dir: &std::path::Path) {
        mgr.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    fn render_at(
        ctx: &egui::Context,
        mgr: &FileManager,
        state: &mut FilesPageState,
        owner: Option<FilesPageOwner>,
        now: Instant,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(411.0, 891.0),
            )),
            focused: true,
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| {
                    show_at(ui, mgr, state, owner.clone(), true, false, now);
                });
        });
        out.textures_delta.clear();
        out
    }

    fn texts_of(frame: &egui::FullOutput) -> Vec<String> {
        let mut pairs = Vec::new();
        collect_texts(&frame.shapes, &mut pairs);
        pairs.into_iter().map(|(t, _)| t).collect()
    }

    fn has_text(frame: &egui::FullOutput, needle: &str) -> bool {
        texts_of(frame).iter().any(|t| t.contains(needle))
    }

    fn label_pos(frame: &egui::FullOutput, label: &str) -> egui::Pos2 {
        let mut texts = Vec::new();
        collect_texts(&frame.shapes, &mut texts);
        texts
            .iter()
            .find(|(t, _)| t == label)
            .map(|(_, p)| *p)
            .unwrap_or_else(|| panic!("missing label {label:?}"))
    }

    fn find_label_pos(frame: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        let mut texts = Vec::new();
        collect_texts(&frame.shapes, &mut texts);
        texts.iter().find(|(t, _)| t == label).map(|(_, p)| *p)
    }

    fn tap_label(
        ctx: &egui::Context,
        mgr: &FileManager,
        state: &mut FilesPageState,
        owner: Option<FilesPageOwner>,
        now: Instant,
        label: &str,
    ) -> egui::FullOutput {
        // `show_at` may kick off async remote listing on its first frame (when
        // `initial_remote_requested` defaults to false). Under CPU contention the
        // listing can finish between the probe frame and the tap frame and shift
        // button coordinates inside the ScrollArea. Settle until remote listing
        // is idle and the label position is identical for 3 consecutive frames.
        let mut last_pos: Option<egui::Pos2> = None;
        let mut stable_frames = 0usize;
        let mut settled_pos = None;
        for _ in 0..300 {
            let frame = render_at(ctx, mgr, state, owner.clone(), now, Vec::new());
            let pos = find_label_pos(&frame, label);
            let busy = mgr.snapshot().remote_busy;
            drop(frame);
            if let (Some(p), Some(prev)) = (pos, last_pos) {
                if !busy && (p - prev).length() < 0.5 {
                    stable_frames += 1;
                    if stable_frames >= 3 {
                        settled_pos = Some(p);
                        break;
                    }
                } else {
                    stable_frames = 0;
                }
            } else {
                stable_frames = 0;
            }
            last_pos = pos;
            std::thread::yield_now();
            std::thread::sleep(Duration::from_millis(2));
        }
        let pos = settled_pos.unwrap_or_else(|| panic!("label {label:?} layout never settled"));
        render_at(ctx, mgr, state, owner, now, tap(pos))
    }

    fn modal_rects(ctx: &egui::Context) -> (egui::Rect, egui::Rect) {
        let cancel = ctx
            .read_response(egui::Id::new("file-delete-cancel"))
            .expect("cancel button registered")
            .rect;
        let confirm = ctx
            .read_response(egui::Id::new("file-delete-confirm"))
            .expect("confirm button registered")
            .rect;
        (cancel, confirm)
    }

    fn settle_modal(
        ctx: &egui::Context,
        mgr: &FileManager,
        state: &mut FilesPageState,
        owner: Option<FilesPageOwner>,
        now: Instant,
    ) {
        for _ in 0..2 {
            let _ = render_at(ctx, mgr, state, owner.clone(), now, Vec::new());
        }
    }

    #[test]
    fn sync_owner_resets_all_fields_only_when_owner_changes() {
        let a1 = owner("A", 1);
        let dirty_a = dirty_state(a1.clone());

        let mut state = dirty_a.clone();
        state.sync_owner(a1.clone());
        assert_eq!(state, dirty_a, "same owner must preserve page state");

        state.sync_owner(owner("B", 1));
        assert_eq!(
            state,
            FilesPageState {
                owner: owner("B", 1),
                ..Default::default()
            }
        );

        state = dirty_a.clone();
        state.sync_owner(owner("A", 2));
        assert_eq!(
            state,
            FilesPageState {
                owner: owner("A", 2),
                ..Default::default()
            },
            "reconnect on same device is a new generation"
        );

        state = dirty_a.clone();
        state.sync_owner(None);
        assert_eq!(state, FilesPageState::default());

        state = dirty_a;
        state.reset();
        assert_eq!(
            state,
            FilesPageState::default(),
            "reset clears private sync flags and owner too"
        );
    }

    #[test]
    fn delete_confirm_snapshot_uses_full_paths_and_reconciles() {
        let t0 = Instant::now();
        let p_win = "C:\\Users\\a\\same.txt";
        let p_posix = "/home/u/dir2/same.txt";
        let p_cjk = "D:\\work\\目录\\文件.txt";
        let root = "C:\\";
        let mut state = FilesPageState {
            selected_remote: BTreeSet::from([
                p_win.to_owned(),
                p_posix.to_owned(),
                p_cjk.to_owned(),
                root.to_owned(),
            ]),
            selected_local: BTreeSet::from(["local-only.txt".to_owned()]),
            ..Default::default()
        };
        state.arm_delete_confirm(t0);
        let expected_paths: Vec<String> = state.selected_remote.iter().cloned().collect();
        let pending = state.delete_confirm.as_ref().expect("armed");
        assert_eq!(pending.paths, expected_paths);
        assert_eq!(pending.opened_at, t0);
        assert!(pending.paths.contains(&root.to_owned()));
        assert!(pending.paths.contains(&p_win.to_owned()));
        assert!(pending.paths.contains(&p_posix.to_owned()));
        assert_eq!(pending.paths.len(), 4);

        state.reconcile_delete_confirm(t0 + Duration::from_millis(4999), true);
        assert!(state.delete_confirm.is_some(), "4.999s still pending");
        state.reconcile_delete_confirm(t0 + Duration::from_micros(4_999_999), true);
        assert!(state.delete_confirm.is_some(), "4.999999s still pending");
        state.reconcile_delete_confirm(t0 + Duration::from_secs(5), true);
        assert!(state.delete_confirm.is_none(), "5.000s expires");

        let rearm = |state: &mut FilesPageState| state.arm_delete_confirm(t0);

        // Local-only selection changes never disarm remote deletion.
        rearm(&mut state);
        state.selected_local.clear();
        state.selected_local.insert("another-local.bin".to_owned());
        state.reconcile_delete_confirm(t0 + Duration::from_secs(1), true);
        assert!(state.delete_confirm.is_some());

        // Adding, removing, swapping one item, or replacing the whole set disarms.
        state.selected_remote.insert("extra".to_owned());
        state.reconcile_delete_confirm(t0 + Duration::from_secs(1), true);
        assert!(state.delete_confirm.is_none(), "add disarms");

        state.selected_remote = BTreeSet::from([p_win.to_owned(), p_posix.to_owned()]);
        rearm(&mut state);
        state.selected_remote.remove(p_win);
        state.reconcile_delete_confirm(t0 + Duration::from_secs(1), true);
        assert!(state.delete_confirm.is_none(), "remove disarms");

        state.selected_remote = BTreeSet::from([p_win.to_owned(), p_posix.to_owned()]);
        rearm(&mut state);
        state.selected_remote.remove(p_win);
        state
            .selected_remote
            .insert("C:\\Users\\b\\same.txt".to_owned());
        state.reconcile_delete_confirm(t0 + Duration::from_secs(1), true);
        assert!(
            state.delete_confirm.is_none(),
            "same-count same-basename swap disarms"
        );

        state.selected_remote = BTreeSet::from([p_win.to_owned(), p_posix.to_owned()]);
        rearm(&mut state);
        state.selected_remote = BTreeSet::from(["/x/1".to_owned(), "/y/2".to_owned()]);
        state.reconcile_delete_confirm(t0 + Duration::from_secs(1), true);
        assert!(state.delete_confirm.is_none(), "different set disarms");

        state.selected_remote = BTreeSet::from([p_win.to_owned()]);
        rearm(&mut state);
        state.reconcile_delete_confirm(t0 + Duration::from_secs(1), false);
        assert!(
            state.delete_confirm.is_none(),
            "!can_use_remote disarms immediately"
        );
    }

    #[test]
    fn back_step_layer_matrix_and_dir_change_cleanup() {
        let now = Instant::now();
        // Confirmation only.
        let mut state = FilesPageState::default();
        state.selected_remote.insert("/a.txt".to_owned());
        state.arm_delete_confirm(now);
        assert!(state.has_open_layer());
        assert!(state.back_step());
        assert!(state.delete_confirm.is_none());
        assert!(!state.has_open_layer());
        assert!(!state.back_step());

        // Confirmation + new-folder form + stale rename fields: layer by layer.
        state.show_new_folder = true;
        state.new_folder_name = "未提交目录".to_owned();
        state.rename_name = "残留改名".to_owned();
        state.rename_target = "/target.txt".to_owned();
        state.arm_delete_confirm(now);
        assert!(state.back_step());
        assert!(state.delete_confirm.is_none());
        assert!(state.show_new_folder, "first back keeps form open");
        assert_eq!(state.new_folder_name, "未提交目录");
        assert!(state.back_step());
        assert!(!state.show_new_folder && !state.show_rename);
        assert!(state.new_folder_name.is_empty() && state.rename_name.is_empty());
        assert!(state.rename_target.is_empty());
        assert!(!state.has_open_layer());
        assert!(!state.back_step());

        // Both form flags open together are closed in one step.
        state.show_new_folder = true;
        state.new_folder_name = "a".to_owned();
        state.show_rename = true;
        state.rename_name = "b".to_owned();
        state.rename_target = "/t".to_owned();
        assert!(state.back_step());
        assert_eq!(
            state,
            FilesPageState {
                selected_remote: BTreeSet::from(["/a.txt".to_owned()]),
                ..Default::default()
            },
            "back_step closes layers/forms without touching selections"
        );
        assert!(!state.back_step());

        // Remote directory change clears remote selection/layers/forms, keeps local selection.
        let mut s = dirty_state(None);
        s.show_rename = false;
        s.selected_remote = BTreeSet::from(["/r/1".to_owned()]);
        s.rename_target = "/r/1".to_owned();
        s.show_rename = true;
        s.on_remote_dir_change();
        assert!(s.selected_remote.is_empty());
        assert!(s.delete_confirm.is_none());
        assert!(!s.show_new_folder && s.new_folder_name.is_empty());
        assert!(!s.show_rename && s.rename_name.is_empty() && s.rename_target.is_empty());
        assert_eq!(s.selected_local.len(), 1);
    }

    #[test]
    fn rename_form_closes_when_target_swapped_for_same_count() {
        let o = owner("A", 1);
        let ctx = w06_ctx();
        let (dir, mgr) = remote_mgr("rename-tighten");
        let p1 = "/remote/one.txt".to_owned();
        let p2 = "/remote/two.txt".to_owned();
        let mut state = FilesPageState {
            selected_remote: BTreeSet::from([p1.clone()]),
            show_rename: true,
            rename_name: "draft".to_owned(),
            rename_target: p1.clone(),
            owner: o.clone(),
            ..Default::default()
        };
        let _ = render_at(
            &ctx,
            &mgr,
            &mut state,
            o.clone(),
            Instant::now(),
            Vec::new(),
        );
        assert!(state.show_rename && state.rename_target == p1);

        // Same count (1), different path.
        state.selected_remote = BTreeSet::from([p2]);
        let _ = render_at(
            &ctx,
            &mgr,
            &mut state,
            o.clone(),
            Instant::now(),
            Vec::new(),
        );
        assert!(!state.show_rename);
        assert!(state.rename_target.is_empty() && state.rename_name.is_empty());

        cleanup_mgr(&mgr, &dir);
    }

    #[test]
    fn files_text_table_covers_both_languages_and_pluralization() {
        fn has_cjk(s: &str) -> bool {
            s.chars().any(|c| {
                let u = c as u32;
                (0x2E80..=0x9FFF).contains(&u)
                    || (0x3000..=0x303F).contains(&u)
                    || (0xFF00..=0xFFEF).contains(&u)
            })
        }

        let zh = text_for(Language::ZhCn);
        let en = text_for(Language::En);
        for t in [zh, en] {
            assert!(!t.delete_selected.is_empty());
            assert!(!t.delete_consequence.is_empty());
            assert!(!t.delete_confirm.is_empty());
            for n in [0, 1, 2, 100] {
                assert!(!(t.delete_title)(n).is_empty());
            }
            assert!(!(t.delete_more)(3).is_empty());
        }
        assert_eq!(zh.delete_selected, "删除选中");
        assert_eq!(zh.delete_consequence, "删除后无法恢复");
        assert_eq!(zh.delete_confirm, "确认删除");
        assert_eq!((zh.delete_title)(3), "删除 3 个项目？");

        assert!(!has_cjk(en.delete_selected));
        assert!(!has_cjk(en.delete_consequence));
        assert!(!has_cjk(en.delete_confirm));
        assert!(!has_cjk(&(en.delete_title)(1)));
        assert!(!has_cjk(&(en.delete_title)(5)));
        assert!(!has_cjk(&(en.delete_more)(4)));
        assert_eq!((en.delete_title)(1), "Delete 1 item?");
        assert_eq!((en.delete_title)(2), "Delete 2 items?");
        assert_eq!((en.delete_title)(100), "Delete 100 items?");
        assert_eq!(en.delete_consequence, "This cannot be undone");

        assert_eq!(
            farwing_client_core::i18n::messages(Language::ZhCn)
                .common
                .cancel,
            "取消"
        );
        assert_eq!(
            farwing_client_core::i18n::messages(Language::En)
                .common
                .cancel,
            "Cancel"
        );
    }

    #[test]
    fn representative_names_prefer_entries_then_basename() {
        let entries = vec![FileEntry {
            full_path: "C:\\dir\\entry-path.txt".to_owned(),
            name: "entry-display-name.txt".to_owned(),
            ..Default::default()
        }];
        assert_eq!(
            remote_display_name("C:\\dir\\entry-path.txt", &entries),
            "entry-display-name.txt"
        );
        assert_eq!(
            remote_display_name("C:\\other\\fallback.txt", &entries),
            "fallback.txt"
        );
        assert_eq!(
            remote_display_name("/posix/dir/name.bin", &entries),
            "name.bin"
        );
        assert_eq!(remote_display_name("/", &entries), "/");
        assert_eq!(remote_display_name("", &entries), "");
    }

    #[test]
    fn ui_form_buttons_are_mutually_exclusive_and_clear_drafts() {
        let o = owner("A", 1);
        let ctx = w06_ctx();
        let (dir, mgr) = remote_mgr("form-mutex");
        let t0 = Instant::now();
        let mut state = FilesPageState {
            selected_remote: BTreeSet::from(["/remote/a.txt".to_owned()]),
            owner: o.clone(),
            ..Default::default()
        };

        // Toggle open, then toggle closed clears draft.
        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "新建文件夹");
        assert!(state.show_new_folder && !state.show_rename);
        state.new_folder_name = "草稿一".to_owned();
        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "新建文件夹");
        assert!(!state.show_new_folder && state.new_folder_name.is_empty());

        // New folder draft is wiped when opening rename; rename has target.
        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "新建文件夹");
        state.new_folder_name = "草稿二".to_owned();
        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "重命名选中");
        assert!(!state.show_new_folder && state.new_folder_name.is_empty());
        assert!(state.show_rename);
        assert_eq!(state.rename_target, "/remote/a.txt");

        // Rename is wiped when switching to new folder.
        state.rename_name = "改名草稿".to_owned();
        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "新建文件夹");
        assert!(!state.show_rename && state.rename_name.is_empty());
        assert!(state.rename_target.is_empty());
        assert!(state.show_new_folder);

        // Cancel buttons clean drafts and targets.
        state.new_folder_name = "取消前草稿".to_owned();
        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "取消");
        assert!(!state.show_new_folder && state.new_folder_name.is_empty());

        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "重命名选中");
        assert!(state.show_rename && !state.rename_target.is_empty());
        state.rename_name = "取消前重命名".to_owned();
        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "取消");
        assert!(!state.show_rename && state.rename_name.is_empty());
        assert!(state.rename_target.is_empty());

        // Submit rename success clears everything through the helper.
        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "重命名选中");
        state.rename_name = "renamed_ok.txt".to_owned();
        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "确定");
        assert!(!state.show_rename && state.rename_name.is_empty());
        assert!(state.rename_target.is_empty() && state.selected_remote.is_empty());

        cleanup_mgr(&mgr, &dir);
    }

    #[test]
    fn ui_delete_modal_fixed_position_rects_across_counts_and_time() {
        let o = owner("A", 1);
        let ctx = w06_ctx();
        let (dir, mgr) = remote_mgr("modal-rects");
        let t0 = Instant::now();
        let mut state = FilesPageState {
            selected_remote: BTreeSet::from([
                "/remote/docs/alpha_very_long_representative_name_for_truncation.txt".to_owned(),
                "C:\\remote\\docs\\beta.txt".to_owned(),
            ]),
            owner: o.clone(),
            ..Default::default()
        };

        let frame0 = render_at(&ctx, &mgr, &mut state, o.clone(), t0, Vec::new());
        assert!(has_text(&frame0, "删除选中"));
        assert!(!has_text(&frame0, "再次点击确认删除按钮以执行删除"));

        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "删除选中");
        assert!(state.delete_confirm.is_some());
        settle_modal(
            &ctx,
            &mgr,
            &mut state,
            o.clone(),
            t0 + Duration::from_millis(50),
        );

        let settled = render_at(
            &ctx,
            &mgr,
            &mut state,
            o.clone(),
            t0 + Duration::from_millis(60),
            Vec::new(),
        );
        assert!(has_text(&settled, "删除 2 个项目？"));
        assert!(has_text(&settled, "删除后无法恢复"));
        assert!(has_text(
            &settled,
            "alpha_very_long_representative_name_for_truncation.txt"
        ));
        assert!(has_text(&settled, "beta.txt"));
        assert!(has_text(&settled, "取消"));
        assert!(has_text(&settled, "确认删除"));
        assert!(!has_text(&settled, "确认删除（再次点击）"));
        assert!(!has_text(&settled, "再次点击确认删除按钮以执行删除"));

        let (cancel0, confirm0) = modal_rects(&ctx);
        assert!(cancel0.height() >= 48.0 && confirm0.height() >= 48.0);
        assert!(cancel0.width() > 40.0 && confirm0.width() > 40.0);
        assert!(
            (cancel0.right() - confirm0.left()).abs() < 0.01
                || confirm0.left() - cancel0.right() >= 8.0
        );
        assert!(cancel0.left() < confirm0.left());
        assert_eq!(
            cancel0.center().y,
            confirm0.center().y,
            "buttons stay vertically aligned"
        );

        // Countdown elapsed time alone never moves or resizes buttons.
        for ms in [500, 1_500, 3_200, 4_900] {
            let _ = render_at(
                &ctx,
                &mgr,
                &mut state,
                o.clone(),
                t0 + Duration::from_millis(ms),
                Vec::new(),
            );
            assert_eq!(modal_rects(&ctx), (cancel0, confirm0));
        }

        // Different item counts (1, 4 with overflow line, 100 long names) keep identical rects.
        state.selected_remote = BTreeSet::from(["/only/one.txt".to_owned()]);
        let t1 = t0 + Duration::from_secs(20);
        state.arm_delete_confirm(t1);
        let one_frame = render_at(&ctx, &mgr, &mut state, o.clone(), t1, Vec::new());
        assert!(has_text(&one_frame, "删除 1 个项目？"));
        assert_eq!(modal_rects(&ctx), (cancel0, confirm0));

        state.selected_remote = BTreeSet::from([
            "/d/1_first.txt".to_owned(),
            "/d/2_second.txt".to_owned(),
            "/d/3_third.txt".to_owned(),
            "/d/4_fourth_unique_name.txt".to_owned(),
        ]);
        let t4 = t0 + Duration::from_secs(30);
        state.arm_delete_confirm(t4);
        let four_frame = render_at(&ctx, &mgr, &mut state, o.clone(), t4, Vec::new());
        assert!(has_text(&four_frame, "删除 4 个项目？"));
        assert!(has_text(&four_frame, "1_first.txt"));
        assert!(has_text(&four_frame, "2_second.txt"));
        assert!(has_text(&four_frame, "3_third.txt"));
        assert!(
            !has_text(&four_frame, "4_fourth_unique_name.txt"),
            "only three name slots are drawn"
        );
        assert!(has_text(&four_frame, "… 以及另外 1 项"));
        assert_eq!(modal_rects(&ctx), (cancel0, confirm0));

        state.selected_remote = (0..100)
            .map(|i| {
                format!(
                    "/bulk/{i}/{}.txt",
                    if i == 0 {
                        "超长文件名".repeat(60)
                    } else {
                        format!("item_{i}")
                    }
                )
            })
            .collect();
        let t100 = t0 + Duration::from_secs(40);
        state.arm_delete_confirm(t100);
        let many_frame = render_at(&ctx, &mgr, &mut state, o.clone(), t100, Vec::new());
        assert!(has_text(&many_frame, "删除 100 个项目？"));
        assert!(has_text(&many_frame, "… 以及另外 97 项"));
        assert_eq!(modal_rects(&ctx), (cancel0, confirm0));

        cleanup_mgr(&mgr, &dir);
    }

    #[test]
    fn ui_delete_modal_cancel_and_backdrop_do_not_delete() {
        let o = owner("A", 1);
        let ctx = w06_ctx();
        let (dir, mgr) = remote_mgr("modal-cancel");
        let t0 = Instant::now();
        let initial = BTreeSet::from([
            "/remote/docs/keep_one.txt".to_owned(),
            "/remote/docs/keep_two.txt".to_owned(),
        ]);
        let mut state = FilesPageState {
            selected_remote: initial.clone(),
            owner: o.clone(),
            ..Default::default()
        };

        // 1) Cancel button closes modal only.
        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "删除选中");
        assert!(state.delete_confirm.is_some());
        let t_tap = t0 + Duration::from_millis(200);
        settle_modal(&ctx, &mgr, &mut state, o.clone(), t_tap);
        let cancel_center = modal_rects(&ctx).0.center();
        let _ = render_at(&ctx, &mgr, &mut state, o.clone(), t_tap, tap(cancel_center));
        assert!(state.delete_confirm.is_none());
        assert_eq!(state.selected_remote, initial, "cancel keeps selection");
        assert!(
            !mgr.snapshot().notice.contains("删除"),
            "cancel never calls delete_remote"
        );

        // 2) Backdrop click outside the card cancels too.
        let t1 = t0 + Duration::from_secs(10);
        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t1, "删除选中");
        assert!(state.delete_confirm.is_some());
        let t_out = t1 + Duration::from_millis(200);
        settle_modal(&ctx, &mgr, &mut state, o.clone(), t_out);
        let outside = egui::pos2(205.0, 850.0);
        let _ = render_at(&ctx, &mgr, &mut state, o.clone(), t_out, tap(outside));
        assert!(state.delete_confirm.is_none());
        assert_eq!(state.selected_remote, initial, "backdrop keeps selection");
        assert!(mgr.snapshot().notice.is_empty(), "backdrop never deletes");

        cleanup_mgr(&mgr, &dir);
    }

    #[test]
    fn ui_delete_modal_confirm_calls_real_delete_and_clears_rename_target() {
        let o = owner("A", 1);
        let ctx = w06_ctx();
        let (dir, mgr) = remote_mgr("modal-confirm");
        let t0 = Instant::now();
        let p1 = "/remote/docs/delete_me_one.txt".to_owned();
        let p2 = "/remote/docs/delete_me_two.txt".to_owned();
        let mut state = FilesPageState {
            selected_remote: BTreeSet::from([p1.clone(), p2.clone()]),
            owner: o.clone(),
            ..Default::default()
        };

        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "删除选中");
        assert!(state.delete_confirm.is_some());
        let t_tap = t0 + Duration::from_millis(200);
        settle_modal(&ctx, &mgr, &mut state, o.clone(), t_tap);
        let confirm_center = modal_rects(&ctx).1.center();
        let frame = render_at(
            &ctx,
            &mgr,
            &mut state,
            o.clone(),
            t_tap,
            tap(confirm_center),
        );
        assert!(state.delete_confirm.is_none());
        assert!(state.selected_remote.is_empty());
        let notice1 = mgr.snapshot().notice;
        assert!(
            notice1.contains("删除") && !notice1.contains("根目录不可删除"),
            "confirm must invoke real FileManager::delete_remote with valid non-root paths, got {notice1:?}"
        );
        drop(frame);

        // Second round: rename target in deleted snapshot closes rename form too.
        mgr.set_notice(String::new());
        let t1 = t0 + Duration::from_secs(20);
        state.selected_remote = BTreeSet::from([p1.clone()]);
        state.show_rename = true;
        state.rename_target = p1.clone();
        state.rename_name = "keep_new_name.txt".to_owned();
        let _ = render_at(&ctx, &mgr, &mut state, o.clone(), t1, Vec::new());
        assert!(state.show_rename, "rename valid before arming delete");

        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t1, "删除选中");
        assert!(state.delete_confirm.is_some());
        settle_modal(&ctx, &mgr, &mut state, o.clone(), t_tap);
        let confirm_center2 = modal_rects(&ctx).1.center();
        let _ = render_at(
            &ctx,
            &mgr,
            &mut state,
            o.clone(),
            t_tap,
            tap(confirm_center2),
        );
        assert!(state.delete_confirm.is_none());
        assert!(state.selected_remote.is_empty());
        assert!(!state.show_rename);
        assert!(state.rename_target.is_empty() && state.rename_name.is_empty());
        let notice2 = mgr.snapshot().notice;
        assert!(
            notice2.contains("删除") && !notice2.contains("根目录不可删除"),
            "confirm must invoke real delete_remote, got {notice2:?}"
        );

        cleanup_mgr(&mgr, &dir);
    }

    #[test]
    fn ui_delete_modal_selection_swap_disarms_and_old_confirm_coord_is_inert() {
        let o = owner("A", 1);
        let ctx = w06_ctx();
        let (dir, mgr) = remote_mgr("modal-swap");
        let t0 = Instant::now();
        let p1 = "/r/d1/old_a.txt".to_owned();
        let p2 = "/r/d2/old_b.txt".to_owned();
        let p3 = "/r/d3/new_c.txt".to_owned();
        let p4 = "/r/d4/new_d.txt".to_owned();
        let mut state = FilesPageState {
            selected_remote: BTreeSet::from([p1, p2]),
            owner: o.clone(),
            ..Default::default()
        };

        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "删除选中");
        assert!(state.delete_confirm.is_some());
        settle_modal(
            &ctx,
            &mgr,
            &mut state,
            o.clone(),
            t0 + Duration::from_millis(100),
        );
        let old_confirm_center = modal_rects(&ctx).1.center();

        // Same count (2), entirely different files.
        let new_set = BTreeSet::from([p3.clone(), p4.clone()]);
        state.selected_remote = new_set.clone();
        let frame_closed = render_at(
            &ctx,
            &mgr,
            &mut state,
            o.clone(),
            t0 + Duration::from_millis(200),
            Vec::new(),
        );
        assert!(state.delete_confirm.is_none());
        assert!(!has_text(&frame_closed, "确认删除"));

        // Tapping the old confirm coordinates must not delete anything.
        let _ = render_at(
            &ctx,
            &mgr,
            &mut state,
            o.clone(),
            t0 + Duration::from_millis(300),
            tap(old_confirm_center),
        );
        let notice = mgr.snapshot().notice;
        assert!(
            !notice.contains("删除"),
            "old confirm coords must not trigger deletion, got notice {notice:?}"
        );
        assert!(state.delete_confirm.is_none());

        cleanup_mgr(&mgr, &dir);
    }

    #[test]
    fn ui_delete_modal_timeout_uses_injected_clock() {
        let o = owner("A", 1);
        let ctx = w06_ctx();
        let (dir, mgr) = remote_mgr("modal-timeout");
        let t0 = Instant::now();
        let mut state = FilesPageState {
            selected_remote: BTreeSet::from(["/remote/timed_item.txt".to_owned()]),
            owner: o.clone(),
            ..Default::default()
        };

        let _ = tap_label(&ctx, &mgr, &mut state, o.clone(), t0, "删除选中");
        assert_eq!(state.delete_confirm.as_ref().unwrap().opened_at, t0);
        settle_modal(
            &ctx,
            &mgr,
            &mut state,
            o.clone(),
            t0 + Duration::from_millis(100),
        );
        let initial_rects = modal_rects(&ctx);

        let still_open = render_at(
            &ctx,
            &mgr,
            &mut state,
            o.clone(),
            t0 + Duration::from_millis(4900),
            Vec::new(),
        );
        assert!(state.delete_confirm.is_some());
        assert!(has_text(&still_open, "删除 1 个项目？"));
        assert!(has_text(&still_open, "timed_item.txt"));
        assert_eq!(modal_rects(&ctx), initial_rects);

        let almost = render_at(
            &ctx,
            &mgr,
            &mut state,
            o.clone(),
            t0 + Duration::from_millis(4999),
            Vec::new(),
        );
        assert!(state.delete_confirm.is_some());
        assert!(has_text(&almost, "确认删除"));

        let expired = render_at(
            &ctx,
            &mgr,
            &mut state,
            o.clone(),
            t0 + Duration::from_secs(5),
            Vec::new(),
        );
        assert!(state.delete_confirm.is_none());
        assert!(!has_text(&expired, "删除 1 个项目？"));
        assert!(!has_text(&expired, "确认删除"));

        cleanup_mgr(&mgr, &dir);
    }

    #[test]
    fn ui_owner_switch_resets_before_drawing_any_old_frame() {
        let oa = owner("device-A", 1);
        let ob = owner("device-B", 1);
        let ctx = w06_ctx();
        let (dir, mgr) = remote_mgr("owner-switch-frame");
        let t0 = Instant::now();
        let a_path = "/device_a_dir/unique_A_file_99.txt".to_owned();
        let mut state = FilesPageState {
            selected_remote: BTreeSet::from([a_path.clone()]),
            show_rename: true,
            rename_name: "unique_A_draft_88".to_owned(),
            rename_target: a_path.clone(),
            new_folder_name: "unique_A_folder_77".to_owned(),
            owner: oa.clone(),
            ..Default::default()
        };
        state.arm_delete_confirm(t0);

        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(411.0, 891.0),
            )),
            focused: true,
            ..Default::default()
        };
        let mut warm = ctx.run_ui(input.clone(), |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| {
                    let _ = show(ui, &mgr, &mut state, oa.clone(), true, false);
                });
        });
        warm.textures_delta.clear();
        drop(warm);

        let mut fa = ctx.run_ui(input.clone(), |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| {
                    let _ = show(ui, &mgr, &mut state, oa.clone(), true, false);
                });
        });
        fa.textures_delta.clear();
        assert!(has_text(&fa, "unique_A_file_99.txt"));

        // Next frame directly with owner B: state AND drawn shapes have zero A residue.
        let mut fb = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| {
                    let _ = show(ui, &mgr, &mut state, ob.clone(), true, false);
                });
        });
        fb.textures_delta.clear();
        assert_eq!(state.owner, ob);
        assert!(state.selected_remote.is_empty());
        assert!(state.rename_target.is_empty() && state.rename_name.is_empty());
        assert!(state.new_folder_name.is_empty());
        assert!(!state.show_new_folder && !state.show_rename);
        assert!(state.delete_confirm.is_none());

        let texts = texts_of(&fb);
        for forbidden in [
            "unique_A_file_99",
            "unique_A_draft_88",
            "unique_A_folder_77",
            "device_a_dir",
        ] {
            assert!(
                !texts.iter().any(|t| t.contains(forbidden)),
                "frame rendered for B still contains A residue {forbidden:?}: {texts:?}"
            );
        }

        cleanup_mgr(&mgr, &dir);
    }

    fn task_cancel_btn_rect(ctx: &egui::Context, key: &str, gen_id: u64) -> egui::Rect {
        ctx.read_response(egui::Id::new(("file-task-cancel", gen_id, key)))
            .expect("task cancel button registered")
            .rect
    }

    fn row_ids(scope: &str, gen_id: u64, path: &str) -> (egui::Id, egui::Id) {
        (
            egui::Id::new(("file-check", scope, gen_id, path)),
            egui::Id::new(("file-body", scope, gen_id, path)),
        )
    }

    fn render_mode_at(
        ctx: &egui::Context,
        w: f32,
        h: f32,
        mgr: &FileManager,
        state: &mut FilesPageState,
        owner: Option<FilesPageOwner>,
        now: Instant,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(w, h))),
            focused: true,
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame_wide(ui.available_width()))
                .show(ui, |ui| {
                    show_at(ui, mgr, state, owner.clone(), true, false, now);
                });
        });
        out.textures_delta.clear();
        out
    }

    #[test]
    fn files_layout_mode_thresholds() {
        assert_eq!(files_layout_mode(1200.0, 800.0), FilesLayoutMode::Dual);
        assert_eq!(
            files_layout_mode(1200.0, 1600.0),
            FilesLayoutMode::Dual,
            "wide tablet portrait >=840dp uses dual pane"
        );
        assert_eq!(files_layout_mode(840.0, 900.0), FilesLayoutMode::Dual);
        assert_eq!(files_layout_mode(839.0, 900.0), FilesLayoutMode::Tabs);
        assert_eq!(files_layout_mode(800.0, 400.0), FilesLayoutMode::Dual);
        assert_eq!(files_layout_mode(720.0, 700.0), FilesLayoutMode::Dual);
        assert_eq!(files_layout_mode(720.0, 720.0), FilesLayoutMode::Tabs);
        assert_eq!(files_layout_mode(719.0, 400.0), FilesLayoutMode::Tabs);
        assert_eq!(files_layout_mode(720.0, 1280.0), FilesLayoutMode::Tabs);
        assert_eq!(files_layout_mode(600.0, 900.0), FilesLayoutMode::Tabs);
        assert_eq!(files_layout_mode_for(1200.0, 800.0), FilesLayoutMode::Dual);
        assert_eq!(files_layout_mode_for(720.0, 1280.0), FilesLayoutMode::Tabs);
    }

    #[test]
    fn ui_remote_dir_name_navigates_without_select_and_checkbox_only_selects() {
        let o = owner("A", 7);
        let ctx = w06_ctx();
        let (dir, mgr) = remote_mgr("row-click-remote");
        let dir_entry = FileEntry {
            entry_type: entry::DIRECTORY,
            name: "dir_alpha".to_owned(),
            full_path: "/remote/dir_alpha".to_owned(),
            ..Default::default()
        };
        let file_entry = FileEntry {
            entry_type: entry::FILE,
            name: "doc_beta.txt".to_owned(),
            full_path: "/remote/doc_beta.txt".to_owned(),
            size: 12,
            ..Default::default()
        };
        mgr.set_test_remote_entries(
            vec![dir_entry.clone(), file_entry.clone()],
            "/remote".to_owned(),
        );
        let t0 = Instant::now();
        let mut state = FilesPageState {
            initial_remote_requested: true,
            tab: FilesTab::Remote,
            ..Default::default()
        };
        state.sync_owner(o.clone());

        let f0 = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            Vec::new(),
        );
        let (chk_id, body_id) = row_ids("remote", 7, &dir_entry.full_path);
        let chk_rect = ctx.read_response(chk_id).expect("dir checkbox rect").rect;
        let body_rect = ctx.read_response(body_id).expect("dir body rect").rect;
        assert!(chk_rect.intersect(body_rect).area() <= 0.0);
        assert!(chk_rect.width() >= 48.0 && chk_rect.height() >= 48.0);
        assert!(find_label_pos(&f0, "dir_alpha").is_some());

        // Tap on drawn directory NAME text: navigates (clears prior selection via on_remote_dir_change),
        // does NOT select directory and does NOT open menu.
        state
            .selected_remote
            .insert("/remote/previous.txt".to_owned());
        let _ = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            Vec::new(),
        );
        let name_pos = find_label_pos(
            &ctx_output_last(&ctx, &mgr, &mut state, o.clone(), t0),
            "dir_alpha",
        )
        .unwrap();
        assert!(body_rect.contains(name_pos) && !chk_rect.contains(name_pos));
        let _ = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            tap(name_pos),
        );
        assert!(
            state.selected_remote.is_empty(),
            "dir name tap must not select dir or keep old selection via toggle: {:?}",
            state.selected_remote
        );
        assert!(
            state.file_menu.is_none(),
            "dir name tap must not open file menu"
        );

        // Tap on checkbox: ONLY toggles selection, keeps pre-existing selection (no dir change), no menu.
        state
            .selected_remote
            .insert("/remote/previous.txt".to_owned());
        let _ = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            Vec::new(),
        );
        let _ = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            tap(chk_rect.center()),
        );
        assert!(state.selected_remote.contains(&dir_entry.full_path));
        assert!(
            state.selected_remote.contains("/remote/previous.txt"),
            "checkbox tap must not run on_remote_dir_change"
        );
        assert!(state.file_menu.is_none());

        // Remote file name opens menu (items >=48dp, non-overlap), does NOT toggle selection; file checkbox toggles without menu.
        state.selected_remote.clear();
        state.file_menu = None;
        mgr.set_test_remote_entries(
            vec![dir_entry.clone(), file_entry.clone()],
            "/remote".to_owned(),
        );
        let f1 = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            Vec::new(),
        );
        drop(f1);
        let file_name_pos = find_label_pos(
            &ctx_output_last(&ctx, &mgr, &mut state, o.clone(), t0),
            "doc_beta.txt",
        )
        .unwrap();
        let _ = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            tap(file_name_pos),
        );
        assert!(state.file_menu.is_some(), "file body tap opens menu");
        assert!(
            state.selected_remote.is_empty(),
            "opening file menu never toggles selection"
        );
        let _ = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            Vec::new(),
        );
        let mut rects = Vec::new();
        for id_str in [
            FILE_MENU_DOWNLOAD_ID,
            FILE_MENU_RENAME_ID,
            FILE_MENU_DELETE_ID,
            FILE_MENU_CANCEL_ID,
        ] {
            let r = ctx
                .read_response(egui::Id::new(id_str))
                .expect("menu item rect")
                .rect;
            assert!(r.height() >= 48.0 && r.width() >= 48.0);
            rects.push(r);
        }
        for a in 0..rects.len() {
            for b in a + 1..rects.len() {
                assert!(rects[a].intersect(rects[b]).area() <= 0.0);
            }
        }
        // Menu open state participates in has_open_layer / back_step (Back closes menu only).
        assert!(state.has_open_layer());
        assert!(state.back_step());
        assert!(state.file_menu.is_none());
        assert!(!state.has_open_layer());

        // Render frames without menu so modal overlay fully leaves pass memory.
        for _ in 0..3 {
            let _ = render_mode_at(
                &ctx,
                411.0,
                891.0,
                &mgr,
                &mut state,
                o.clone(),
                t0,
                Vec::new(),
            );
        }
        // Tap file checkbox: selects file and does NOT open menu.
        let (f_chk_id, _) = row_ids("remote", 7, &file_entry.full_path);
        let f_chk_rect = ctx
            .read_response(f_chk_id)
            .expect("file checkbox rect")
            .rect;
        let _ = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            tap(f_chk_rect.center()),
        );
        assert!(state.selected_remote.contains(&file_entry.full_path));
        assert!(
            state.file_menu.is_none(),
            "file checkbox tap must not open menu"
        );

        cleanup_mgr(&mgr, &dir);
    }

    fn ctx_output_last(
        ctx: &egui::Context,
        mgr: &FileManager,
        state: &mut FilesPageState,
        owner: Option<FilesPageOwner>,
        now: Instant,
    ) -> egui::FullOutput {
        render_mode_at(ctx, 411.0, 891.0, mgr, state, owner, now, Vec::new())
    }

    #[test]
    fn ui_cancel_confirm_fixed_ids_5s_timeout_real_cancel_and_back_layer() {
        let o = owner("A", 3);
        let ctx = w06_ctx();
        let (dir, mgr) = remote_mgr("cancel-confirm");
        let t0 = Instant::now();
        let mut state = FilesPageState {
            tab: FilesTab::Tasks,
            owner: o.clone(),
            ..Default::default()
        };

        // 1) Confirm button ("file-cancel-task-confirm") calls real FileManager::cancel.
        let k1 = mgr.insert_test_task_for_back(TaskState::Running);
        state.arm_cancel_confirm(k1.clone(), "back-probe.txt".to_owned(), t0);
        for _ in 0..4 {
            let _ = render_mode_at(
                &ctx,
                411.0,
                891.0,
                &mgr,
                &mut state,
                o.clone(),
                t0,
                Vec::new(),
            );
        }
        let c_rect = ctx
            .read_response(egui::Id::new(CANCEL_TASK_CONFIRM_BUTTON_ID))
            .expect("confirm id")
            .rect;
        let k_rect = ctx
            .read_response(egui::Id::new(CANCEL_TASK_KEEP_BUTTON_ID))
            .expect("keep id")
            .rect;
        assert!(c_rect.height() >= 48.0 && k_rect.height() >= 48.0);
        assert!(c_rect.intersect(k_rect).area() <= 0.0);
        let f = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            tap(c_rect.center()),
        );
        assert!(has_text(&f, &text().cancel_keep) || state.cancel_confirm.is_none());
        assert!(mgr.test_task_state_for_back(&k1) == Some(TaskState::Cancelled));
        assert!(state.cancel_confirm.is_none());

        // 2) Keep button ("file-cancel-task-cancel") closes dialog without cancelling.
        let k2 = mgr.insert_test_task_for_back(TaskState::Running);
        state.arm_cancel_confirm(k2.clone(), "back-probe.txt".to_owned(), t0);
        for _ in 0..4 {
            let _ = render_mode_at(
                &ctx,
                411.0,
                891.0,
                &mgr,
                &mut state,
                o.clone(),
                t0,
                Vec::new(),
            );
        }
        let k_rect2 = ctx
            .read_response(egui::Id::new(CANCEL_TASK_KEEP_BUTTON_ID))
            .unwrap()
            .rect;
        let _ = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            tap(k_rect2.center()),
        );
        assert!(state.cancel_confirm.is_none());
        assert!(mgr.test_task_state_for_back(&k2) == Some(TaskState::Running));

        // 3) 5s timeout via injected clock: still open at 4999ms, cleared at 5000ms, task NOT cancelled.
        let k3 = mgr.insert_test_task_for_back(TaskState::Queued);
        state.arm_cancel_confirm(k3.clone(), "back-probe.txt".to_owned(), t0);
        assert!(state.has_open_layer());
        let _ = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0 + Duration::from_millis(4999),
            Vec::new(),
        );
        assert!(state.cancel_confirm.is_some());
        let expired = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0 + Duration::from_millis(5000),
            Vec::new(),
        );
        assert!(state.cancel_confirm.is_none());
        assert!(
            mgr.test_task_state_for_back(&k3) == Some(TaskState::Queued),
            "timeout never cancels task"
        );
        assert!(!has_text(&expired, &text().cancel_confirm_action));

        // 4) back_step closes cancel_confirm before forms/layers and before navigation.
        let k4 = mgr.insert_test_task_for_back(TaskState::Queued);
        state.arm_cancel_confirm(k4.clone(), "back-probe.txt".to_owned(), t0);
        assert!(state.has_open_layer());
        assert!(state.back_step());
        assert!(state.cancel_confirm.is_none());
        assert!(!state.has_open_layer());
        assert!(mgr.test_task_state_for_back(&k4) == Some(TaskState::Queued));

        // 5) Task removed externally clears confirm on next reconcile without cancelling.
        state.arm_cancel_confirm(k4.clone(), "back-probe.txt".to_owned(), t0);
        mgr.remove_task(&k4);
        let _ = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            Vec::new(),
        );
        assert!(state.cancel_confirm.is_none());
        assert!(mgr.test_task_state_for_back(&k4).is_none());

        // 6) Cancel button on Tasks tab arms confirmation instead of cancelling immediately.
        // k2 is already non-finished and sits in the first visible rows of tasks.
        state.tab = FilesTab::Tasks;
        for _ in 0..4 {
            let _ = render_mode_at(
                &ctx,
                411.0,
                891.0,
                &mgr,
                &mut state,
                o.clone(),
                t0,
                Vec::new(),
            );
        }
        let cbtn = task_cancel_btn_rect(&ctx, &k2, 3);
        let _ = render_mode_at(
            &ctx,
            411.0,
            891.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            tap(cbtn.center()),
        );
        assert!(
            state.cancel_confirm.is_some(),
            "task row cancel opens confirm"
        );
        assert!(
            mgr.test_task_state_for_back(&k2) == Some(TaskState::Running),
            "not cancelled before confirm"
        );

        cleanup_mgr(&mgr, &dir);
    }

    #[test]
    fn dual_mode_renders_remote_form_once_and_independent_scroll_salts() {
        let o = owner("A", 9);
        let ctx = w06_ctx();
        let (dir, mgr) = remote_mgr("dual-once");
        mgr.set_test_remote_entries(
            vec![FileEntry {
                entry_type: entry::FILE,
                name: "r.txt".to_owned(),
                full_path: "/r.txt".to_owned(),
                ..Default::default()
            }],
            "/remote".to_owned(),
        );
        let mut state = FilesPageState {
            owner: o.clone(),
            initial_remote_requested: true,
            show_new_folder: true,
            new_folder_name: "keep".to_owned(),
            tab: FilesTab::Remote,
            ..Default::default()
        };
        for (w, h) in [(1200.0, 800.0), (800.0, 400.0)] {
            nf_reset_frame(&ctx);
            let f = render_mode_at(
                &ctx,
                w,
                h,
                &mgr,
                &mut state,
                o.clone(),
                Instant::now(),
                Vec::new(),
            );
            assert_eq!(files_layout_mode(w, h), FilesLayoutMode::Dual);
            let hints = texts_of(&f)
                .into_iter()
                .filter(|t| t == "新文件夹名称")
                .count();
            assert_eq!(
                hints, 1,
                "new-folder field hint rendered exactly once at {w}x{h}"
            );
            let specs = crate::native_fields::frame_specs(&ctx);
            assert_eq!(
                specs
                    .iter()
                    .filter(|s| s.key == crate::native_fields::KEY_FILES_NEW_FOLDER)
                    .count(),
                1
            );
        }
        // Narrow Tabs keeps form only when Remote tab active.
        state.set_tab(FilesTab::Local);
        assert!(!state.show_new_folder && !state.has_open_layer());
        cleanup_mgr(&mgr, &dir);
    }

    fn nf_reset_frame(ctx: &egui::Context) {
        crate::native_fields::begin_frame(ctx);
    }

    #[test]
    fn file_row_enum_state_colors_ignore_state_text_label() {
        // No string label comparison: even if state_text were localized differently,
        // TaskState::Failed maps to Failed color and Failed TaskStatus.
        let mut row = crate::file_transfer::FileTaskRow {
            key: "k".to_owned(),
            name: "n".to_owned(),
            state: TaskState::Failed,
            state_text: "Localized failure label".to_owned(),
            ..Default::default()
        };
        assert!(state_color(&row) == pal().red);
        assert_eq!(task_status_of(&row), TaskStatus::Failed);
        row.state = TaskState::Done;
        assert!(state_color(&row) == pal().green);
        row.state = TaskState::Cancelled;
        assert!(state_color(&row) == pal().muted);
        assert_eq!(task_status_of(&row), TaskStatus::Cancelled);
    }
    #[test]
    fn row_action_rects_are_non_overlapping_48dp_and_8dp_gap() {
        let row =
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(320.0, FILE_ROW_HEIGHT));
        let (chk, body) = file_row_action_rects(row);
        assert!(chk.width() >= 48.0 && chk.height() >= 48.0);
        assert!(body.width() >= 48.0 && body.height() >= 48.0);
        assert!(chk.intersect(body).area() <= 0.0);
        assert!(body.left() - chk.right() >= 8.0);

        // Cross-row separation at exact show_rows pitch (`item_spacing.y = 0`).
        assert!(
            FILE_ROW_HEIGHT >= 64.0,
            "64dp row height leaves >=8dp cross-row gap"
        );
        let row1 = row.translate(egui::vec2(0.0, FILE_ROW_HEIGHT));
        let (chk1, body1) = file_row_action_rects(row1);
        for prev_r in [chk, body] {
            for next_r in [chk1, body1] {
                assert!(prev_r.intersect(next_r).area() <= 0.0);
                assert!(next_r.top() - prev_r.bottom() >= 8.0);
            }
        }
        // Text rects stay inside row/body and never overlap buttons or each other.
        let (name_r, meta_r) = file_row_text_rects(row);
        assert!(row.contains(name_r.min) && row.contains(name_r.max));
        assert!(row.contains(meta_r.min) && row.contains(meta_r.max));
        assert!(chk.intersect(name_r).area() <= 0.0 && chk.intersect(meta_r).area() <= 0.0);
        assert!(name_r.intersect(meta_r).area() <= 0.0);
        assert!(body.intersect(meta_r).area() == meta_r.area() && meta_r.area() > 0.0);

        // Task row button slots: >=48, inside row, >=8dp horizontal and cross-row gaps.
        for rw in [200.0, 320.0, 600.0] {
            let tr0 =
                egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(rw, TASK_ROW_HEIGHT));
            let b0 = task_row_action_rects(tr0);
            let tr1 = tr0.translate(egui::vec2(0.0, TASK_ROW_HEIGHT));
            let b1 = task_row_action_rects(tr1);
            for r in &b0 {
                assert!(r.width() >= 48.0 && r.height() >= 48.0);
                assert!(tr0.contains(r.min) && tr0.contains(r.max));
            }
            for pair in [(0, 1), (1, 2)] {
                assert!(b0[pair.0].intersect(b0[pair.1]).area() <= 0.0);
                assert!((b0[pair.1].left() - b0[pair.0].right() - 8.0).abs() < 0.01);
            }
            for p in &b0 {
                for q in &b1 {
                    assert!(q.top() - p.bottom() >= 8.0);
                }
            }
        }
    }

    fn assert_rect_inside(outer: egui::Rect, inner: egui::Rect, tag: &str) {
        assert!(
            inner.min.x >= outer.min.x - 0.01
                && inner.min.y >= outer.min.y - 0.01
                && inner.max.x <= outer.max.x + 0.01
                && inner.max.y <= outer.max.y + 0.01,
            "{tag}: {inner:?} must be inside {outer:?}"
        );
    }

    #[test]
    fn files_dual_and_tabs_geometry_invariants_across_sizes() {
        let sizes = [
            (320.0, 480.0),
            (360.0, 640.0),
            (640.0, 360.0),
            (800.0, 1280.0),
            (1200.0, 800.0),
        ];
        for (w, h) in sizes {
            for origin in [egui::pos2(0.0, 0.0), egui::pos2(13.0, 27.0)] {
                let body = egui::Rect::from_min_size(origin, egui::vec2(w, h));
                for gap in [8.0, 12.0] {
                    let d = files_dual_layout_rects(body, gap);
                    assert!((d.bottom_bar.height() - BOTTOM_BAR_H).abs() < 1e-4);
                    assert!((d.bottom_bar.top() - (body.bottom() - 48.0)).abs() < 1e-4);
                    assert_eq!(d.bottom_bar.max, body.right_bottom());
                    assert!((d.left.bottom() - (body.bottom() - 48.0 - gap)).abs() < 1e-4);
                    assert!((d.right.bottom() - (body.bottom() - 48.0 - gap)).abs() < 1e-4);
                    for (i, a) in [d.left, d.right, d.bottom_bar].into_iter().enumerate() {
                        assert_rect_inside(body, a, "dual child");
                        assert!(a.is_positive(), "dual child positive: {a:?}");
                        for b in [d.left, d.right, d.bottom_bar].into_iter().skip(i + 1) {
                            assert!(a.intersect(b).area() <= 0.0, "dual children disjoint");
                        }
                    }
                    assert!((d.right.left() - d.left.right() - gap).abs() < 1e-4);
                    assert!((d.bottom_bar.top() - d.left.bottom() - gap).abs() < 1e-4);
                    assert!((d.bottom_bar.top() - d.right.bottom() - gap).abs() < 1e-4);
                    assert!((d.left.width() - d.right.width()).abs() < 0.01);

                    let t = files_tabs_layout_rects(body, gap);
                    assert!((t.tabs.height() - 48.0).abs() < 1e-4);
                    assert!(t.summary.height() >= 48.0);
                    assert!((t.content.bottom() - body.bottom()).abs() < 1e-4);
                    for (i, a) in [t.tabs, t.summary, t.content].into_iter().enumerate() {
                        assert_rect_inside(body, a, "tabs child");
                        assert!(a.is_positive());
                        for b in [t.tabs, t.summary, t.content].into_iter().skip(i + 1) {
                            assert!(a.intersect(b).area() <= 0.0, "tabs children disjoint");
                        }
                    }
                    assert!((t.summary.top() - t.tabs.bottom() - gap).abs() < 1e-4);
                    assert!((t.content.top() - t.summary.bottom() - gap).abs() < 1e-4);

                    // Inner rects of bottom bar and summary bar also stay non-overlapping inside.
                    let (bt, bb) = files_bottom_bar_inner_rects(d.bottom_bar);
                    assert_rect_inside(d.bottom_bar, bt, "bottom text");
                    assert_rect_inside(d.bottom_bar, bb, "bottom button");
                    assert!(bb.height() >= 48.0 && bb.width() >= 64.0);
                    assert!(bt.intersect(bb).area() <= 0.0);
                    assert!(bb.left() - bt.right() >= 8.0 - 1e-4);

                    let (sl, sr) = files_summary_text_rects(t.summary);
                    assert_rect_inside(t.summary, sl, "summary left");
                    assert_rect_inside(t.summary, sr, "summary right");
                    assert!(sl.width() <= t.summary.width() * 0.45);
                    assert!(sl.intersect(sr).area() <= 0.0);
                    assert!(sr.left() - sl.right() >= 8.0 - 1e-4);
                }
            }
        }
    }

    #[test]
    fn dual_bottom_bar_and_tabs_summary_render_and_interact() {
        let o = owner("A", 5);
        let ctx = w06_ctx();
        let (dir, mgr) = remote_mgr("bars-render");
        mgr.set_test_remote_entries(Vec::new(), "/remote/target".to_owned());
        let t0 = Instant::now();

        // Wide Dual: right pane on Local, bottom bar still renders task summary + view button.
        let mut state = FilesPageState {
            owner: o.clone(),
            initial_remote_requested: true,
            tab: FilesTab::Remote,
            right_pane_tasks: false,
            ..Default::default()
        };
        mgr.set_test_task_state_for_back("nonexistent", TaskState::Queued);
        let _ = render_mode_at(
            &ctx,
            1200.0,
            800.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            Vec::new(),
        );
        let body_probe = render_mode_at(
            &ctx,
            1200.0,
            800.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            Vec::new(),
        );
        for _ in 0..2 {
            let _ = render_mode_at(
                &ctx,
                1200.0,
                800.0,
                &mgr,
                &mut state,
                o.clone(),
                t0,
                Vec::new(),
            );
        }
        assert!(
            has_text(&body_probe, "传输中") && has_text(&body_probe, "已完成"),
            "bottom summary rendered when right pane is Local"
        );
        let btn_r = ctx
            .read_response(egui::Id::new(DUAL_BOTTOM_VIEW_TASKS_ID))
            .expect("bottom view button rect")
            .rect;
        let bg_r = ctx
            .read_response(egui::Id::new(DUAL_BOTTOM_BAR_BG_ID))
            .expect("bottom bar bg rect")
            .rect;
        assert!(btn_r.height() >= 48.0 && btn_r.width() >= 64.0);
        assert_rect_inside(bg_r, btn_r, "button inside bottom bar");
        // Tap the view button: switches right pane to Tasks without scrolling bar.
        let _ = render_mode_at(
            &ctx,
            1200.0,
            800.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            tap(btn_r.center()),
        );
        assert!(
            state.right_pane_tasks,
            "tapping bottom view button opens right-pane Tasks"
        );
        assert!(bg_r.contains(btn_r.min));

        // Bottom bar non-button area click also opens right-pane Tasks.
        state.right_pane_tasks = false;
        for _ in 0..3 {
            let _ = render_mode_at(
                &ctx,
                1200.0,
                800.0,
                &mgr,
                &mut state,
                o.clone(),
                t0,
                Vec::new(),
            );
        }
        let (bt_rect, _) = files_bottom_bar_inner_rects(bg_r);
        assert!(bt_rect.width() > 8.0);
        let _ = render_mode_at(
            &ctx,
            1200.0,
            800.0,
            &mgr,
            &mut state,
            o.clone(),
            t0,
            tap(bt_rect.center()),
        );
        assert!(
            state.right_pane_tasks,
            "tapping non-button bottom bar area opens Tasks"
        );

        // Narrow 360x640 Tabs: all 3 tabs render persistent selected count and target path bar.
        mgr.set_test_remote_entries(Vec::new(), "/remote/target".to_owned());
        let mut s_tabs = FilesPageState {
            owner: o.clone(),
            initial_remote_requested: true,
            selected_remote: ["/remote/target/a.txt".to_owned()].into_iter().collect(),
            ..Default::default()
        };
        for tab in [FilesTab::Remote, FilesTab::Local, FilesTab::Tasks] {
            s_tabs.set_tab(tab);
            let _ = render_mode_at(
                &ctx,
                360.0,
                640.0,
                &mgr,
                &mut s_tabs,
                o.clone(),
                t0,
                Vec::new(),
            );
            let f = render_mode_at(
                &ctx,
                360.0,
                640.0,
                &mgr,
                &mut s_tabs,
                o.clone(),
                t0,
                Vec::new(),
            );
            assert!(
                has_text(&f, "已选"),
                "tab {tab:?} shows persistent selected count"
            );
            assert!(
                has_text(&f, text().target_path),
                "tab {tab:?} shows target path label"
            );
            assert!(
                has_text(&f, "/remote/target"),
                "tab {tab:?} shows current remote dir target"
            );
            assert_eq!(
                s_tabs.tab, tab,
                "summary bar non-button display never changes tab"
            );
        }

        // Short 600x360 Tabs (if Tabs mode selected at 600x360) geometry + render containment.
        assert_eq!(files_layout_mode(600.0, 360.0), FilesLayoutMode::Tabs);
        let _ = render_mode_at(
            &ctx,
            600.0,
            360.0,
            &mgr,
            &mut s_tabs,
            o.clone(),
            t0,
            Vec::new(),
        );
        let f_short = render_mode_at(
            &ctx,
            600.0,
            360.0,
            &mgr,
            &mut s_tabs,
            o.clone(),
            t0,
            Vec::new(),
        );
        assert!(has_text(&f_short, "已选") && has_text(&f_short, text().target_path));

        cleanup_mgr(&mgr, &dir);
    }
}
