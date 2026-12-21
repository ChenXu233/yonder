//! What the host reports: its status, connections and streams.
use super::*;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Status<W> {
    /// The first participant's connection (single-connection views).
    #[serde(default)]
    pub connection: Option<ConnectionInfo>,
    /// Every participant connected to this host.
    #[serde(default)]
    pub connections: Vec<ConnectionInfo>,
    pub ended_connection: Option<EndedConnection>,
    #[serde(default)]
    pub power_message: Option<String>,
    #[serde(default)]
    pub wol: wol::Status,
    #[serde(default)]
    pub wol_setup: W,
    pub ready: bool,
    pub connected: bool,
    pub session_active: bool,
    pub assistance: bool,
    pub message: String,
    pub error: Option<String>,
    pub settings_error: Option<String>,
    pub input_backend: Option<String>,
    pub input_error: Option<String>,
    #[serde(default)]
    pub clipboard: clipboard::Status,
    #[serde(default)]
    pub files: files::Status,
    #[serde(default)]
    pub file_transfers: Vec<crate::features::file_transfer::host::notices::Notice>,
    #[serde(default)]
    pub ports: crate::features::port_mapping::host::Status,
    #[serde(default)]
    pub audio: audio::Status,
    #[serde(default)]
    pub microphone: microphone::Status,
    pub saving: bool,
    pub encoder: Option<(i32, (u32, u32))>,
    pub capture: Option<String>,
    pub source: Option<capture::Source>,
    pub video: Option<ActiveEncoding>,
    pub streams: std::collections::BTreeMap<usize, StreamStatus>,
}

impl<W> Status<W> {
    pub fn disconnect_target(&self) -> Option<&str> {
        self.connection
            .as_ref()
            .filter(|c| self.session_active && !c.observation_lost && !c.session_id.is_empty())
            .map(|c| c.session_id.as_str())
    }
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct StreamStatus {
    pub encoder: Option<(i32, (u32, u32))>,
    pub capture: Option<String>,
    pub source: Option<capture::Source>,
    pub video: Option<ActiveEncoding>,
}

pub(super) fn update_media_summary<W>(status: &mut Status<W>) {
    let current = status
        .streams
        .values()
        .find(|s| s.video.is_some())
        .or_else(|| status.streams.values().next());
    status.encoder = current.and_then(|s| s.encoder);
    status.capture = current.and_then(|s| s.capture.clone());
    status.source = current.and_then(|s| s.source.clone());
    status.video = current.and_then(|s| s.video);
}
