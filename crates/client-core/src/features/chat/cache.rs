//! The local cache of chat (`docs/protocol/chat-design.md` §12.1): each
//! channel's latest messages, shown at once when it opens and replaced by
//! the server's answer. The application supplies local protection. A failed
//! encryption or decryption never falls back to plaintext.
use farwing_protocol::chat::{Id, Message};
use std::path::{Path, PathBuf};

/// Messages kept per channel.
pub const PER_CHANNEL: usize = 200;

#[derive(Clone)]
pub struct Cache {
    dir: PathBuf,
    protect: fn(&[u8], bool) -> anyhow::Result<Vec<u8>>,
}

impl Cache {
    /// The cache of `user` on `server` under `profile_dir`.
    pub fn new(
        profile_dir: &Path,
        server: &str,
        user: &str,
        protect: fn(&[u8], bool) -> anyhow::Result<Vec<u8>>,
    ) -> Self {
        use sha2::{Digest, Sha256};
        let key: String = Sha256::digest(format!("{server}\n{user}"))[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Self {
            protect,
            dir: profile_dir.join("cache").join("chat").join(key),
        }
    }

    pub fn file(&self, channel: Id) -> PathBuf {
        self.dir.join(format!("{channel}.bin"))
    }

    pub fn load(&self, channel: Id) -> Option<Vec<Message>> {
        let bytes = std::fs::read(self.file(channel)).ok()?;
        let plain = (self.protect)(&bytes, false).ok()?;
        serde_json::from_slice(&plain).ok()
    }

    pub fn store(&self, channel: Id, messages: &[Message]) {
        let start = messages.len().saturating_sub(PER_CHANNEL);
        let Ok(json) = serde_json::to_vec(&messages[start..]) else {
            return;
        };
        let Ok(sealed) = (self.protect)(&json, true) else {
            return;
        };
        if std::fs::create_dir_all(&self.dir).is_ok() {
            let tmp = self.dir.join(format!("{channel}.tmp"));
            if std::fs::write(&tmp, sealed).is_ok() {
                let _ = std::fs::rename(&tmp, self.file(channel));
            }
        }
    }

    /// Remove every account's chat cache under `profile_dir`.
    pub fn clear_all(profile_dir: &Path) {
        let _ = std::fs::remove_dir_all(profile_dir.join("cache").join("chat"));
    }
}

#[cfg(test)]
#[test]
fn cache_protection_failure_never_writes_plaintext() {
    let dir = std::env::temp_dir().join(format!("farwing-cache-{}", uuid::Uuid::new_v4()));
    let cache = Cache::new(&dir, "https://example", "user", |_, _| {
        anyhow::bail!("no protected storage")
    });
    cache.store(
        Id(7),
        &[Message {
            content: "private text".into(),
            ..Default::default()
        }],
    );
    assert!(!cache.file(Id(7)).exists());
}
