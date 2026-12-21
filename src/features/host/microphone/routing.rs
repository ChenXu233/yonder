use super::shared::Routing as DefaultRouting;
use crate::platform::windows::virtual_audio::Routing;
use anyhow::Result;

/// The default-device routing: in this process, or, for the background
/// host, in the service (which keeps it current and gives the devices back
/// when this process goes).
pub(super) enum Defaults {
    Local(Routing),
    Service(Option<(bool, bool)>),
}
impl DefaultRouting for Defaults {
    fn new() -> Self {
        if crate::platform::windows::host_service::resident::is_owner() {
            Self::Service(None)
        } else {
            Self::Local(Routing::default())
        }
    }
    fn apply(&mut self, speakers: bool, microphone: bool) -> Result<()> {
        match self {
            Self::Local(routing) => routing.apply(speakers, microphone),
            Self::Service(current) => {
                crate::platform::windows::host_service::requests::audio_routing(Some((
                    speakers, microphone,
                )))?;
                *current = Some((speakers, microphone));
                Ok(())
            }
        }
    }
    fn maintain(&mut self) -> Result<()> {
        match self {
            Self::Local(routing) => routing.maintain(),
            Self::Service(_) => Ok(()),
        }
    }
    fn reset(&mut self) {
        match self {
            Self::Local(routing) => *routing = Routing::default(),
            Self::Service(current) => {
                if current.take().is_some()
                    && let Err(error) =
                        crate::platform::windows::host_service::requests::audio_routing(None)
                {
                    tracing::warn!(%error, "default audio devices not given back");
                }
            }
        }
    }
}
impl Drop for Defaults {
    fn drop(&mut self) {
        self.reset();
    }
}
