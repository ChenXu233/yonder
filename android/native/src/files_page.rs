//! Touch-friendly file transfer page over an in-session `FileManager`.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::file_transfer::{FileManager, FileTaskRow, is_safe_name, remote_parent};
use crate::ui::icons::Icon;
use crate::ui::{controls, settings, theme};
use egui::{Color32, RichText};
use farwing_client_core::features::file_transfer::model::{FileEntry, entry};
use farwing_client_core::i18n::{self, Language};

pub const DELETE_CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);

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
        self.delete_confirm.is_some() || self.show_new_folder || self.show_rename
    }

    pub fn back_step(&mut self) -> bool {
        if self.delete_confirm.is_some() {
            self.delete_confirm = None;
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

pub(crate) struct FilesText {
    pub delete_selected: &'static str,
    pub delete_title: fn(usize) -> String,
    pub delete_consequence: &'static str,
    pub delete_more: fn(usize) -> String,
    pub delete_confirm: &'static str,
}

const ZH_CN: FilesText = FilesText {
    delete_selected: "删除选中",
    delete_title: |n| format!("删除 {n} 个项目？"),
    delete_consequence: "删除后无法恢复",
    delete_more: |rest| format!("… 以及另外 {rest} 项"),
    delete_confirm: "确认删除",
};

const EN: FilesText = FilesText {
    delete_selected: "Delete selected",
    delete_title: |n| {
        if n == 1 {
            "Delete 1 item?".to_owned()
        } else {
            format!("Delete {n} items?")
        }
    },
    delete_consequence: "This cannot be undone",
    delete_more: |rest| format!("… and {rest} more"),
    delete_confirm: "Confirm delete",
};

pub(crate) fn text_for(lang: Language) -> &'static FilesText {
    match lang {
        Language::ZhCn => &ZH_CN,
        Language::En => &EN,
    }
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

fn state_color(row: &FileTaskRow) -> Color32 {
    if row.error.is_some() || row.state_text == "失败" {
        theme::RED
    } else if row.finished {
        theme::GREEN
    } else if row.paused {
        theme::AMBER
    } else {
        theme::MUTED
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
    ui.add(egui::Label::new(RichText::new(text).size(theme::SMALL).color(theme::MUTED)).wrap());
}

/// Render the full file transfer page.
///
/// The caller wraps `ui` in its page frame (`CentralPanel` + `page_frame`).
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

    ui.vertical(|ui| {
        let header = settings::header(ui, "文件传输");
        if header.back {
            out.back = true;
        }

        controls::page_scroll("file-transfer-body").show(ui, |ui| {
            let snapshot = manager.snapshot();
            let can_use_remote = snapshot.supported && snapshot.allowed;
            let remote_is_roots = snapshot.remote_path.is_empty() || snapshot.remote_path == ":/";

            state.reconcile_selection(now, can_use_remote);

            if !snapshot.supported {
                controls::banner(
                    ui,
                    Icon::Alert,
                    "被控端未协商 files 文件传输能力",
                    theme::AMBER,
                );
                ui.add_space(8.0);
            } else if !snapshot.allowed {
                controls::banner(
                    ui,
                    Icon::Alert,
                    "没有 files 权限 / 被控端未授权文件访问",
                    theme::RED,
                );
                ui.add_space(8.0);
            }

            if !snapshot.notice.is_empty() {
                controls::banner(ui, Icon::Alert, &snapshot.notice, theme::ACCENT_LIGHT);
                ui.add_space(8.0);
            }

            // ---------------------------------------------------- remote
            let remote_note = if snapshot.remote_busy {
                "读取中…".to_owned()
            } else {
                format!("{} 项", snapshot.remote_entries.len())
            };
            controls::section(ui, "远端电脑", &remote_note, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!remote_is_roots, egui::Button::new("上级"))
                        .clicked()
                    {
                        state.on_remote_dir_change();
                        manager.open_remote(remote_parent(&snapshot.remote_path));
                    }
                    if ui.button("刷新").clicked() {
                        manager.refresh_remote();
                    }
                    let label = if remote_is_roots {
                        "根目录（磁盘与常用位置）"
                    } else {
                        snapshot.remote_path.as_str()
                    };
                    ui.add(
                        egui::Label::new(
                            RichText::new(label).size(theme::SMALL).color(theme::MUTED),
                        )
                        .wrap(),
                    );
                });

                if let Some(err) = &snapshot.remote_error {
                    ui.add_space(4.0);
                    controls::banner(ui, Icon::Alert, err, theme::RED);
                }
                ui.add_space(6.0);

                if snapshot.remote_busy && snapshot.remote_entries.is_empty() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        small_note(ui, "正在读取远端目录…");
                    });
                } else if snapshot.remote_entries.is_empty() {
                    small_note(ui, "（目录为空）");
                } else {
                    for e in &snapshot.remote_entries {
                        remote_row(ui, e, state, manager, can_use_remote, &snapshot.local_path);
                        ui.add_space(4.0);
                    }
                }

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                state.reconcile_selection(now, can_use_remote);

                ui.horizontal_wrapped(|ui| {
                    if ui.button("新建文件夹").clicked() {
                        if state.show_new_folder {
                            state.close_new_folder_form();
                        } else {
                            state.close_rename_form();
                            state.show_new_folder = true;
                        }
                    }

                    let one_selected = state.selected_remote.len() == 1;
                    if ui
                        .add_enabled(one_selected, egui::Button::new("重命名选中"))
                        .clicked()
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

                    let n_sel = state.selected_remote.len();
                    if ui
                        .add_enabled(
                            n_sel > 0 && can_use_remote,
                            egui::Button::new(text().delete_selected),
                        )
                        .clicked()
                    {
                        state.arm_delete_confirm(now);
                        opened_modal_this_frame = true;
                    }

                    let can_dl_sel = !state.selected_remote.is_empty()
                        && can_use_remote
                        && !snapshot.local_path.is_empty();
                    if ui
                        .add_enabled(can_dl_sel, egui::Button::new("下载选中到本机"))
                        .clicked()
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
                });

                state.reconcile_selection(now, can_use_remote);

                if state.show_new_folder {
                    use crate::native_fields as nf;
                    let key = nf::KEY_FILES_NEW_FOLDER;
                    let row_width = ui.available_width();
                    ui.horizontal_wrapped(|ui| {
                        let field_w = (row_width - 200.0).max(120.0).min(row_width);
                        let field_response = controls::native_field_slot(
                            ui,
                            key,
                            egui::Id::new("file-transfer-new-folder"),
                            egui::vec2(field_w, theme::CONTROL_HEIGHT),
                            crate::native_fields::NativeFieldKind::FileName,
                            "新文件夹名称",
                            "新文件夹名称",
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
                        let ok_btn = ui.add_enabled(ok, egui::Button::new("确定"));
                        if (confirm_ev && ok) || ok_btn.clicked() {
                            manager.mkdir_remote(snapshot.remote_path.clone(), draft);
                            state.close_new_folder_form();
                            nf::clear_field_error(ui.ctx(), key);
                            nf::request_hide_ime(ui.ctx());
                        } else if confirm_ev && !ok {
                            nf::set_field_error(ui.ctx(), key, "名称无效或当前目录不可写入");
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
                        small_note(ui, "请先进入远端具体目录再新建文件夹");
                    }
                }

                if state.show_rename {
                    use crate::native_fields as nf;
                    let key = nf::KEY_FILES_RENAME;
                    let row_width = ui.available_width();
                    ui.horizontal_wrapped(|ui| {
                        let field_w = (row_width - 220.0).max(120.0).min(row_width);
                        let field_response = controls::native_field_slot(
                            ui,
                            key,
                            egui::Id::new("file-transfer-rename"),
                            egui::vec2(field_w, theme::CONTROL_HEIGHT),
                            crate::native_fields::NativeFieldKind::FileName,
                            "新名称",
                            "新名称",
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
                        let ok = is_safe_name(&draft)
                            && !draft.chars().any(|c| (c as u32) < 32)
                            && can_use_remote;
                        let confirm_ev = nf::take_files_confirm(ui.ctx(), key);
                        let ok_btn = ui.add_enabled(ok, egui::Button::new("确定"));
                        if (confirm_ev && ok) || ok_btn.clicked() {
                            manager.rename_remote(state.rename_target.clone(), draft);
                            state.close_rename_form();
                            state.selected_remote.clear();
                            nf::clear_field_error(ui.ctx(), key);
                            nf::request_hide_ime(ui.ctx());
                        } else if confirm_ev && !ok {
                            nf::set_field_error(ui.ctx(), key, "名称无效或当前目录不可写入");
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
            });

            // ---------------------------------------------------- local
            let local_note = format!("{} 项", snapshot.local_entries.len());
            controls::section(ui, "本机", &local_note, |ui| {
                let up_dir = manager.local_up_dir();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(up_dir.is_some(), egui::Button::new("上级"))
                        .clicked()
                    {
                        if let Some(up) = manager.local_up_dir() {
                            manager.open_local(up);
                            state.selected_local.clear();
                        }
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(&snapshot.local_path)
                                .size(theme::SMALL)
                                .color(theme::MUTED),
                        )
                        .wrap(),
                    );
                });
                ui.add_space(6.0);

                if snapshot.local_entries.is_empty() {
                    small_note(ui, "（目录为空）");
                } else {
                    for e in &snapshot.local_entries {
                        local_row(ui, e, state, manager);
                        ui.add_space(4.0);
                    }
                }

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                ui.horizontal_wrapped(|ui| {
                    let can_upload =
                        !state.selected_local.is_empty() && can_use_remote && !remote_is_roots;
                    if ui
                        .add_enabled(can_upload, egui::Button::new("上传选中到远端"))
                        .clicked()
                    {
                        let paths: Vec<PathBuf> = snapshot
                            .local_entries
                            .iter()
                            .filter(|e| state.selected_local.contains(&e.full_path))
                            .map(|e| PathBuf::from(&e.full_path))
                            .collect();
                        manager.upload_many(paths, snapshot.remote_path.clone());
                        state.selected_local.clear();
                    }

                    if ui
                        .add_enabled(
                            !state.selected_local.is_empty(),
                            egui::Button::new("导出到系统下载目录"),
                        )
                        .clicked()
                    {
                        let files: Vec<&FileEntry> = snapshot
                            .local_entries
                            .iter()
                            .filter(|e| {
                                state.selected_local.contains(&e.full_path)
                                    && e.entry_type == entry::FILE
                            })
                            .collect();
                        if files.is_empty() {
                            manager.set_notice("导出仅支持文件，请选择本地文件".to_owned());
                        } else {
                            for e in files {
                                manager.export_local_to_downloads(PathBuf::from(&e.full_path));
                            }
                        }
                    }

                    if !all_files_access {
                        if ui.button("开启完整存储访问（设置）").clicked() {
                            out.open_all_files_settings = true;
                        }
                    }

                    let mut allow_all = manager.allow_all_storage();
                    if ui
                        .checkbox(&mut allow_all, "直接浏览公共存储（需已授权）")
                        .changed()
                    {
                        manager.set_allow_all_storage(allow_all);
                        out.storage_pref_changed = Some(allow_all);
                    }
                });

                if remote_is_roots {
                    small_note(ui, "请先进入远端具体目录");
                }
            });

            // ---------------------------------------------------- queue
            controls::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("传输任务").size(theme::SECTION).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let has_finished = snapshot.tasks.iter().any(|t| t.finished);
                        if ui
                            .add_enabled(has_finished, egui::Button::new("清除已完成"))
                            .clicked()
                        {
                            manager.clear_finished();
                        }
                    });
                });
                ui.add_space(6.0);

                if snapshot.tasks.is_empty() {
                    small_note(ui, "暂无传输任务");
                } else {
                    for row in &snapshot.tasks {
                        task_row(ui, row, manager);
                        ui.add_space(6.0);
                    }
                }
            });

            ui.add_space(12.0);
        });
    });

    {
        let snap = manager.snapshot();
        let can_use_remote = snap.supported && snap.allowed;
        state.reconcile_selection(now, can_use_remote);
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
    }

    let end_snap = manager.snapshot();
    let active = end_snap.tasks.iter().any(|t| t.running) || end_snap.remote_busy;
    if active {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeleteModalAction {
    None,
    Cancel,
    Confirm,
}

const DELETE_MODAL_CONTENT_HEIGHT: f32 = 260.0;
const DELETE_MODAL_BUTTON_Y: f32 = 196.0;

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
        rt = rt.strong();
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
            egui::Stroke::new(1.0, theme::LINE),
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
        ui.painter().galley(pos, galley, text_color);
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
        .fill(theme::SURFACE)
        .stroke(egui::Stroke::new(1.0, theme::LINE))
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
                    theme::TEXT,
                    true,
                );
                put_modal_label(
                    ui,
                    egui::Rect::from_min_size(egui::pos2(x, top + 38.0), egui::vec2(w, 24.0)),
                    t.delete_consequence.to_owned(),
                    theme::BODY,
                    theme::MUTED,
                    false,
                );

                let preview_rect =
                    egui::Rect::from_min_size(egui::pos2(x, top + 74.0), egui::vec2(w, 96.0));
                ui.painter()
                    .rect_filled(preview_rect, theme::CONTROL_RADIUS, theme::SIDEBAR);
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
                            theme::TEXT,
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
                        theme::MUTED,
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
                    theme::SIDEBAR,
                    theme::TEXT,
                );
                let confirm = modal_button(
                    ui,
                    confirm_rect,
                    egui::Id::new("file-delete-confirm"),
                    t.delete_confirm,
                    Color32::from_rgb(150, 42, 52),
                    Color32::WHITE,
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

fn remote_row(
    ui: &mut egui::Ui,
    e: &FileEntry,
    state: &mut FilesPageState,
    manager: &FileManager,
    can_use_remote: bool,
    local_path: &str,
) {
    let is_dir = e.entry_type < entry::FILE;
    let key = e.full_path.clone();
    let selected = state.selected_remote.contains(&key);
    egui::Frame::new()
        .fill(if selected {
            theme::SELECTION
        } else {
            theme::SIDEBAR
        })
        .corner_radius(theme::CONTROL_RADIUS)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let mut sel = selected;
                if ui.checkbox(&mut sel, "").changed() {
                    toggle_btree(&mut state.selected_remote, &key);
                }
                if ui
                    .selectable_label(selected, RichText::new(&e.name).color(theme::TEXT))
                    .clicked()
                {
                    toggle_btree(&mut state.selected_remote, &key);
                }
                let meta = if is_dir {
                    "文件夹".to_owned()
                } else {
                    human_bytes(e.size)
                };
                ui.label(RichText::new(meta).size(theme::TINY).color(theme::MUTED));

                if is_dir
                    && ui
                        .add_enabled(can_use_remote, egui::Button::new("打开"))
                        .clicked()
                {
                    state.on_remote_dir_change();
                    manager.open_remote(e.full_path.clone());
                }
                if ui
                    .add_enabled(
                        can_use_remote && !local_path.is_empty(),
                        egui::Button::new("下载"),
                    )
                    .clicked()
                {
                    manager.download(vec![e.clone()], PathBuf::from(local_path));
                }
            });
        });
}

fn local_row(ui: &mut egui::Ui, e: &FileEntry, state: &mut FilesPageState, manager: &FileManager) {
    let is_dir = e.entry_type < entry::FILE;
    let key = e.full_path.clone();
    let selected = state.selected_local.contains(&key);
    egui::Frame::new()
        .fill(if selected {
            theme::SELECTION
        } else {
            theme::SIDEBAR
        })
        .corner_radius(theme::CONTROL_RADIUS)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let mut sel = selected;
                if ui.checkbox(&mut sel, "").changed() {
                    toggle_btree(&mut state.selected_local, &key);
                }
                if ui
                    .selectable_label(selected, RichText::new(&e.name).color(theme::TEXT))
                    .clicked()
                {
                    toggle_btree(&mut state.selected_local, &key);
                }
                let meta = if is_dir {
                    "文件夹".to_owned()
                } else {
                    human_bytes(e.size)
                };
                ui.label(RichText::new(meta).size(theme::TINY).color(theme::MUTED));
                if is_dir && ui.button("进入").clicked() {
                    manager.open_local(PathBuf::from(&e.full_path));
                    state.selected_local.clear();
                }
            });
        });
}

fn task_row(ui: &mut egui::Ui, row: &FileTaskRow, manager: &FileManager) {
    egui::Frame::new()
        .fill(theme::SIDEBAR)
        .corner_radius(theme::CONTROL_RADIUS)
        .inner_margin(egui::Margin::symmetric(10, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let arrow = if row.uploading {
                "↑ 上传"
            } else {
                "↓ 下载"
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(arrow)
                        .size(theme::SMALL)
                        .color(theme::ACCENT_LIGHT),
                );
                ui.add(egui::Label::new(RichText::new(&row.name).color(theme::TEXT)).wrap());
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(&row.state_text)
                        .size(theme::SMALL)
                        .color(state_color(row)),
                );
                ui.label(
                    RichText::new(if row.total_bytes > 0 {
                        format!(
                            "{} / {}",
                            human_bytes(row.done_bytes),
                            human_bytes(row.total_bytes)
                        )
                    } else {
                        human_bytes(row.done_bytes)
                    })
                    .size(theme::TINY)
                    .color(theme::MUTED),
                );
            });
            if row.total_bytes > 0 {
                let frac = (row.done_bytes as f32 / row.total_bytes as f32).clamp(0.0, 1.0);
                ui.add(egui::ProgressBar::new(frac));
            }
            if let Some(err) = &row.error {
                ui.add(
                    egui::Label::new(RichText::new(err).size(theme::SMALL).color(theme::RED))
                        .wrap(),
                );
            }
            ui.horizontal_wrapped(|ui| {
                if !row.finished {
                    if row.paused {
                        if ui.button("继续").clicked() {
                            manager.resume(&row.key);
                        }
                    } else if ui.button("暂停").clicked() {
                        manager.pause(&row.key);
                    }
                    if ui.button("取消").clicked() {
                        manager.cancel(&row.key);
                    }
                }
                if ui
                    .add_enabled(!row.running, egui::Button::new("移除"))
                    .clicked()
                {
                    manager.remove_task(&row.key);
                }
            });
        });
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
        let mut state = FilesPageState::default();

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
}
