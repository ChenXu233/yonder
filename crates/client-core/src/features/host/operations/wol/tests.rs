use super::*;
use farwing_protocol::realtime::{Envelope, types};

#[test]
fn enabling_wake_does_not_grant_relay_access() {
    let mut owner = Authority::default();
    assert!(!Access::new(&owner, false, true, true).registration_permitted());
    owner.set_allowed(true);
    let local = Access::new(&owner, false, false, true);
    assert!(local.registration_permitted());
    assert!(!local.relay_permitted());
    let assist = Access::new(&owner, false, true, false);
    assert!(assist.registration_permitted() && assist.relay_permitted());
    assert!(!Access::new(&owner, true, true, true).registration_permitted());
    owner.retire();
    assert!(!Access::new(&owner, false, true, true).relay_permitted());
}

#[derive(Clone, Default)]
struct Local {
    handle: Handle,
    ended: CancellationToken,
}

impl super::super::Account for Local {
    fn is_guest(&self) -> bool {
        false
    }
    fn ended(&self) -> CancellationToken {
        self.ended.clone()
    }
}

impl Backend for Local {
    type Watcher = ();

    fn watch(_: Arc<NetworkChanges>) -> Result<()> {
        unreachable!()
    }
    fn inventory() -> Result<Vec<Interface>> {
        unreachable!()
    }
    async fn wol_info(&self, _: farwing_protocol::api::WolInfoRequest) -> Result<bool> {
        unreachable!()
    }
    fn wol_status(&self, _: u64, _: Status) {}
    fn relay(&self) -> &Handle {
        &self.handle
    }
    fn access(&self) -> Access {
        let mut owner = Authority::default();
        owner.set_allowed(true);
        Access::new(&owner, false, true, false)
    }
    async fn send(_: Target, valid: impl Fn() -> bool + Send + 'static) -> Result<Sent> {
        assert!(valid());
        Ok(Sent {
            attempted: 6,
            sent: 5,
        })
    }
}

#[tokio::test]
async fn relay_discards_stale_and_recently_delivered_requests() -> Result<()> {
    let client = Local::default();
    let stop = CancellationToken::new();
    let push = Envelope::new(
        types::WOL_WAKE,
        serde_json::json!({
            "target": LanInfo::new([2, 0, 0, 0, 0, 7], [192, 0, 2, 7].into(), 24)
        }),
    );
    let (tx, mut rx) = mpsc::channel(8);
    *super::super::lock(&client.handle.0.binding) = Some((0, tx));
    let room = CancellationToken::new();
    client.handle.push(&push, &room);
    assert!(rx.try_recv().is_err());

    client.handle.online(true);
    let mut status = Status::default();
    let mut recent = VecDeque::new();
    for change in 0..3 {
        client.handle.push(&push, &room);
        match change {
            0 => client.handle.0.network.changed(),
            1 => client.handle.change(),
            _ => room.cancel(),
        }
        relay(
            &client,
            rx.try_recv()?,
            &stop,
            true,
            &mut recent,
            &mut status,
        )
        .await;
    }
    assert_eq!((status.packets_sent, status.skipped), (0, 0));

    let room = CancellationToken::new();
    client.handle.push(&push, &room);
    let mut expired = rx.try_recv()?;
    expired.received -= Duration::from_secs(6);
    relay(&client, expired, &stop, true, &mut recent, &mut status).await;
    assert_eq!(
        status.error.as_deref(),
        Some(t().features.wol_request_expired)
    );
    for _ in 0..2 {
        client.handle.push(&push, &room);
        relay(
            &client,
            rx.try_recv()?,
            &stop,
            true,
            &mut recent,
            &mut status,
        )
        .await;
    }
    assert_eq!((status.packets_sent, status.skipped), (5, 2));
    Ok(())
}
