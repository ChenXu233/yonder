//! Controller-side channel bindings, shared by every lease on the same connection.
use crate::diagnostics::performance::PerformanceMonitor;
use crate::features::stream_control::{NativeEndpoints, StreamControlHandle};
use crate::media::{ConnectionMediaOptions, ConnectionMediaProfile, LocalDisplayInfo, TransportChoice};
use crate::protocol::dispatch::{self, Controller};
use crate::protocol::peer::{self, channel as label, feature};
use crate::transport::rtc::{DataChannels, IceServer, NativePeer, SessionWorkers};
use anyhow::Result;
use bytes::Bytes;
use farwing_client_core::session::controller::senders;
use farwing_net::channel::Channel;
use farwing_net::fct::FctControl;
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
        let workers = SessionWorkers::new();
        let (stream_control, control_messages, echo_responses) =
            StreamControlHandle::new(profile, performance, NativeEndpoints::native(), controller_hello());
        let port_mapping = Arc::new(crate::features::port_mapping::Transport::default());
        for channel in &local_channels {
            if matches!(channel.label(), label::TUNNEL | label::DGRAM) {
                let channel = channel.clone();
                let mapping = Arc::clone(&port_mapping);
                workers.spawn(async move { mapping.bind(&channel).await });
            }
            stream_control.file_transfer().bind(channel);
            stream_control.drag_drop().bind(channel);
            stream_control.diagnostics().bind(channel);
            Self::install_handlers(
                channel,
                stream_control.clone(),
                core.control.clone(),
                Arc::clone(&port_mapping),
            );
        }
        let channel = |label: &str| {
            local_channels
                .iter()
                .find(|channel| channel.label() == label)
                .expect("the controller opens all Farwing data channels")
                .clone()
        };
        let control_channel = channel(label::CONTROL);
        let text_channel = channel(label::SESSION);
        let bulk_channel = channel(label::BULK);
        let clipboard = clipboard_of(&stream_control);
        let session_channel = text_channel.clone();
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
        workers.spawn(senders::send_remote_input(
            control_channel.clone(),
            core.control.clone(),
            (*stream_control).clone(),
        ));
        workers.spawn(senders::send_session_messages(
            text_channel,
            control_messages,
            (*stream_control).clone(),
        ));
        workers.spawn(senders::send_control_messages(
            control_channel,
            echo_responses,
            (*stream_control).clone(),
            core.control.clone(),
        ));
        let control = stream_control.clone();
        Self {
            _local_channels: local_channels,
            port_mapping,
            stream_control,
            control_receiver: Arc::new(move |_, bytes| control.handle_protocol_message(bytes)),
            workers,
        }
    }

    fn install_handlers(
        channel: &Channel,
        stream_control: StreamControlHandle,
        fct: FctControl,
        port_mapping: Arc<crate::features::port_mapping::Transport>,
    ) {
        let channel_label = channel.label().to_owned();
        let opened_channel = channel.downgrade();
        let open_stream_control = stream_control.clone();
        let open_kcp = fct.clone();
        let open_mapping = Arc::clone(&port_mapping);
        channel.on_open(Box::new(move || {
            open_mapping.wake();
            let label = channel_label.clone();
            let opened_channel = opened_channel.clone();
            let stream_control = open_stream_control.clone();
            let fct = open_kcp.clone();
            Box::pin(async move {
                let Some(opened_channel) = opened_channel.upgrade() else {
                    return;
                };
                tracing::info!(%label, stream_id = opened_channel.id(), "peer data channel opened");
                if matches!(label.as_str(), label::CONTROL | label::SESSION) {
                    stream_control.set_data_channel_open(&label, true);
                }
                if label == label::CONTROL {
                    fct.set_control_stream(opened_channel.id(), true);
                } else {
                    fct.bind_stream(opened_channel.id(), false);
                }
            })
        }));

        let label = channel.label().to_owned();
        let close_stream_control = stream_control.clone();
        let closed_channel = channel.downgrade();
        let close_mapping = Arc::clone(&port_mapping);
        channel.on_close(Box::new(move || {
            if matches!(label.as_str(), label::SESSION | label::BULK) {
                close_stream_control.file_transfer().close();
                if let Some(channel) = closed_channel.upgrade() {
                    close_stream_control.drag_drop().close(&channel);
                }
            }
            // Forwarded connections live on the tunnel and dgram channels.
            if matches!(label.as_str(), label::TUNNEL | label::DGRAM) {
                close_mapping.close();
            }
            let label = label.clone();
            let stream_control = close_stream_control.clone();
            let closed_channel = closed_channel.clone();
            let fct = fct.clone();
            Box::pin(async move {
                tracing::info!(%label, "peer data channel closed");
                if label == label::CONTROL
                    && let Some(channel) = closed_channel.upgrade()
                {
                    fct.set_control_stream(channel.id(), false);
                }
                if matches!(label.as_str(), label::CONTROL | label::SESSION) {
                    stream_control.set_data_channel_open(&label, false);
                }
            })
        }));

        let label = channel.label().to_owned();
        channel.on_error(Box::new(move |error| {
            let label = label.clone();
            Box::pin(async move {
                tracing::warn!(%label, %error, "peer data channel error");
            })
        }));

        let channel_label = channel.label().to_owned();
        let message_stream_control = stream_control;
        let drag_channel = channel.downgrade();
        channel.on_message(Box::new(move |message| {
            let drag_channel = drag_channel.clone();
            let mapping = Arc::clone(&port_mapping);
            let label = channel_label.clone();
            let stream_control = message_stream_control.clone();
            Box::pin(async move {
                route_message(
                    &label,
                    &message,
                    &stream_control,
                    &mapping,
                    drag_channel.upgrade(),
                )
                .await;
            })
        }));
    }
}

/// Route one received frame by its type. Channels only select delivery
/// quality; the frame header decides the owner.
async fn route_message(
    label: &str,
    data: &Bytes,
    stream_control: &StreamControlHandle,
    mapping: &Arc<crate::features::port_mapping::Transport>,
    channel: Option<Channel>,
) {
    let route = match dispatch::controller(label, data) {
        Ok(route) => route,
        Err(error) => {
            tracing::warn!(%label, %error, bytes = data.len(), "discarded data that is not a Farwing peer frame");
            return;
        }
    };
    let result = match route {
        Controller::Drag { bulk } => match channel {
            Some(channel) => stream_control
                .drag_drop()
                .receive(&channel, data, bulk)
                .map_err(|error| ("native drag", error)),
            None => Ok(()),
        },
        Controller::Port => mapping
            .receive(data)
            .map(drop)
            .map_err(|error| ("port mapping", error)),
        Controller::Datagram => mapping
            .receive_datagram(data)
            .map(drop)
            .map_err(|error| ("port mapping", error)),
        Controller::File => stream_control
            .file_transfer()
            .receive(data)
            .await
            .map(drop)
            .map_err(|error| ("file transfer", error)),
        Controller::Diagnostics => stream_control
            .diagnostics()
            .receive(data)
            .map(drop)
            .map_err(|error| ("diagnostics", error)),
        Controller::Clipboard => receive_clipboard(stream_control, data),
        Controller::Session => stream_control
            .handle_protocol_message(data)
            .map_err(|error| ("session", error)),
        Controller::UnknownStream(kind) => {
            tracing::debug!(kind, "ignored bulk stream without a controller owner");
            Ok(())
        }
        Controller::Unhandled(other) => {
            tracing::debug!(%label, kind = other.name(), "ignored peer frame without a controller consumer");
            Ok(())
        }
        Controller::UnknownFrame(kind) => {
            tracing::debug!(%label, kind, "ignored unknown peer frame type");
            Ok(())
        }
    };
    if let Err((owner, error)) = result {
        tracing::warn!(%label, owner, %error, bytes = data.len(), "invalid peer frame");
    }
    tracing::trace!(%label, bytes = data.len(), "peer frame received");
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
            route_message(label, &Bytes::from(data), control, mapping, None).await;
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
