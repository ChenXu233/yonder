//! A background owner restores one host identity and its presence at a time.
//! The service keeps its platform-specific authority, IPC and shutdown checks.
use super::startup::Probe;
use crate::account::device_change::relay::Relay;
use crate::session::presence::{ActivePresence, PresenceEvent, PresenceState};
use crate::session::signal::SignalFailure;
use anyhow::Result;
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq, Eq)]
pub enum Identity {
    Account(String),
    Guest(String),
    Local(String),
}

impl Identity {
    pub fn generation(&self) -> &str {
        match self {
            Self::Account(id) | Self::Guest(id) | Self::Local(id) => id,
        }
    }
}

/// Keep the last known mode when settings are briefly unavailable during a handoff.
#[derive(Default)]
pub struct IdentitySelector {
    serverless: Option<(Instant, bool)>,
}

impl IdentitySelector {
    pub fn select(
        &mut self,
        saved: Option<String>,
        installation: impl FnOnce() -> Result<String>,
        serverless: impl FnOnce() -> Option<bool>,
    ) -> Result<Identity> {
        if let Some(generation) = saved {
            return Ok(Identity::Account(generation));
        }
        let generation = format!("guest:{}", installation()?);
        let local = match self.serverless {
            Some((at, cached)) if at.elapsed() < Duration::from_secs(3) => cached,
            previous => {
                let value = serverless()
                    .or(previous.map(|(_, known)| known))
                    .unwrap_or(false);
                self.serverless = Some((Instant::now(), value));
                value
            }
        };
        Ok(if local {
            Identity::Local(generation)
        } else {
            Identity::Guest(generation)
        })
    }
}

pub trait Host {
    fn generation(&self) -> String;
    fn matches(&self, identity: &Identity) -> bool;
    fn prepare(&self) -> Probe;
    fn connect(&self) -> ActivePresence;
    fn retire_login(&self);
    fn stop_hosting(&self);
    fn close(&self) -> impl Future<Output = ()>;
}

pub struct Resident<C> {
    client: Option<C>,
    presence: Option<ActivePresence>,
    probe: Option<Probe>,
    online: PresenceState,
    changes: Relay,
    blocked: String,
    next_start: Instant,
}

impl<C: Host> Default for Resident<C> {
    fn default() -> Self {
        Self {
            client: None,
            presence: None,
            probe: None,
            online: PresenceState::Offline,
            changes: Relay::new(),
            blocked: String::new(),
            next_start: Instant::now(),
        }
    }
}

impl<C: Host> Resident<C> {
    pub fn current(&self) -> Option<&C> {
        self.client.as_ref()
    }

    pub fn changes(&self) -> &Relay {
        &self.changes
    }

    pub fn online(&self) -> &PresenceState {
        &self.online
    }

    pub fn probing(&self) -> bool {
        self.probe.as_ref().is_some_and(Probe::running)
    }

    pub async fn poll_probe(&mut self) {
        if let Some(probe) = &mut self.probe
            && let Some(Err(error)) = probe.ended().await
        {
            tracing::debug!(%error, "resident media preparation ended");
        }
    }

    pub fn retire(&mut self) {
        if let Some(current) = &self.client {
            self.blocked = current.generation();
            current.retire_login();
        }
    }

    pub async fn restart_presence(&mut self) {
        if let Some(presence) = self.presence.take() {
            presence.close().await;
            self.online = PresenceState::Offline;
        }
    }

    /// Maintenance suspends hosting. Only retiring a login can clear credentials.
    pub async fn pause(&mut self) {
        self.stop(Stop::Hosting).await;
    }

    async fn stop(&mut self, reason: Stop) {
        if let Some(probe) = self.probe.take() {
            probe.cancel().await;
        }
        if let Some(client) = self.client.take() {
            match reason {
                Stop::Login => client.retire_login(),
                Stop::Hosting => client.stop_hosting(),
            }
            self.restart_presence().await;
            client.close().await;
        }
        self.online = PresenceState::Offline;
    }

    /// Refresh after each tick or IPC command, while the service owns the profile.
    pub async fn maintain<F: Future<Output = Result<Duration>>>(
        &mut self,
        identity: Identity,
        restore: impl FnOnce(Identity) -> Result<C>,
        retry_delay: impl FnOnce() -> F,
    ) -> Result<()> {
        if self.client.as_ref().is_some_and(|c| !c.matches(&identity)) {
            self.stop(Stop::Login).await;
        }
        if self.client.is_none()
            && identity.generation() != self.blocked
            && Instant::now() >= self.next_start
        {
            match restore(identity) {
                Ok(client) => {
                    self.probe = Some(client.prepare());
                    self.changes.reset();
                    self.client = Some(client);
                }
                Err(error) => {
                    tracing::warn!(%error, "unattended account restoration failed");
                    self.next_start = Instant::now() + Duration::from_secs(3);
                }
            }
        }
        if self.presence.is_none()
            && let Some(client) = &self.client
            && self.probe.as_ref().is_none_or(Probe::online)
        {
            self.presence = Some(client.connect());
        }
        self.receive_events();
        if self.presence.as_ref().is_some_and(|p| p.task.is_finished()) {
            let result = self
                .presence
                .take()
                .unwrap()
                .task
                .await
                .unwrap_or_else(|e| Err(e.into()));
            if matches!(
                result
                    .as_ref()
                    .err()
                    .and_then(|error| error.downcast_ref::<SignalFailure>()),
                Some(SignalFailure::Kicked(_))
            ) && let Some(current) = self.current()
            {
                self.blocked = current.generation();
            }
            self.stop(Stop::Hosting).await;
            self.next_start = Instant::now() + retry_delay().await?;
        }
        Ok(())
    }

    fn receive_events(&mut self) {
        if let Some(presence) = &self.presence {
            while let Ok(event) = presence.events.try_recv() {
                match event {
                    PresenceEvent::State(state) => {
                        if matches!(state, PresenceState::Online)
                            && !matches!(self.online, PresenceState::Online)
                        {
                            self.changes.reset();
                        }
                        self.online = state;
                    }
                    PresenceEvent::DeviceChanged(change) => self.changes.push(change),
                    PresenceEvent::Warning(error) => tracing::warn!(%error, "unattended presence"),
                    _ => (),
                }
            }
        }
    }
}

enum Stop {
    Hosting,
    Login,
}

#[cfg(test)]
mod tests;
