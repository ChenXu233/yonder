//! Capture source identity; backend handles never enter this descriptor.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Screen {
    pub id: i32,
    pub device_name: String,
    pub display_name: String,
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    pub primary: bool,
    pub fps: u32,
    pub dpi_scale: Option<u32>,
    pub hdr: bool,
    pub adapter: u64,
    pub render_adapter: Option<u64>,
    pub identity: Option<String>,
}
/// What an encoder pipeline captures (`docs/protocol/camera-design.md` §9.1).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Source {
    Screen(Screen),
    Camera(crate::media::camera::Spec),
}

impl Source {
    /// Identifies the source among the process's encoder pipelines: two
    /// members share a pipeline only if their sources have the same key.
    pub fn key(&self) -> &str {
        match self {
            Self::Screen(screen) => &screen.device_name,
            Self::Camera(camera) => camera.key(),
        }
    }
    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Screen(screen) => (screen.width, screen.height),
            Self::Camera(camera) => (camera.mode.width, camera.mode.height),
        }
    }
    /// The highest frame rate it produces.
    pub fn fps(&self) -> u32 {
        match self {
            Self::Screen(screen) => screen.fps,
            Self::Camera(camera) => camera.mode.fps(),
        }
    }
    pub fn hdr(&self) -> bool {
        match self {
            Self::Screen(screen) => screen.hdr,
            Self::Camera(_) => false,
        }
    }
    /// The adapter its frames are on.
    pub fn adapter(&self) -> u64 {
        match self {
            Self::Screen(screen) => screen.adapter,
            Self::Camera(camera) => camera.adapter,
        }
    }
    /// The adapter that renders it (an encoder there avoids a copy).
    pub fn render_adapter(&self) -> u64 {
        match self {
            Self::Screen(screen) => screen.render_adapter.unwrap_or(screen.adapter),
            Self::Camera(camera) => camera.adapter,
        }
    }
    pub fn screen(&self) -> Option<&Screen> {
        match self {
            Self::Screen(screen) => Some(screen),
            Self::Camera(_) => None,
        }
    }
    pub fn camera(&self) -> Option<&crate::media::camera::Spec> {
        match self {
            Self::Camera(camera) => Some(camera),
            Self::Screen(_) => None,
        }
    }
    /// For diagnostics.
    pub fn label(&self) -> String {
        match self {
            Self::Screen(screen) => screen.label(),
            Self::Camera(camera) => camera.name.clone(),
        }
    }
}

#[derive(Debug)]
pub struct SourceGone;
impl std::fmt::Display for SourceGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::t().session.capture_display_disconnected)
    }
}
impl std::error::Error for SourceGone {}

#[cfg(feature = "publish")]
pub mod inventory;
#[cfg(feature = "publish")]
pub mod recovery;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub hotspot: [u32; 2],
    pub kind: i32,
    pub png: String,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Snapshot {
    pub showing: bool,
    pub x: i32,
    pub y: i32,
    pub image: Option<Image>,
}

/// A captured picture and the backend's buffer or texture. Clones retain the same storage.
#[derive(Clone)]
pub struct Frame<T> {
    pub width: u32,
    pub height: u32,
    pub texture: T,
    pub captured: std::time::Instant,
    pub is_new: bool,
    pub hdr_metadata: Option<crate::media::video_color::HdrMetadata>,
    /// A shared buffer cannot be recycled while cached frames still refer to it.
    pub storage: Option<std::sync::Arc<()>>,
}

/// Opened and polled on the capture thread. Neither a device nor a frame must cross threads.
pub trait FrameSource {
    type Device;
    type Frame;
    /// The device its frames are on.
    fn device(&self) -> &Self::Device;
    /// Changes whenever the source was reopened (its device or format may
    /// differ): the pipeline rebuilds what depends on them.
    fn generation(&self) -> u64;
    /// It shows a picture now (a locked or lost desktop does not).
    fn available(&self) -> bool;
    /// It can deliver HDR (FP16) frames now.
    fn hdr_available(&self) -> bool;
    /// For diagnostics: how it captures.
    fn backend_name(&self) -> &'static str;
    /// What it is now; may change while open (a display mode change).
    fn descriptor(&self) -> Source;
    /// True when waiting in `next` itself follows desktop presents. Polling
    /// sources and intermediaries keep the pipeline's fixed capture clock.
    fn waits_for_present(&self) -> bool {
        false
    }
    /// The pointer, for sources that have one.
    fn cursor(&self) -> Option<Snapshot> {
        None
    }
    /// The next frame scaled for `tier` within `maximum`: `None` when no new
    /// picture arrived within `timeout` ms.
    fn next(
        &mut self,
        timeout: u32,
        tier: crate::media::geometry::Tier,
        cursor: bool,
        hdr: bool,
        maximum: (u32, u32),
    ) -> anyhow::Result<Option<Self::Frame>>;
}

/// Ignore device paths returned as display names by some remote implementations.
/// Keep actual model names intact; identity and selection never use this label.
pub fn monitor_name(name: &str) -> Option<&str> {
    let name = name.trim();
    let source = name.strip_prefix(r"\\.\").unwrap_or(name);
    // display-info also returns "Unknown Display <handle>" when Windows has no name.
    let numbered_source = ["DISPLAY", "Unknown Display "].iter().any(|prefix| {
        source
            .get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
            && source
                .get(prefix.len()..)
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    });
    (!name.is_empty() && !numbered_source).then_some(name)
}
impl Screen {
    /// Keep the caller's stable screen id and rendering adapter across mode changes.
    pub fn refreshed(&self, inventory: impl IntoIterator<Item = Self>) -> Result<Self, SourceGone> {
        let mut found = inventory
            .into_iter()
            .find(|s| match &self.identity {
                Some(identity) => s.identity.as_ref() == Some(identity),
                None => s.adapter == self.adapter && s.device_name == self.device_name,
            })
            .ok_or(SourceGone)?;
        found.id = self.id;
        found.render_adapter = self.render_adapter;
        Ok(found)
    }

    /// A name-only inventory update does not invalidate the capture resources.
    pub fn needs_reopen(&mut self, current: &Self) -> bool {
        self.display_name.clone_from(&current.display_name);
        self != current
    }

    pub fn label(&self) -> String {
        monitor_name(&self.display_name)
            .map(str::to_owned)
            .unwrap_or_else(|| (crate::i18n::t().session.display_number)(i64::from(self.id) + 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selected() -> Screen {
        Screen {
            id: 10,
            device_name: "output".into(),
            display_name: "Desk".into(),
            width: 1920,
            height: 1080,
            left: 0,
            top: 0,
            primary: true,
            fps: 60,
            dpi_scale: None,
            hdr: false,
            adapter: 2,
            render_adapter: Some(3),
            identity: Some("monitor".into()),
        }
    }

    #[test]
    fn refresh_keeps_the_binding_and_rejects_a_reused_output() {
        let screen = selected();
        let unrelated = Screen {
            identity: Some("other".into()),
            ..screen.clone()
        };
        assert!(screen.refreshed([unrelated.clone()]).is_err());
        let changed = Screen {
            id: 77,
            adapter: 4,
            render_adapter: None,
            device_name: "new".into(),
            ..screen.clone()
        };
        let result = screen.refreshed([unrelated, changed]).unwrap();
        assert_eq!(
            (result.id, result.adapter, result.render_adapter),
            (10, 4, Some(3))
        );
        assert_eq!(result.device_name, "new");

        let anonymous = Screen {
            identity: None,
            ..screen
        };
        assert!(
            anonymous
                .refreshed([Screen {
                    adapter: 9,
                    ..anonymous.clone()
                }])
                .is_err()
        );
        assert!(
            anonymous
                .refreshed([Screen {
                    device_name: "other".into(),
                    ..anonymous.clone()
                }])
                .is_err()
        );
        assert_eq!(anonymous.refreshed([anonymous.clone()]).unwrap(), anonymous);
    }

    #[test]
    fn a_label_refresh_does_not_replace_the_capture_device() {
        let mut screen = selected();
        let updated = Screen {
            display_name: "New name".into(),
            ..screen.clone()
        };
        assert!(!screen.needs_reopen(&updated));
        assert_eq!(screen.display_name, "New name");
        let resized = Screen {
            width: 1280,
            height: 720,
            ..updated
        };
        assert!(screen.needs_reopen(&resized));
        assert_eq!((screen.width, screen.height), (1920, 1080));
    }
}
