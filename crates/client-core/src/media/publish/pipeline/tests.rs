//! The production capture loop and registry with a finite, in-memory source.
use super::*;
use crate::media::capture::{Frame, FrameSource, Screen, Source, SourceGone};
use crate::media::encoding::{Encoded, Format, FrameControl};
use crate::media::geometry::Tier;
use crate::media::publish::encode_group::{Joining, Key, Membership, Registry, Vote};
use std::sync::atomic::AtomicBool;

struct Pictures {
    source: Source,
    sequence: u8,
    still: bool,
}

impl FrameSource for Pictures {
    type Device = u64;
    type Frame = Frame<u8>;

    fn device(&self) -> &u64 {
        &1
    }
    fn generation(&self) -> u64 {
        u64::from(self.sequence >= 4)
    }
    fn available(&self) -> bool {
        true
    }
    fn hdr_available(&self) -> bool {
        false
    }
    fn backend_name(&self) -> &'static str {
        "test"
    }
    fn descriptor(&self) -> Source {
        self.source.clone()
    }

    fn next(
        &mut self,
        timeout: u32,
        _: Tier,
        _: bool,
        _: bool,
        _: (u32, u32),
    ) -> Result<Option<Frame<u8>>> {
        self.sequence += 1;
        match self.sequence {
            1 => Ok(None),
            3 if self.still => {
                assert_eq!(timeout, 0, "the pending image must not wait for a new one");
                Ok(None)
            }
            2..=4 => Ok(Some(Frame {
                width: 1280,
                height: 720,
                texture: self.sequence,
                captured: Instant::now(),
                is_new: true,
                hdr_metadata: None,
                storage: None,
            })),
            _ => Err(SourceGone.into()),
        }
    }
}

const NORMAL: u64 = 2;
const BUSY_ONCE: u64 = 3;
const REJECT: u64 = 4;

struct Memory<const STILL: bool = false> {
    opened: u8,
    adapter: u64,
}

impl<const STILL: bool> Backend for Memory<STILL> {
    type Device = u64;
    type Texture = u8;
    type Encoder = Self;
    type Transfer = ();
    type Delivery = Box<Frame<u8>>;

    fn new() -> Result<Self> {
        Ok(Self {
            opened: 0,
            adapter: 0,
        })
    }
    fn open(&mut self, source: &Source, _: bool) -> Result<Box<Frames<Self>>> {
        Ok(Box::new(Pictures {
            source: source.clone(),
            sequence: 0,
            still: STILL,
        }))
    }
    fn encoding_device(&mut self, _: &u64, _: &Source, key: &Key) -> Result<u64> {
        Ok(key.adapter)
    }
    fn device_lost(_: &u64) -> bool {
        false
    }
    fn reset_device(&mut self) {
        unreachable!()
    }
    fn open_encoder(
        &mut self,
        _: &u64,
        key: &Key,
        _: (u32, u32),
        _: Rate,
        _: Color,
    ) -> Result<Self> {
        self.opened += 1;
        Ok(Self {
            opened: self.opened,
            adapter: key.adapter,
        })
    }
    fn transfer(
        state: &mut Option<()>,
        _: &u64,
        destination: &u64,
        frame: &Frame<u8>,
        _: &AtomicBool,
    ) -> Result<Option<Self::Delivery>> {
        let reused = state.replace(()).is_some();
        if frame.texture == 4 {
            assert!(!reused, "never transfer across generations");
        } else if frame.texture == 3 {
            assert!(reused);
        }
        if *destination == BUSY_ONCE && frame.texture == 2 && !reused {
            return Ok(None);
        }
        let mut copy = frame.clone();
        copy.texture += 10;
        Ok(Some(Box::new(copy)))
    }
}

impl<const STILL: bool> Encoder<Memory<STILL>> for Memory<STILL> {
    fn implementation(&self) -> i32 {
        5
    }
    fn maximum_size(&self) -> (u32, u32) {
        (1280, 720)
    }
    fn ltr_slots(&self) -> u8 {
        0
    }
    fn reconfigure_stream(
        &mut self,
        _: &u64,
        _: (u32, u32),
        _: Format,
        _: Rate,
        _: Color,
    ) -> Result<bool> {
        unreachable!()
    }
    fn configure_rate(&mut self, _: Rate) -> Result<bool> {
        Ok(false)
    }
    fn encode_with(
        &mut self,
        texture: &u8,
        timestamp_100ns: i64,
        control: FrameControl,
        _: &Arc<AtomicBool>,
    ) -> Result<Vec<Encoded>> {
        if self.adapter == REJECT {
            return Err(encoder::SwitchCandidate("unsupported format".into()).into());
        }
        Ok(vec![Encoded {
            data: vec![self.opened, *texture],
            keyframe: control.keyframe,
            timestamp_100ns,
            is_new: false,
            timing: None,
            format: Format::AVC,
            color: Color::Sdr.space(None),
            meta: None,
            ltr: Default::default(),
        }])
    }
}

type Viewer = (Membership, tokio::sync::mpsc::Receiver<Encoded>);

fn two_viewers(adapter: u64) -> Result<(Arc<Group>, Start, Viewer, Viewer)> {
    let screen = Screen {
        id: 0,
        device_name: "D1".into(),
        display_name: "Screen".into(),
        width: 1280,
        height: 720,
        left: 0,
        top: 0,
        primary: true,
        fps: 60,
        hdr: false,
        dpi_scale: None,
        adapter: 1,
        render_adapter: None,
        identity: None,
    };
    let (tx, starts) = std::sync::mpsc::channel();
    let registry = Arc::new(Registry::new(move |g, s| tx.send((g, s)).unwrap()));
    let key = Key {
        source: screen.device_name.clone(),
        adapter,
        backend: Implementation::Software,
        format: Format::AVC,
        hdr: false,
        maximum: (1280, 720),
        fps: 60,
        cursor: false,
        cinema: false,
        target: parameters::Target::Tier(Tier::P720),
        isolated: 0,
        low: false,
    };
    let join = || {
        let (frames, rx) = tokio::sync::mpsc::channel(4);
        let member = registry.join(
            key.clone(),
            key.maximum,
            4,
            Joining {
                frames,
                clock: Instant::now(),
                av1_visible_size: true,
                start: Start {
                    source: Source::Screen(screen.clone()),
                    gpu_compatibility: false,
                },
            },
        );
        member.vote(Some(Vote {
            peak: 2_000_000,
            ratio: 0.,
            fps: 60,
        }));
        (member, rx)
    };
    let first = join();
    let second = join();
    let (group, start) = starts.try_recv()?;
    assert!(starts.try_recv().is_err());
    Ok((group, start, first, second))
}

#[test]
fn a_reopened_screen_rebuilds_devices_and_supplies_fresh_keyframes_to_both_members() -> Result<()> {
    let (group, start, (mut first, a), (second, b)) = two_viewers(NORMAL)?;
    assert!(run::<Memory>(&group, start).unwrap_err().is::<SourceGone>());
    for mut rx in [a, b] {
        for expected in [[1, 12], [1, 13], [2, 14]] {
            let frame = rx.try_recv()?;
            assert_eq!(frame.data, expected);
            if expected[1] != 13 {
                assert!(frame.keyframe);
            }
            assert!(frame.is_new && frame.timing.is_some() && frame.meta.is_some());
        }
        assert!(rx.try_recv().is_err());
    }
    assert_eq!(first.output_changed().unwrap().capture, "test");
    drop(first);
    assert!(!group.stopped());
    drop(second);
    assert!(group.stopped());
    Ok(())
}

#[test]
fn a_busy_transfer_skips_the_frame_and_both_viewers_start_on_the_next_keyframe() -> Result<()> {
    let (group, start, (_first, a), (_second, b)) = two_viewers(BUSY_ONCE)?;
    assert!(run::<Memory>(&group, start).unwrap_err().is::<SourceGone>());
    for mut rx in [a, b] {
        let frame = rx.try_recv()?;
        assert_eq!(frame.data, [1, 13]);
        assert!(frame.keyframe);
        assert_eq!(rx.try_recv()?.data, [2, 14]);
        assert!(rx.try_recv().is_err());
    }
    Ok(())
}

#[test]
fn a_quiet_screen_keeps_its_first_picture_when_the_transfer_was_busy() -> Result<()> {
    let (group, start, (_first, a), (_second, b)) = two_viewers(BUSY_ONCE)?;
    assert!(
        run::<Memory<true>>(&group, start)
            .unwrap_err()
            .is::<SourceGone>()
    );
    for mut rx in [a, b] {
        let first = rx.try_recv()?;
        assert!(first.keyframe && first.is_new);
        assert_eq!(first.data, [1, 12]);
        assert_eq!(rx.try_recv()?.data, [2, 14]);
        assert!(rx.try_recv().is_err());
    }
    Ok(())
}

#[test]
fn a_waiting_viewer_can_trigger_a_poll_without_consuming_the_keyframe() -> Result<()> {
    let (group, _, (first, _a), (_second, _b)) = two_viewers(NORMAL)?;
    let now = Instant::now();
    assert!(group.take_keyframe(now));
    assert!(!group.keyframe_due(now));
    first.request_keyframe();
    assert!(group.keyframe_due(now));
    assert!(group.take_keyframe(now));
    assert!(!group.keyframe_due(now));
    Ok(())
}

#[test]
fn a_rejected_candidate_tells_both_viewers_to_switch() -> Result<()> {
    let (group, start, (first, mut a), (second, mut b)) = two_viewers(REJECT)?;
    spawn::<Memory>(group, start);
    let deadline = Instant::now() + Duration::from_secs(5);
    while first.ended().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(matches!(first.ended(), Some(End::Candidate)));
    assert!(matches!(second.ended(), Some(End::Candidate)));
    assert!(a.try_recv().is_err() && b.try_recv().is_err());
    Ok(())
}
