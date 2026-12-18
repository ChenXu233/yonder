//! DIAGNOSTICS v2 session messages. The bundle itself travels on the bulk channel.
use crate::protocol::peer::{self, FrameType};
use anyhow::{Context, Result};
use prost::Message;

/// Push (host → controller): whether this participant may fetch a bundle.
/// Sent when the session channel opens and whenever it changes.
#[derive(Clone, PartialEq, Message)]
pub struct Status {
    #[prost(bool, tag = "1")]
    pub allowed: bool,
}
/// Request (controller → host): prepare a bundle and send it on `stream`
/// → [`Ready`], or `RESPONSE|ERROR`.
#[derive(Clone, PartialEq, Message)]
pub struct Request {
    #[prost(uint32, tag = "1")]
    pub stream: u32,
}
/// Push (host → controller) while the bundle is prepared.
#[derive(Clone, PartialEq, Message)]
pub struct Progress {
    #[prost(uint32, tag = "1")]
    pub stream: u32,
    /// The step's key ([`crate::diagnostics::bundle::Step::key`]); the
    /// receiver words it.
    #[prost(string, tag = "2")]
    pub stage: String,
    #[prost(uint64, tag = "3")]
    pub completed: u64,
    #[prost(uint64, tag = "4")]
    pub total: u64,
    /// `packing_logs`: which log (from 1), of how many.
    #[prost(uint32, tag = "5")]
    pub index: u32,
    #[prost(uint32, tag = "6")]
    pub count: u32,
}
/// Response to [`Request`]: the archive follows on the request's stream.
#[derive(Clone, PartialEq, Message)]
pub struct Ready {
    #[prost(uint64, tag = "1")]
    pub size: u64,
    /// Lowercase hex SHA-256 of the archive.
    #[prost(string, tag = "2")]
    pub sha256: String,
    #[prost(uint32, tag = "3")]
    pub logs: u32,
    #[prost(uint32, tag = "4")]
    pub warnings: u32,
}
/// Push (controller → host): stop preparing or sending `stream`.
#[derive(Clone, PartialEq, Message)]
pub struct Cancel {
    #[prost(uint32, tag = "1")]
    pub stream: u32,
}
/// Push (host → controller): the transfer of `stream` stopped after
/// [`Ready`] (read error, permission revoked).
#[derive(Clone, PartialEq, Message)]
pub struct Failed {
    #[prost(uint32, tag = "1")]
    pub stream: u32,
}
#[derive(Clone, PartialEq, prost::Oneof)]
pub enum Body {
    #[prost(message, tag = "1")]
    Status(Status),
    #[prost(message, tag = "2")]
    Request(Request),
    #[prost(message, tag = "3")]
    Progress(Progress),
    #[prost(message, tag = "4")]
    Ready(Ready),
    #[prost(message, tag = "5")]
    Cancel(Cancel),
    #[prost(message, tag = "6")]
    Failed(Failed),
}
#[derive(Clone, PartialEq, Message)]
struct DiagnosticsMessage {
    #[prost(oneof = "Body", tags = "1, 2, 3, 4, 5, 6")]
    body: Option<Body>,
}

pub fn frame(flags: u8, request_id: u32, body: Body) -> Vec<u8> {
    peer::framed(
        FrameType::Diagnostics,
        flags,
        request_id,
        &DiagnosticsMessage { body: Some(body) },
    )
}

/// A received `DIAGNOSTICS` message.
#[derive(Debug, PartialEq)]
pub enum Received {
    Push(Body),
    Request(u32, Body),
    Response(u32, Body),
    /// A refused request, with the error's code ([`farwing_protocol::peer::error_code`]).
    Failure(u32, String),
}

pub fn decode(bytes: &[u8]) -> Result<Option<Received>> {
    let Ok((header, body)) = peer::decode(bytes) else {
        return Ok(None);
    };
    if header.kind != FrameType::Diagnostics as u16 {
        return Ok(None);
    }
    if header.is_response() && header.is_error() {
        let error = farwing_protocol::peer::PeerError::decode(body)
            .context(crate::i18n::t().session.rdiag_error_reply_invalid)?;
        return Ok(Some(Received::Failure(header.request_id, error.code)));
    }
    let message = DiagnosticsMessage::decode(body)
        .context(crate::i18n::t().session.rdiag_message_invalid)?
        .body
        .context(crate::i18n::t().session.rdiag_message_empty)?;
    Ok(Some(match (header.request_id, header.is_response()) {
        (0, _) => Received::Push(message),
        (id, false) => Received::Request(id, message),
        (id, true) => Received::Response(id, message),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::peer::flags;

    #[test]
    fn messages_round_trip_and_ignore_other_frames() {
        let request = frame(0, 4, Body::Request(Request { stream: 9 }));
        // Keep the request and stream tags used by existing hosts.
        assert_eq!(peer::decode(&request).unwrap().1, &[0x12, 2, 0x08, 9]);
        assert_eq!(
            decode(&request).unwrap(),
            Some(Received::Request(4, Body::Request(Request { stream: 9 })))
        );
        let ready = Body::Ready(Ready {
            size: 10,
            sha256: "ab".repeat(32),
            logs: 2,
            warnings: 1,
        });
        assert_eq!(
            decode(&frame(flags::RESPONSE, 4, ready.clone())).unwrap(),
            Some(Received::Response(4, ready))
        );
        let refused = peer::error_response(FrameType::Diagnostics, 4, "forbidden", "no");
        assert_eq!(
            decode(&refused).unwrap(),
            Some(Received::Failure(4, "forbidden".into()))
        );
        let status = frame(0, 0, Body::Status(Status { allowed: true }));
        assert_eq!(
            decode(&status).unwrap(),
            Some(Received::Push(Body::Status(Status { allowed: true })))
        );
        assert!(peer::is_type(&status, &[FrameType::Diagnostics]));
        assert_eq!(decode(&peer::frame(FrameType::File, &[])).unwrap(), None);
    }
}
