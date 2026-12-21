//! Decisions for session-owned virtual displays. The caller holds the native
//! layout lock and persists the journal before applying each hardware operation.
use super::{Journal, Preference, SavedTopology, Virtual};
use crate::i18n::t;
use anyhow::{Context, Result};

impl Preference {
    /// Only manual displays survive between sessions. A restored device gets
    /// a new output identity, even when its persistent source key is reused.
    pub fn reopen(
        &self,
        existing: usize,
        can_change_layout: impl FnOnce() -> bool,
    ) -> Result<Vec<Virtual>> {
        self.check_capacity(existing)?;
        if !self.manual.is_empty() && !can_change_layout() {
            tracing::info!(
                count = self.manual.len(),
                "saved virtual screens wait for the desktop"
            );
            return Ok(Vec::new());
        }
        Ok(self
            .manual
            .iter()
            .cloned()
            .map(|mut spec| {
                spec.identity = None;
                spec
            })
            .collect())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Cleanup {
    /// Keep the journal until the layout is restorable.
    Retry,
    /// The original layout is still pending, but virtual screens must go now.
    DetachAndRetry,
    /// Before removing these outputs, verify that another display will remain.
    EnsureFallback(Vec<String>),
    Finish,
}

impl Journal {
    pub fn preferences(&self) -> Preference {
        Preference {
            manual: self
                .owned
                .iter()
                .filter(|o| o.kind == Virtual::MANUAL)
                .cloned()
                .collect(),
        }
    }

    pub fn restore_before_removal(&self, current: &SavedTopology, identity: &str) -> bool {
        matches!(current.targets.as_slice(), [only] if only.identity == identity)
            && !self.baseline.targets.is_empty()
    }

    /// A disconnected or deliberately retired fallback must not be brought
    /// back by final restoration of an earlier session snapshot.
    pub fn fallback_retired(&mut self, retiring: Option<&str>, available: impl Fn(&str) -> bool) {
        self.baseline
            .targets
            .retain(|old| retiring != Some(old.identity.as_str()) && available(&old.identity));
    }

    pub fn exclusive_outputs(&self) -> impl Iterator<Item = &Virtual> {
        self.owned.iter().filter(|o| o.kind == Virtual::EXCLUSIVE)
    }

    /// Re-entering exclusive mode resizes its current output. While arrival
    /// is pending, creating a second output would lose the original baseline.
    pub fn exclusive_target(&self) -> Result<Option<String>> {
        self.exclusive_outputs()
            .next()
            .map(|o| {
                o.identity
                    .clone()
                    .context(t().features.screen_super_not_ready)
            })
            .transpose()
    }

    /// Called only after removal succeeds, including a successful rollback
    /// after a failed creation. Any surviving owned output still needs recovery.
    pub fn finish_exclusive(&mut self) {
        self.owned.retain(|o| o.kind != Virtual::EXCLUSIVE);
        self.super_baseline = None;
        self.super_dpi.clear();
    }

    pub fn cleanup_plan(
        &self,
        restored: bool,
        desktop_available: impl FnOnce() -> bool,
        fallback_pinned: bool,
    ) -> Cleanup {
        if !restored {
            if !desktop_available() && !self.owned.is_empty() {
                return Cleanup::DetachAndRetry;
            }
            return Cleanup::Retry;
        }
        if self.owned.is_empty() || !fallback_pinned {
            return Cleanup::Finish;
        }
        Cleanup::EnsureFallback(
            self.owned
                .iter()
                .filter_map(|o| o.identity.clone())
                .collect(),
        )
    }
}
