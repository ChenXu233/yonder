//! PCM blocks and the source contract shared by capture and Opus senders.
use super::encoder::Config as Encoding;
use crossbeam_queue::ArrayQueue;
use std::sync::atomic::AtomicBool;
use std::time::Instant;
use tokio::sync::Notify;

pub const BLOCK: usize = 480;
pub struct Frame {
    pub samples: [f32; BLOCK * 2],
    pub timestamp: u32,
    pub generation: u64,
    pub created: Instant,
}
pub trait Source: Send + Sync {
    fn current(&self, generation: u64) -> bool;
    fn stopped(&self) -> &AtomicBool;
    fn encoding(&self) -> Option<Encoding>;
    fn frames(&self) -> &ArrayQueue<Frame>;
    fn wake(&self) -> &Notify;
    fn report_wake(&self) -> &Notify;
    fn fault(&self, error: String);
    fn send_error(&self, error: String);
    /// The frame as sent: encrypted for end-to-end forwarding, else `None`.
    fn seal(&self, _frame: &[u8]) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(None)
    }
}
