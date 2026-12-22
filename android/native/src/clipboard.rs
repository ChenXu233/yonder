//! The phone's clipboard for the shared clipboard exchange: text only.
//!
//! `farwing_client_core::features::clipboard` owns the exchange: offers,
//! fetches, streams and the epoch/policy state machine. This module is its
//! `Backend` on Android: it watches the system clipboard while the exchange
//! runs, offers copies as CF_UNICODETEXT, writes a host offer into the system
//! clipboard, and answers the peer's fetches from the last local copy.

use crate::intent;
use anyhow::Result;
use farwing_client_core::features::clipboard::{
    Backend, Clipboard as Exchange, Session,
    wire::{self, Body, Format},
};
use farwing_client_core::features::stream_control::controller::handle::endpoints::Clipboard as ClipboardEndpoint;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// `CF_UNICODETEXT`: the text format every host and viewer knows.
const UNICODE: u32 = 13;
/// How often the phone's clipboard is read while a session runs.
const POLL: Duration = Duration::from_millis(400);
/// Grace between a submitted offer and the Ctrl+V that pastes it: the host
/// installs the offer on a different channel from INPUT.
const PASTE_DELAY: Duration = Duration::from_millis(150);

fn text_format() -> Format {
    Format {
        id: UNICODE,
        name: String::new(),
    }
}

fn is_text(format: &Format) -> bool {
    format.id == UNICODE && format.name.is_empty()
}

/// CF_UNICODETEXT: UTF-16LE, CRLF line ends, NUL-terminated.
pub(crate) fn encode_text(text: &str) -> Vec<u8> {
    text.replace("\r\n", "\n")
        .replace('\n', "\r\n")
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// The inverse of [`encode_text`], as plain text for Android's clipboard.
pub(crate) fn decode_text(bytes: &[u8]) -> Option<String> {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    if units.is_empty() {
        return None;
    }
    Some(String::from_utf16_lossy(&units).replace("\r\n", "\n"))
}

#[derive(Clone)]
struct Offered {
    offer: u32,
    bytes: Vec<u8>,
}

#[derive(Default)]
struct Shared {
    /// The exchange whose session is active.
    session: Mutex<Option<Weak<Session>>>,
    /// Text put on the system clipboard from the host: seeing it there again
    /// must not offer it back.
    installed: Mutex<Option<String>>,
    /// The last text read from the system clipboard.
    seen: Mutex<Option<String>>,
    /// The local offer we announced, with the bytes a fetch gets.
    offered: Mutex<Option<Offered>>,
    /// A submitted text waiting for its Ctrl+V.
    paste_at: Mutex<Option<Instant>>,
}

/// The Android clipboard device of the shared controller.
#[derive(Clone)]
pub struct Clipboard {
    exchange: Exchange,
    shared: Arc<Shared>,
}

impl Default for Clipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Clipboard {
    pub fn new() -> Self {
        let shared = Arc::new(Shared::default());
        let exchange = Exchange::new(
            Android {
                shared: shared.clone(),
            },
            farwing_client_core::transport::transfer::kind::CLIPBOARD,
            None,
        );
        let weak = Arc::downgrade(&shared);
        if let Err(error) = std::thread::Builder::new()
            .name("yonder-clipboard".to_owned())
            .spawn(move || watch(weak))
        {
            log::warn!("clipboard watcher thread unavailable: {error}");
        }
        Self { exchange, shared }
    }

    /// Whether the exchange runs and may sync automatically: the viewer holds
    /// control and the host negotiated the clipboard feature.
    pub fn can_paste(&self) -> bool {
        let snapshot = self.exchange.snapshot();
        snapshot.active && snapshot.auto
    }

    /// Offer `text` to the host (the keyboard's paste path). The host fetches
    /// it like any other copy; `paste_due` sends the Ctrl+V once it had time.
    pub fn submit(&self, text: &str) -> Result<(), &'static str> {
        if text.is_empty() || text.contains('\0') {
            return Err("文本为空或包含无效字符");
        }
        let bytes = encode_text(text);
        let epoch = self.exchange.epoch();
        let offer = self
            .exchange
            .session()
            .offer(epoch, vec![text_format()])
            .map_err(|_| "会话已断开，文字没有发送")?;
        if let Ok(mut offered) = self.shared.offered.lock() {
            *offered = Some(Offered { offer, bytes });
        }
        if let Ok(mut due) = self.shared.paste_at.lock() {
            *due = Some(Instant::now() + PASTE_DELAY);
        }
        Ok(())
    }

    /// The editor's frame: `None` while nothing is pending, `Some(false)`
    /// while the host is taking the offer, `Some(true)` when Ctrl+V is due.
    pub fn paste_due(&self) -> Option<bool> {
        let mut due = self.shared.paste_at.lock().ok()?;
        let at = (*due)?;
        if Instant::now() < at {
            return Some(false);
        }
        *due = None;
        Some(true)
    }
}

impl ClipboardEndpoint for Clipboard {
    fn exchange(&self) -> Option<Exchange> {
        Some(self.exchange.clone())
    }
    fn set_enabled(&self, enabled: bool) -> Result<()> {
        self.exchange.set_enabled(enabled)
    }
    fn set_files(&self, enabled: bool) {
        self.exchange.set_files(enabled);
    }
    fn policy(&self, ready: bool, auto: bool, files: bool) {
        self.exchange.policy(ready, auto, files);
    }
    fn suspend(&self) {
        self.exchange.suspend();
    }
    fn protocol_error(&self, error: String) {
        self.exchange.protocol_error(error);
    }
}

/// The shared exchange's local device: watch the phone's clipboard, install
/// host offers, answer fetches from the last local offer.
struct Android {
    shared: Arc<Shared>,
}

impl Backend for Android {
    fn activate(&self, session: &Arc<Session>) -> Result<()> {
        if let Ok(mut slot) = self.shared.session.lock() {
            *slot = Some(Arc::downgrade(session));
        }
        Ok(())
    }

    fn remove(&self, _id: u64) {
        if let Ok(mut slot) = self.shared.session.lock() {
            *slot = None;
        }
    }

    fn offer(
        &self,
        session: &Arc<Session>,
        epoch: u64,
        offer: u32,
        formats: Vec<Format>,
        pulled: bool,
    ) -> Result<()> {
        let Some(format) = formats.iter().find(|format| is_text(format)).cloned() else {
            // Images, files and the rest are not this phone's clipboard.
            return Ok(());
        };
        let session = session.clone();
        let shared = self.shared.clone();
        let spawned = std::thread::Builder::new()
            .name("yonder-clipboard-offer".to_owned())
            .spawn(move || {
                let result = (|| -> Result<()> {
                    let data = session.data(epoch, offer, &format)?;
                    let Some(text) = decode_text(&data) else {
                        return Ok(());
                    };
                    if !session.valid(epoch) || !(pulled || session.auto()) {
                        return Ok(());
                    }
                    if let Ok(mut installed) = shared.installed.lock() {
                        *installed = Some(text.clone());
                    }
                    if let Ok(mut seen) = shared.seen.lock() {
                        *seen = Some(text.clone());
                    }
                    if !intent::set_clipboard_text(&text) {
                        log::warn!("clipboard text could not be put on the system clipboard");
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    log::debug!("clipboard offer not installed: {error:#}");
                }
            });
        if let Err(error) = spawned {
            log::warn!("clipboard offer thread unavailable: {error}");
        }
        Ok(())
    }

    fn request(&self, session: &Arc<Session>, epoch: u64, id: u32, body: Body) -> Result<()> {
        if let Body::Fetch(fetch) = body {
            let offered = self
                .shared
                .offered
                .lock()
                .ok()
                .and_then(|slot| slot.clone());
            if let Some(offered) = offered
                && offered.offer == fetch.offer
                && fetch.format.as_ref().is_some_and(is_text)
            {
                session.respond_data(epoch, id, fetch.stream, offered.bytes.clone())?;
                return Ok(());
            }
        }
        session.refuse(
            id,
            farwing_protocol::peer::error_code::NOT_FOUND,
            wire::reason::FORMAT_UNAVAILABLE,
        );
        Ok(())
    }
}

/// Watch the phone's clipboard while the exchange is alive. Android 10+ lets a
/// foreground app read it; a copy made in another app is picked up when the
/// viewer comes back to the foreground.
fn watch(shared: Weak<Shared>) {
    loop {
        std::thread::sleep(POLL);
        let Some(shared) = shared.upgrade() else {
            return;
        };
        let Some(text) = intent::clipboard_text() else {
            continue;
        };
        {
            let mut seen = shared.seen.lock().unwrap_or_else(|e| e.into_inner());
            match seen.as_deref() {
                // First look at a new session: the clipboard as it already was
                // is not a change, and must not overwrite the host's.
                None => {
                    *seen = Some(text.clone());
                    continue;
                }
                Some(current) if current == text.as_str() => continue,
                Some(_) => *seen = Some(text.clone()),
            }
        }
        if text.is_empty() {
            continue;
        }
        if shared
            .installed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_deref()
            == Some(text.as_str())
        {
            continue;
        }
        let Some(session) = shared
            .session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .and_then(|session| session.upgrade())
        else {
            continue;
        };
        let epoch = session.epoch();
        if !session.valid(epoch) || !session.auto() {
            continue;
        }
        let bytes = encode_text(&text);
        match session.offer(epoch, vec![text_format()]) {
            Ok(offer) => {
                *shared.offered.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Offered { offer, bytes });
            }
            Err(error) => log::debug!("clipboard offer not sent: {error:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_text_is_utf16le_crlf_and_nul_terminated() {
        let bytes = encode_text("a\n中\r\nb");
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(units.last(), Some(&0));
        assert_eq!(
            String::from_utf16(&units[..units.len() - 1]).unwrap(),
            "a\r\n中\r\nb"
        );
        assert_eq!(decode_text(&bytes).as_deref(), Some("a\n中\nb"));
        assert_eq!(decode_text(&[]), None);
    }
}
