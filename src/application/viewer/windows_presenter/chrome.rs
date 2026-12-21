//! Viewer caption and window geometry.
use crate::i18n::t;
use super::screen_windows::ScreenTabBar;
use crate::application::viewer::StreamControlUi;
use crate::application::viewer_shortcuts::Action as ViewerShortcut;
use crate::diagnostics::performance::PerformanceMonitor;
use crate::features::stream_control::StreamControlHandle;
use crate::media::geometry::{PixelRect, WindowAspect};
use crate::platform::graphics::window_hwnd;
use crate::ui::chrome::{
    WindowMoveState, WindowResizeState, handle_title_drag, paint_brand_logo,
    title_bar_height_pixels, update_nonmodal_window_move, update_nonmodal_window_resize,
    window_buttons,
};
use crate::ui::controls::{
    ViewerCaptionIcon as TitleIcon, viewer_caption_button as title_icon_button,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use winit::dpi::PhysicalSize;
use winit::window::{ResizeDirection, Window};

pub(in crate::application::viewer) struct PlayerTitleBar<'a> {
    pub(in crate::application::viewer) screens: &'a mut ScreenTabBar,
    pub(in crate::application::viewer) window: &'a Window,
    pub(in crate::application::viewer) title: &'a str,
    pub(in crate::application::viewer) performance: &'a PerformanceMonitor,
    pub(in crate::application::viewer) stream_control: &'a StreamControlHandle,
    pub(in crate::application::viewer) stream_control_ui: &'a mut StreamControlUi,
    pub(in crate::application::viewer) plugin_menu_open: &'a mut bool,
    pub(in crate::application::viewer) move_state: Option<&'a mut WindowMoveState>,
    /// The window shows a camera: no control or annotation.
    pub(in crate::application::viewer) camera: bool,
}

pub(in crate::application::viewer) fn player_title_bar(
    ui: &mut egui::Ui,
    mut bar: PlayerTitleBar<'_>,
) -> PlayerChromeAction {
    ui.set_min_height(crate::ui::theme::WINDOW_TITLE_CONTENT_HEIGHT);
    let mut action = PlayerChromeAction::default();
    let stats = bar.performance.snapshot();
    let rect = egui::Rect::from_min_size(
        ui.available_rect_before_wrap().min,
        egui::vec2(
            ui.available_width(),
            crate::ui::theme::WINDOW_TITLE_CONTENT_HEIGHT,
        ),
    );
    // Hosts with multi-participant sessions list everyone; one more action.
    let participants = bar.stream_control.participants().members();
    let view_actions_width = crate::ui::theme::VIEWER_ACTIONS_WIDTH
        + if participants.is_empty() {
            0.0
        } else {
            crate::ui::theme::VIEWER_CAPTION_BUTTON + 4.0
        }
        - if bar.camera {
            2.0 * (crate::ui::theme::VIEWER_CAPTION_BUTTON + 4.0)
        } else {
            0.0
        };
    #[cfg(not(feature = "plugins"))]
    let view_actions_width = view_actions_width - (crate::ui::theme::VIEWER_CAPTION_BUTTON + 4.0);
    let title = bar.title.trim_start_matches(crate::VIEWER_TITLE_PREFIX);
    let title_width = if bar.screens.device_switch.is_some() {
        crate::ui::controls::viewer_device_button_width(ui, title)
    } else {
        ui.painter()
            .layout_no_wrap(
                title.into(),
                egui::FontId::proportional(crate::ui::theme::BODY),
                crate::ui::theme::TEXT,
            )
            .size()
            .x
    };
    let identity_width =
        (crate::ui::theme::WINDOW_LOGO_SIZE + ui.spacing().item_spacing.x + title_width)
            .min(crate::ui::theme::VIEWER_IDENTITY_MAX_WIDTH);
    let controls_rect = egui::Rect::from_min_max(
        egui::pos2(
            rect.max.x - crate::ui::theme::WINDOW_CONTROLS_WIDTH,
            rect.min.y,
        ),
        rect.max,
    );
    let actions_rect = egui::Rect::from_min_max(
        egui::pos2(controls_rect.min.x - view_actions_width, rect.min.y),
        egui::pos2(controls_rect.min.x, rect.max.y),
    );
    let identity_rect = egui::Rect::from_min_size(
        rect.min,
        egui::vec2(
            identity_width.min((actions_rect.min.x - rect.min.x).max(0.0)),
            rect.height(),
        ),
    );
    let content_rect = egui::Rect::from_min_max(
        egui::pos2(
            identity_rect.max.x + crate::ui::theme::VIEWER_IDENTITY_GAP,
            rect.min.y,
        ),
        egui::pos2(actions_rect.min.x, rect.max.y),
    );
    let metrics_rect = egui::Rect::from_min_max(
        egui::pos2(
            (content_rect.max.x - 184.0).max(content_rect.min.x),
            rect.min.y,
        ),
        content_rect.max,
    );
    let tabs_rect =
        egui::Rect::from_min_max(content_rect.min, egui::pos2(metrics_rect.min.x, rect.max.y));

    // Register the caption background before the tabs. Actual tab buttons
    // take priority for detach gestures; unused tab space and stream metrics
    // remain part of the draggable caption. Keep action buttons outside it.
    let drag = ui.interact(
        egui::Rect::from_min_max(
            egui::pos2(
                if bar.screens.device_switch.is_some() {
                    identity_rect.max.x
                } else {
                    rect.min.x
                },
                rect.min.y,
            ),
            metrics_rect.max,
        ),
        ui.id().with("player-title-drag"),
        egui::Sense::click_and_drag(),
    );
    if bar.window.fullscreen().is_some() {
        // Floating fullscreen chrome must not move/maximize the playback window.
    } else if let Some(state) = bar.move_state.as_deref_mut() {
        update_nonmodal_window_move(ui.ctx(), bar.window, &drag, state);
    } else {
        action.drag_window = handle_title_drag(bar.window, &drag);
    }

    let mut identity = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(identity_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    identity.set_clip_rect(identity_rect);
    paint_brand_logo(&mut identity);
    if let Some(switcher) = &bar.screens.device_switch {
        let response = crate::ui::controls::viewer_device_button(
            &mut identity,
            bar.title.trim_start_matches(crate::VIEWER_TITLE_PREFIX),
        );
        switcher.menu(&response, bar.window.id());
    } else {
        identity.add(
            egui::Label::new(
                egui::RichText::new(bar.title.trim_start_matches(crate::VIEWER_TITLE_PREFIX))
                    .size(crate::ui::theme::BODY)
                    .strong()
                    .color(crate::ui::theme::TEXT),
            )
            .truncate(),
        );
    }

    crate::ui::controls::viewer_caption_separator(
        ui,
        egui::pos2(
            identity_rect.right() + crate::ui::theme::VIEWER_IDENTITY_GAP / 2.0,
            rect.center().y,
        ),
    );

    if !bar.screens.tabs.is_empty() {
        let mut tabs = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(tabs_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        tabs.set_clip_rect(tabs_rect);
        bar.screens.draw(&mut tabs, bar.window, bar.stream_control);
    }
    let codec_info = if stats.video_format.contains("264") || stats.video_format.contains("265") {
        &stats.video_format
    } else {
        &stats.video_codec
    };
    let codec = if codec_info.contains("AV1") {
        "AV1"
    } else if codec_info.contains("265") || codec_info.contains("HEVC") {
        "H.265"
    } else if codec_info.contains("264") || codec_info.contains("AVC") {
        "H.264"
    } else {
        "—"
    };
    let parameters = stats.decoded_resolution.map_or_else(
        || t().viewer.waiting_for_video.to_owned(),
        |(width, height)| {
            format!(
                "{width}×{height} · {:.0} FPS · {codec}",
                stats.actual_fps.max(1.0)
            )
        },
    );
    let mut metrics = ui.new_child(egui::UiBuilder::new().max_rect(metrics_rect).layout(
        egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
    ));
    metrics.set_clip_rect(metrics_rect);
    metrics
        .add(
            egui::Label::new(
                egui::RichText::new(parameters)
                    .size(crate::ui::theme::TINY)
                    .color(crate::ui::theme::MUTED),
            )
            .truncate(),
        )
        .on_hover_text(&stats.video_format);

    let mut actions = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(actions_rect.shrink2(egui::vec2(4.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    actions.spacing_mut().item_spacing.x = 4.0;
    let quality_button = title_icon_button(
        &mut actions,
        TitleIcon::Quality,
        bar.stream_control_ui.open,
        t().viewer.quality_and_stream_settings,
    );
    if quality_button.clicked() {
        bar.stream_control_ui.open = !bar.stream_control_ui.open;
        if bar.stream_control_ui.open {
            *bar.plugin_menu_open = false;
        }
    }
    #[cfg(feature = "plugins")]
    if title_icon_button(
        &mut actions,
        TitleIcon::Plugins,
        *bar.plugin_menu_open,
        t().viewer.plugins,
    )
    .clicked()
    {
        *bar.plugin_menu_open = !*bar.plugin_menu_open;
        if *bar.plugin_menu_open {
            bar.stream_control_ui.open = false;
        }
    }
    let annotation = bar.stream_control.annotation_snapshot();
    // What this participant was not granted is shown, disabled, with why.
    let annotation_granted = crate::application::viewer::stream_menu::granted(
        &bar.stream_control,
        farwing_protocol::caps::ANNOTATION,
    );
    // A camera has nothing to annotate or control: no buttons for it.
    action.toggle_annotation = !bar.camera
        && actions
        .add_enabled_ui(
            !annotation.toggling
                && (annotation.enabled || (annotation.supported && annotation_granted)),
            |ui| {
                title_icon_button(
                    ui,
                    TitleIcon::Annotation,
                    annotation.enabled,
                    t().controls.annotation,
                )
            },
        )
        .inner
        .on_disabled_hover_text(if annotation_granted {
            t().viewer.annotation_unavailable.to_owned()
        } else {
            crate::application::viewer::stream_menu::missing(farwing_protocol::caps::ANNOTATION)
        })
        .clicked();
    action.mini_window =
        title_icon_button(&mut actions, TitleIcon::MiniWindow, false, t().viewer.mini_window)
            .clicked();
    action.one_to_one = actions
        .add_enabled_ui(
            !bar.window.is_maximized() && bar.window.fullscreen().is_none(),
            |ui| title_icon_button(ui, TitleIcon::OneToOne, false, t().viewer.one_to_one),
        )
        .inner
        .on_disabled_hover_text(t().viewer.one_to_one)
        .clicked();
    let control = bar.stream_control.snapshot();
    let mic = bar.stream_control.microphone().snapshot();
    let mic_hint = if mic.pending {
        t().viewer.mic_hint_waiting
    } else if let Some(error) = mic.error.as_deref() {
        error
    } else if mic.capturing {
        t().viewer.mic_sending
    } else if mic.enabled {
        t().viewer.mic_on
    } else {
        t().viewer.microphone
    };
    let mic_granted = crate::application::viewer::stream_menu::granted(
        &bar.stream_control,
        farwing_protocol::caps::MICROPHONE,
    );
    if actions
        .add_enabled_ui(
            mic.enabled
                || (bar.stream_control.microphone_available() && control.ready && mic_granted),
            |ui| title_icon_button(ui, TitleIcon::Microphone, mic.enabled, mic_hint),
        )
        .inner
        .on_disabled_hover_text(if mic_granted {
            t().viewer.mic_unavailable.to_owned()
        } else {
            crate::application::viewer::stream_menu::missing(farwing_protocol::caps::MICROPHONE)
        })
        .clicked()
    {
        crate::ui::controls::clear_notice(actions.ctx(), "microphone-request-error");
        match bar.stream_control.set_microphone_enabled(!mic.enabled) {
            // Reset after acceptance so an identical rejection arriving before
            // the next frame is shown again. A local rejection must not re-arm
            // an old asynchronous error that is still in the microphone state.
            Ok(()) => crate::ui::controls::clear_notice(actions.ctx(), "microphone-error"),
            Err(error) => crate::ui::controls::notice(
                actions.ctx(),
                "microphone-request-error",
                t().viewer.microphone,
                crate::ui::controls::DialogIcon::Error,
                error.to_string(),
            ),
        }
    }
    let enabled = control.mouse_mode != crate::features::remote_input::MouseMode::View
        || control.mouse_pending;
    // One participant controls at a time: wait until the holder gives it back.
    let holder = (!enabled)
        .then(|| bar.stream_control.participants().controlled_by_other())
        .flatten();
    if bar.camera {
        // (see above)
    } else {
    let mouse_button = actions
        .add_enabled_ui((enabled || control.ready) && holder.is_none(), |ui| {
            let hint = if control.control_asking {
                t().viewer.control_asking.into()
            } else if bar.stream_control.mouse().transport_recovering() {
                t().viewer.control_recovering.into()
            } else if bar.stream_control.mouse().waiting_for_neutral() {
                t().viewer.release_all_keys.into()
            } else if enabled {
                (t().viewer.release_control)(&crate::application::viewer_shortcuts::label(
                    ViewerShortcut::ReleaseMouse,
                ))
            } else {
                if bar.stream_control.mouse().keyboard_supported() {
                    t().viewer.control_keyboard_mouse.into()
                } else {
                    t().viewer.control_mouse.into()
                }
            };

            title_icon_button(ui, TitleIcon::Mouse, enabled, &hint)
        })
        .inner;
    action.toggle_mouse = match &holder {
        Some(holder) => mouse_button.on_disabled_hover_text(
            crate::features::stream_control::held_by(&holder.nickname),
        ),
        None => mouse_button,
    }
    .clicked();
    }
    if !participants.is_empty() {
        let response = crate::ui::controls::viewer_participants_button(
            &mut actions,
            participants.len(),
            &crate::application::viewer::participants::button_hint(&participants),
        );
        crate::application::viewer::participants::menu(
            &response,
            &participants,
            bar.stream_control.forwarded_e2ee(),
        );
    }

    let mut controls = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(controls_rect.shrink2(egui::vec2(4.0, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    controls.spacing_mut().item_spacing.x = 4.0;
    if bar.window.fullscreen().is_some() {
        if title_icon_button(
            &mut controls,
            TitleIcon::Minimize,
            false,
            t().controls.minimize,
        )
        .clicked()
        {
            bar.window.set_minimized(true);
        }
        action.exit_fullscreen = title_icon_button(
            &mut controls,
            TitleIcon::Restore,
            false,
            t().viewer.exit_fullscreen,
        )
        .clicked();
        action.close =
            title_icon_button(&mut controls, TitleIcon::Close, false, t().common.close).clicked();
    } else {
        action.close = window_buttons(&mut controls, bar.window);
    }
    ui.painter().line_segment(
        [
            egui::pos2(controls_rect.min.x, rect.min.y + 8.0),
            egui::pos2(controls_rect.min.x, rect.max.y - 8.0),
        ],
        egui::Stroke::new(1.0, crate::ui::theme::LINE),
    );
    ui.advance_cursor_after_rect(rect);
    action
}

#[derive(Clone, Copy, Debug, Default)]
pub(in crate::application::viewer) struct PlayerChromeAction {
    pub(in crate::application::viewer) exit_fullscreen: bool,
    pub(in crate::application::viewer) close: bool,
    pub(in crate::application::viewer) one_to_one: bool,
    pub(in crate::application::viewer) mini_window: bool,
    pub(in crate::application::viewer) toggle_mouse: bool,
    pub(in crate::application::viewer) toggle_annotation: bool,
    pub(in crate::application::viewer) drag_window: bool,
}

pub(in crate::application::viewer) fn monitor_work_area(window: &Window) -> Option<PixelRect> {
    let hwnd = window_hwnd(window).ok()?;
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if monitor.0.is_null() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then_some(PixelRect {
            left: info.rcWork.left,
            top: info.rcWork.top,
            right: info.rcWork.right,
            bottom: info.rcWork.bottom,
        })
}

fn window_aspect(window: &Window, video: (u32, u32)) -> WindowAspect {
    WindowAspect {
        video,
        title_height: title_bar_height_pixels(window),
    }
}

fn request_aspect_size(
    window: &Window,
    pending: &mut Option<PhysicalSize<u32>>,
    (width, height): (u32, u32),
) {
    let size = PhysicalSize::new(width, height);
    *pending = Some(size);
    let _ = window.request_inner_size(size);
}

pub(in crate::application::viewer) fn constrain_window_aspect(
    window: &Window,
    size: PhysicalSize<u32>,
    video_size: Option<(u32, u32)>,
    last_window_size: &mut PhysicalSize<u32>,
    pending_aspect_size: &mut Option<PhysicalSize<u32>>,
) {
    if size.width == 0 || size.height == 0 || window.is_maximized() || window.fullscreen().is_some()
    {
        *last_window_size = size;
        return;
    }
    if *pending_aspect_size == Some(size) {
        *pending_aspect_size = None;
        *last_window_size = size;
        return;
    }
    let last = *last_window_size;
    *last_window_size = size;
    if let Some(video) = video_size
        && let Some(desired) = window_aspect(window, video)
            .constrain_resize((size.width, size.height), (last.width, last.height))
    {
        request_aspect_size(window, pending_aspect_size, desired);
    }
}

pub(in crate::application::viewer) fn fit_window_to_aspect(
    window: &Window,
    video: (u32, u32),
    pending_aspect_size: &mut Option<PhysicalSize<u32>>,
) {
    if window.is_maximized() || window.fullscreen().is_some() {
        return;
    }
    let width = window.inner_size().width;
    let desired = window_aspect(window, video).fit_to_work_area(width, monitor_work_area(window));
    request_aspect_size(window, pending_aspect_size, desired);
}

pub(in crate::application::viewer) fn resize_window_one_to_one(
    window: &Window,
    video: (u32, u32),
    pending_aspect_size: &mut Option<PhysicalSize<u32>>,
) {
    let aspect = window_aspect(window, video);
    let size = window.inner_size();
    let client = (size.width, size.height);
    let available = match (monitor_work_area(window), window.outer_position()) {
        (Some(work), Ok(origin)) => {
            let outer = window.outer_size();
            work.available_client_size((origin.x, origin.y), (outer.width, outer.height), client)
        }
        _ => client,
    };
    request_aspect_size(window, pending_aspect_size, aspect.one_to_one(available));
}

pub(in crate::application::viewer) fn borderless_resize(
    ui: &mut egui::Ui,
    window: &Window,
    mut manual: Option<(&mut WindowResizeState, Option<(u32, u32)>)>,
) -> Option<ResizeDirection> {
    let ctx = ui.ctx().clone();
    let mut requested = None;
    crate::ui::chrome::resize_regions(ui, window, |response, direction| {
        if let Some((state, aspect)) = manual.as_mut() {
            update_nonmodal_window_resize(&ctx, window, response, direction, state, *aspect);
        } else if response.drag_started() {
            requested = Some(direction);
        }
    });
    requested
}
