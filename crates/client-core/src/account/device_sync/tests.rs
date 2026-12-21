use super::*;
use crate::account::api::DeviceInfo;
use farwing_protocol::Platform;
use farwing_protocol::realtime::{DeviceChangeKind, DeviceChanged, Envelope, types};

const ME: &str = "abcdefghijklmnop";
const OTHER: &str = "bcdefghijklmnopq";

fn list() -> DeviceList {
    DeviceList {
        current_device: DeviceInfo {
            device_id: ME.into(),
            ..Default::default()
        },
        devices: vec![DeviceInfo {
            device_id: OTHER.into(),
            alias: "old".into(),
            platform: Platform::Linux,
            version_name: "v1".into(),
            ..Default::default()
        }],
        shared: Vec::new(),
    }
}

async fn completed<T: Send + 'static>(result: Result<T>) -> JoinHandle<Result<T>> {
    let task = tokio::spawn(async move { result });
    while !task.is_finished() {
        tokio::task::yield_now().await;
    }
    task
}

#[tokio::test]
async fn pushes_and_renames_survive_both_pending_reads() {
    let list = list();
    let groups = DeviceGroups::from_list(&list);
    let mut sync = DeviceSync {
        list_read: Some(Read::new(completed(Ok(list.clone())).await)),
        group_read: Some(Read::new(completed(Ok(groups.clone())).await)),
        list_requested: false,
        groups_requested: false,
        catalog: Some(Catalog::from_groups(
            groups,
            None,
            "here".into(),
            FeatureCatalog::default(),
        )),
        list: Some(list.clone()),
        ..Default::default()
    };
    let mut device = list.devices[0].clone();
    device.status = "online".into();
    let push = Envelope::new(
        types::DEVICE_CHANGED,
        DeviceChanged {
            kind: DeviceChangeKind::Updated,
            shared: false,
            device: device.into(),
        },
    );
    let mut events = Vec::new();
    sync.change(DeviceChange::parse(&push).unwrap().unwrap(), |e| {
        events.push(e)
    });
    assert!(
        matches!(events.as_slice(), [Event::Devices(d), Event::Catalog(Ok(_))] if d.devices[0].is_connected())
    );

    sync.change(DeviceChange::renamed(OTHER.into(), "desk".into()), |_| {});
    sync.refresh(false);
    assert!(!sync.list_requested && !sync.groups_requested);
    sync.detail_read = Some(DetailRead {
        id: OTHER.into(),
        version: sync.version(OTHER),
        task: completed(Ok(DeviceDetail::default())).await,
    });
    events.clear();
    let failure = sync
        .receive(
            &mut |e| events.push(e),
            "desk".into(),
            FeatureCatalog::default(),
        )
        .await;
    assert!(failure.is_none());
    let [
        Event::Detail(id, Ok(_)),
        Event::Devices(d),
        Event::Catalog(Ok(c)),
    ] = events.as_slice()
    else {
        panic!("expected detail, list and catalog in order")
    };
    assert_eq!(id, OTHER);
    assert!(d.devices[0].is_connected());
    assert_eq!(d.devices[0].alias, "desk");
    assert!(
        c.groups
            .entries()
            .any(|(_, d)| d.device_id == OTHER && d.alias == "desk" && d.is_connected())
    );
    assert_eq!(c.suggested_name, "desk-mnop");
    assert!(c.details[OTHER].value.is_ok());
}

#[tokio::test]
async fn details_are_retried_only_for_devices_still_in_the_catalog() {
    let mut list = list();
    let mut catalog = Catalog::from_groups(
        DeviceGroups::from_list(&list),
        None,
        "here".into(),
        FeatureCatalog::default(),
    );
    catalog.store_detail(OTHER, Ok(DeviceDetail::default()));
    catalog.store_detail(OTHER, Err("offline".into()));
    assert!(catalog.details[OTHER].value.is_ok());
    assert_eq!(
        catalog.details[OTHER].refresh_error.as_deref(),
        Some("offline")
    );

    let mut sync = DeviceSync {
        catalog: Some(catalog),
        ..Default::default()
    };
    for (platform, version) in [(Platform::Linux, "v2"), (Platform::Macos, "v2")] {
        sync.detail_read = Some(DetailRead {
            id: OTHER.into(),
            version: sync.version(OTHER),
            task: completed(Ok(DeviceDetail::default())).await,
        });
        sync.detail(OTHER.into());
        assert!(sync.details.is_empty());
        list.devices[0].platform = platform;
        list.devices[0].version_name = version.into();
        sync.group_read = Some(Read::new(
            completed(Ok(DeviceGroups::from_list(&list))).await,
        ));
        let mut events = Vec::new();
        let failure = sync
            .receive(
                &mut |e| events.push(e),
                "here".into(),
                FeatureCatalog::default(),
            )
            .await;
        assert!(failure.is_none());
        assert!(matches!(events.as_slice(), [Event::Catalog(Ok(c))] if c.details.is_empty()));
        assert_eq!(sync.details.pop_front().as_deref(), Some(OTHER));
    }
    sync.detail(OTHER.into());
    sync.change(DeviceChange::removed(OTHER.into()), |_| {});
    assert!(sync.details.is_empty());
    assert!(sync.version(OTHER).is_none());
}

#[test]
fn repeated_changes_to_an_unknown_device_request_one_refresh_until_removal() {
    let change = DeviceChange::renamed(OTHER.into(), "desk".into());
    let mut sync = DeviceSync {
        list_requested: false,
        groups_requested: false,
        ..Default::default()
    };
    sync.change(change.clone(), |_| {});
    assert!(sync.list_requested && sync.groups_requested);
    sync.list_requested = false;
    sync.groups_requested = false;
    sync.change(change.clone(), |_| {});
    assert!(!sync.list_requested && !sync.groups_requested);
    sync.change(DeviceChange::removed(OTHER.into()), |_| {});
    sync.change(change, |_| {});
    assert!(sync.list_requested && sync.groups_requested);
}

#[tokio::test]
async fn resync_discards_old_reads_and_logout_awaits_pending_tasks() {
    let mut sync = DeviceSync {
        list_read: Some(Read::new(completed(Ok(list())).await)),
        group_read: Some(Read::new(
            completed(Ok(DeviceGroups::from_list(&list()))).await,
        )),
        detail_read: Some(DetailRead {
            id: OTHER.into(),
            version: None,
            task: tokio::spawn(std::future::pending()),
        }),
        ..Default::default()
    };
    sync.resynchronize();
    assert!(sync.list_requested && sync.groups_requested);
    let failure = sync
        .receive(
            &mut |_| panic!("snapshot from before the gap"),
            "here".into(),
            FeatureCatalog::default(),
        )
        .await;
    assert!(failure.is_none());
    sync.list_read = Some(Read::new(tokio::spawn(std::future::pending())));
    sync.group_read = Some(Read::new(tokio::spawn(std::future::pending())));
    let handles = [
        sync.list_read.as_ref().unwrap().task.abort_handle(),
        sync.group_read.as_ref().unwrap().task.abort_handle(),
        sync.detail_read.as_ref().unwrap().task.abort_handle(),
    ];
    sync.detail(ME.into());
    sync.reset().await;
    assert!(handles.iter().all(|h| h.is_finished()));
    assert!(sync.details.is_empty());
    assert!(sync.list_requested && sync.groups_requested);
}
