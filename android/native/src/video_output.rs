//! Output of the decoder is replaceable; compressed H.264 references are not.
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

pub struct Frame {
    pub image: egui::ColorImage,
    pub timing: Option<Timing>,
}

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
        self.frame.lock().unwrap().take()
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
    #[test]
    fn slow_viewer_gets_only_the_newest_picture_and_observes_shutdown() {
        let (tx, rx) = channel();
        let ctx = egui::Context::default();
        let push = |w| {
            tx.publish(Frame {
                image: egui::ColorImage::filled([w, 1], egui::Color32::BLACK),
                timing: None,
            })
        };
        assert!(!push(1));
        assert!(push(2));
        assert!(push(3));
        assert_eq!(rx.upgrade().unwrap().take(&ctx).unwrap().image.size, [3, 1]);
        assert!(rx.upgrade().unwrap().take(&ctx).is_none());
        drop(tx);
        assert!(rx.upgrade().is_none());
    }
}
