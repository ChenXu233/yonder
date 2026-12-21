//! Restore our changes without overwriting later changes by other owners.
use super::*;
use crate::i18n::t;
use crate::platform::display::recovery as native;

impl State {
    pub(super) fn restore_layout(
        &self,
        baseline: &SavedTopology,
        dpi: &[(String, u32)],
        temporary: bool,
    ) -> Result<Vec<String>> {
        let current = Topology::query(true)?.snapshot()?;
        let (restore, restored) = self.journal.plan_restore(baseline, &current, temporary);
        if let Some(restore) = restore {
            let missing = Topology::apply(&restore)?;
            if !missing.is_empty() {
                tracing::warn!(
                    targets = missing.len(),
                    "unavailable display targets omitted during recovery"
                );
            }
        }
        let targets = Topology::query(true)?.targets()?;
        for (identity, original) in dpi {
            if let Some(target) = targets.iter().find(|t| &t.identity == identity)
                && target.dpi.as_ref().is_some_and(|d| self.journal.restore_dpi(identity, *original, d.current))
            {
                target.set_dpi(*original, || true)?;
            }
        }
        Ok(restored)
    }
    pub(super) fn intend_layout(&mut self, layout: &SavedTopology) -> Result<()> {
        let current = Topology::query(true)?.snapshot()?;
        self.journal.intend_layout(&current, layout);
        self.save()
    }
    pub(super) fn intend_mode(&mut self, identity: &str, width: u32, height: u32) -> Result<()> {
        let current = Topology::query(true)?.snapshot()?;
        self.journal.intend_mode(&current, identity, width, height)?;
        self.save()
    }
    pub(super) fn intend_dpi(&mut self, identity: &str, dpi: u32) -> Result<()> {
        let current = current_dpi()?.into_iter().find(|(id, _)| id == identity).map(|(_, value)| value);
        self.journal.intend_dpi(identity, dpi, current);
        self.save()
    }
}

pub(crate) fn watch(token: &str) -> Result<()> {
    let token = uuid::Uuid::parse_str(token)?.to_string();
    let path = store::root()?
        .join("recovery")
        .join(format!("{token}.json"));
    let journal: Journal = store::read(&path)?.context("显示恢复记录不存在")?;
    ensure!(journal.token == token, "显示恢复标识不匹配");
    let parent = native::parent(journal.owner_pid, journal.owner_birth)?;
    native::ready(&token)?;
    while !native::exited(&parent, 500)? {
        let Some(journal) = store::read::<Journal>(&path)? else {
            return Ok(());
        };
        if journal.retired {
            break;
        }
    }
    recover(&path)
}

fn recover(path: &std::path::Path) -> Result<()> {
    let _serial = native::Serial::acquire()?;
    let Some(journal) = store::read::<Journal>(path)? else {
        return Ok(());
    };
    ensure!(
        journal.retired || !native::owner_alive(journal.owner_pid, journal.owner_birth)?,
        "{}",
        t().features.screen_owner_running
    );
    let mut state = State {
        journal,
        path: path.into(),
        preferences: Preference::default(),
        preference_path: None,
        driver: None,
        fallback_pin: fallback::pin()?,
        render_adapter: None,
        dirty: true,
        restoring: true,
    };
    state.cleanup()
}

pub(crate) fn recover_abandoned() -> Result<()> {
    let directory = store::root()?.join("recovery");
    if !directory.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Some(journal) = store::read::<Journal>(&path)? else {
            continue;
        };
        if !journal.retired && native::owner_alive(journal.owner_pid, journal.owner_birth)? {
            continue;
        }
        recover(&path)?;
    }
    Ok(())
}
