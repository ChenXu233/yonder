//! Bind the shared host peer to Windows devices and the local user session.
mod channels;
mod media;
pub(crate) mod screens;

use super::audio::Audio;
use super::{Lease, SessionLease};
use crate::platform::windows::host_service::activity;
use crate::session::host_client::HostClient;
use anyhow::Result;
use farwing_client_core::features::host::{
    annotation, forwarding, input, microphone, screens::Inventory,
};
use farwing_client_core::media::publish::bandwidth::History;
use farwing_client_core::session::host::peer;
pub(crate) use peer::upgrade::UpdateNotice;
use std::sync::{Arc, Weak, atomic::AtomicBool};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use webrtc::{
    peer_connection::RTCPeerConnection, rtp_transceiver::rtp_sender::RTCRtpSender,
    track::track_local::track_local_static_rtp::TrackLocalStaticRTP,
};

pub(crate) type Peer = peer::Peer<screens::Windows>;

impl peer::Lease for Lease {
    fn with_cancellation(&self, cancel: CancellationToken) -> Self {
        Lease::with_cancellation(self, cancel)
    }
    fn set_update_notice(&self, notice: Arc<UpdateNotice>) {
        self.shared().set_update_notice(notice)
    }
    fn update(&self, ready: bool, connected: bool, message: &str) {
        self.shared().update(ready, connected, message)
    }
    fn file_scope(&self) -> String {
        self.shared().file_scope()
    }
    fn controller_device(&self) -> String {
        self.shared().controller_device()
    }
    fn finish(&self) {
        self.shared().finish()
    }
}

impl peer::Platform for screens::Windows {
    type Owner = SessionLease;
    type Audio = super::audio::Windows;
    type Forwarder = HostClient;
    type Activity = activity::Work;
    fn activity() -> Self::Activity {
        activity::Work::new()
    }
    fn nat() -> farwing_net::nat::Config {
        crate::transport::nat::config()
    }
    fn send_config() -> farwing_net::send::Config {
        crate::media::publish::sending::config()
    }
    fn interface_mtu(address: std::net::IpAddr) -> Option<u32> {
        crate::platform::windows::interface_mtu::interface_mtu(address)
    }
    fn inputs() -> &'static Arc<input::Registry> {
        &super::input::REGISTRY
    }
    fn history() -> &'static History {
        &super::bandwidth::HISTORY
    }
    fn rooms() -> &'static Arc<forwarding::Rooms<HostClient>> {
        &super::forwarding::ROOMS
    }
    fn inventory_changes() -> watch::Receiver<Option<Arc<Inventory<Self::Target>>>> {
        screens::shared::subscribe()
    }
    fn listen(
        track: Arc<TrackLocalStaticRTP>,
        sender: Arc<RTCRtpSender>,
        peer: Weak<RTCPeerConnection>,
    ) -> Self::Listen {
        super::listen::Listen::new(track, sender, peer)
    }
    fn microphone(
        lease: Lease,
        cancel: CancellationToken,
        connected: Arc<AtomicBool>,
    ) -> Result<microphone::Session> {
        super::microphone::start(lease, cancel, connected)
    }
    fn annotation(
        viewing: bool,
        context: impl Fn() -> annotation::Context + Send + 'static,
        cancel: CancellationToken,
    ) -> (annotation::Receiver, JoinHandle<()>) {
        super::annotation::start(viewing, context, cancel)
    }
    fn join(
        lease: &Lease,
        key: u64,
        control: impl Fn() -> bool + Send + Sync + 'static,
        watching: bool,
    ) -> super::participants::Membership {
        super::participants::join(key, lease.profile(), control, watching)
    }
    fn diagnostics(
        lease: Lease,
        connected: Arc<AtomicBool>,
        cancel: CancellationToken,
    ) -> farwing_client_core::diagnostics::remote::host::Host {
        crate::diagnostics::remote::start(lease, connected, cancel)
    }
    fn send_audio(
        audio: &Audio,
        audio_track: Arc<TrackLocalStaticRTP>,
        audio_sender: Arc<RTCRtpSender>,
        connection: &Arc<RTCPeerConnection>,
        cancel: &CancellationToken,
        stream_tasks: &mut Vec<JoinHandle<()>>,
    ) {
        let send_audio = audio.clone();
        let send_cancel = cancel.clone();
        stream_tasks.push(tokio::spawn(async move {
            tokio::select! { _=send_cancel.cancelled()=>{}, _=send_audio.transmitter().send(&send_audio,audio_track)=>{} }
        }));
        let report_audio = audio.clone();
        let report_sender = audio_sender.clone();
        let report_peer = Arc::downgrade(connection);
        let report_cancel = cancel.clone();
        stream_tasks.push(tokio::spawn(async move {
            tokio::select! { _=report_cancel.cancelled()=>{}, _=report_audio.transmitter().send_reports(&report_audio,report_peer,report_sender)=>{} }
        }));
        let feedback_audio = audio.clone();
        let feedback_cancel = cancel.clone();
        stream_tasks.push(tokio::spawn(async move {
            tokio::select! { _=feedback_cancel.cancelled()=>{}, _=feedback_audio.transmitter().rtp.feedback(audio_sender)=>{} }
        }));
    }
    fn observe_user(handle: &Lease, cancel: &CancellationToken) -> Option<JoinHandle<()>> {
        if !crate::platform::windows::host_service::resident::is_owner() {
            return None;
        }
        let user_cancel = cancel.clone();
        let user_lease = handle.clone();
        Some(tokio::spawn(async move {
            let mut observed: Option<
                crate::platform::windows::host_service::user_backend::Observer,
            > = None;
            loop {
                tokio::select! {_=user_cancel.cancelled()=>break,_=tokio::time::sleep(Duration::from_millis(100))=>{}}
                if let Some(owner) = &observed {
                    if !owner.alive() {
                        // A restarted GUI is a new user execution authority.
                        // Do not retain old file/clipboard/input operations.
                        tracing::warn!("user backend exited; retiring controlled connection");
                        // Retire the execution lease so signaling sends
                        // clear_out; a bare media cancel leaves viewers
                        // waiting to reconnect to an invalid old session.
                        user_lease.finish();
                        user_cancel.cancel();
                        break;
                    }
                } else {
                    match crate::platform::windows::host_service::user_backend::observe() {
                        Ok(owner) => observed = owner.filter(|owner| owner.alive()),
                        Err(error) => {
                            tracing::warn!(%error,"user backend observation failed");
                            user_lease.finish();
                            user_cancel.cancel();
                            break;
                        }
                    }
                }
            }
        }))
    }
}
