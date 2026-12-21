//! Enumerate the display drivers once for all viewers of the same desktop.
use super::{Backend, Inventory};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tokio::sync::watch;
pub struct Monitor<B: Backend> {
    latest: watch::Sender<Option<Arc<Inventory<B::Target>>>>,
    running: AtomicBool,
}
impl<B: Backend> Monitor<B> {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            latest: watch::channel(None).0,
            running: AtomicBool::new(false),
        })
    }
    /// The latest inventory; a change every read (also when the read
    /// failed, so the participants still check their tracks).
    pub fn subscribe(self: &Arc<Self>) -> watch::Receiver<Option<Arc<Inventory<B::Target>>>> {
        let mut receiver = self.latest.subscribe();
        receiver.mark_unchanged();
        if !self.running.swap(true, Ordering::AcqRel) {
            let monitor = self.clone();
            let started = std::thread::Builder::new()
                .name("display-inventory".into())
                .spawn(move || monitor.run());
            if started.is_err() {
                self.running.store(false, Ordering::Release);
            }
        }
        receiver
    }

    fn run(self: Arc<Self>) {
        loop {
            std::thread::sleep(Duration::from_secs(1));
            if self.latest.receiver_count() == 0 {
                self.running.store(false, Ordering::Release);
                // A participant that subscribed meanwhile found it running.
                if self.latest.receiver_count() == 0 || self.running.swap(true, Ordering::AcqRel) {
                    return;
                }
            }
            match B::inventory(false) {
                Ok(inventory) => {
                    self.latest.send_replace(Some(Arc::new(inventory)));
                }
                Err(error) => {
                    tracing::debug!(%error, "host screen inventory read failed");
                    self.latest.send_modify(|_| {});
                }
            }
        }
    }
}
