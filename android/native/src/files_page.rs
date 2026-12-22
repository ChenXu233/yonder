//! Touch-friendly file transfer page over an in-session `FileManager`.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use crate::file_transfer::{FileManager, FileTaskRow, is_safe_name, remote_parent};
use crate::ui::icons::Icon;
use crate::ui::{controls, settings, theme};
use egui::{Color32, RichText};
use farwing_client_core::features::file_transfer::model::{FileEntry, entry};

/// Local egui state of the file transfer page.
#[derive(Clone, Debug, Default)]
pub struct FilesPageState {
    pub selected_remote: BTreeSet<String>,
    pub selected_local: BTreeSet<String>,
    pub new_folder_name: String,
    pub show_new_folder: bool,
    pub rename_name: String,
    pub show_rename: bool,
    pub rename_target: String,
    pub confirm_delete: bool,
    pub delete_selection_len: usize,
    storage_pref_synced: bool,
    initial_remote_requested: bool,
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
    all_files_access: bool,
    storage_pref_enabled: bool,
) -> FilesPageAction {
    manager.start();
    let mut out = FilesPageAction::default();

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

            if state.confirm_delete && state.selected_remote.len() != state.delete_selection_len {
                state.confirm_delete = false;
            }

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

                ui.horizontal_wrapped(|ui| {
                    if ui.button("新建文件夹").clicked() {
                        state.show_new_folder = !state.show_new_folder;
                    }

                    let one_selected = state.selected_remote.len() == 1;
                    if ui
                        .add_enabled(one_selected, egui::Button::new("重命名选中"))
                        .clicked()
                    {
                        if let Some(path) = state.selected_remote.iter().next().cloned() {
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
                    let del_label = if state.confirm_delete {
                        "确认删除（再次点击）"
                    } else {
                        "删除选中"
                    };
                    if ui
                        .add_enabled(n_sel > 0 && can_use_remote, egui::Button::new(del_label))
                        .clicked()
                    {
                        if state.confirm_delete {
                            let paths: Vec<String> =
                                state.selected_remote.iter().cloned().collect();
                            manager.delete_remote(paths);
                            state.selected_remote.clear();
                            state.confirm_delete = false;
                        } else {
                            state.confirm_delete = true;
                            state.delete_selection_len = n_sel;
                        }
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
                        state.confirm_delete = false;
                    }
                });

                if state.confirm_delete {
                    ui.label(
                        RichText::new("再次点击确认删除按钮以执行删除")
                            .size(theme::SMALL)
                            .color(theme::RED),
                    );
                }

                if state.show_new_folder {
                    let row_width = ui.available_width();
                    ui.horizontal_wrapped(|ui| {
                        let field_w = (row_width - 130.0).max(120.0).min(row_width);
                        let field_response = ui.add_sized(
                            [field_w, theme::CONTROL_HEIGHT],
                            controls::field(&mut state.new_folder_name, "新文件夹名称")
                                .id(egui::Id::new("file-transfer-new-folder")),
                        );
                        crate::field_ime::note_response(ui.ctx(), &field_response);
                        let draft = state.new_folder_name.trim().to_owned();
                        let ok = is_safe_name(&draft)
                            && !draft.chars().any(|c| (c as u32) < 32)
                            && !remote_is_roots
                            && can_use_remote;
                        if ui.add_enabled(ok, egui::Button::new("确定")).clicked() {
                            manager.mkdir_remote(snapshot.remote_path.clone(), draft);
                            state.new_folder_name.clear();
                            state.show_new_folder = false;
                        }
                    });
                    if remote_is_roots {
                        small_note(ui, "请先进入远端具体目录再新建文件夹");
                    }
                }

                if state.show_rename {
                    if state.selected_remote.len() != 1 {
                        state.show_rename = false;
                    } else {
                        let row_width = ui.available_width();
                        ui.horizontal_wrapped(|ui| {
                            let field_w = (row_width - 220.0).max(120.0).min(row_width);
                            let field_response = ui.add_sized(
                                [field_w, theme::CONTROL_HEIGHT],
                                controls::field(&mut state.rename_name, "新名称")
                                    .id(egui::Id::new("file-transfer-rename")),
                            );
                            crate::field_ime::note_response(ui.ctx(), &field_response);
                            let draft = state.rename_name.trim().to_owned();
                            let ok = is_safe_name(&draft)
                                && !draft.chars().any(|c| (c as u32) < 32)
                                && can_use_remote;
                            if ui.add_enabled(ok, egui::Button::new("确定")).clicked() {
                                manager.rename_remote(state.rename_target.clone(), draft);
                                state.rename_name.clear();
                                state.show_rename = false;
                                state.selected_remote.clear();
                            }
                            if ui.button("取消").clicked() {
                                state.show_rename = false;
                            }
                        });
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

    let end_snap = manager.snapshot();
    let active = end_snap.tasks.iter().any(|t| t.running) || end_snap.remote_busy;
    if active {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
    out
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
                    state.selected_remote.clear();
                    state.confirm_delete = false;
                    state.show_rename = false;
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
                    action = show(ui, &mgr, &mut state, false, false);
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
                    let _ = show(ui, &mgr, &mut state, false, false);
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
                    let _ = show(ui, &mgr, &mut state, true, false);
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
                    clicked = show(ui, &mgr, &mut state, true, false);
                });
        });
        frame2.textures_delta.clear();
        assert!(clicked.back, "tapping 返回 should emit back=true");

        mgr.shutdown();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
