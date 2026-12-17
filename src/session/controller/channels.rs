//! Controller-side channel bindings, shared by every lease on the same connection.
use crate::diagnostics::performance::PerformanceMonitor;
use crate::features::stream_control::{NativeEndpoints, StreamControlHandle};
use crate::media::{ConnectionMediaOptions, ConnectionMediaProfile, LocalDisplayInfo, TransportChoice};
use crate::protocol::peer::{self, channel as label, feature};
use crate::transport::rtc::{DataChannels, IceServer, NativePeer, SessionWorkers};
use anyhow::Result;
use bytes::Bytes;
use farwing_client_core::session::controller::channels::{self, AppFrame, ChannelFeatures};
use farwing_net::channel::Channel;
use farwing_net::rtc::ConnectionCore;
use std::sync::Arc;

impl farwing_net::rtc::recovery::RecoveryFeedback for StreamControlHandle {
    fn enabled(&self) -> bool {
        crate::features::stream_control::controller_recovery()
            && self.peer_supports(peer::feature::VIDEO_RECOVERY)
    }

    fn send(
        &self,
        ssrc: u32,
        snapshot: &farwing_net::rtc::recovery::RecoverySnapshot,
        request: Option<u32>,
    ) -> bool {
        self.video_feedback(crate::features::stream_control::wire::VideoFeedback {
            ssrc,
            epoch: u32::from(snapshot.epoch),
            decoded: u32::from(snapshot.decoded),
            ltr: snapshot.held.iter().take(4).map(|id| u32::from(*id)).collect(),
            recover: request.is_some(),
            request: request.unwrap_or_default(),
            rtp_timestamp: None,
        })
    }
}

impl NativePeer {
    pub async fn new(ice_servers: Vec<IceServer>, transport: TransportChoice) -> Result<Self> {
        let profile = ConnectionMediaOptions::default().resolve(LocalDisplayInfo::FALLBACK)?;
        connect(ice_servers, transport, profile).await
    }
}

pub(super) async fn connect(
    ice_servers: Vec<IceServer>,
    transport: TransportChoice,
    profile: ConnectionMediaProfile,
) -> Result<NativePeer> {
    NativePeer::with_channels(ice_servers, transport, async move |core: &ConnectionCore, performance| {
        let channels = core.open_channels().await?;
        // The controller opens every channel before negotiation.
        core.on_channel(Box::new(move |channel| {
            tracing::warn!(label = channel.label(), "ignored a data channel opened by the host");
            Box::pin(async {})
        }));
        Ok(DataChannels::bind(core, channels, performance, profile))
    })
    .await
}

impl NativeEndpoints {
    pub(crate) fn native() -> Self {
        crate::features::remote_input::use_platform_timer();
        Self {
            microphone: crate::media::microphone::Microphone::new(),
            clipboard: crate::features::clipboard::Clipboard::new(),
            drag_drop: Default::default(),
            files: Arc::new(crate::features::file_transfer::Transport::default()),
            diagnostics: Default::default(),
            mouse: Default::default(),
            audio: crate::media::audio::AudioPlayback::new(),
        }
    }
}

fn controller_hello() -> peer::Hello {
    let mut hello = peer::hello(&[
        feature::TOUCH,
        feature::PEN,
        feature::DISPLAY_CONFIG,
        feature::DISPLAY_VIRTUAL,
        feature::CLIPBOARD,
        feature::CLIPBOARD_FILES,
        feature::FILES,
        feature::CURSOR_PARTICIPANTS,
    ]);
    if crate::features::stream_control::controller_recovery() {
        hello.features.insert(feature::VIDEO_RECOVERY.into(), 1);
    }
    hello
}

impl DataChannels {
    fn bind(
        core: &ConnectionCore,
        local_channels: Vec<Channel>,
        performance: PerformanceMonitor,
        profile: ConnectionMediaProfile,
    ) -> Self {
        let (stream_control, control_messages, echo_responses) =
            StreamControlHandle::new(profile, performance, NativeEndpoints::native(), controller_hello());
        let bound = channels::bind(
            core,
            local_channels,
            (*stream_control).clone(),
            control_messages,
            echo_responses,
            Arc::new(NativeFeatures(stream_control.clone())),
        );
        Self {
            _local_channels: bound.channels,
            port_mapping: bound.port_mapping,
            stream_control,
            control_receiver: bound.control_receiver,
            workers: bound.workers,
        }
    }
}

/// What this application runs on a session's channels beside the shared
/// features: clipboard, drag and drop, remote diagnostics.
struct NativeFeatures(StreamControlHandle);

impl ChannelFeatures for NativeFeatures {
    fn bind(&self, channel: &Channel) {
        self.0.drag_drop().bind(channel);
        self.0.diagnostics().bind(channel);
    }

    fn start(&self, workers: &Arc<SessionWorkers>, channels: &[Channel]) {
        let channel = |label: &str| {
            channels
                .iter()
                .find(|channel| channel.label() == label)
                .expect("the controller opens all Farwing data channels")
                .clone()
        };
        let session_channel = channel(label::SESSION);
        let bulk_channel = channel(label::BULK);
        let clipboard = clipboard_of(&self.0);
        workers.spawn(clipboard.clone().sender(move |epoch, data| {
            let bulk = crate::features::clipboard::is_bulk(&data);
            let channel = if bulk {
                bulk_channel.clone()
            } else {
                session_channel.clone()
            };
            let owner = clipboard.clone();
            let frame = Bytes::from(data);
            async move {
                if bulk {
                    crate::transport::outbox::send_while(&channel, frame, || owner.delivery_allowed(epoch)).await
                } else {
                    crate::transport::outbox::send(&channel, frame).await
                }
            }
        }));
    }

    fn receive(
        &self,
        frame: AppFrame,
        data: &Bytes,
        channel: Option<&Channel>,
    ) -> Result<(), (&'static str, anyhow::Error)> {
        match frame {
            AppFrame::Drag { bulk } => match channel {
                Some(channel) => self
                    .0
                    .drag_drop()
                    .receive(channel, data, bulk)
                    .map_err(|error| ("native drag", error)),
                None => Ok(()),
            },
            AppFrame::Diagnostics => self
                .0
                .diagnostics()
                .receive(data)
                .map(drop)
                .map_err(|error| ("diagnostics", error)),
            AppFrame::Clipboard => receive_clipboard(&self.0, data),
        }
    }

    fn closed(&self, channel: Option<&Channel>) {
        if let Some(channel) = channel {
            self.0.drag_drop().close(channel);
        }
    }
}

/// The clipboard exchange of this connection: the viewer's, or the one
/// `dev clipboard` installed.
fn clipboard_of(stream_control: &StreamControlHandle) -> crate::features::clipboard::Clipboard {
    crate::features::clipboard::dev_exchange().unwrap_or_else(|| stream_control.clipboard().clone())
}

fn receive_clipboard(
    stream_control: &StreamControlHandle,
    data: &Bytes,
) -> Result<(), (&'static str, anyhow::Error)> {
    let clipboard = clipboard_of(stream_control);
    match clipboard.receive(data) {
        Ok(_) => Ok(()),
        Err(error) => {
            clipboard.protocol_error(error.to_string());
            Err(("clipboard", error))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::{file_transfer, port_mapping};
    use crate::protocol::host_event::encode_permissions;
    use farwing_net::nat;
    use farwing_protocol::caps;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn controller_routes_session_and_fct_to_the_same_transfer() -> Result<()> {
        let core = ConnectionCore::new(
            Default::default(),
            webrtc::interceptor::registry::Registry::new(),
            ConnectionCore::settings(false),
            Default::default(),
            nat::Config {
                aggressive_punching: false,
                port_mapping: false,
                discovery: Arc::new(nat::Discovery::new(|| None)),
            },
        )
        .await?;
        let channels = DataChannels::bind(
            &core,
            core.open_channels().await?,
            PerformanceMonitor::new(""),
            ConnectionMediaOptions::default().resolve(LocalDisplayInfo::FALLBACK)?,
        );
        let control = &channels.stream_control;
        let mapping = &channels.port_mapping;
        control.set_transport_connected(true);
        control.set_data_channel_open(label::CONTROL, true);
        let local = peer::decode_hello(&control.hello_request(None).unwrap())?.unwrap();
        assert!(local.hello.has(feature::FILES));
        let route = async |label: &str, data: Vec<u8>| {
            channels::route_message(label, &Bytes::from(data), control, mapping, &(), None).await;
        };
        let hello = peer::hello(&[peer::feature::FILES]);
        (channels.control_receiver)(0, &peer::hello_response(&hello, 1))?;
        let grants = vec![caps::FILES.to_owned(), caps::PORTS.to_owned()];
        route(label::SESSION, encode_permissions(grants.clone())).await;
        assert_eq!(control.granted(), Some(grants));
        let files = control.file_transfer();
        let transfer = files.register(CancellationToken::new())?;
        let credit = files.credit(&transfer).await? + 100;
        route(label::BULK, file_transfer::wire::flow(transfer.id, credit)).await;
        assert_eq!(files.credit(&transfer).await?, credit);

        // A port stream can have the same number as a file transfer.
        let (_port, mut received) = mapping.register(transfer.id, CancellationToken::new())?;
        route(label::TUNNEL, port_mapping::wire::encode_flow(transfer.id, credit + 1)).await;
        assert_eq!(files.credit(&transfer).await?, credit);
        let packet = Bytes::from_static(b"test");
        route(label::DGRAM, port_mapping::wire::encode_datagram(transfer.id, packet.clone())).await;
        assert!(matches!(received.try_recv()?, port_mapping::Inbound::Datagram(data) if data == packet));

        (channels.control_receiver)(0, &encode_permissions(vec![caps::PORTS.into()]))?;
        assert!(transfer.stopped());
        assert!(mapping.contains(transfer.id));
        channels.workers.close().await;
        core.close().await
    }
}
