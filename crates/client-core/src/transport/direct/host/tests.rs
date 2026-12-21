//! Real TLS sockets restricted to loopback, with independent temporary profiles.
use super::*;
use crate::account::api::ClientIdentity;
use crate::transport::direct::{Target, client, listener};
use farwing_net::signal::Incoming;
use tokio::sync::oneshot;

#[derive(Clone)]
struct Local {
    device: LocalDevice,
    assistance: assist::Handle,
}

impl Client for Local {
    fn direct_device(&self) -> Result<LocalDevice> {
        Ok(self.device.clone())
    }
    fn is_active(&self) -> bool {
        true
    }
    fn requested(&self) -> bool {
        true
    }
    fn assistance(&self) -> &assist::Handle {
        &self.assistance
    }
    fn account_user_id(&self) -> Option<String> {
        None
    }
    fn offline(&self) -> bool {
        true
    }
    async fn refresh_account_cache(&self) -> Result<()> {
        unreachable!()
    }
    fn lan_ipv4_addresses() -> Vec<Ipv4Addr> {
        Vec::new()
    }
}

fn device(name: &str) -> Result<LocalDevice> {
    let key = farwing_protocol::crypto::DeviceKey::generate();
    LocalDevice::from_identity(ClientIdentity::new(name, "", &key.seed())?, name.into())
}

#[tokio::test]
async fn paired_controller_and_host_share_the_router_until_the_direct_session_ends() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("farwing-direct-{}", uuid::Uuid::new_v4()));
    let host_dir = dir.join("host");
    let guest_dir = dir.join("controller");
    let records = store::Store::new(move || Ok(host_dir.clone()));
    let history = store::Store::new(move || Ok(guest_dir.clone()));
    let host = Local {
        device: device("host")?,
        assistance: assist::Handle::new(records.clone(), || Some(false)),
    };
    let controller = device("controller")?;
    let router = Router::new();
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let port = socket.local_addr()?.port();
    let target = Target::parse(&format!("127.0.0.1:{port}"))?;
    let shared = Shared::new(
        host.clone(),
        router.clone(),
        records.clone(),
        host.direct_device()?,
        tokio_rustls::TlsAcceptor::from(listener::server_tls()?),
        port,
    );
    let stop = shared.cancel.clone();
    let serving = tokio::spawn(shared.accept(socket));
    let result = timeout(Duration::from_secs(12), async {
        let cancel = CancellationToken::new();
        let id = &host.device.identity.device_id;
        let (shown, code) = oneshot::channel();
        let (agree, agreed) = oneshot::channel();
        host.assistance.touch_ui();
        let pair = client::pair(
            &target,
            id,
            &controller,
            move |c| {
                let _ = shown.send(c);
            },
            agreed,
            &cancel,
            &history,
        );
        let confirm = async {
            let code = code.await?;
            let request = loop {
                if let Some(request) = host.assistance.snapshot().pending {
                    break request;
                }
                tokio::task::yield_now().await;
            };
            assert_eq!(request.pairing.as_deref(), Some(code.as_str()));
            host.assistance
                .answer(request.id, request.token, true, true)?;
            assert!(!records.has_trusted());
            agree.send(()).unwrap();
            anyhow::Ok(())
        };
        let (paired, ()) = tokio::try_join!(pair, confirm)?;
        assert_eq!(&paired.device_id, id);
        assert!(
            records
                .find_trusted(&controller.identity.public_key())
                .unwrap()
                .paired
        );
        assert!(history.known_host(id).unwrap().trusted);

        let connected = client::connect(
            &target,
            &controller,
            client::Auth::Key,
            Some(id),
            &cancel,
            &history,
        )
        .await?;
        assert_eq!(connected.relation, Relation::Trusted);
        let mut signal = connected.signal;
        let started = signal
            .start_control(&SessionStart {
                attempt_id: uuid::Uuid::new_v4().to_string(),
                options: Default::default(),
                purpose: Some(Purpose::Desktop),
                visit: String::new(),
            })
            .await?;
        let sid = started.session_id.as_str();
        let incoming = router.recv().await.unwrap();
        assert_eq!(incoming.kind, types::SESSION_INCOMING);
        assert_eq!(incoming.sid.as_deref(), Some(sid));
        let info = incoming.body::<SessionIncoming>()?;
        assert_eq!(info.participant_id, started.participant_id);
        assert_eq!(info.controller.device_id, controller.identity.device_id);
        assert_eq!(info.relation, Relation::Trusted);
        assert_eq!(info.grants, started.grants);
        assert_eq!(router.session_ports(sid).unwrap().0, port);

        signal.send(Envelope::new(types::RTC_OFFER, ()).with_sid(sid))?;
        assert_eq!(router.recv().await.unwrap().kind, types::RTC_OFFER);
        assert!(
            router
                .route(Envelope::new(types::RTC_ANSWER, ()).with_sid(sid))
                .is_ok()
        );
        let Incoming::Message(answer) = signal.next_event().await? else {
            bail!("expected the direct answer");
        };
        assert_eq!(answer.kind, types::RTC_ANSWER);
        signal.send(Envelope::new(types::SESSION_END, ()).with_sid(sid))?;
        let ended = router.recv().await.unwrap();
        assert_eq!(ended.kind, types::SESSION_ENDED);
        assert_eq!(ended.body::<SessionEnd>()?.reason, reason::CONTROLLER_LEFT);
        signal.close().await?;
        while router.is_direct(sid) {
            tokio::task::yield_now().await;
        }
        anyhow::Ok(())
    })
    .await;
    stop.cancel();
    serving.await?;
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    result?
}
