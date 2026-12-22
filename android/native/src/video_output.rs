//! Output of the decoder is replaceable; compressed H.264 references are not.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

pub struct Frame {
    pub image: egui::ColorImage,
    pub timing: Option<Timing>,
}

#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub assembled: Instant,
    pub submitted: Instant,
    pub decoded: Instant,
    pub converted: Instant,
}

/// The decoder owns the strong reference. The UI observes its disappearance
/// on shutdown, without having to retain a FIFO of stale RGBA frames.
#[derive(Default)]
pub struct Latest {
    frame: Mutex<Option<Frame>>,
    repaint: OnceLock<egui::Context>,
    on_take: Mutex<Option<Arc<dyn Fn(&Frame) + Send + Sync>>>,
}

pub type Receiver = Weak<Latest>;

pub fn channel() -> (Arc<Latest>, Receiver) {
    let slot = Arc::new(Latest::default());
    let receiver = Arc::downgrade(&slot);
    (slot, receiver)
}

impl Latest {
    /// Return true if an older, unshown frame was replaced.
    pub fn publish(&self, frame: Frame) -> bool {
        let old = self.frame.lock().unwrap().replace(frame);
        if let Some(ctx) = self.repaint.get() {
            ctx.request_repaint();
        }
        old.is_some()
    }

    pub fn take(&self, ctx: &egui::Context) -> Option<Frame> {
        self.repaint.get_or_init(|| ctx.clone());
        let frame = self.frame.lock().unwrap().take();
        if let Some(presented) = frame.as_ref().filter(|frame| frame.timing.is_some()) {
            let callback = self.on_take.lock().unwrap().clone();
            if let Some(callback) = callback {
                callback(presented);
            }
        }
        frame
    }

    /// Observe frames taken by the UI, e.g. to attribute render stats to the
    /// track currently feeding this slot. Does not replace or copy frames.
    pub fn set_on_take(&self, callback: Option<Arc<dyn Fn(&Frame) + Send + Sync>>) {
        *self.on_take.lock().unwrap() = callback;
    }
}

/// Serializes frame publication against screen/decoder switches so a decoder
/// thread from an older track can never paint over the current picture.
pub struct EpochGuard {
    epoch: AtomicU64,
    lock: Mutex<()>,
}

impl Default for EpochGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl EpochGuard {
    pub fn new() -> Self {
        Self {
            epoch: AtomicU64::new(1),
            lock: Mutex::new(()),
        }
    }

    pub fn current(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    /// Advance to a fresh epoch, invalidating every worker holding an older one.
    pub fn advance(&self) -> u64 {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.epoch.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
    }

    /// Publish only while `expected` is still the current epoch. Returns
    /// `None` when superseded, otherwise `Latest::publish`'s replaced flag.
    pub fn publish(&self, expected: u64, latest: &Latest, frame: Frame) -> Option<bool> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if self.epoch.load(Ordering::Acquire) != expected {
            return None;
        }
        Some(latest.publish(frame))
    }
}

#[derive(Default)]
pub struct Latency {
    samples: Vec<[Duration; 5]>,
    since: Option<Instant>,
    median: Option<Duration>,
}

impl Latency {
    pub fn record(&mut self, t: Timing, now: Instant) {
        self.samples.push([
            now - t.assembled,
            t.submitted - t.assembled,
            t.decoded - t.submitted,
            t.converted - t.decoded,
            now - t.converted,
        ]);
        if now.duration_since(*self.since.get_or_insert(now)) < Duration::from_secs(1) {
            return;
        }
        // Report a single representative frame so that the stages add up.
        self.samples.sort_unstable_by_key(|s| s[0]);
        let [total, queue, codec, color, ui] = self.samples[self.samples.len() / 2];
        self.median = Some(total);
        log::info!(
            "video local p50={} ms (queue={} codec={} color={} ui={} ms, worst={} ms, {} frames)",
            total.as_millis(),
            queue.as_millis(),
            codec.as_millis(),
            color.as_millis(),
            ui.as_millis(),
            self.samples.last().unwrap()[0].as_millis(),
            self.samples.len()
        );
        self.samples.clear();
        self.since = Some(now);
    }

    pub fn label(&self) -> String {
        self.median
            .filter(|_| {
                self.since
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
            })
            .map_or_else(|| "—".into(), |v| format!("{} ms", v.as_millis()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(size: usize) -> Frame {
        Frame {
            image: egui::ColorImage::filled([size, 1], egui::Color32::BLACK),
            timing: None,
        }
    }

    #[test]
    fn slow_viewer_gets_only_the_newest_picture_and_observes_shutdown() {
        let (tx, rx) = channel();
        let ctx = egui::Context::default();
        let push = |w| tx.publish(frame(w));
        assert!(!push(1));
        assert!(push(2));
        assert!(push(3));
        assert_eq!(rx.upgrade().unwrap().take(&ctx).unwrap().image.size, [3, 1]);
        assert!(rx.upgrade().unwrap().take(&ctx).is_none());
        drop(tx);
        assert!(rx.upgrade().is_none());
    }

    #[test]
    fn epoch_guard_rejects_superseded_publishers() {
        let (slot, _rx) = channel();
        let guard = EpochGuard::new();
        let first = guard.current();
        assert_eq!(guard.publish(first, &slot, frame(1)), Some(false));
        let second = guard.advance();
        assert_ne!(first, second);
        assert_eq!(guard.publish(first, &slot, frame(2)), None);
        assert_eq!(guard.publish(second, &slot, frame(3)), Some(true));
        let ctx = egui::Context::default();
        assert_eq!(slot.take(&ctx).unwrap().image.size, [3, 1]);
    }

    #[test]
    fn on_take_observes_presented_timing_once_per_take() {
        let (slot, _rx) = channel();
        let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen_in_hook = seen.clone();
        slot.set_on_take(Some(Arc::new(move |_| {
            seen_in_hook.fetch_add(1, Ordering::Relaxed);
        })));
        let now = Instant::now();
        slot.publish(Frame {
            image: egui::ColorImage::filled([1, 1], egui::Color32::BLACK),
            timing: Some(Timing {
                assembled: now,
                submitted: now,
                decoded: now,
                converted: now,
            }),
        });
        let ctx = egui::Context::default();
        assert!(slot.take(&ctx).is_some());
        assert!(slot.take(&ctx).is_none());
        assert_eq!(seen.load(Ordering::Relaxed), 1);
    }
}
