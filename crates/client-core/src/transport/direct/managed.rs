//! Direct access records and the updates accepted from a local settings client.
use super::store::{self, TrustedDevice};
use crate::i18n::t;
use crate::transport::nat::{NetworkProfile, Settings};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

/// What the hosting process uses for direct connections right now.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostDirect {
    #[serde(default)]
    pub settings: Settings,
    /// Devices this host trusts (`docs/access-model.md` §2.2).
    #[serde(default)]
    pub trusted: Vec<TrustedDevice>,
    /// TCP port of the direct endpoint, when it is listening.
    #[serde(default)]
    pub listening_port: Option<u16>,
}

impl HostDirect {
    pub fn current(profile: &NetworkProfile, listening_port: Option<u16>) -> Self {
        Self {
            settings: profile.current(),
            trusted: profile.records.trusted(),
            listening_port,
        }
    }

    /// Show an accepted change before the next snapshot confirms it.
    pub fn assume(&mut self, action: &Action) {
        match action {
            Action::Trust {
                device_id,
                public_key,
                name,
                grants,
                paired,
            } => {
                let was_paired = self
                    .trusted
                    .iter()
                    .any(|d| &d.device_id == device_id && d.paired);
                self.trusted.retain(|d| &d.device_id != device_id);
                self.trusted.push(TrustedDevice {
                    device_id: device_id.clone(),
                    public_key: public_key.clone(),
                    name: name.clone(),
                    grants: store::with_view(grants),
                    trusted_at: chrono::Utc::now().timestamp(),
                    last_seen: 0,
                    paired: *paired || was_paired,
                });
            }
            Action::SetGrants { device_id, grants } => {
                let grants = store::with_view(grants);
                for device in self
                    .trusted
                    .iter_mut()
                    .filter(|d| &d.device_id == device_id)
                {
                    device.grants = grants.clone();
                }
            }
            Action::Remove { device_id } => self.trusted.retain(|d| &d.device_id != device_id),
            Action::Network(settings) => self.settings = *settings,
        }
    }
}

/// A change to the host side, made by the user's GUI or CLI.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Action {
    /// Trust a device (or replace what it may do).
    Trust {
        device_id: String,
        public_key: String,
        name: String,
        grants: Vec<String>,
        /// Paired: it trusts this device too. Kept once set.
        #[serde(default)]
        paired: bool,
    },
    /// What a trusted device may do.
    SetGrants {
        device_id: String,
        grants: Vec<String>,
    },
    /// Stop trusting a device and end its sessions.
    Remove { device_id: String },
    /// Every network switch (NAT traversal and direct connections).
    Network(Settings),
}

/// What the hosting process does after an action besides storing it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// End this device's current sessions.
    pub end_sessions_of: Option<String>,
    /// "Direct connections only" changed: the host's server connection must
    /// be rebuilt.
    pub restart_presence: bool,
}

fn checked_caps(grants: &[String]) -> Result<()> {
    ensure!(grants.len() <= 64, "{}", t().session.caps_too_many);
    if let Some(unknown) = grants
        .iter()
        .find(|cap| !farwing_protocol::caps::is_known(cap))
    {
        bail!("{}", (t().session.caps_unknown)(unknown));
    }
    Ok(())
}

fn checked_device(device_id: &str) -> Result<()> {
    crate::account::api::validate_device_id(device_id).context(t().session.device_id_invalid)
}

/// Check an action before applying it (resident side).
pub fn validate(action: &Action) -> Result<()> {
    match action {
        Action::Trust {
            device_id,
            public_key,
            name,
            grants,
            ..
        } => {
            checked_device(device_id)?;
            ensure!(
                store::device_id_of(public_key).as_deref() == Some(device_id.as_str()),
                "{}",
                t().session.device_key_mismatch
            );
            ensure!(
                name.chars().count() <= 128,
                "{}",
                t().session.device_name_too_long
            );
            checked_caps(grants)
        }
        Action::SetGrants { device_id, grants } => {
            checked_device(device_id)?;
            checked_caps(grants)
        }
        Action::Remove { device_id } => checked_device(device_id),
        Action::Network(settings) => settings.validate(),
    }
}

/// Apply an action to this (hosting) process's records.
pub fn apply(profile: &NetworkProfile, action: Action) -> Result<Applied> {
    // NetworkProfile::save validates the settings before persisting them.
    if !matches!(action, Action::Network(_)) {
        validate(&action)?;
    }
    match action {
        Action::Trust {
            device_id,
            public_key,
            name,
            grants,
            paired,
        } => {
            let now = chrono::Utc::now().timestamp();
            let previous = profile.records.find_trusted(&public_key);
            let new = previous.is_none();
            let name = super::sanitize_name(&name);
            profile.records.save_trusted(TrustedDevice {
                device_id: device_id.clone(),
                public_key,
                name: name.clone(),
                grants: store::with_view(&grants),
                trusted_at: previous.as_ref().map_or(now, |p| p.trusted_at),
                last_seen: previous.as_ref().map_or(0, |p| p.last_seen),
                paired: paired || previous.is_some_and(|p| p.paired),
            })?;
            tracing::info!(device = %device_id, "device trusted");
            if new {
                crate::account::records::device_event(
                    farwing_protocol::api::device_event::TRUSTED_ADD,
                    &device_id,
                    &name,
                );
            }
            Ok(Applied::default())
        }
        Action::SetGrants { device_id, grants } => {
            ensure!(
                profile.records.set_trusted_grants(&device_id, &grants)?,
                "{}",
                (t().session.device_not_trusted)(&device_id)
            );
            Ok(Applied::default())
        }
        Action::Remove { device_id } => {
            let name = profile
                .records
                .trusted()
                .into_iter()
                .find(|d| d.device_id == device_id)
                .map(|d| d.name);
            if profile.records.remove_trusted(&device_id)? > 0 {
                crate::account::records::device_event(
                    farwing_protocol::api::device_event::TRUSTED_REMOVE,
                    &device_id,
                    &name.unwrap_or_default(),
                );
            }
            Ok(Applied {
                end_sessions_of: Some(device_id),
                restart_presence: false,
            })
        }
        Action::Network(settings) => {
            let before = profile.current();
            profile.save(settings)?;
            Ok(Applied {
                end_sessions_of: None,
                restart_presence: before.serverless != settings.serverless,
            })
        }
    }
}

/// Adopt the trusted records transferred by a previous owner. Discard
/// invalid records without dropping unrelated devices.
pub fn adopt_trusted(profile: &NetworkProfile, devices: Vec<TrustedDevice>) -> Result<usize> {
    let mut trusted = Vec::new();
    for device in devices {
        let checked = validate(&Action::Trust {
            device_id: device.device_id.clone(),
            public_key: device.public_key.clone(),
            name: device.name.clone(),
            grants: device.grants.clone(),
            paired: device.paired,
        });
        match checked {
            Ok(()) => trusted.push(TrustedDevice {
                name: super::sanitize_name(&device.name),
                grants: store::with_view(&device.grants),
                ..device
            }),
            Err(error) => tracing::warn!(
                device = %device.device_id,
                error = %format!("{error:#}"),
                "handed-over trusted device skipped"
            ),
        }
    }
    let count = trusted.len();
    profile.records.replace_trusted(trusted)?;

    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> String {
        farwing_protocol::crypto::b64(&[n; 32])
    }

    fn trust(n: u8) -> Action {
        Action::Trust {
            device_id: store::device_id_of(&key(n)).unwrap(),
            public_key: key(n),
            name: format!("PC{n}"),
            grants: vec!["control".into()],
            paired: false,
        }
    }

    #[test]
    fn actions_are_validated() {
        assert!(validate(&trust(1)).is_ok());
        assert!(
            validate(&Action::Trust {
                device_id: store::device_id_of(&key(2)).unwrap(),
                public_key: key(1),
                name: "x".into(),
                grants: vec![],
                paired: false,
            })
            .is_err(),
            "the ID must be the key's"
        );
        assert!(
            validate(&Action::SetGrants {
                device_id: "../../x".into(),
                grants: vec![]
            })
            .is_err()
        );
        assert!(
            validate(&Action::SetGrants {
                device_id: store::device_id_of(&key(1)).unwrap(),
                grants: vec!["root".into()]
            })
            .is_err()
        );
        assert!(
            validate(&Action::Remove {
                device_id: String::new()
            })
            .is_err()
        );
        let mut settings = Settings::default();
        assert!(validate(&Action::Network(settings)).is_ok());
        settings.direct_port = 80;
        assert!(validate(&Action::Network(settings)).is_err());
    }

    #[test]
    fn accepted_changes_show_before_the_next_snapshot() {
        let mut state = HostDirect::default();
        state.assume(&trust(1));
        state.assume(&trust(2));
        let first = store::device_id_of(&key(1)).unwrap();
        state.assume(&Action::SetGrants {
            device_id: first.clone(),
            grants: vec!["files".into()],
        });
        state.assume(&Action::Remove {
            device_id: store::device_id_of(&key(2)).unwrap(),
        });
        let settings = Settings {
            lan_discovery: false,
            ..Default::default()
        };
        state.assume(&Action::Network(settings));
        assert_eq!(state.trusted.len(), 1);
        assert_eq!(state.trusted[0].device_id, first);
        assert_eq!(
            state.trusted[0].grants,
            vec!["view".to_owned(), "files".to_owned()]
        );
        assert!(!state.settings.lan_discovery);
    }

    #[test]
    fn host_changes_persist_and_report_the_required_session_effects() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("farwing-trust-{}", uuid::Uuid::new_v4()));
        let path = dir.clone();
        let profile = NetworkProfile::new(move || Ok(path.clone()), || None);
        let mut paired = trust(3);
        if let Action::Trust { paired, .. } = &mut paired {
            *paired = true;
        }
        apply(&profile, paired)?;
        apply(&profile, trust(3))?;
        let id = store::device_id_of(&key(3)).unwrap();
        apply(
            &profile,
            Action::SetGrants {
                device_id: id.clone(),
                grants: vec!["files".into(), "files".into()],
            },
        )?;
        let mut state = HostDirect::current(&profile, Some(28777));
        assert_eq!(state.listening_port, Some(28777));
        assert_eq!(state.trusted.len(), 1);
        assert!(state.trusted[0].paired);
        assert_eq!(state.trusted[0].grants, ["view", "files"]);
        let mut invalid = state.trusted[0].clone();
        invalid.public_key = key(4);
        state.trusted.push(invalid);
        assert_eq!(adopt_trusted(&profile, state.trusted)?, 1);
        let settings = Settings {
            serverless: true,
            ..Default::default()
        };
        assert!(apply(&profile, Action::Network(settings))?.restart_presence);
        assert!(!apply(&profile, Action::Network(settings))?.restart_presence);
        assert_eq!(profile.load(), settings);
        let effect = apply(
            &profile,
            Action::Remove {
                device_id: id.clone(),
            },
        )?;
        assert_eq!(effect.end_sessions_of, Some(id));
        assert!(!profile.records.has_trusted());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn host_state_round_trips_and_defaults() {
        let state = HostDirect {
            listening_port: Some(28890),
            ..Default::default()
        };
        let bytes = serde_json::to_vec(&state).unwrap();
        assert_eq!(serde_json::from_slice::<HostDirect>(&bytes).unwrap(), state);
        assert_eq!(
            serde_json::from_str::<HostDirect>("{}").unwrap(),
            HostDirect::default()
        );
    }
}
