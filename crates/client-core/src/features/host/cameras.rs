//! The host's cameras for its participants (`docs/protocol/camera-design.md`
//! §4): the inventory, the display IDs cameras take in the display list, and
//! which parameters a running camera uses (the first viewer's).
use super::lock;
use crate::media::camera::{Camera, Spec};
use crate::media::camera::{Control, ControlState};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Display IDs of cameras: this bit set, the rest from the camera's ID.
pub const DISPLAY_ID_BIT: i32 = 0x4000_0000;

/// The display ID `camera` takes in the display list (stable across
/// sessions: from its device link).
pub fn display_id(camera: &str) -> i32 {
    let mut hash = 0x811c_9dc5u32;
    for byte in camera.bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    DISPLAY_ID_BIT | (hash & 0x0fff_ffff) as i32
}

/// Whether display `id` is a camera.
pub fn is_camera(id: i32) -> bool {
    id > 0 && id & DISPLAY_ID_BIT != 0
}

/// A listing this recent is used as it is.
const FRESH: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Inventory {
    cameras: Vec<Camera>,
    read_at: Option<Instant>,
    reading: bool,
}

/// A running camera: the parameters everyone watching it uses, whose they
/// are, and who watches (participant key, name).
struct Running {
    spec: Spec,
    chosen_by: String,
    viewers: Vec<(u64, String)>,
}

/// A participant watching a camera (or hearing the microphone: `None`);
/// leaves on drop.
pub struct Use {
    owner: Arc<Devices>,
    camera: Option<String>,
    participant: u64,
}

impl Drop for Use {
    fn drop(&mut self) {
        match &self.camera {
            Some(camera) => {
                let mut running = lock(&self.owner.running);
                if let Some(entry) = running.get_mut(camera) {
                    if let Some(at) = entry
                        .viewers
                        .iter()
                        .position(|(key, _)| *key == self.participant)
                    {
                        entry.viewers.remove(at);
                    }
                    if entry.viewers.is_empty() {
                        running.remove(camera);
                    }
                }
            }
            None => {
                let mut listeners = lock(&self.owner.listeners);
                if let Some(at) = listeners
                    .iter()
                    .position(|(key, _)| *key == self.participant)
                {
                    listeners.remove(at);
                }
            }
        }
        self.owner.notice();
    }
}

/// Enumerate hardware on demand; the session keeps its current capture alive
/// while another viewer joins or the inventory refreshes in the background.
pub trait Backend: Send + Sync + 'static {
    fn list(&self) -> Result<Vec<Camera>>;
    fn default_adapter(&self) -> Result<u64>;
    fn adjust(
        &self,
        id: &str,
        control: Control,
        value: i32,
        auto: bool,
    ) -> Result<Vec<ControlState>>;
    fn notice(&self, text: Option<String>);
}

pub struct Devices {
    backend: Box<dyn Backend>,
    inventory: Mutex<Inventory>,
    running: Mutex<HashMap<String, Running>>,
    listeners: Mutex<Vec<(u64, String)>>,
    /// The owner stopped these participants for their session.
    stopped: Mutex<HashSet<u64>>,
}

impl Devices {
    pub fn new(backend: impl Backend) -> Arc<Self> {
        Arc::new(Self {
            backend: Box::new(backend),
            inventory: Mutex::default(),
            running: Mutex::default(),
            listeners: Mutex::default(),
            stopped: Mutex::default(),
        })
    }
    pub fn default_adapter(&self) -> Result<u64> {
        self.backend.default_adapter()
    }
    pub fn adjust(&self, id: &str, control: Control, value: i32, auto: bool) -> Result<()> {
        let controls = self.backend.adjust(id, control, value, auto)?;
        if let Some(known) = lock(&self.inventory)
            .cameras
            .iter_mut()
            .find(|c| c.id == id)
        {
            known.controls = controls;
        }
        Ok(())
    }
    /// Read the cameras now. A camera this process captures keeps the modes
    /// read before (it cannot be opened a second time to read them).
    pub fn read(&self) -> Vec<Camera> {
        let read = self.backend.list().unwrap_or_else(|error| {
            tracing::info!(error = %format!("{error:#}"), "cameras not listed");
            Vec::new()
        });
        let mut state = lock(&self.inventory);
        let cameras = read
            .into_iter()
            .map(|camera| {
                let running = lock(&self.running).contains_key(&camera.id);
                match state.cameras.iter().find(|c| c.id == camera.id) {
                    Some(known) if running && camera.modes.is_empty() => known.clone(),
                    _ => camera,
                }
            })
            .collect::<Vec<_>>();
        state.cameras = cameras.clone();
        state.read_at = Some(Instant::now());
        cameras
    }

    /// The cameras as last read; a read older than a few seconds is renewed in
    /// the background (cameras come and go).
    pub fn cameras(self: &Arc<Self>) -> Vec<Camera> {
        let mut state = lock(&self.inventory);
        let stale = state.read_at.is_none_or(|at| at.elapsed() >= FRESH);
        if stale && !state.reading {
            state.reading = true;
            let devices = self.clone();
            let started = std::thread::Builder::new()
                .name("camera-inventory".into())
                .spawn(move || {
                    devices.read();
                    lock(&devices.inventory).reading = false;
                });
            if started.is_err() {
                state.reading = false;
            }
        }
        state.cameras.clone()
    }

    /// `participant` hears the microphone while the returned value lives.
    pub fn listen(self: &Arc<Self>, participant: u64, nickname: &str) -> Arc<Use> {
        lock(&self.listeners).push((participant, nickname.to_owned()));
        self.notice();
        Arc::new(Use {
            owner: self.clone(),
            camera: None,
            participant,
        })
    }

    /// Whether the owner stopped `participant`'s cameras.
    pub fn stopped(&self, participant: u64) -> bool {
        lock(&self.stopped).contains(&participant)
    }

    /// The owner pressed "stop": everyone watching stops, for their session.
    pub fn stop_all(&self) {
        let mut watching: Vec<u64> = lock(&self.running)
            .values()
            .flat_map(|r| r.viewers.iter().map(|(key, _)| *key))
            .collect();
        watching.extend(lock(&self.listeners).iter().map(|(key, _)| *key));
        tracing::info!(
            participants = watching.len(),
            "owner stopped camera viewing"
        );
        lock(&self.stopped).extend(watching);
    }

    /// The corner notice on this computer: who watches a camera now.
    fn notice(&self) {
        let watching: Vec<String> = lock(&self.running)
            .values()
            .flat_map(|r| r.viewers.iter().map(|(_, name)| name.clone()))
            .collect();
        let listening: Vec<String> = lock(&self.listeners)
            .iter()
            .map(|(_, name)| name.clone())
            .collect();
        let text = &crate::i18n::t().camera;
        let mut names: Vec<String> = watching.iter().chain(&listening).cloned().collect();
        names.sort();
        names.dedup();
        let text = match (watching.is_empty(), listening.is_empty()) {
            (true, true) => None,
            (false, true) => Some((text.notice_watching)(&names)),
            (true, false) => Some((text.notice_listening)(&names)),
            (false, false) => Some((text.notice_both)(&names)),
        };
        self.backend.notice(text);
    }

    /// `participant` watches `wanted.camera`: with `wanted` when nobody watches
    /// it yet, else with the parameters of the one who started it. Returns them
    /// and who chose them.
    pub fn join(
        self: &Arc<Self>,
        wanted: Spec,
        participant: u64,
        nickname: &str,
    ) -> (Spec, String, Arc<Use>) {
        let mut running = lock(&self.running);
        let camera = wanted.camera.clone();
        let entry = running.entry(camera.clone()).or_insert_with(|| Running {
            spec: wanted.clone(),
            chosen_by: nickname.to_owned(),
            viewers: Vec::new(),
        });
        entry.viewers.push((participant, nickname.to_owned()));
        let joined = (entry.spec.clone(), entry.chosen_by.clone());
        drop(running);
        self.notice();
        (
            joined.0,
            joined.1,
            Arc::new(Use {
                owner: self.clone(),
                camera: Some(camera),
                participant,
            }),
        )
    }

    /// How many participants watch `camera`.
    pub fn viewers(&self, camera: &str) -> usize {
        lock(&self.running)
            .get(camera)
            .map_or(0, |r| r.viewers.len())
    }

    /// Who chose the parameters `camera` runs with, if it runs.
    pub fn chosen_by(&self, camera: &str) -> Option<String> {
        lock(&self.running).get(camera).map(|r| r.chosen_by.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::camera::{Color, Mode, PixelFormat};

    struct Source(Mutex<Camera>);

    impl Backend for Source {
        fn list(&self) -> Result<Vec<Camera>> {
            let mut camera = lock(&self.0);
            let listed = camera.clone();
            camera.modes.clear();
            Ok(vec![listed])
        }
        fn default_adapter(&self) -> Result<u64> {
            Ok(2)
        }
        fn adjust(&self, _: &str, _: Control, _: i32, _: bool) -> Result<Vec<ControlState>> {
            unreachable!()
        }
        fn notice(&self, _: Option<String>) {}
    }

    #[test]
    fn a_running_camera_keeps_the_first_viewers_mode_until_the_last_release() {
        let mode = Mode {
            width: 1920,
            height: 1080,
            fps_numerator: 30,
            fps_denominator: 1,
            format: PixelFormat::Nv12,
        };
        let lower = Mode {
            width: 1280,
            height: 720,
            ..mode
        };
        let camera = Camera {
            id: "test-camera".into(),
            name: "Camera".into(),
            modes: vec![mode, lower],
            controls: vec![],
            unavailable: None,
        };
        let devices = Devices::new(Source(Mutex::new(camera)));
        let camera = devices.read().remove(0);
        let request = |mode| Spec::new(&camera, mode, Color::default(), 2);
        let (_, _, alice) = devices.join(request(mode), 1, "Alice");
        assert_eq!(devices.read()[0].modes, [mode, lower]);
        let (chosen, name, bob) = devices.join(request(lower), 2, "Bob");
        assert_eq!(chosen.mode, mode);
        assert_eq!(name, "Alice");
        drop(alice);
        assert_eq!(devices.viewers(&camera.id), 1);
        assert_eq!(devices.chosen_by(&camera.id).as_deref(), Some("Alice"));

        let listener = devices.listen(3, "Carol");
        devices.stop_all();
        assert!(!devices.stopped(1));
        assert!(devices.stopped(2) && devices.stopped(3));
        drop((bob, listener));
        assert_eq!(devices.viewers(&camera.id), 0);
        assert!(devices.read()[0].modes.is_empty());
        let (chosen, _, _new) = devices.join(request(lower), 4, "Dan");
        assert_eq!(chosen.mode, lower);
    }

    #[test]
    fn camera_display_ids_are_stable_and_apart_from_screens() {
        let id = display_id(r"\\?\usb#vid_0bda&pid_58c2#camera");
        assert_eq!(id, display_id(r"\\?\usb#vid_0bda&pid_58c2#camera"));
        assert!(is_camera(id));
        assert!(!is_camera(0) && !is_camera(1) && !is_camera(-1));
        assert_ne!(id, display_id("synthetic"));
    }
}
