//! `server.changed` on the presence connection: the server's address or
//! certificate changed. The saved setting follows once the new address
//! answers; credentials stay bound to the server. An installation that was
//! away follows the realtime endpoint the server hands out instead.
use crate::account::{
    api::{RealtimeTicket, ServerApi},
    server::ServerConfig,
};
use anyhow::Result;
use farwing_protocol::realtime::{Envelope, ServerChanged, types};
use std::time::Duration;

/// Tries of the new address (DNS or a port mapping may need a moment).
const TRIES: u32 = 6;
const TRY_AGAIN: Duration = Duration::from_secs(10);

/// Access to the server setting of the active profile. A process override must
/// never alter the saved server.
#[derive(Clone, Copy)]
pub struct ServerUpdates {
    pub load: fn() -> Result<Option<ServerConfig>>,
    pub save: fn(&ServerConfig) -> Result<()>,
    pub overridden: fn() -> bool,
}

impl ServerUpdates {
    /// Handle `push` if it is `server.changed`.
    pub fn push(self, push: &Envelope) -> bool {
        if push.kind != types::SERVER_CHANGED {
            return false;
        }
        match push.body::<ServerChanged>() {
            Ok(changed) => {
                tokio::spawn(async move {
                    match self.follow(&changed, TRIES).await {
                        Ok(Some(server)) => tracing::info!(
                            url = server.origin(),
                            pinned = server.pinned_fingerprint().is_some(),
                            "server setting follows the server"
                        ),
                        Ok(None) => {
                            tracing::debug!(url = %changed.url, "server change does not concern this setting")
                        }
                        Err(error) => {
                            tracing::warn!(url = %changed.url, error = %format!("{error:#}"),
                        "server setting not changed")
                        }
                    }
                });
            }
            Err(_) => tracing::warn!("discarded malformed server push"),
        }
        true
    }

    /// The realtime endpoint `ticket` (from the saved server `server`) names
    /// another host: the server's public address changed while this
    /// installation was away. The setting follows once the new address
    /// answers.
    pub async fn follow_endpoint(
        &self,
        server: &ServerConfig,
        ticket: &RealtimeTicket,
    ) -> Option<ServerConfig> {
        let endpoint = url::Url::parse(ticket.endpoints().first()?).ok()?;
        if server.accepts_endpoint(&endpoint) {
            return None;
        }
        let host = endpoint.host_str()?;
        let url = match endpoint.port() {
            Some(port) => format!("https://{host}:{port}"),
            None => format!("https://{host}"),
        };
        let changed = ServerChanged {
            url,
            previous: server.origin().to_owned(),
            sha256: None,
        };
        match self.follow(&changed, 1).await {
            Ok(Some(next)) => {
                tracing::info!(
                    url = next.origin(),
                    "server setting follows the server's new address"
                );
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(url = %changed.url, error = %format!("{error:#}"), "the server's new address does not answer");
            }
        }
        // Followed here, or by another connection of this process meanwhile.
        let current = (self.load)().ok().flatten()?;
        current.accepts_endpoint(&endpoint).then_some(current)
    }

    /// Follow `changed`, trying the new address `tries` times.
    async fn follow(&self, changed: &ServerChanged, tries: u32) -> Result<Option<ServerConfig>> {
        if (self.overridden)() {
            return Ok(None);
        }
        let Some(saved) = (self.load)()? else {
            return Ok(None);
        };
        let Some(next) = saved.follow(changed)? else {
            return Ok(None);
        };
        let api = ServerApi::new(&next)?;
        let mut tried = 1;
        while let Err(error) = api.server_info().await {
            if tried >= tries {
                return Err(error);
            }
            tried += 1;
            tokio::time::sleep(TRY_AGAIN).await;
        }
        // Another change came meanwhile.
        if (self.load)()?.as_ref() != Some(&saved) {
            return Ok(None);
        }
        (self.save)(&next)?;
        next.followed();
        Ok(Some(next))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn explicit_server_overrides_ignore_address_changes() -> Result<()> {
        let updates = ServerUpdates {
            load: || ServerConfig::new("https://current.example", None, None).map(Some),
            save: |_| panic!("changed a server with an active override"),
            overridden: || true,
        };
        let original = (updates.load)()?.unwrap();
        let changed = ServerChanged {
            url: "https://moved.example".into(),
            previous: original.origin().into(),
            sha256: None,
        };
        assert!(original.follow(&changed)?.is_some());
        assert!(updates.follow(&changed, TRIES).await?.is_none());
        let ticket = farwing_protocol::api::PresenceTicket {
            ticket: String::new(),
            endpoints: vec!["wss://moved.example/api/v2/ws".into()],
            connect_timeout_ms: 0,
            retry_delay_ms: 0,
            max_reconnect_delay_s: 0,
        };
        assert!(
            updates
                .follow_endpoint(&original, &ticket.into())
                .await
                .is_none()
        );
        Ok(())
    }
}
