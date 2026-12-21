//! Track ownership of layout and DPI changes across display operations.
//! The application persists the journal before each native operation.
use super::{SavedTarget, SavedTopology, Virtual};
use crate::i18n::t;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

// The owner fields are opaque to recovery planning. The platform guard uses
// them to detect abandoned journals.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Journal {
    pub mode_changes: Vec<ModeChange>,
    pub owner_pid: u32,
    pub owner_birth: u64,
    pub retired: bool,
    pub token: String,
    pub baseline: SavedTopology,
    pub dpi: Vec<(String, u32)>,
    pub owned: Vec<Virtual>,
    pub super_baseline: Option<SavedTopology>,
    pub super_dpi: Vec<(String, u32)>,
    pub applied: Option<SavedTopology>,
    pub desired: Option<SavedTopology>,
    pub applied_dpi: Vec<(String, u32)>,
    pub desired_dpi: Vec<(String, u32)>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ModeChange {
    pub identity: String,
    pub before: Option<SavedTarget>,
    pub after: Option<SavedTarget>,
    pub pending: bool,
}

fn same_target(a: Option<&SavedTarget>, b: Option<&SavedTarget>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => same_mode(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn record_changes(changes: &mut Vec<ModeChange>, current: &SavedTopology, desired: &SavedTopology) {
    // An external writer ends the old lease, even if a later remote request
    // happens to choose the same mode again.
    changes.retain(|c| {
        same_target(
            current.targets.iter().find(|t| t.identity == c.identity),
            c.after.as_ref(),
        )
    });
    let ids: std::collections::BTreeSet<_> = current
        .targets
        .iter()
        .chain(&desired.targets)
        .map(|t| t.identity.clone())
        .collect();
    for identity in ids {
        let before = current.targets.iter().find(|t| t.identity == identity);
        let after = desired.targets.iter().find(|t| t.identity == identity);
        if same_target(before, after) {
            continue;
        }
        if let Some(change) = changes.iter_mut().find(|c| c.identity == identity) {
            change.after = after.cloned();
            change.pending = true;
        } else {
            changes.push(ModeChange {
                identity,
                before: before.cloned(),
                after: after.cloned(),
                pending: true,
            });
        }
    }
}

fn same_mode(a: &SavedTarget, b: &SavedTarget) -> bool {
    (
        a.width,
        a.height,
        a.left,
        a.top,
        a.rotation,
        a.refresh_numerator,
        a.refresh_denominator,
        a.scan_line_ordering,
    ) == (
        b.width,
        b.height,
        b.left,
        b.top,
        b.rotation,
        b.refresh_numerator,
        b.refresh_denominator,
        b.scan_line_ordering,
    )
}

impl Journal {
    pub fn new(token: String, owner_pid: u32, owner_birth: u64) -> Self {
        Self {
            mode_changes: Vec::new(),
            owner_pid,
            owner_birth,
            retired: false,
            token,
            baseline: SavedTopology::default(),
            dpi: Vec::new(),
            owned: Vec::new(),
            super_baseline: None,
            super_dpi: Vec::new(),
            applied: None,
            desired: None,
            applied_dpi: Vec::new(),
            desired_dpi: Vec::new(),
        }
    }
    /// A pending operation still owns its requested change until the backend
    /// reports the resulting snapshot.
    pub fn observe_layout(&mut self, current: &SavedTopology) -> bool {
        let before = self.mode_changes.len();
        self.mode_changes
            .retain(|c| c.pending || same_target(current.target(&c.identity), c.after.as_ref()));
        self.mode_changes.len() != before
    }
    pub fn intend_layout(&mut self, current: &SavedTopology, layout: &SavedTopology) {
        record_changes(&mut self.mode_changes, current, layout);
        // Include targets plugged in after the original baseline was recorded.
        for change in &self.mode_changes {
            if let Some(before) = &change.before
                && self.baseline.target(&change.identity).is_none()
                && !self.owns(&change.identity)
            {
                self.baseline.targets.push(before.clone());
            }
        }
        self.desired = Some(layout.clone());
    }
    pub fn intend_mode(
        &mut self,
        current: &SavedTopology,
        identity: &str,
        width: u32,
        height: u32,
    ) -> Result<()> {
        let mut layout = current.clone();
        let target = layout
            .targets
            .iter_mut()
            .find(|t| t.identity == identity)
            .context(t().features.screen_target_disconnected)?;
        target.width = width;
        target.height = height;
        // A second inventory read could mistake a local mode change for our own.
        self.intend_layout(current, &layout);
        Ok(())
    }
    pub fn intend_dpi(&mut self, identity: &str, dpi: u32, current: Option<u32>) {
        if let Some(current) = current
            && !self
                .applied_dpi
                .iter()
                .any(|(id, value)| id == identity && *value == current)
        {
            self.dpi.retain(|(id, _)| id != identity);
            self.dpi.push((identity.into(), current));
        }
        self.desired_dpi.retain(|(id, _)| id != identity);
        self.desired_dpi.push((identity.into(), dpi));
    }
    pub fn applied(&mut self, snapshot: SavedTopology, dpi: &[(String, u32)]) {
        for owned in &mut self.owned {
            if let Some(target) = snapshot
                .targets
                .iter()
                .find(|t| owned.identity.as_deref() == Some(t.identity.as_str()))
            {
                owned.layout = Some(target.clone());
                owned.width = target.width;
                owned.height = target.height;
                if let Some((_, value)) = dpi
                    .iter()
                    .find(|(id, _)| owned.identity.as_deref() == Some(id.as_str()))
                {
                    owned.dpi = *value;
                }
            }
        }
        {
            let changes = &mut self.mode_changes;

            for change in changes.iter_mut().filter(|c| c.pending) {
                let observed = snapshot
                    .targets
                    .iter()
                    .find(|t| t.identity == change.identity);
                if let (Some(expected), Some(observed)) = (&change.after, observed) {
                    if (
                        expected.width,
                        expected.height,
                        expected.left,
                        expected.top,
                        expected.rotation,
                    ) == (
                        observed.width,
                        observed.height,
                        observed.left,
                        observed.top,
                        observed.rotation,
                    ) {
                        change.after = Some(observed.clone());
                    }
                }
                change.pending = false;
            }
            changes.retain(|c| !same_target(c.before.as_ref(), c.after.as_ref()));
        }
        // Observation is not ownership: unrelated game/local changes must not
        // become our expected modes merely because another operation completed.
        if self.desired.is_some() {
            self.applied = Some(snapshot);
        }
        for (id, expected) in &self.desired_dpi {
            if let Some(value) = dpi
                .iter()
                .find(|(key, value)| key == id && value == expected)
            {
                self.applied_dpi.retain(|(key, _)| key != id);
                self.applied_dpi.push(value.clone());
            }
        }
        self.desired = None;
        self.desired_dpi.clear();
    }
    /// Only restore a target still in the mode we applied. An exclusive
    /// layout has a temporary baseline distinct from the session baseline.
    pub fn plan_restore(
        &self,
        baseline: &SavedTopology,
        current: &SavedTopology,
        temporary: bool,
    ) -> (Option<SavedTopology>, Vec<String>) {
        let mut restore = SavedTopology::default();
        let mut restored = Vec::new();
        let changes = &self.mode_changes;
        for original in &baseline.targets {
            let now = current
                .targets
                .iter()
                .find(|t| t.identity == original.identity);
            let change = changes.iter().find(|c| c.identity == original.identity);
            // A connection-start snapshot alone never grants restoration rights.
            if let Some(change) = change.filter(|c| same_target(now, c.after.as_ref())) {
                restored.push(change.identity.clone());
                let original = if temporary {
                    Some(original)
                } else {
                    change.before.as_ref()
                };
                if let Some(original) = original {
                    restore.targets.push(original.clone());
                }
            } else if let Some(now) = now {
                let mut keep = now.clone();
                keep.source_group = format!("current/{}", keep.source_group);
                restore.targets.push(keep);
            }
        }
        for now in &current.targets {
            if !baseline.targets.iter().any(|t| t.identity == now.identity)
                && !self.owns(&now.identity)
            {
                let mut keep = now.clone();
                keep.source_group = format!("current/{}", keep.source_group);
                restore.targets.push(keep);
            }
        }
        let unchanged = restore.targets.len() == current.targets.len()
            && restore.targets.iter().all(|a| {
                current
                    .targets
                    .iter()
                    .any(|b| a.identity == b.identity && same_mode(a, b))
            });
        (
            (!restore.targets.is_empty() && !unchanged).then_some(restore),
            restored,
        )
    }
    pub fn restore_dpi(&self, identity: &str, original: u32, current: u32) -> bool {
        let expected = self
            .desired_dpi
            .iter()
            .chain(&self.applied_dpi)
            .find(|(id, _)| id == identity);
        expected.is_some_and(|(_, value)| *value == current && current != original)
    }
    pub fn restored_exclusive(&mut self, layout: &SavedTopology, restored: &[String]) {
        for change in self
            .mode_changes
            .iter_mut()
            .filter(|c| restored.contains(&c.identity))
        {
            change.after = layout.target(&change.identity).cloned();
            change.pending = false;
        }
        self.mode_changes
            .retain(|c| !same_target(c.before.as_ref(), c.after.as_ref()));
    }
}
