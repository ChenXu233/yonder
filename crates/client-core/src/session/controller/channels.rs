//! A controller's data channels: which feature receives what, and the
//! senders. The stream controls, file transfer, port forwarding, clipboard
//! and remote diagnostics are bound here. Application features such as
//! drag and drop join through [`ChannelFeatures`].
use super::senders;
use crate::features::clipboard;
use crate::features::port_mapping::transport::Transport as PortMapping;
use crate::features::stream_control::controller::handle::{
    OutgoingControlMessage, StreamControlHandle,
};
use crate::protocol::dispatch::{self, Controller};
use crate::protocol::peer::channel as label;
use crate::transport::outbox;
use bytes::Bytes;
use farwing_net::channel::Channel;
use farwing_net::fct::{ControlReceiver, FctControl};
use farwing_net::rtc::{ConnectionCore, SessionWorkers};
use std::sync::Arc;
use tokio::sync::mpsc;

/// A frame for one of the application's own features.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppFrame {
    Drag { bulk: bool },
}

/// A refused frame: the feature it was for, and why.
pub type Refusal = (&'static str, anyhow::Error);

/// The features an application adds to a session's channels.
pub trait ChannelFeatures: Send + Sync + 'static {
    /// A channel of the session, before it opens.
    fn bind(&self, _channel: &Channel) {}
    /// A received frame; `channel` is the one it came on, while it lives.
    fn receive(
        &self,
        _frame: AppFrame,
        _data: &Bytes,
        _channel: Option<&Channel>,
    ) -> Result<(), Refusal> {
        Ok(())
    }
    /// The session or the bulk channel closed.
    fn closed(&self, _channel: Option<&Channel>) {}
}

/// No features of its own: frames for them are dropped.
impl ChannelFeatures for () {}

/// The bound channels of a session.
pub struct SessionChannels {
    pub port_mapping: Arc<PortMapping>,
    pub channels: Vec<Channel>,
    pub stream_control: StreamControlHandle,
    pub control_receiver: ControlReceiver,
    pub workers: Arc<SessionWorkers>,
}

/// Bind the channels this controller opened to the features and start the
/// senders. `control_messages` and `echo_responses` are what
/// `StreamControlHandle::new` returned beside `stream_control`.
pub fn bind(
    core: &ConnectionCore,
    channels: Vec<Channel>,
    stream_control: StreamControlHandle,
    control_messages: mpsc::UnboundedReceiver<OutgoingControlMessage>,
    echo_responses: mpsc::UnboundedReceiver<Vec<u8>>,
    features: Arc<dyn ChannelFeatures>,
) -> SessionChannels {
    let workers = SessionWorkers::new();
    let port_mapping = Arc::new(PortMapping::default());
    for channel in &channels {
        if matches!(channel.label(), label::TUNNEL | label::DGRAM) {
            let channel = channel.clone();
            let mapping = Arc::clone(&port_mapping);
            workers.spawn(async move { mapping.bind(&channel).await });
        }
        stream_control.file_transfer().bind(channel);
        features.bind(channel);
        stream_control.diagnostics().bind(channel);
        install_handlers(
            channel,
            stream_control.clone(),
            core.control.clone(),
            Arc::clone(&port_mapping),
            Arc::clone(&features),
        );
    }
    let channel = |label: &str| {
        channels
            .iter()
            .find(|channel| channel.label() == label)
            .expect("the controller opens all Farwing data channels")
            .clone()
    };
    let control_channel = channel(label::CONTROL);
    let text_channel = channel(label::SESSION);
    if let Some(exchange) = stream_control.clipboard().exchange() {
        let session = text_channel.clone();
        let bulk = channel(label::BULK);
        workers.spawn(exchange.clone().sender(move |epoch, data| {
            let is_bulk = clipboard::is_bulk(&data);
            let channel = if is_bulk {
                bulk.clone()
            } else {
                session.clone()
            };
            let owner = exchange.clone();
            let frame = Bytes::from(data);
            async move {
                if is_bulk {
                    outbox::send_while(&channel, frame, || owner.delivery_allowed(epoch)).await
                } else {
                    outbox::send(&channel, frame).await
                }
            }
        }));
    }
    workers.spawn(senders::send_remote_input(
        control_channel.clone(),
        core.control.clone(),
        stream_control.clone(),
    ));
    workers.spawn(senders::send_session_messages(
        text_channel,
        control_messages,
        stream_control.clone(),
    ));
    workers.spawn(senders::send_control_messages(
        control_channel,
        echo_responses,
        stream_control.clone(),
        core.control.clone(),
    ));
    let control = stream_control.clone();
    SessionChannels {
        channels,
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
    port_mapping: Arc<PortMapping>,
    features: Arc<dyn ChannelFeatures>,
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
            if matches!(label.as_str(), label::SESSION | label::BULK) {
                stream_control.file_transfer().wake();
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
    let close_features = Arc::clone(&features);
    channel.on_close(Box::new(move || {
        if matches!(label.as_str(), label::SESSION | label::BULK) {
            close_stream_control.file_transfer().close();
            close_features.closed(closed_channel.upgrade().as_ref());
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
    let message_channel = channel.downgrade();
    channel.on_message(Box::new(move |message| {
        let message_channel = message_channel.clone();
        let mapping = Arc::clone(&port_mapping);
        let label = channel_label.clone();
        let stream_control = message_stream_control.clone();
        let features = Arc::clone(&features);
        Box::pin(async move {
            route_message(
                &label,
                &message,
                &stream_control,
                &mapping,
                features.as_ref(),
                message_channel.upgrade(),
            )
            .await;
        })
    }));
}

/// Route one received frame by its type. Channels only select delivery
/// quality; the frame header decides the owner.
pub async fn route_message(
    label: &str,
    data: &Bytes,
    stream_control: &StreamControlHandle,
    mapping: &Arc<PortMapping>,
    features: &dyn ChannelFeatures,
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
        Controller::Drag { bulk } => {
            features.receive(AppFrame::Drag { bulk }, data, channel.as_ref())
        }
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
        Controller::Clipboard => match stream_control.clipboard().exchange() {
            Some(exchange) => exchange.receive(data).map(drop).map_err(|error| {
                exchange.protocol_error(error.to_string());
                ("clipboard", error)
            }),
            None => Ok(()),
        },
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

#[cfg(test)]
#[tokio::test]
async fn clipboard_offers_and_errors_route_without_app_features() -> anyhow::Result<()> {
    use crate::diagnostics::performance::PerformanceMonitor;
    use crate::features::clipboard::{memory::MemoryClipboard, wire};
    use crate::features::stream_control::controller::handle::ControlEndpoints;
    use crate::media::{ConnectionMediaOptions, LocalDisplayInfo};
    use crate::protocol::peer;
    use crate::transport::transfer::kind;
    use std::time::Duration;

    let memory = MemoryClipboard::new(kind::CLIPBOARD);
    let mut endpoints = ControlEndpoints::watching();
    endpoints.clipboard = Arc::new((*memory).clone());
    let (control, _, _) = StreamControlHandle::new(
        ConnectionMediaOptions::default().resolve(LocalDisplayInfo::FALLBACK)?,
        PerformanceMonitor::new(""),
        endpoints,
        peer::hello(&[peer::feature::CLIPBOARD]),
    );
    let mapping = Arc::new(PortMapping::default());
    let offer = async |format: wire::Format| {
        let frame = wire::push(wire::Body::Offer(wire::Offer {
            offer: 42,
            formats: vec![format],
        }));
        route_message(label::SESSION, &frame.into(), &control, &mapping, &(), None).await;
    };
    let text = wire::Format {
        id: 13,
        name: String::new(),
    };
    offer(text.clone()).await;
    assert_eq!(
        memory.memory_wait_offer(0, Duration::ZERO)?,
        (42, vec![text])
    );
    offer(wire::Format {
        id: 0,
        name: "x".repeat(1025),
    })
    .await;
    assert_eq!(
        memory.snapshot().error.as_deref(),
        Some(crate::i18n::t().features.clipboard_invalid_formats)
    );
    Ok(())
}
