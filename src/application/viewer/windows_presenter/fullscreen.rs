//! Bind the shared fullscreen toolbar to the local window and configured shortcuts.
use super::chrome::{PlayerChromeAction, PlayerTitleBar, player_title_bar};
use crate::application::viewer_shortcuts::{self, Action};
use crate::i18n::t;
pub(super) use farwing_ui::viewer::fullscreen::FullscreenChrome;
use farwing_ui::viewer::fullscreen::Toolbar;

pub(super) fn show(
    chrome: &mut FullscreenChrome,
    ctx: &egui::Context,
    bar: PlayerTitleBar<'_>,
) -> PlayerChromeAction {
    let toolbar = Toolbar {
        relative_mouse: bar.stream_control.mouse().relative_mode(),
        menu_open: bar.stream_control_ui.open || *bar.plugin_menu_open,
        pending: bar.screens.is_pending(),
        handle_label: t().controls.show_fullscreen_toolbar,
    };
    chrome.show(ctx, toolbar, shortcut_hint, |ui| player_title_bar(ui, bar))
}

fn shortcut_hint() -> String {
    let t = &t().viewer;
    let mut text = String::from(t.fullscreen_entered);
    if let Some(key) = viewer_shortcuts::bound(Action::Fullscreen) {
        text.push('\n');
        text.push_str(&(t.fullscreen_exit_key)(&key));
    }
    if let Some(key) = viewer_shortcuts::bound(Action::ReleaseMouse) {
        text.push('\n');
        text.push_str(&(t.release_control_key)(&key));
    }
    text
}
