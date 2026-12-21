use super::*;
use farwing_protocol::api::PowerAction;
use farwing_protocol::realtime::{Envelope, PowerRequestPush, types};

fn push(action: PowerAction) -> Envelope {
    Envelope::new(
        types::POWER_REQUEST,
        PowerRequestPush {
            request_id: uuid::Uuid::new_v4().to_string(),
            action,
            requester: Default::default(),
            requester_device: String::new(),
        },
    )
}

#[test]
fn only_a_valid_online_action_enters_the_inbox() -> Result<()> {
    let handle = Handle::default();
    let mut inbox = handle.bind();
    assert!(!handle.push(&Envelope::new(types::WOL_WAKE, ())));
    assert!(handle.push(&push(PowerAction::Wake)));
    let mut invalid = push(PowerAction::Shutdown);
    invalid.data["request_id"] = "not-a-request".into();
    assert!(handle.push(&invalid));
    assert!(inbox.receiver.try_recv().is_err());

    let first = push(PowerAction::Reboot);
    assert!(handle.push(&first));
    let request = inbox.receiver.try_recv()?;
    assert_eq!(request.action(), Action::Reboot);
    assert!(handle.push(&push(PowerAction::Shutdown)));
    drop(request);
    assert!(handle.push(&first));
    assert!(inbox.receiver.try_recv().is_err());
    Ok(())
}

#[test]
fn revoked_and_rebound_requests_cannot_commit_or_clear_the_next_operation() -> Result<()> {
    let handle = Handle::default();
    let mut first = handle.bind();
    handle.push(&push(PowerAction::Shutdown));
    let stale = first.receiver.try_recv()?;
    handle.invalidate();
    assert!(!stale.valid());
    assert!(stale.claim().is_err());

    handle.push(&push(PowerAction::Reboot));
    let rebound = first.receiver.try_recv()?;
    let mut current = handle.bind();
    handle.push(&push(PowerAction::Shutdown));
    let active = current.receiver.try_recv()?;
    assert!(rebound.claim().is_err());
    drop((first, stale, rebound));
    assert!(active.valid());
    assert_eq!(active.action(), Action::Shutdown);
    active.claim()?;
    assert!(active.claim().is_err());
    drop(active);
    handle.push(&push(PowerAction::Reboot));
    assert!(current.receiver.try_recv().is_err());
    Ok(())
}

#[derive(Clone)]
struct Device {
    access: Arc<Mutex<crate::features::host::access::Authority>>,
    ended: tokio_util::sync::CancellationToken,
    replies: mpsc::UnboundedSender<(String, i32)>,
}

impl super::super::Account for Device {
    fn is_guest(&self) -> bool {
        false
    }
    fn ended(&self) -> tokio_util::sync::CancellationToken {
        self.ended.clone()
    }
}

impl Backend for Device {
    fn power_permitted(&self) -> bool {
        self.access.lock().unwrap().power_permitted(false, true)
    }
    fn probe() -> Result<()> {
        Ok(())
    }
    async fn power_response(&self, id: String, code: i32, _: String) -> Result<()> {
        self.replies.send((id, code))?;
        Ok(())
    }
    fn begin_power(&self) -> Result<()> {
        unreachable!()
    }
    fn execute(&self, _: Action) -> Result<()> {
        panic!("executed a revoked operation")
    }
    fn power_result(&self, _: Result<(), String>) {
        unreachable!()
    }
}

#[tokio::test]
async fn permission_is_required_both_before_reply_and_at_execution() -> Result<()> {
    let (replies, mut responses) = mpsc::unbounded_channel();
    let client = Device {
        access: Default::default(),
        ended: Default::default(),
        replies,
    };
    let handle = Handle::default();
    let mut inbox = handle.bind();
    for permitted in [false, true] {
        client.access.lock().unwrap().set_allowed(permitted);
        let command = push(PowerAction::Reboot);
        handle.push(&command);
        let Event::Prepare(request) = inbox.next().await else {
            unreachable!()
        };
        inbox.prepare(request, client.clone());
        let Event::Ready(result) = inbox.next().await else {
            unreachable!()
        };
        let (id, code) = responses.try_recv()?;
        assert_eq!(command.data["request_id"], id);
        if permitted {
            assert_eq!(code, 0);
            client.access.lock().unwrap().set_allowed(false);
            assert!(result?.execute(&client).is_err());
        } else {
            assert_eq!(code, -1);
            assert!(result.is_err());
        }
    }
    Ok(())
}
