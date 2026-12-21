//! The forwarding rules saved for one account and device.
use super::rules::Rule;
use crate::i18n::t;
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::PathBuf,
};

pub struct Store(PathBuf);
impl Store {
    /// `data_dir` is where the application keeps this profile's data.
    pub fn new(data_dir: &std::path::Path, account: &str, device: &str) -> Result<Self> {
        crate::account::api::validate_device_id(device)?;
        ensure!(!account.is_empty(), "{}", t().features.mapping_no_account);
        Ok(Self(
            data_dir
                .join("port-mapping")
                .join(format!("{:x}", Sha256::digest(account.as_bytes())))
                .join(format!("{device}.json")),
        ))
    }
    pub fn load(&self) -> Result<Vec<Rule>> {
        let file = match std::fs::File::open(&self.0) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut bytes = Vec::new();
        file.take(1_048_577).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 1_048_576, "{}", t().features.mapping_rules_file_too_large);
        let rules: Vec<Rule> = serde_json::from_slice(&bytes).context(t().features.mapping_rules_file_invalid)?;
        validate(&rules)?;
        Ok(rules)
    }
    pub fn save(&self, rules: &[Rule]) -> Result<()> {
        validate(rules)?;
        crate::storage::write(&self.0, rules)
    }
}
fn validate(rules: &[Rule]) -> Result<()> {
    ensure!(rules.len() <= 256, "{}", t().features.mapping_too_many_rules);
    let mut ids = std::collections::HashSet::new();
    for rule in rules {
        rule.validate()?;
        ensure!(ids.insert(rule.id), "{}", t().features.mapping_duplicate_rule_id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: &str = "a2b3c4d5e6f7g2h3";

    fn rule(id: u64) -> Rule {
        Rule {
            id,
            name: "web".into(),
            local_addr: std::net::Ipv4Addr::LOCALHOST.into(),
            local_port: 8080,
            target: "localhost".into(),
            remote_port: 80,
            enabled: true,
            protocol: Default::default(),
        }
    }

    #[test]
    fn rules_are_kept_per_account_and_device() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("farwing-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(Store::new(&dir, "", DEVICE).is_err());
        assert!(Store::new(&dir, "user", "not a device").is_err());

        let store = Store::new(&dir, "user", DEVICE)?;
        assert!(store.load()?.is_empty());
        store.save(&[rule(1), rule(2)])?;
        assert_eq!(store.load()?, vec![rule(1), rule(2)]);
        assert!(store.save(&[rule(1), rule(1)]).is_err(), "a rule number twice");
        assert_eq!(store.load()?.len(), 2);

        let account = format!("{:x}", Sha256::digest(b"user"));
        assert!(dir.join("port-mapping").join(account).join(format!("{DEVICE}.json")).is_file());
        assert!(Store::new(&dir, "other", DEVICE)?.load()?.is_empty());
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
