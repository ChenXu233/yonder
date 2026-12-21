//! Device snapshots and presence pushes for one signed-in account.
use super::api::{DeviceDetail, DeviceGroups, DeviceList, validate_device_id};
use super::client::AccountClient;
use super::device_change::{ChangeKind, DeviceChange};
use super::feature_ability::FeatureCatalog;
use anyhow::Result;
use catalog::Catalog;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use tokio::task::JoinHandle;

pub mod catalog;
#[cfg(test)]
mod tests;

/// Events are delivered in order. The frontend associates them with its login generation.
pub enum Event {
    Refreshing,
    Devices(DeviceList),
    Catalog(Result<Catalog, String>),
    Detail(String, Result<DeviceDetail, String>),
}

struct Read<T> {
    task: JoinHandle<Result<T>>,
    changes: HashMap<String, DeviceChange>,
}

impl<T> Read<T> {
    fn new(task: JoinHandle<Result<T>>) -> Self {
        Self {
            task,
            changes: HashMap::new(),
        }
    }

    fn remember(&mut self, change: &DeviceChange) {
        self.changes
            .entry(change.id.clone())
            .and_modify(|old| old.merge(change))
            .or_insert_with(|| change.clone());
    }
}

impl<T> Drop for Read<T> {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct DetailRead {
    id: String,
    version: Option<(farwing_protocol::Platform, String)>,
    task: JoinHandle<Result<DeviceDetail>>,
}

impl Drop for DetailRead {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// One owner polls the reads and applies pushed changes between polls.
pub struct DeviceSync {
    list: Option<DeviceList>,
    catalog: Option<Catalog>,
    list_read: Option<Read<DeviceList>>,
    group_read: Option<Read<DeviceGroups>>,
    detail_read: Option<DetailRead>,
    list_requested: bool,
    groups_requested: bool,
    details: VecDeque<String>,
    unresolved: HashSet<String>,
}

impl Default for DeviceSync {
    fn default() -> Self {
        Self {
            list: None,
            catalog: None,
            list_read: None,
            group_read: None,
            detail_read: None,
            list_requested: true,
            groups_requested: true,
            details: VecDeque::new(),
            unresolved: HashSet::new(),
        }
    }
}

impl DeviceSync {
    pub async fn reset(&mut self) {
        if let Some(mut read) = self.list_read.take() {
            read.task.abort();
            let _ = (&mut read.task).await;
        }
        if let Some(mut read) = self.group_read.take() {
            read.task.abort();
            let _ = (&mut read.task).await;
        }
        if let Some(mut read) = self.detail_read.take() {
            read.task.abort();
            let _ = (&mut read.task).await;
        }
        *self = Self::default();
    }

    pub fn refresh(&mut self, reconnect: bool) {
        self.list_requested |= reconnect || self.list_read.is_none();
        self.groups_requested |= reconnect || self.group_read.is_none();
    }

    pub fn resynchronize(&mut self) {
        // An HTTP read from before an event gap must not overwrite the new
        // baseline. Dropping Read cancels its task and discards its overlays.
        self.list_read.take();
        self.group_read.take();
        self.refresh(true);
    }

    pub fn refresh_status(&mut self) {
        self.list_requested = true;
    }

    pub fn detail(&mut self, id: String) {
        if validate_device_id(&id).is_err() || self.detail_read.as_ref().is_some_and(|r| r.id == id)
        {
            return;
        }
        self.details.retain(|d| d != &id);
        self.details.push_front(id);
    }

    fn version(&self, id: &str) -> Option<(farwing_protocol::Platform, String)> {
        self.catalog
            .as_ref()?
            .groups
            .entries()
            .find(|(_, d)| d.device_id == id)
            .map(|(_, d)| (d.platform, d.version_name.clone()))
    }

    fn emit_snapshots(
        &self,
        emit: &mut impl FnMut(Event),
        list_changed: bool,
        catalog_changed: bool,
    ) {
        if list_changed && let Some(list) = &self.list {
            emit(Event::Devices(list.clone()));
        }
        if catalog_changed && let Some(catalog) = &self.catalog {
            emit(Event::Catalog(Ok(catalog.clone())));
        }
    }

    pub fn change(&mut self, change: DeviceChange, mut emit: impl FnMut(Event)) {
        let known = self
            .list
            .as_ref()
            .is_some_and(|l| l.all().any(|d| d.device_id == change.id))
            || self
                .catalog
                .as_ref()
                .is_some_and(|c| c.groups.entries().any(|(_, d)| d.device_id == change.id));
        if let Some(read) = &mut self.list_read {
            read.remember(&change);
        }
        if let Some(read) = &mut self.group_read {
            read.remember(&change);
        }
        if let Some(list) = &mut self.list {
            change.apply_list(list);
        }
        if let Some(catalog) = &mut self.catalog {
            change.apply_groups(&mut catalog.groups);
            catalog.prune_details();
        }
        if change.kind == ChangeKind::Removed {
            self.unresolved.remove(&change.id);
            self.details.retain(|id| id != &change.id);
            if self.detail_read.as_ref().is_some_and(|r| r.id == change.id) {
                self.detail_read.take();
            }
        } else if (!known || change.kind == ChangeKind::Bound)
            && change.bound_device().is_none()
            && self.unresolved.insert(change.id.clone())
        {
            // Unknown membership is resolved once, not on every repeated push.
            self.refresh(true);
        }
        self.emit_snapshots(&mut emit, true, true);
    }

    async fn receive(
        &mut self,
        emit: &mut impl FnMut(Event),
        suggested: String,
        features: FeatureCatalog,
    ) -> Option<anyhow::Error> {
        let mut failure = None;
        let mut list_changed = false;
        let mut catalog_changed = false;
        if self
            .list_read
            .as_ref()
            .is_some_and(|r| r.task.is_finished())
        {
            let mut read = self.list_read.take().unwrap();
            match (&mut read.task).await.unwrap_or_else(|e| Err(e.into())) {
                Ok(mut list) => {
                    for change in read.changes.values() {
                        change.apply_list(&mut list);
                    }
                    self.list = Some(list);
                    list_changed = true;
                }
                Err(error) => failure = Some(error),
            }
        }
        if self
            .group_read
            .as_ref()
            .is_some_and(|r| r.task.is_finished())
        {
            let mut read = self.group_read.take().unwrap();
            match (&mut read.task).await.unwrap_or_else(|e| Err(e.into())) {
                Ok(mut groups) => {
                    if let Err(error) = validate_device_id(&groups.current_device_id) {
                        emit(Event::Catalog(Err(error.to_string())));
                    } else {
                        for change in read.changes.values() {
                            change.apply_groups(&mut groups);
                        }
                        self.catalog = Some(Catalog::from_groups(
                            groups,
                            self.catalog.take(),
                            suggested,
                            features,
                        ));
                        catalog_changed = true;
                    }
                }
                Err(error) => {
                    emit(Event::Catalog(Err(format!("{error:#}"))));
                }
            }
        }
        if self
            .detail_read
            .as_ref()
            .is_some_and(|r| r.task.is_finished())
        {
            let mut read = self.detail_read.take().unwrap();
            let result = (&mut read.task)
                .await
                .unwrap_or_else(|e| Err(e.into()))
                .map_err(|e| format!("{e:#}"));
            let version = self.version(&read.id);
            if read.version != version {
                // An update during this read made the hardware result stale.
                if version.is_some() {
                    self.details.push_front(read.id.clone());
                }
            } else {
                if let Some(catalog) = &mut self.catalog {
                    catalog.store_detail(&read.id, result.clone());
                }
                emit(Event::Detail(read.id.clone(), result));
                catalog_changed = true;
            }
        }
        self.emit_snapshots(emit, list_changed, catalog_changed);
        failure
    }

    /// Poll even when the window is hidden. A list error goes to the owner
    /// for session recovery, whereas group and detail errors go to the view.
    pub async fn poll<C: AccountClient>(
        &mut self,
        client: &Arc<C>,
        mut emit: impl FnMut(Event),
    ) -> Option<anyhow::Error> {
        let account = client.account();
        let failure = self
            .receive(
                &mut emit,
                account.suggested_device_name(),
                account.feature_catalog(),
            )
            .await;
        self.start_reads(client, &mut emit);
        failure
    }

    fn start_reads<C: AccountClient>(&mut self, client: &Arc<C>, emit: &mut impl FnMut(Event)) {
        if self.list_requested && self.list_read.is_none() {
            self.list_requested = false;
            let client = Arc::clone(client);
            emit(Event::Refreshing);
            self.list_read = Some(Read::new(tokio::spawn(async move {
                client.account().sync_devices().await
            })));
        }
        if self.groups_requested && self.group_read.is_none() {
            self.groups_requested = false;
            let client = Arc::clone(client);
            self.group_read = Some(Read::new(tokio::spawn(async move {
                client.account().sync_device_groups().await
            })));
        }
        if self.detail_read.is_none()
            && let Some(id) = self.details.pop_front()
        {
            let version = self.version(&id);
            let target = id.clone();
            let client = Arc::clone(client);
            self.detail_read = Some(DetailRead {
                id,
                version,
                task: tokio::spawn(async move { client.account().device_detail(&target).await }),
            });
        }
    }
}
