//! A non-resumable chat WebSocket. Each new ticket supplies a fresh snapshot
//! before the caller consumes chat, voice and call pushes on the same socket.
use crate::ws;
use anyhow::{Context, Result};
use farwing_protocol::chat::{Snapshot, types as chat};
use farwing_protocol::realtime::{Envelope, Hello, Ping, close, types};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use tokio_util::sync::CancellationToken;

#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    /// Another chat connection took over this device. Wait for an explicit takeover.
    Superseded,
    Retry,
}

pub struct Connection<S = ws::Socket> {
    socket: S,
    limit: Duration,
}

/// Read the device's idle state at the time of the chat greeting.
pub async fn connect(
    endpoint: &str,
    ticket: &str,
    tls: Arc<rustls::ClientConfig>,
    idle: impl FnOnce() -> bool,
) -> Result<(Connection, Snapshot)> {
    let request = ws::realtime_request(endpoint, None, ticket)?;
    let socket = ws::connect_socket(request, tls).await?;
    Connection::handshake(socket, idle).await
}

fn text(envelope: Envelope) -> Message {
    Message::Text(envelope.encode().into())
}

impl<S: AsyncRead + AsyncWrite + Unpin> Connection<WebSocketStream<S>> {
    async fn handshake(
        mut socket: WebSocketStream<S>,
        idle: impl FnOnce() -> bool,
    ) -> Result<(Self, Snapshot)> {
        let hello: Hello = Self::wait_for(&mut socket, Duration::from_secs(10), |env| {
            env.kind == types::HELLO
        })
        .await?;
        let request = Envelope::new(chat::HELLO, json!({"idle": idle()})).with_id("h");
        socket.send(text(request)).await?;
        let snapshot = Self::wait_for(&mut socket, Duration::from_secs(15), |env| {
            env.kind == types::ACK && env.re.as_deref() == Some("h")
        })
        .await?;
        let limit =
            Duration::from_millis(u64::from(hello.heartbeat_ms) + u64::from(hello.idle_timeout_ms))
                .max(Duration::from_secs(10));
        Ok((Self { socket, limit }, snapshot))
    }

    async fn wait_for<T: serde::de::DeserializeOwned>(
        socket: &mut WebSocketStream<S>,
        wait: Duration,
        expected: impl Fn(&Envelope) -> bool,
    ) -> Result<T> {
        loop {
            let message = timeout(wait, socket.next()).await?.context("closed")??;
            if let Message::Text(data) = message
                && let Ok(env) = Envelope::decode(&data)
                && expected(&env)
            {
                return Ok(env.body()?);
            }
        }
    }

    /// The caller retains its outbound queue across reconnects and handles
    /// each push in wire order.
    pub async fn run(
        self,
        stop: &CancellationToken,
        outgoing: &mut mpsc::UnboundedReceiver<Envelope>,
        mut push: impl FnMut(Envelope),
    ) -> Result<Ended> {
        let (mut sink, mut stream) = self.socket.split();
        loop {
            tokio::select! {
                _ = stop.cancelled() => {
                    let _ = sink.send(text(Envelope::new(types::BYE, json!({})))).await;
                    let _ = sink.close().await;
                    return Ok(Ended::Retry);
                }
                env = outgoing.recv() => {
                    let Some(env) = env else { return Ok(Ended::Retry) };
                    sink.send(text(env)).await?;
                }
                frame = timeout(self.limit, stream.next()) => {
                    let Ok(Some(frame)) = frame else { return Ok(Ended::Retry) };
                    match frame? {
                        Message::Text(data) => {
                            let Ok(env) = Envelope::decode(&data) else { continue };
                            match env.kind.as_str() {
                                types::PING => {
                                    let t = env.data.get("t").and_then(|t| t.as_i64()).unwrap_or(0);
                                    sink.send(text(Envelope::new(types::PONG, Ping { t }))).await?;
                                }
                                types::PONG | types::ACK | types::ERROR => {}
                                _ => push(env),
                            }
                        }
                        Message::Close(frame) => {
                            let code = frame.map(|f| u16::from(f.code));
                            tracing::info!(?code, "chat connection closed");
                            return Ok(match code {
                                Some(close::SUPERSEDED) => Ended::Superseded,
                                _ => Ended::Retry,
                            });
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farwing_protocol::chat::Status;
    use tokio::io::DuplexStream;
    use tokio_tungstenite::tungstenite::protocol::CloseFrame;
    use tokio_tungstenite::{accept_async, client_async};

    type Socket = WebSocketStream<DuplexStream>;

    async fn read(socket: &mut Socket) -> Result<Envelope> {
        let Message::Text(body) = socket.next().await.context("expected chat frame")?? else {
            anyhow::bail!("expected text")
        };
        Ok(Envelope::decode(&body)?)
    }

    async fn pair() -> Result<(Connection<Socket>, Socket)> {
        let (client, server) = tokio::io::duplex(8192);
        let request = ws::realtime_request("ws://localhost/chat", None, "ticket")?;
        let ((client, _), mut server) =
            tokio::try_join!(client_async(request, client), accept_async(server))?;
        let greet = async {
            server
                .send(text(Envelope::new(
                    types::HELLO,
                    json!({
                        "resume_token": "", "heartbeat_ms": 5000, "idle_timeout_ms": 15000,
                    }),
                )))
                .await?;
            let hello = read(&mut server).await?;
            assert_eq!(hello.kind, chat::HELLO);
            assert_eq!(hello.id.as_deref(), Some("h"));
            assert_eq!(hello.data, json!({"idle": true}));
            server
                .send(text(Envelope::ack("other", Snapshot::default())))
                .await?;
            server
                .send(text(Envelope::ack(
                    "h",
                    Snapshot {
                        status: Status::Idle,
                        ..Default::default()
                    },
                )))
                .await?;
            Ok::<_, anyhow::Error>(())
        };
        let ((socket, snapshot), ()) =
            tokio::try_join!(Connection::handshake(client, || true), greet)?;
        assert_eq!(snapshot.status, Status::Idle);
        assert_eq!(socket.limit, Duration::from_secs(20));
        Ok((socket, server))
    }

    #[tokio::test]
    async fn pushes_keep_their_order_and_only_supersession_stops_reconnection() -> Result<()> {
        for (code, expected) in [
            (close::SUPERSEDED, Ended::Superseded),
            (close::NORMAL, Ended::Retry),
        ] {
            let (socket, mut server) = pair().await?;
            let stop = CancellationToken::new();
            let (tx, mut rx) = mpsc::unbounded_channel();
            tx.send(Envelope::new(chat::TYPING, json!({"channel_id": "7"})))?;
            let mut pushes = Vec::new();
            let drive = socket.run(&stop, &mut rx, |env| pushes.push(env.kind));
            let remote = async {
                assert_eq!(read(&mut server).await?.kind, chat::TYPING);
                server
                    .send(text(Envelope::new(types::PING, Ping { t: 123 })))
                    .await?;
                let pong = read(&mut server).await?;
                assert_eq!(pong.kind, types::PONG);
                assert_eq!(pong.body::<Ping>()?.t, 123);
                for kind in [
                    types::PONG,
                    types::ACK,
                    types::ERROR,
                    chat::VOICE_STATE,
                    chat::MESSAGE,
                ] {
                    server.send(text(Envelope::new(kind, json!({})))).await?;
                }
                server
                    .close(Some(CloseFrame {
                        code: code.into(),
                        reason: "".into(),
                    }))
                    .await?;
                Ok::<_, anyhow::Error>(())
            };
            let (ended, ()) = timeout(Duration::from_secs(3), async {
                tokio::try_join!(drive, remote)
            })
            .await??;
            assert_eq!(ended, expected);
            assert_eq!(pushes, [chat::VOICE_STATE, chat::MESSAGE]);
        }
        Ok(())
    }

    #[tokio::test]
    async fn stopping_sends_bye_before_the_websocket_close() -> Result<()> {
        let (socket, mut server) = pair().await?;
        let stop = CancellationToken::new();
        let (_tx, mut rx) = mpsc::unbounded_channel();
        stop.cancel();
        let ended = timeout(Duration::from_secs(3), socket.run(&stop, &mut rx, |_| {})).await??;
        assert_eq!(ended, Ended::Retry);
        assert_eq!(read(&mut server).await?.kind, types::BYE);
        assert!(matches!(server.next().await, Some(Ok(Message::Close(_)))));
        Ok(())
    }
}
