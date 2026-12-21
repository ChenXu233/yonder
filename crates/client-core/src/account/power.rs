//! Account-device power commands.
use crate::account::api::{DeviceInfo, DeviceList};
use crate::i18n::t;
use anyhow::{Result, bail};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Wake,
    Shutdown,
    Reboot,
}

impl PowerAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wake => t().session.power_wake,
            Self::Shutdown => t().session.power_shutdown,
            Self::Reboot => t().session.power_restart,
        }
    }

    pub fn check(
        self,
        device: &DeviceInfo,
        features: &crate::account::feature_ability::FeatureCatalog,
    ) -> Result<()> {
        device.validated_device_id()?;
        if !device.platform.is_desktop() || !device.controlled_support {
            bail!("{}", t().session.power_unsupported_device);
        }
        if !device.controllable {
            bail!("{}", t().session.power_control_not_allowed);
        }
        match self {
            Self::Wake => {
                if !device.is_offline() {
                    bail!("{}", t().session.power_wake_offline_only);
                }
                if !device.support_wol {
                    bail!("{}", t().session.power_wake_unsupported);
                }
            }
            Self::Shutdown | Self::Reboot => {
                let feature = if self == Self::Shutdown {
                    crate::account::feature_ability::Feature::Power
                } else {
                    crate::account::feature_ability::Feature::Power
                };
                if !features.policy_for(device).supports(feature) {
                    bail!("{}", t().session.power_action_unsupported);
                }
                if !device.is_connected() {
                    bail!("{}", t().session.power_online_only);
                }
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct PowerReceipt {
    pub current_device_in_same_network: Option<bool>,
    pub assist_count: Option<u32>,
    /// Wake-on-LAN target when this device is on the target's LAN.
    pub target: Option<farwing_protocol::api::WolTarget>,
    /// Magic packets this device broadcast itself.
    pub local_packets: Option<u32>,
}

impl PowerReceipt {
    pub fn summary(&self, action: PowerAction) -> String {
        if action != PowerAction::Wake {
            return t().session.power_accepted.into();
        }
        let mut routes = Vec::new();
        match self.local_packets {
            Some(0) => routes.push(t().session.wake_same_network_send_failed.to_owned()),
            Some(sent) => routes.push((t().session.wake_packets_sent)(sent)),
            None if self.current_device_in_same_network == Some(true) => {
                routes.push(t().session.wake_same_network.to_owned())
            }
            None => {}
        }
        if let Some(count) = self.assist_count {
            routes.push((t().session.wake_helper_devices)(count));
        }
        if routes.is_empty() {
            t().session.wake_accepted.into()
        } else {
            (t().session.wake_accepted_via)(&routes.join(" · "))
        }
    }
}

pub struct AcceptedPower {
    pub device: DeviceInfo,
    pub action: PowerAction,
    pub receipt: PowerReceipt,
}

pub struct PendingPower {
    pub id: String,
    pub action: PowerAction,
    pub saw_offline: bool,
}

impl PendingPower {
    /// An offline push can arrive before the HTTP acknowledgement.
    pub fn observe(&mut self, devices: &DeviceList) {
        self.saw_offline |= devices
            .devices
            .iter()
            .any(|d| d.device_id == self.id && d.is_offline());
    }
}

pub enum PowerOutcome {
    Waiting(String),
    Confirmed,
    TimedOut,
}

pub struct PowerProgress {
    pub device: DeviceInfo,
    pub action: PowerAction,
    started: Instant,
    saw_offline: bool,
    outcome: PowerOutcome,
}

impl AcceptedPower {
    pub fn track(self, pending: Option<PendingPower>, now: Instant) -> PowerProgress {
        let saw_offline = pending.is_some_and(|p| {
            p.id == self.device.device_id && p.action == self.action && p.saw_offline
        });
        PowerProgress {
            device: self.device,
            action: self.action,
            started: now,
            saw_offline,
            outcome: PowerOutcome::Waiting(self.receipt.summary(self.action)),
        }
    }
}

impl PowerProgress {
    pub fn waiting(&self) -> bool {
        matches!(self.outcome, PowerOutcome::Waiting(_))
    }

    pub fn outcome(&self) -> &PowerOutcome {
        &self.outcome
    }

    pub fn elapsed(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    pub fn observe(&mut self, devices: &DeviceList) {
        if !self.waiting() {
            return;
        }
        let Some(device) = devices
            .devices
            .iter()
            .find(|d| d.device_id == self.device.device_id)
        else {
            return;
        };
        self.saw_offline |= device.is_offline();
        let observed = match self.action {
            PowerAction::Wake => device.is_connected(),
            PowerAction::Shutdown => device.is_offline(),
            PowerAction::Reboot => self.saw_offline && device.is_connected(),
        };
        if observed {
            self.outcome = PowerOutcome::Confirmed;
        }
    }

    /// Waiting for a device push must not trigger an HTTP poll.
    pub fn tick(&mut self, now: Instant) {
        if self.waiting() && now.duration_since(self.started) >= Duration::from_secs(120) {
            self.outcome = PowerOutcome::TimedOut;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(status: &str) -> DeviceList {
        DeviceList {
            current_device: DeviceInfo::default(),
            devices: vec![DeviceInfo {
                device_id: "target".into(),
                status: status.into(),
                ..Default::default()
            }],
            shared: Vec::new(),
        }
    }

    fn accepted(action: PowerAction) -> AcceptedPower {
        AcceptedPower {
            device: list("online").devices.remove(0),
            action,
            receipt: PowerReceipt::default(),
        }
    }

    #[test]
    fn reboot_requires_an_offline_push_even_if_it_precedes_the_receipt() {
        let now = Instant::now();
        let mut pending = PendingPower {
            id: "target".into(),
            action: PowerAction::Reboot,
            saw_offline: false,
        };
        pending.observe(&list("offline"));
        let mut early = accepted(PowerAction::Reboot).track(Some(pending), now);
        early.observe(&list("online"));
        assert!(matches!(early.outcome(), PowerOutcome::Confirmed));
        let mut late = accepted(PowerAction::Reboot).track(None, now);
        late.observe(&list("online"));
        assert!(late.waiting());
        late.observe(&list("offline"));
        assert!(late.waiting());
        late.observe(&list("online"));
        assert!(matches!(late.outcome(), PowerOutcome::Confirmed));
    }

    #[test]
    fn timeout_and_confirmation_are_final() {
        let now = Instant::now();
        let mut wake = accepted(PowerAction::Wake).track(None, now);
        wake.tick(now + Duration::from_secs(119));
        assert!(wake.waiting());
        wake.tick(now + Duration::from_secs(120));
        wake.observe(&list("online"));
        assert!(matches!(wake.outcome(), PowerOutcome::TimedOut));
        let mut shutdown = accepted(PowerAction::Shutdown).track(None, now);
        shutdown.observe(&list("offline"));
        shutdown.tick(now + Duration::from_secs(120));
        assert!(matches!(shutdown.outcome(), PowerOutcome::Confirmed));
    }
}
