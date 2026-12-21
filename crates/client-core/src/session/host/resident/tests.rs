use super::*;
use tokio_util::sync::CancellationToken;

#[test]
fn signed_out_mode_uses_the_last_known_setting_but_a_login_wins() -> Result<()> {
    let mut selector = IdentitySelector::default();
    assert_eq!(
        selector.select(None, || Ok("id".into()), || Some(true))?,
        Identity::Local("guest:id".into())
    );
    assert_eq!(
        selector.select(None, || Ok("id".into()), || panic!("cached"))?,
        Identity::Local("guest:id".into())
    );
    selector.serverless.as_mut().unwrap().0 -= Duration::from_secs(4);
    assert_eq!(
        selector.select(None, || Ok("id".into()), || None)?,
        Identity::Local("guest:id".into())
    );
    assert_eq!(
        selector.select(
            Some("signed-in".into()),
            || unreachable!(),
            || unreachable!()
        )?,
        Identity::Account("signed-in".into())
    );
    Ok(())
}

#[derive(Default)]
struct Session {
    ended: CancellationToken,
    retired: CancellationToken,
    closed: CancellationToken,
}

impl Host for Session {
    fn generation(&self) -> String {
        "login".into()
    }
    fn matches(&self, _: &Identity) -> bool {
        !self.ended.is_cancelled()
    }
    fn prepare(&self) -> Probe {
        Probe::start(|_| async { Ok(()) })
    }
    fn connect(&self) -> ActivePresence {
        ActivePresence::spawn(
            self.ended.clone(),
            || Ok(()),
            |events, cancel| async move {
                events
                    .send(PresenceEvent::State(PresenceState::Online))
                    .unwrap();
                cancel.cancelled().await;
                Ok(())
            },
        )
    }
    fn retire_login(&self) {
        self.ended.cancel();
    }
    fn stop_hosting(&self) {
        self.retired.cancel();
    }
    async fn close(&self) {
        self.closed.cancel();
    }
}

async fn unexpected_retry() -> Result<Duration> {
    panic!("unexpected retry")
}

#[tokio::test]
async fn pause_cancels_hosting_but_keeps_the_login_and_logout_prevents_restoring_it() -> Result<()>
{
    let mut resident = Resident::<Session>::default();
    let login = || Identity::Account("login".into());
    let restore = |_| Ok(Session::default());
    resident
        .maintain(login(), restore, unexpected_retry)
        .await?;
    let client = resident.current().unwrap();
    let ended = client.ended.clone();
    let retired = client.retired.clone();
    let closed = client.closed.clone();
    let before = resident.changes().read(None).cursor;
    tokio::time::timeout(Duration::from_secs(3), async {
        while !matches!(resident.online(), PresenceState::Online) {
            tokio::task::yield_now().await;
            resident.poll_probe().await;
            resident
                .maintain(login(), restore, unexpected_retry)
                .await?;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    assert!(resident.changes().read(Some(&before)).resync);
    resident.pause().await;
    assert!(retired.is_cancelled() && closed.is_cancelled());
    assert!(!ended.is_cancelled());
    assert!(resident.current().is_none());
    assert!(matches!(resident.online(), PresenceState::Offline));

    resident
        .maintain(login(), restore, unexpected_retry)
        .await?;
    let login_end = resident.current().unwrap().ended.clone();
    resident.retire();
    resident
        .maintain(login(), |_| panic!("retired login"), unexpected_retry)
        .await?;
    assert!(login_end.is_cancelled());
    assert!(resident.current().is_none());
    resident
        .maintain(
            Identity::Account("another".into()),
            restore,
            unexpected_retry,
        )
        .await?;
    assert!(resident.current().is_some());
    resident.pause().await;
    Ok(())
}
