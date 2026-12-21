//! Bind the inventory worker to the local display query and application messages.
use crate::i18n::t;
use farwing_client_core::media::capture::inventory::Failure;
pub(super) use farwing_client_core::media::capture::inventory::Refresh;

pub(super) fn start() -> anyhow::Result<Refresh> {
    Refresh::new(super::refresh, |failure| {
        let text = &t().system;
        match failure {
            Failure::Start => text.capture_start_status_thread,
            Failure::Stopped => text.capture_status_reader_stopped,
            Failure::Submit => text.capture_submit_status_read,
            Failure::Ended => text.capture_status_thread_ended,
        }
    })
}
