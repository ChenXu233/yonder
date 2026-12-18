//! A receiving controller and a publisher exchange CONTROL over FCT and
//! SESSION over the negotiated reliable data channel.
use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
use farwing_client_core::diagnostics::remote::{
    Controller,
    wire::{Body, Ready, Received, Request, Status, decode, frame},
};
use farwing_client_core::features::stream_control::{
    controller::viewer::ViewerControl,
    wire::{self, SessionBody},
};
use farwing_client_core::protocol::peer::{self, FrameType, channel, flags};
use farwing_client_core::session::controller::video::preferred_track;
use farwing_client_core::transport::transfer::{self, Chunk};
use farwing_net::{
    channel::Channel,
    fct::{ControlReceiver, FctControl},
    rtc::{
        ConnectionCore,
        controller::{ControllerPeer, PeerState},
    },
};
use sha2::{Digest, Sha256};
use std::{fs, sync::Arc, time::Duration};
use tokio::sync::mpsc;

enum Event {
    Open(Channel),
    Connected,
    Session(Bytes),
}

pub struct Endpoint {
    pub receiver: ControlReceiver,
    fct: FctControl,
    hellos: mpsc::UnboundedReceiver<(u16, Bytes)>,
    events: mpsc::UnboundedReceiver<Event>,
}

impl Endpoint {
    fn new(core: &ConnectionCore) -> (Self, mpsc::UnboundedSender<Event>) {
        let (tx, events) = mpsc::unbounded_channel();
        let (control, hellos) = mpsc::unbounded_channel();
        let receiver: ControlReceiver = Arc::new(move |id, data| {
            let _ = control.send((id, Bytes::copy_from_slice(data)));
            Ok(())
        });
        (
            Self {
                receiver,
                fct: core.control.clone(),
                events,
                hellos,
            },
            tx,
        )
    }

    async fn next(&mut self) -> Result<Event> {
        self.events.recv().await.context("channel closed")
    }

    async fn open(
        &mut self,
        mut viewer: Option<&mut ViewerControl>,
    ) -> Result<(Channel, Channel, Channel)> {
        let mut control = None;
        let mut session = None;
        let mut bulk = None;
        while control.is_none()
            || session.is_none()
            || bulk.is_none()
            || viewer.as_ref().is_some_and(|v| !v.transport_connected())
        {
            match self.next().await? {
                Event::Connected => viewer.as_mut().unwrap().set_transport_connected(true),
                Event::Open(ch) => {
                    if let Some(viewer) = &mut viewer {
                        viewer.set_channel_open(ch.label(), true);
                    }
                    if ch.label() == channel::CONTROL {
                        self.fct.set_control_stream(ch.id(), true);
                        control = Some(ch);
                    } else if ch.label() == channel::SESSION {
                        session = Some(ch);
                    } else {
                        bulk = Some(ch);
                    }
                }
                _ => bail!("unexpected application frame before channels opened"),
            }
        }
        ensure!(self.fct.is_negotiated(), "expected negotiated FCT");
        Ok((control.unwrap(), session.unwrap(), bulk.unwrap()))
    }

    async fn hello(&mut self, ch: &Channel) -> Result<peer::ReceivedHello> {
        let (id, bytes) = self.hellos.recv().await.context("expected FCT HELLO")?;
        assert_eq!(id, ch.id());
        peer::decode_hello(&bytes)?.context("missing peer HELLO")
    }

    async fn session(&mut self) -> Result<wire::Received> {
        let Event::Session(bytes) = self.next().await? else {
            bail!("expected SESSION message")
        };
        wire::decode(&bytes)?.context("missing SESSION frame")
    }
}

fn observe(ch: &Channel, events: &mpsc::UnboundedSender<Event>) {
    if ch.label() == channel::SESSION {
        let tx = events.clone();
        ch.on_message(Box::new(move |data| {
            let _ = tx.send(Event::Session(data));
            Box::pin(async {})
        }));
    } else if !matches!(ch.label(), channel::CONTROL | channel::BULK) {
        return;
    }
    let tx = events.clone();
    let opened = ch.downgrade();
    ch.on_open(Box::new(move || {
        if let Some(ch) = opened.upgrade() {
            let _ = tx.send(Event::Open(ch));
        }
        Box::pin(async {})
    }));
}

pub fn host_channels(core: &ConnectionCore) -> Endpoint {
    let (endpoint, tx) = Endpoint::new(core);
    core.on_channel(Box::new(move |ch| {
        observe(&ch, &tx);
        Box::pin(async {})
    }));
    endpoint
}

pub fn controller_channels(peer: &ControllerPeer, channels: &[Channel]) -> Endpoint {
    let (endpoint, tx) = Endpoint::new(peer.core());
    for ch in channels {
        observe(ch, &tx);
    }
    peer.on_state(move |state| {
        if state == PeerState::Connected {
            let _ = tx.send(Event::Connected);
        }
    });
    endpoint
}

pub async fn start_viewing(viewer: Endpoint, host: Endpoint) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(10), exchange(viewer, host))
        .await
        .context("timed out opening viewer channels or requesting capture")?
}

async fn exchange(viewer: Endpoint, host: Endpoint) -> Result<()> {
    tokio::try_join!(request_viewing(viewer), accept_viewing(host, &[]))?;
    Ok(())
}

async fn request_viewing(mut viewer: Endpoint) -> Result<()> {
    let mut control = ViewerControl::new(peer::hello(&[]));
    let (viewer_control, viewer_session, _) = viewer.open(Some(&mut control)).await?;
    let hello = control.hello_request(None).context("HELLO unavailable")?;
    let request = peer::decode_hello(&hello)?.context("invalid HELLO")?;
    viewer.fct.send_control(&viewer_control, hello).await?;
    let answer = viewer.hello(&viewer_control).await?;
    assert!(answer.response && answer.request_id == request.request_id);
    assert!(control.receive_hello(answer).is_none());
    assert!(control.handshake.status().ready());

    let Some(SessionBody::Displays(list)) = viewer.session().await?.body else {
        bail!("expected display list")
    };
    control.apply_displays(list);
    let id = control.first_screen().context("no desktop available")?;
    let (sequence, request) = control.capture(id, true)?;
    viewer_session.send_all([request.into()], || true).await?;
    let response = viewer.session().await?;
    assert!(response.response && response.sequence() == sequence);
    let Some(SessionBody::Displays(list)) = response.body else {
        bail!("missing capture response")
    };
    control.apply_displays(list);
    assert_eq!(preferred_track(&control.screens, Some(id), None), Some(0));
    Ok(())
}

/// The host serves both the standalone viewer control and the full controller.
pub async fn accept_viewing(mut host: Endpoint, features: &[&str]) -> Result<HostSession> {
    let (host_control, host_session, bulk) = host.open(None).await?;
    let request = host.hello(&host_control).await?;
    let hello = peer::hello(features);
    assert!(!request.response);
    assert_eq!(request.hello.features, hello.features);
    let reply = peer::hello_response(&hello, request.request_id);
    host.fct.send_control(&host_control, reply).await?;

    let displays = |revision, track| {
        SessionBody::Displays(wire::Displays {
            revision,
            active: 7,
            displays: vec![wire::Display {
                id: 7,
                width: 1280,
                height: 720,
                primary: true,
                track,
                ..Default::default()
            }],
        })
    };
    host_session
        .send_all([wire::push(displays(1, -1)).into()], || true)
        .await?;
    let capture = loop {
        let received = host.session().await?;
        assert!(!received.response);
        if !matches!(received.body, Some(SessionBody::StreamRequest(_))) {
            break received;
        }
        let reply = wire::answer(received.request_id, Ok(()));
        host_session.send_all([reply.into()], || true).await?;
    };
    assert_ne!(capture.request_id, 0);
    assert!(matches!(
        capture.body,
        Some(SessionBody::Capture(wire::CaptureControl {
            screen_id: 7,
            start: true,
            ..
        }))
    ));
    let reply = wire::response(capture.request_id, displays(2, 0));
    host_session.send_all([reply.into()], || true).await?;
    Ok(HostSession {
        host,
        session: host_session,
        bulk,
    })
}

pub struct HostSession {
    host: Endpoint,
    session: Channel,
    bulk: Channel,
}

impl HostSession {
    pub async fn check_diagnostics(mut self, controller: &Controller) -> Result<()> {
        let dir = std::env::temp_dir().join(format!("farwing-diag-{}", uuid::Uuid::new_v4()));
        let mut poll = tokio::time::interval(Duration::from_millis(5));
        let denied = frame(0, 0, Body::Status(Status { allowed: false }));
        self.session.send_all([denied.into()], || true).await?;
        while !controller.snapshot().supported {
            poll.tick().await;
        }
        assert!(controller.start(dir.clone()).is_err());
        assert!(!dir.exists());

        let status = frame(0, 0, Body::Status(Status { allowed: true }));
        self.session.send_all([status.into()], || true).await?;
        while !controller.snapshot().allowed {
            poll.tick().await;
        }
        let data = Bytes::from_static(b"test diagnostic bundle");
        for valid in [true, false] {
            controller.start(dir.clone())?;
            let (id, stream) = self.diagnostic_request().await?;
            let chunk = Chunk {
                stream,
                kind: transfer::kind::DIAGNOSTICS,
                data: data.clone(),
                last: true,
                ..Default::default()
            };
            let packet = peer::message(FrameType::Transfer, &chunk);
            self.bulk.send_all([packet.into()], || true).await?;
            // Make BULK overtake Ready deterministically, without relying on network timing.
            while controller.snapshot().progress.completed != data.len() as u64 {
                poll.tick().await;
            }
            let ready = Ready {
                size: data.len() as u64,
                sha256: if valid {
                    format!("{:x}", Sha256::digest(&data))
                } else {
                    "00".repeat(32)
                },
                logs: 1,
                warnings: 2,
            };
            let reply = frame(flags::RESPONSE, id, Body::Ready(ready));
            self.session.send_all([reply.into()], || true).await?;
            while controller.snapshot().busy {
                poll.tick().await;
            }
            let result = controller.snapshot();
            if valid {
                let path = result.path.context("missing verified bundle")?;
                assert_eq!(path.parent(), Some(dir.as_path()));
                assert_eq!(path.extension().unwrap(), "zip");
                assert_eq!(fs::read(&path)?, data.as_ref());
                assert_eq!(result.warnings, 2);
                fs::remove_file(path)?;
            } else {
                assert!(result.path.is_none());
                assert_eq!(
                    result.error.as_deref(),
                    Some(farwing_client_core::i18n::t().session.rdiag_checksum_failed)
                );
            }
            assert_eq!(fs::read_dir(&dir)?.count(), 0);
        }
        controller.start(dir.clone())?;
        let (_, stream) = self.diagnostic_request().await?;
        controller.cancel();
        loop {
            if let Event::Session(bytes) = self.host.next().await?
                && let Some(Received::Push(Body::Cancel(cancel))) = decode(&bytes)?
                && cancel.stream == stream
            {
                break;
            }
        }
        while controller.snapshot().busy {
            poll.tick().await;
        }
        assert!(controller.snapshot().path.is_none());
        fs::remove_dir(dir)?;
        Ok(())
    }

    async fn diagnostic_request(&mut self) -> Result<(u32, u32)> {
        loop {
            if let Event::Session(bytes) = self.host.next().await?
                && let Some(Received::Request(id, Body::Request(Request { stream }))) =
                    decode(&bytes)?
            {
                return Ok((id, stream));
            }
        }
    }
}
