use super::*;
use crate::features::clipboard::{memory::MemoryClipboard, wire};
use crate::protocol::{
    drag_drop::{self, Packet, Payload},
    peer,
};
use crate::transport::transfer::{Chunk, kind};

const OFF: Settings = Settings {
    enabled: false,
    files: false,
};
const ON: Settings = Settings {
    enabled: true,
    files: true,
};

#[test]
fn manual_pull_obeys_desktop_access_without_turning_on_automatic_sync() -> Result<()> {
    let memory = MemoryClipboard::new(kind::CLIPBOARD);
    let mut policy = Policy::default();
    policy.update(OFF, ON, HostPolicy::default());
    policy.apply(&memory, true)?;
    assert!(memory.snapshot().active);
    assert!(!policy::snapshot(&memory).active);
    let epoch = memory.epoch();
    policy.apply(&memory, false)?;
    assert!(!memory.delivery_allowed(epoch));
    assert!(!memory.snapshot().active);
    policy.update(ON, OFF, HostPolicy::default());
    policy.apply(&memory, true)?;
    let status = policy::snapshot(&memory);
    assert!(status.active && status.files);
    Ok(())
}

#[test]
fn clipboard_revision_and_drag_token_are_independent() -> Result<()> {
    let mut policy = Policy::default();
    let mut drag = HostPolicy {
        token: 8,
        enabled: true,
        screens: vec![],
    };
    policy.update(ON, ON, drag.clone());
    let frame = wire::push(wire::Body::Release(wire::Release { offer: 1 }));
    let native = |payload| {
        drag_drop::encode(Packet {
            token: 8,
            drag: 5,
            sequence: 1,
            payload: Some(payload),
        })
    };
    let clipboard = policy.incoming(frame.clone());
    let files = policy.incoming(native(Payload::Files(frame))?);
    let cancel = policy.incoming(native(Payload::Cancel(true))?);
    let data = policy.incoming(peer::message(
        peer::FrameType::Transfer,
        &Chunk {
            stream: 2,
            kind: kind::DRAG,
            ..Default::default()
        },
    ));
    assert!(data.native && policy.current(&data));
    policy.update(OFF, OFF, drag.clone());
    assert!(policy.accept(clipboard).is_none());
    assert!(policy.current(&files));
    drag.enabled = false;
    policy.update(OFF, OFF, drag.clone());
    assert!(!policy.current(&data) && !policy.current(&files));
    assert!(policy.current(&cancel));
    drag.token = 9;
    policy.update(OFF, OFF, drag);
    assert!(!policy.current(&cancel));
    assert!(policy.accept(data).is_none());
    Ok(())
}

#[test]
fn rebinding_the_same_channel_id_discards_stale_frames() -> Result<()> {
    let receiver = Receiver::default();
    let old = receiver.bind(4);
    receiver.receive(old, b"queued")?;
    let next = receiver.bind(4);
    receiver.receive(old, b"stale")?;
    receiver.receive(next, b"current")?;
    let mut incoming = super::super::lock(&receiver.0).receiver.take().unwrap();
    assert_eq!(incoming.try_recv()?, b"current");
    assert!(incoming.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn backend_retries_replace_the_queue_but_keep_the_session_generation() -> Result<()> {
    use super::super::lock;
    use farwing_net::rtc::controller::ControllerPeer;

    let peer = ControllerPeer::loopback().await?;
    let replacement = ControllerPeer::loopback().await?;
    let session = async |owner: &ControllerPeer| -> Result<Channel> {
        Ok(owner
            .core()
            .open_channels()
            .await?
            .into_iter()
            .find(|channel| channel.label() == peer::channel::SESSION)
            .unwrap())
    };
    let channel = session(&peer).await?;
    let next = session(&replacement).await?;
    assert_eq!(channel.id(), next.id());
    let receiver = Receiver::default();
    let generation = receiver.bind(channel.id());
    let attach = |channel: &Channel, now| lock(&receiver.0).attach(channel, now);
    let mut now = Instant::now();
    let (_, mut rx) = attach(&channel, now).unwrap();
    let mut token = lock(&receiver.0).token;
    let second = Duration::from_secs(1);
    for attempt in 0..6 {
        receiver.receive(generation, b"queued before failure")?;
        drop(rx);
        // A stable backend earns a fresh budget after its third retry.
        let started = now;
        if attempt == 3 {
            now += Duration::from_secs(30);
        }
        assert!(lock(&receiver.0).failed(generation, started, now));
        receiver.receive(generation, b"during backoff")?;
        assert!(attach(&channel, now + Duration::from_millis(999)).is_none());
        now += second;
        assert!(attach(&next, now).is_none());
        let (bound, fresh) = attach(&channel, now).unwrap();
        assert_eq!(bound, generation);
        rx = fresh;
        assert_eq!(rx.capacity(), INBOX);
        let fresh_token = lock(&receiver.0).token;
        assert_ne!(fresh_token, token);
        token = fresh_token;
        receiver.receive(generation, b"fresh")?;
        assert_eq!(rx.try_recv()?, b"fresh");
        assert!(rx.try_recv().is_err());
    }
    drop(rx);
    assert!(lock(&receiver.0).failed(generation, now, now));
    assert!(attach(&channel, now + Duration::from_secs(60)).is_none());

    // A late failure from the old backend must not discard the next queue,
    // even before on_open has published the replacement channel.
    let new_generation = receiver.bind(next.id());
    assert!(!lock(&receiver.0).failed(generation, now, now));
    receiver.receive(new_generation, b"replacement")?;
    assert!(attach(&channel, now + second).is_none());
    let (bound, mut rx) = attach(&next, now).unwrap();
    assert_eq!(bound, new_generation);
    assert_eq!(rx.try_recv()?, b"replacement");
    peer.core().close().await?;
    replacement.core().close().await?;
    Ok(())
}

#[test]
fn offline_clipboard_answers_a_pull_without_opening_the_native_backend() -> Result<()> {
    let policy = Policy::default();
    let requests = wire::request(71, wire::Body::Pull(wire::Pull {}));
    let answer = policy.unavailable(Some(&requests[0]))?.unwrap();
    let (header, body) = peer::decode(&answer.data)?;
    assert!(
        matches!(wire::decode(&header,body)?,wire::Received::Failure(71,_,reason) if reason==wire::reason::UNAVAILABLE)
    );
    assert!(policy.unavailable(Some(&answer.data))?.is_none());
    Ok(())
}

#[tokio::test]
async fn user_worker_discards_old_inputs_and_outputs_on_policy_change() -> Result<()> {
    let (queue, worker) = Queue::new(Arc::new(|| {}));
    let pull = |id| wire::request(id, wire::Body::Pull(wire::Pull {})).remove(0);
    let mut processed = 0;
    let mut drain = || -> Result<()> {
        let stop = CancellationToken::new();
        worker.run(
            &stop,
            &mut (),
            |_, policy, packet| {
                processed += usize::from(packet.is_some());
                Ok((Status::default(), policy.unavailable(packet.as_deref())?))
            },
            |_, wait| {
                assert!(matches!(wait, Wait::Idle));
                stop.cancel();
                Ok(())
            },
        )
    };
    queue.policy(ON, OFF, HostPolicy::default());
    queue.receive(pull(1))?;
    queue.policy(OFF, OFF, HostPolicy::default());
    queue.receive(pull(2))?;
    drain()?;
    queue.policy(OFF, ON, HostPolicy::default());
    queue.receive(pull(3))?;
    drain()?;
    assert_eq!(processed, 2);
    drop(worker);
    let reply = queue.next().await.unwrap();
    let (header, body) = peer::decode(&reply.data)?;
    assert!(matches!(
        wire::decode(&header, body)?,
        wire::Received::Failure(3, _, _)
    ));
    assert!(queue.next().await.is_none());
    Ok(())
}

#[tokio::test]
async fn full_worker_output_stops_on_cancellation_without_reordering() -> Result<()> {
    let (queue, worker) = Queue::new(Arc::new(|| {}));
    for id in 1..=33 {
        queue.receive(wire::request(id, wire::Body::Pull(wire::Pull {})).remove(0))?;
    }
    let stop = CancellationToken::new();
    worker.run(
        &stop,
        &mut (),
        |_, policy, packet| Ok((Status::default(), policy.unavailable(packet.as_deref())?)),
        |_, wait| {
            assert!(matches!(wait, Wait::Output));
            stop.cancel();
            Ok(())
        },
    )?;
    drop(worker);
    for id in 1..=32 {
        let reply = queue.next().await.unwrap();
        let (header, _) = peer::decode(&reply.data)?;
        assert_eq!(header.request_id, id);
    }
    assert!(queue.next().await.is_none());
    Ok(())
}
