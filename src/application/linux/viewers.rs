use super::joins::{Join, JoinRequest};
use super::viewer::LinuxOutput;
use super::viewer::{ViewerWindow, viewport_builder};
use super::{Event, device_switch};
use crate::account::api::DeviceList;
use crate::account::client::AuthenticatedClient;
use crate::connection_progress::{ConnectionProgress, ConnectionProgressState};
use crate::features::remote_upgrade::progress_prompt;
use crate::i18n::t;
use crate::media::ConnectionMediaOptions;
use crate::session::controller::{ConnectionProgressReporter, viewing};
use egui::{ViewportCommand, ViewportId};
use std::time::Duration;
use std::{
    collections::HashMap,
    sync::mpsc,
    sync::{Arc, Mutex, MutexGuard},
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(super) struct Windows {
    windows: HashMap<ViewportId, Arc<Mutex<ViewerWindow>>>,
    switches: HashMap<ViewportId, ViewportId>,
    next: u64,
}

fn window(state: &Mutex<ViewerWindow>) -> MutexGuard<'_, ViewerWindow> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) fn account_viewport(target: &str) -> ViewportId {
    ViewportId::from_hash_of(("account-viewer", target))
}

impl Windows {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open(
        &mut self,
        ctx: &egui::Context,
        runtime: &tokio::runtime::Handle,
        mut client: Option<Arc<AuthenticatedClient>>,
        target_id: Option<String>,
        title: String,
        options: ConnectionMediaOptions,
        join: Option<JoinRequest>,
    ) -> ViewportId {
        let viewport = if let Some(target) = &target_id {
            account_viewport(target)
        } else {
            self.next += 1;
            ViewportId::from_hash_of(("viewer", self.next))
        };
        if self.windows.get(&viewport).is_some_and(|state| {
            let state = window(state);
            !state.cancel.is_cancelled()
                && !matches!(state.progress.state, ConnectionProgressState::Failed)
        }) {
            ctx.send_viewport_cmd_to(viewport, ViewportCommand::Focus);
            return viewport;
        }
        let cancel = CancellationToken::new();
        let state = Arc::new(Mutex::new(ViewerWindow {
            alias: title.clone(),
            current_device: target_id.clone(),
            cancel: cancel.clone(),
            playback: None,
            progress: ConnectionProgress::working(
                1,
                t().viewer.preparing_connection,
                t().viewer.reading_local_settings,
            ),
        }));
        self.windows.insert(viewport, Arc::clone(&state));
        let ctx = ctx.clone();
        runtime.spawn(async move {
            let mut progress: ConnectionProgressReporter = {
                let ctx = ctx.clone();
                let state = Arc::clone(&state);
                Arc::new(move |progress| {
                    let mut state = window(&state);
                    // Keep one update prompt through the new room's handshake and media startup.
                    if matches!(state.progress.state, ConnectionProgressState::Updating(_))
                        && !matches!(progress.state, ConnectionProgressState::Updating(_))
                    {
                        return;
                    }
                    state.progress = progress;
                    drop(state);
                    ctx.request_repaint_of(viewport);
                })
            };
            let result = async {
                let mut owned = false;
                let mut assist = None;
                let mut direct = None;
                if let Some(join) = join {
                    match join.resolve(client.take())? {
                        Join::Assist {
                            client: account,
                            owned: standalone,
                            request,
                        } => {
                            client = Some(account);
                            owned = standalone;
                            assist = Some(request);
                        }
                        Join::Direct(request) => direct = Some(request),
                    }
                }
                let (ready, display) = tokio::sync::oneshot::channel();
                let _ = ready.send(());
                let request = viewing::ViewingRequest {
                    client: client.clone(),
                    output: LinuxOutput {
                        ctx: ctx.clone(),
                        viewport,
                        state: state.clone(),
                    },
                    display,
                    owns_presence: owned,
                    monitor: tokio::sync::watch::channel(None).0,
                    target: tokio::sync::watch::channel(None).0,
                    target_id,
                    assist,
                    direct,
                };
                let result = viewing::run_viewer_connection_owner(
                    title,
                    options,
                    request,
                    &cancel,
                    &mut progress,
                )
                .await;
                if owned && let Some(client) = client {
                    client.close().await;
                }
                result
            }
            .await;
            if !cancel.is_cancelled() {
                let mut state = window(&state);
                state.playback = None;
                state.progress = match result {
                    Ok(()) => ConnectionProgress::ended(t().session.connection_ended),
                    Err(error) => ConnectionProgress::from_error(&error),
                };
                ctx.request_repaint_of(viewport);
                ctx.request_repaint_of(ViewportId::ROOT);
            }
        });
        viewport
    }

    pub(super) fn contains(&self, viewport: ViewportId) -> bool {
        self.windows
            .get(&viewport)
            .is_some_and(|state| !window(state).cancel.is_cancelled())
    }

    pub(super) fn switch_when_ready(&mut self, from: ViewportId, to: ViewportId) {
        if from != to {
            self.switches.insert(from, to);
        }
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        devices: Option<&DeviceList>,
        events: &mpsc::Sender<Event>,
        busy: bool,
    ) {
        let parent = ctx.viewport_id();
        self.switches.retain(|from, to| {
            let Some(destination) = self.windows.get(to) else {
                return false;
            };
            let destination = window(destination);
            if destination.cancel.is_cancelled()
                || matches!(destination.progress.state, ConnectionProgressState::Failed)
            {
                return false;
            }
            if destination.is_presenting() {
                if let Some(source) = self.windows.get(from) {
                    window(source).cancel.cancel();
                }
                ctx.send_viewport_cmd_to(*to, ViewportCommand::Focus);
                return false;
            }
            self.windows
                .get(from)
                .is_some_and(|source| !window(source).cancel.is_cancelled())
        });
        self.windows
            .retain(|_, state| !window(state).cancel.is_cancelled());
        let devices = devices.cloned().map(Arc::new);
        for (&id, state) in &self.windows {
            let title = format!("{}{}", crate::VIEWER_TITLE_PREFIX, window(state).alias);
            let state = Arc::clone(state);
            let devices = devices.clone();
            let events = events.clone();
            ctx.show_viewport_deferred(id, viewport_builder(title), move |ui, _| {
                let mut state = window(&state);
                let current = state.current_device.clone();
                state.show(ui, parent, |ui| {
                    if let Some(devices) = &devices {
                        device_switch::show(
                            ui,
                            devices,
                            &events,
                            parent,
                            id,
                            current.as_deref(),
                            busy,
                        );
                    }
                });
                if !state.cancel.is_cancelled()
                    && let ConnectionProgressState::Updating(started) = state.progress.state
                {
                    let ctx = ui.ctx();
                    if progress_prompt(ctx, started) {
                        state.cancel.cancel();
                        ctx.request_repaint_of(parent);
                    } else {
                        ctx.request_repaint_after(Duration::from_millis(200));
                    }
                }
            });
        }
    }

    pub(super) fn close_all(&mut self) {
        self.switches.clear();
        for state in self.windows.drain().map(|(_, state)| state) {
            window(&state).cancel.cancel();
        }
    }
}

impl Drop for Windows {
    fn drop(&mut self) {
        self.close_all();
    }
}
