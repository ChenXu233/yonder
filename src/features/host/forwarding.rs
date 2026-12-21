//! Windows host registration and audio capture for the shared forwarding room.
use crate::session::host_client::HostClient;
use farwing_client_core::features::host::forwarding::{
    self as shared, AudioFeed, ConfigureAudio, Rooms, StartAudio,
};
use farwing_client_core::media::publish::encode_group::Registry;
use farwing_client_core::transport::nat::NetworkProfile;
use farwing_protocol::api::{Forwarding, RoomCreated};
use std::sync::{Arc, LazyLock};

pub(crate) use shared::Mode;

pub(crate) static ROOMS: LazyLock<Arc<Rooms<HostClient>>> = LazyLock::new(Rooms::new);

pub(crate) fn wake() {
    ROOMS.wake()
}
pub(crate) fn set_mode(mode: Mode) {
    ROOMS.set_mode(mode)
}
pub(crate) fn set_eligible(key: u64, eligible: bool) {
    ROOMS.set_eligible(key, eligible)
}
impl shared::Backend for HostClient {
    async fn forwarding(&self) -> anyhow::Result<Option<Forwarding>> {
        self.identity.forwarding().await
    }
    async fn sfu_create_room(
        &self,
        sessions: Vec<String>,
        mode: Mode,
        offer: String,
    ) -> anyhow::Result<RoomCreated> {
        self.identity.sfu_create_room(sessions, mode, offer).await
    }
    async fn sfu_update_room(&self, room: String, sessions: Vec<String>) -> anyhow::Result<()> {
        self.identity.sfu_update_room(room, sessions).await
    }
    async fn sfu_close_room(&self, room: String) -> anyhow::Result<()> {
        self.identity.sfu_close_room(room).await
    }
    fn network(&self) -> &NetworkProfile {
        &crate::transport::NETWORK
    }
    fn send_config(&self) -> farwing_net::send::Config {
        crate::media::publish::sending::config()
    }
    fn encoders(&self) -> Arc<Registry> {
        crate::media::publish::encode_group::REGISTRY.clone()
    }
    fn audio(&self) -> Option<StartAudio> {
        let host = self.host.clone();
        Some(Box::new(move |feed, tasks| start_audio(host, feed, tasks)))
    }
}

fn start_audio(
    host: super::Handle,
    feed: AudioFeed,
    tasks: &mut Vec<tokio::task::JoinHandle<()>>,
) -> ConfigureAudio {
    let AudioFeed {
        cancel,
        connected,
        transport,
        cipher,
        track,
        sender,
        peer: report_peer,
    } = feed;
    let audio = crate::features::host::audio::Audio::new(
        Arc::new(crate::features::host::audio::HostAudio(host)),
        cancel,
        connected,
        transport,
    );
    audio.encrypt(cipher);
    let capture = audio.clone();
    tasks.push(tokio::spawn(async move {
        let _ = tokio::task::spawn_blocking(move || capture.run()).await;
    }));
    let send = audio.clone();
    tasks.push(tokio::spawn(async move {
        send.transmitter().send(&send, track).await;
    }));
    let reports = audio.clone();
    let report_sender = sender.clone();
    tasks.push(tokio::spawn(async move {
        reports
            .transmitter()
            .send_reports(&reports, report_peer, report_sender)
            .await;
    }));
    let feedback = audio.clone();
    tasks.push(tokio::spawn(async move {
        feedback.transmitter().rtp.feedback(sender).await;
    }));
    Box::new(move |config| audio.configure(config))
}
