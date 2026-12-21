pub mod encoder;
pub mod source;

pub const MAX_VOLUME: u8 = 200;
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct AudioSettings {
    pub volume: u8,
    pub muted: bool,
}

#[derive(Clone, Default)]
pub struct AudioSnapshot {
    pub device: String,
    pub error: Option<String>,
    pub receiving: bool,
}

#[derive(Clone, Default)]
pub struct MicrophoneSnapshot {
    pub enabled: bool,
    pub pending: bool,
    pub remote_active: bool,
    pub capturing: bool,
    pub device: String,
    pub error: Option<String>,
    pub level: f32,
}

/// One participant's Opus stream in a 48 kHz, stereo, 10 ms mix.
pub trait VoiceDecoder: Sized {
    fn valid(data: &[u8]) -> bool;
    fn new(generation: u64) -> anyhow::Result<Self>;
    fn generation(&self) -> u64;
    fn insert(&mut self, data: &[u8], timestamp: u32, sequence: u16, arrived: std::time::Instant);
    fn add_to(&mut self, mix: &mut [f32; 960], scratch: &mut [f32; 960]) -> anyhow::Result<()>;
    fn limit(sample: f32) -> f32;
}
