//! Sending-side business protocol; deliberately separate from viewer consumers.
use super::wire::{SessionBody, microphone_state};
use crate::protocol::peer::{self, feature};
use anyhow::Result;

/// A `MicrophonePolicy` request of the controller.
pub struct MicrophonePolicy {
    pub enabled: bool,
    request_id: u32,
}
pub fn microphone_policy(bytes: &[u8]) -> Result<Option<MicrophonePolicy>> {
    let Some(received) = super::wire::decode(bytes)? else {
        return Ok(None);
    };
    let Some(SessionBody::MicrophonePolicy(policy)) = received.body else {
        return Ok(None);
    };
    anyhow::ensure!(received.request_id != 0, "麦克风请求缺少标识");
    Ok(Some(MicrophonePolicy {
        enabled: policy.enabled,
        request_id: received.request_id,
    }))
}
impl MicrophonePolicy {
    /// The answer: carried out, or the refusal's code and reason.
    pub fn response(&self, result: std::result::Result<(), (&str, &str)>) -> Vec<u8> {
        super::wire::answer(self.request_id, result)
    }
}

/// A `ControlTurn` request of the controller.
pub struct ControlTurn {
    pub take: bool,
    pub automatic: bool,
    pub ask: bool,
    request_id: u32,
}
pub fn control_turn(bytes: &[u8]) -> Result<Option<ControlTurn>> {
    let Some(received) = super::wire::decode(bytes)? else {
        return Ok(None);
    };
    let Some(SessionBody::ControlTurn(request)) = received.body else {
        return Ok(None);
    };
    anyhow::ensure!(received.request_id != 0, "控制权请求缺少标识");
    Ok(Some(ControlTurn {
        take: request.take,
        automatic: request.automatic,
        ask: request.ask,
        request_id: received.request_id,
    }))
}
impl ControlTurn {
    /// The answer: carried out (taken or given back), or the refusal's code
    /// and reason.
    pub fn response(&self, result: std::result::Result<(), (&str, &str)>) -> Vec<u8> {
        super::wire::answer(self.request_id, result)
    }
}

/// Host virtual microphone state (one of [`microphone_state`]).
pub fn microphone_event(state: i32) -> Vec<u8> {
    debug_assert!(matches!(
        state,
        microphone_state::ACTIVE | microphone_state::INACTIVE | microphone_state::RESTART
    ));
    super::wire::push(SessionBody::Microphone(super::wire::MicrophoneState {
        state,
    }))
}

/// `HOST_EVENT` announcing a locally confirmed update of this host.
pub fn update_started() -> Vec<u8> {
    crate::protocol::host_event::encode(crate::protocol::host_event::kind::UPDATING, "")
}

pub use crate::session::host::ConnectOptions;

/// Clipboard support of a peer: 0 none, 1 text and images, 2 also files.
fn clipboard_level(features: &peer::Hello) -> i32 {
    if features.has(feature::CLIPBOARD_FILES) {
        2
    } else if features.has(feature::CLIPBOARD) {
        1
    } else {
        0
    }
}

#[derive(Default)]
pub struct Received {
    pub messages: Vec<Vec<u8>>,
    pub handshake_complete: bool,
    pub handshake_request: bool,
    pub cursor_color: Option<u32>,
    pub refresh_state: bool,
    pub clipboard: Option<i32>,
    pub files: Option<crate::features::file_transfer::host::Capabilities>,
    pub media_active: Option<bool>,
}
impl From<Vec<Vec<u8>>> for Received {
    fn from(messages: Vec<Vec<u8>>) -> Self {
        Self {
            messages,
            ..Default::default()
        }
    }
}
pub use crate::media::publish::encoder::{config_of, configure, valid};

/// Host side of the peer `HELLO` on a control or session channel.
pub fn receive(bytes: &[u8], host_hello: impl FnOnce() -> peer::Hello) -> Result<Received> {
    let Some(received) = peer::decode_hello(bytes)? else {
        return Ok(Received::default());
    };
    let hello = &received.hello;
    tracing::debug!(
        response = received.response,
        peer_version = %hello.client_version,
        "host peer HELLO received"
    );
    Ok(Received {
        handshake_complete: received.response,
        handshake_request: !received.response,
        cursor_color: hello.profile.as_ref().map(|profile| profile.color),
        messages: if received.response {
            Vec::new()
        } else {
            vec![peer::hello_response(&host_hello(), received.request_id)]
        },
        clipboard: Some(clipboard_level(hello)),
        files: Some(
            crate::features::file_transfer::host::Capabilities::from_feature(
                hello.has(feature::FILES),
            ),
        ),
        ..Default::default()
    })
}

/// Whether this host accepts files on the clipboard.
pub fn clipboard_permission(enabled: bool) -> Vec<u8> {
    super::wire::push(SessionBody::ClipboardFiles(
        super::wire::ClipboardPermission { enabled },
    ))
}
