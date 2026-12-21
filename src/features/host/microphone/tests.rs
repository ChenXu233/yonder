//! Run the shared participant mixer with the production Opus decoder and a memory sink.
use super::*;
use crate::media::audio::encoder;
use bytes::Bytes;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

static REGISTRY: LazyLock<shared::Registry> = LazyLock::new(Default::default);
static OPENED: AtomicUsize = AtomicUsize::new(0);
static PLAYED: AtomicBool = AtomicBool::new(false);

struct Grant(Arc<AtomicBool>);

impl shared::Access for Grant {
    fn requested(&self) -> bool {
        true
    }
    fn microphone_granted(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    fn audio_defaults(&self) -> DefaultDevices {
        DefaultDevices::Keep
    }
    fn microphone_status(&self, _: Status) {}
}

struct Memory;

impl shared::Backend for Memory {
    type Decoder = mix::Decoder;
    type Bridge = Sink;
    type Routing = Self;
    type Priority = ();

    fn priority() -> Result<()> {
        Ok(())
    }
}

impl shared::Routing for Memory {
    fn new() -> Self {
        Memory
    }
    fn apply(&mut self, speakers: bool, microphone: bool) -> Result<()> {
        assert!(!speakers && !microphone);
        Ok(())
    }
    fn maintain(&mut self) -> Result<()> {
        Ok(())
    }
    fn reset(&mut self) {}
}

struct Sink(shared::State);

impl shared::Bridge for Sink {
    fn open() -> Result<Self> {
        OPENED.fetch_add(1, Ordering::Relaxed);
        Ok(Sink(shared::State::default()))
    }
    fn enable(&mut self, enabled: bool) -> Result<shared::State> {
        self.0.microphone_running = enabled;
        Ok(self.0)
    }
    fn state(&mut self) -> Result<shared::State> {
        Ok(self.0)
    }
    fn write(&mut self, samples: &[f32]) -> Result<()> {
        assert_eq!(samples.len(), 240);
        if samples.iter().any(|v| v.abs() > 0.01) {
            PLAYED.store(true, Ordering::Release);
        }
        Ok(())
    }
    fn wait(&mut self, _: u32) -> Result<()> {
        std::thread::sleep(Duration::from_millis(2));
        Ok(())
    }
}

#[tokio::test]
async fn microphone_mix_shares_one_endpoint_and_mutes_each_participant_independently() -> Result<()>
{
    let start = |allowed| {
        shared::Session::new::<Memory>(
            &REGISTRY,
            Grant(allowed),
            CancellationToken::new(),
            Arc::new(AtomicBool::new(true)),
        )
    };
    let permit = Arc::new(AtomicBool::new(false));
    let first = start(permit.clone())?;
    let second = start(Arc::new(AtomicBool::new(true)))?;
    let a = first.receiver();
    let b = second.receiver();
    assert_eq!(
        shared::refusal(&a.policy(true).await.unwrap_err()),
        crate::protocol::microphone::NOT_ALLOWED
    );
    assert_eq!(OPENED.load(Ordering::Relaxed), 0);
    permit.store(true, Ordering::Release);
    a.policy(true).await?;
    b.policy(true).await?;
    a.policy(false).await?;
    assert!(!a.status().borrow().enabled);
    assert!(b.status().borrow().active);

    let config = encoder::Config::negotiated("stereo=1", Some(20))?;
    let mut opus = encoder::create_encoder(config).unwrap();
    let samples: Vec<f32> = (0..1920)
        .map(|i| ((i / 2) as f32 * 0.1).sin() * 0.3)
        .collect();
    let generation = b.select_source();
    let mut buffer = [0; encoder::MAX_PACKET];
    for seq in 1..=8u16 {
        let len = opus.encode_float_to_slice(&samples, &mut buffer).unwrap();
        b.receive(
            generation,
            Bytes::copy_from_slice(&buffer[..len]),
            seq,
            u32::from(seq) * 960,
        );
    }
    tokio::time::timeout(Duration::from_secs(3), async {
        while !PLAYED.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    b.policy(false).await?;
    a.policy(true).await?;
    assert_eq!(OPENED.load(Ordering::Relaxed), 1);
    permit.store(false, Ordering::Release);
    assert_eq!(
        shared::refusal(&a.policy(true).await.unwrap_err()),
        crate::protocol::microphone::NOT_ALLOWED
    );
    a.transport_lost();
    b.transport_lost();
    drop((first, second));
    Ok(())
}
