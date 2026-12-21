use super::*;
use farwing_net::nat;
use farwing_net::rtc::ConnectionCore;

#[derive(Clone)]
struct Policy(watch::Sender<u64>);

impl Access for Policy {
    fn requested(&self) -> bool {
        true
    }
    fn port_policy(&self) -> (bool, u64) {
        (true, *self.0.borrow())
    }
    fn port_changes(&self) -> watch::Receiver<u64> {
        self.0.subscribe()
    }
    fn port_status(&self, _: Status) {}
    fn record_port(&self, _: String) {
        panic!("unexpected outbound connection")
    }
}

fn open(host: &str) -> wire::Open {
    wire::Open {
        stream: 5,
        proto: wire::proto::TCP,
        host: host.into(),
        port: 9000,
    }
}

#[tokio::test]
async fn the_host_only_resolves_unicast_addresses() -> Result<()> {
    for host in [
        "0.0.0.0",
        "255.255.255.255",
        "224.0.0.1",
        "[::]",
        "[ff02::1]",
    ] {
        let request = open(host);
        request.validate()?;
        assert_eq!(
            resolve(&request).await.unwrap_err().0,
            wire::code::NOT_UNICAST
        );
    }
    assert_eq!(
        resolve(&open("[::1]")).await.unwrap(),
        vec!["[::1]:9000".parse::<SocketAddr>()?]
    );
    Ok(())
}

#[tokio::test]
async fn queued_opens_expire_on_permission_change_and_channel_replacement() -> Result<()> {
    let core = ConnectionCore::new(
        Default::default(),
        webrtc::interceptor::registry::Registry::new(),
        ConnectionCore::settings(false),
        Default::default(),
        nat::Config {
            aggressive_punching: false,
            port_mapping: false,
            discovery: Arc::new(nat::Discovery::new(|| None)),
        },
    )
    .await?;
    let tunnel = core
        .open_channels()
        .await?
        .into_iter()
        .find(|c| c.label() == crate::protocol::peer::channel::TUNNEL)
        .unwrap();
    let policy = Policy(watch::channel(1).0);
    let connected = Arc::new(AtomicBool::new(true));
    let (receiver, mut rx) = Receiver::new(policy.clone(), connected.clone());
    let bytes = wire::encode(Body::Open(open("127.0.0.1")));
    receiver.bind(&tunnel).await;
    receiver.receive(&tunnel, &bytes).await?;
    let request = rx.try_recv()?;
    assert!(
        receiver
            .denial(request.generation, request.policy, &request.open, 0)
            .is_none()
    );
    assert_eq!(
        receiver
            .denial(
                request.generation,
                request.policy,
                &request.open,
                MAX_STREAMS
            )
            .unwrap()
            .0,
        wire::code::LIMIT
    );

    policy.0.send_replace(2);
    assert!(!receiver.permitted(request.generation, request.policy));
    receiver.receive(&tunnel, &bytes).await?;
    let current = rx.try_recv()?;
    assert!(receiver.permitted(current.generation, current.policy));
    let (stream, _) = receiver
        .transport
        .register(current.open.stream, CancellationToken::new())?;
    assert_eq!(
        receiver
            .denial(current.generation, current.policy, &current.open, 0)
            .unwrap()
            .0,
        wire::code::PROTOCOL
    );

    receiver.close(&tunnel);
    assert!(stream.stop.is_cancelled());
    receiver.bind(&tunnel).await;
    assert!(!receiver.permitted(current.generation, current.policy));
    receiver.receive(&tunnel, &bytes).await?;
    let latest = rx.try_recv()?;
    connected.store(false, Ordering::Release);
    assert!(!receiver.permitted(latest.generation, latest.policy));
    receiver.close(&tunnel);
    core.close().await
}
