//! Per-participant camera parameters, capture and microphone listening.
use super::*;
impl<B: Backend> Screens<B> {
    /// The cameras this participant may see, as display list entries.
    pub(super) fn camera_displays(
        &self,
        tracks: &BTreeMap<i32, usize>,
    ) -> Vec<crate::features::stream_control::wire::Display> {
        use crate::features::host::cameras;
        if !self.lease.camera_access() {
            return Vec::new();
        }
        B::cameras()
            .cameras()
            .into_iter()
            .map(|camera| {
                let id = cameras::display_id(&camera.id);
                let running = self.slots.iter().find_map(|s| {
                    s.source
                        .as_ref()
                        .and_then(capture::Source::camera)
                        .filter(|c| c.camera == camera.id)
                });
                let params = self.params(&camera.id);
                let mode = running
                    .map(|spec| spec.mode)
                    .or(params.mode)
                    .or_else(|| crate::media::camera::default_mode(&camera.modes));
                crate::features::stream_control::wire::Display {
                    id,
                    kind: crate::features::stream_control::wire::DisplayKind::Camera as i32,
                    name: camera.name.clone(),
                    width: mode.map_or(0, |m| m.width),
                    height: mode.map_or(0, |m| m.height),
                    refresh_hz: mode.map_or(0, |m| m.fps()),
                    track: tracks.get(&id).map_or(-1, |i| *i as i32),
                    mirror: params.orientation.mirror,
                    quarter_turns: u32::from(params.orientation.quarter_turns),
                    ..Default::default()
                }
            })
            .collect()
    }
    pub fn set_listen(&mut self, listen: B::Listen) {
        self.listen = Some(listen);
    }
    pub fn listening(&self) -> bool {
        self.listen.as_ref().is_some_and(B::listening)
    }
    /// Hear the host's microphone or stop.
    pub async fn set_listening(&mut self, start: bool) -> Result<()> {
        use crate::features::{host::displays::refuse, stream_control::wire::display_reason};
        let stopped = self
            .lease
            .participant()
            .is_some_and(|participant| B::cameras().stopped(participant));
        let access = self.lease.listen_access().filter(|_| !stopped);
        if start && access.is_none() {
            return Err(refuse(
                farwing_protocol::peer::error_code::FORBIDDEN,
                display_reason::LISTEN_NOT_ALLOWED,
            ));
        }
        let using = start.then(|| {
            B::cameras().listen(
                self.lease.participant().unwrap_or_default(),
                &self.lease.nickname(),
            )
        });
        let Some(listen) = self.listen.as_mut() else {
            return Ok(());
        };
        let device = access.flatten();
        B::set_listening(listen, start, device.as_deref(), using).await?;
        self.reports.notify();
        Ok(())
    }
    /// The cameras in detail, for this participant (`Cameras`).
    pub fn camera_list(&self) -> crate::features::stream_control::camera::Cameras {
        use crate::features::host::cameras;
        use crate::features::stream_control::camera::{CameraInfo, CameraParams, Cameras};
        if !self.lease.camera_access() {
            return Cameras::default();
        }
        let nickname = self.lease.nickname();
        let stopped = self
            .lease
            .participant()
            .is_some_and(|participant| B::cameras().stopped(participant));
        let cameras = B::cameras()
            .cameras()
            .into_iter()
            .map(|camera| {
                let mut owner = self.lease.camera_defaults(&camera.id).unwrap_or_default();
                if owner.mode.is_none_or(|m| !camera.modes.contains(&m)) {
                    owner.mode = crate::media::camera::default_mode(&camera.modes);
                }
                let running = self.slots.iter().find_map(|s| {
                    s.source
                        .as_ref()
                        .and_then(capture::Source::camera)
                        .filter(|c| c.camera == camera.id)
                });
                let params = self.params(&camera.id);
                CameraInfo {
                    id: cameras::display_id(&camera.id),
                    name: camera.name.clone(),
                    unavailable: if stopped {
                        t().camera.stopped_by_owner.to_owned()
                    } else {
                        camera.unavailable.clone().unwrap_or_default()
                    },
                    modes: camera.modes.iter().copied().map(Into::into).collect(),
                    owner: Some(owner.into()),
                    custom: self.camera_params.get(&camera.id).copied().map(Into::into),
                    running: running.map(|spec| {
                        CameraParams::from(crate::media::camera::Params {
                            mode: Some(spec.mode),
                            color: spec.color,
                            bitrate_kbps: Some(spec.bitrate_kbps()),
                            orientation: params.orientation,
                        })
                    }),
                    chosen_by: running
                        .and_then(|_| B::cameras().chosen_by(&camera.id))
                        .filter(|name| *name != nickname)
                        .unwrap_or_default(),
                    controls: camera.controls.iter().copied().map(Into::into).collect(),
                }
            })
            .collect();
        Cameras { cameras }
    }
    /// A participant's camera request: its parameters, back to the owner's,
    /// or a picture adjustment.
    pub async fn camera_request(
        &mut self,
        op: crate::features::stream_control::camera::CameraOp,
    ) -> Result<()> {
        use crate::features::host::cameras;
        use crate::features::stream_control::camera::{CameraControlKind, CameraOp};
        use crate::features::{host::displays::refuse, stream_control::wire::display_reason};
        use farwing_protocol::peer::error_code;
        if !self.lease.camera_access() {
            return Err(refuse(
                error_code::FORBIDDEN,
                display_reason::CAMERA_NOT_ALLOWED,
            ));
        }
        match op {
            CameraOp::Params(set) => {
                let params = set
                    .params
                    .ok_or_else(|| refuse(error_code::BAD_REQUEST, display_reason::INVALID))?;
                self.set_camera_params(set.camera, Some(params.params()))
                    .await
            }
            CameraOp::Reset(camera) => self.set_camera_params(camera, None).await,
            CameraOp::Adjust(adjust) => {
                let camera = B::cameras()
                    .cameras()
                    .into_iter()
                    .find(|c| cameras::display_id(&c.id) == adjust.camera)
                    .ok_or_else(|| refuse(error_code::NOT_FOUND, display_reason::NOT_FOUND))?;
                let control = CameraControlKind::try_from(adjust.control)
                    .map_err(|_| refuse(error_code::BAD_REQUEST, display_reason::INVALID))?
                    .into();
                tokio::task::spawn_blocking(move || {
                    B::cameras().adjust(&camera.id, control, adjust.value, adjust.auto)
                })
                .await??;
                self.reports.notify();
                Ok(())
            }
        }
    }
    /// The parameters for `camera`: this participant's, else the owner's.
    fn params(&self, camera: &str) -> crate::media::camera::Params {
        self.camera_params
            .get(camera)
            .copied()
            .or_else(|| self.lease.camera_defaults(camera))
            .unwrap_or_default()
    }
    /// Show camera display `id` on `track` (or a free one).
    pub(super) async fn start_camera(&mut self, id: i32, track: Option<usize>) -> Result<()> {
        use crate::features::host::cameras;
        use crate::features::{host::displays::refuse, stream_control::wire::display_reason};
        use farwing_protocol::peer::error_code;
        if !self.lease.camera_access()
            || self
                .lease
                .participant()
                .is_some_and(|participant| B::cameras().stopped(participant))
        {
            return Err(refuse(
                error_code::FORBIDDEN,
                display_reason::CAMERA_NOT_ALLOWED,
            ));
        }
        let find = |list: Vec<crate::media::camera::Camera>| {
            list.into_iter().find(|c| cameras::display_id(&c.id) == id)
        };
        let camera = match find(B::cameras().cameras()) {
            Some(camera) => camera,
            None => find(tokio::task::spawn_blocking(|| B::cameras().read()).await?)
                .ok_or_else(|| refuse(error_code::NOT_FOUND, display_reason::NOT_FOUND))?,
        };
        if let Some(reason) = &camera.unavailable {
            anyhow::bail!("{reason}");
        }
        if let Some(index) = self.active_slot(id) {
            let mut config = lock(&self.slots[index].config);
            config.capturing = true;
            config.sending = true;
            return Ok(());
        }
        let index = track
            .or_else(|| self.available_slot())
            .ok_or_else(|| refuse(error_code::BUSY, display_reason::NO_FREE_TRACK))?;
        let params = self.params(&camera.id);
        let mode = params
            .mode
            .filter(|m| camera.modes.contains(m))
            .or_else(|| crate::media::camera::default_mode(&camera.modes))
            .context(t().camera.no_mode)?;
        let adapter = self
            .initial
            .as_ref()
            .map(|s| s.render_adapter.unwrap_or(s.adapter))
            .map_or_else(|| B::cameras().default_adapter(), Ok)?;
        let mut wanted = crate::media::camera::Spec::new(&camera, mode, params.color, adapter);
        wanted.bitrate_kbps = params.bitrate_kbps;
        // Stopped first: its old use of the camera ends before joining.
        self.stop_at(index).await;
        let (spec, chosen_by, using) = B::cameras().join(
            wanted,
            self.lease.participant().unwrap_or_default(),
            &self.lease.nickname(),
        );
        tracing::info!(camera = %camera.name, width = spec.mode.width, height = spec.mode.height,
            fps = spec.mode.fps(), %chosen_by, track = index, "participant camera starts");
        let config = self.base;
        self.watching(true);
        self.show_at(index, capture::Source::Camera(spec), config)
            .await?;
        self.slots[index].camera = Some(using);
        self.lease.record_camera();
        Ok(())
    }
    /// This participant's parameters for `camera` (`None`: the owner's);
    /// a camera it alone watches restarts with them.
    pub async fn set_camera_params(
        &mut self,
        id: i32,
        params: Option<crate::media::camera::Params>,
    ) -> Result<()> {
        use crate::features::host::cameras;
        let Some(camera) = B::cameras()
            .cameras()
            .into_iter()
            .find(|c| cameras::display_id(&c.id) == id)
        else {
            return Err(crate::features::host::displays::refuse(
                farwing_protocol::peer::error_code::NOT_FOUND,
                crate::features::stream_control::wire::display_reason::NOT_FOUND,
            ));
        };
        let before = self.params(&camera.id);
        match params {
            Some(params) => self.camera_params.insert(camera.id.clone(), params),
            None => self.camera_params.remove(&camera.id),
        };
        let after = self.params(&camera.id);
        // Mirror and rotation are the viewer's: only the capture's own
        // parameters restart it.
        let restart = (before.mode, before.color, before.bitrate_kbps)
            != (after.mode, after.color, after.bitrate_kbps);
        if restart
            && let Some(index) = self.active_slot(id)
            && B::cameras().viewers(&camera.id) == 1
        {
            self.stop_at(index).await;
            self.start_camera(id, Some(index)).await?;
        }
        self.reports.notify();
        Ok(())
    }
}
