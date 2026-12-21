use super::*;
use std::cell::RefCell;

type Attempt = (Request, oneshot::Sender<Result<Reply>>);

#[derive(Clone)]
struct Local(mpsc::UnboundedSender<Attempt>);

impl Backend for Local {
    fn server(&self) -> Result<ServerConfig> {
        ServerConfig::new("https://example.test", Some(&"ab".repeat(32)), None)
    }

    async fn register(&self, request: Request) -> Result<Reply> {
        let (reply, receive) = oneshot::channel();
        self.0.send((request, reply)).unwrap();
        receive.await?
    }
}

async fn attempt(requests: &mut mpsc::UnboundedReceiver<Attempt>) -> Attempt {
    tokio::time::timeout(std::time::Duration::from_secs(5), requests.recv())
        .await
        .expect("registration attempt timed out")
        .expect("queue stopped")
}

fn accepted(request: Request) -> Reply {
    Reply {
        sent: request.identity,
        server_key: request.server_key,
        device_id: "abcdefghijklmnop".into(),
    }
}

#[tokio::test]
async fn concurrent_requests_share_the_retry_after_a_profile_change() -> Result<()> {
    let (send, mut requests) = mpsc::unbounded_channel();
    let runtime = Runtime::start(RefCell::new(NativeIdentity::generate()?), Local(send))?;
    let device = runtime.handle();
    let (first, second, changed) = tokio::join!(device.ensure(false), device.ensure(true), async {
        let (request, reply) = attempt(&mut requests).await;
        assert_eq!(request.identity.device_name(), None);
        device.set_name(String::new(), "Office".into()).await?;
        let policy = DevicePolicy::default();
        device.set_policy(policy).await?;
        assert!(reply.send(Ok(accepted(request))).is_ok());
        let (retry, reply) = attempt(&mut requests).await;
        assert_eq!(retry.identity.device_name(), Some("Office"));
        assert_eq!(retry.identity.policy(), policy);
        assert!(reply.send(Ok(accepted(retry))).is_ok());
        anyhow::Ok(())
    });
    changed?;
    let identity = first?;
    assert_eq!(identity, second?);
    assert_eq!(identity, device.identity());
    assert_eq!(identity, device.ensure(false).await?);
    assert_eq!(identity.device_name(), Some("Office"));
    assert!(requests.try_recv().is_err());
    runtime.close().await;
    Ok(())
}

#[tokio::test]
async fn closing_the_queue_drops_the_request_and_releases_every_waiter() -> Result<()> {
    let (send, mut requests) = mpsc::unbounded_channel();
    let runtime = Runtime::start(RefCell::new(NativeIdentity::generate()?), Local(send))?;
    let device = runtime.handle();
    let before = device.identity();
    let (first, second, ()) = tokio::join!(device.ensure(true), device.ensure(false), async {
        let (_, reply) = attempt(&mut requests).await;
        runtime.close().await;
        assert!(reply.is_closed());
    });
    assert!(first.is_err() && second.is_err());
    assert_eq!(device.identity(), before);
    assert!(device.ensure(true).await.is_err());
    Ok(())
}
