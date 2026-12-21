use super::*;
use crate::media::publish::format::{Backend, Format};
use crate::media::publish::parameters::Target;

/// Tiers 1–4, else a custom bitrate of that many Mbit/s.
fn target(quality: i32) -> Target {
    use crate::media::geometry::Tier;
    match quality {
        1..=4 => Target::Tier(Tier::ALL[quality as usize - 1]),
        _ => Target::Custom {
            bps: quality as u32 * 1_000_000,
        },
    }
}
fn key(source: &str, quality: i32) -> Key {
    Key {
        source: source.into(),
        adapter: 1,
        backend: Backend::Nvidia,
        format: Format::AVC,
        hdr: false,
        maximum: (3840, 2160),
        fps: 60,
        cursor: true,
        cinema: false,
        target: target(quality),
        isolated: 0,
        low: false,
    }
}

fn vote(peak: u32, ratio: f64, fps: u32) -> Vote {
    Vote { peak, ratio, fps }
}

const SDR: crate::media::video_color::VideoColorSpace =
    crate::media::video_color::VideoColorSpace {
        primaries: 1,
        transfer: 1,
        matrix: 1,
        range: 1,
        hdr_metadata: None,
    };

fn frame(keyframe: bool, timestamp_100ns: i64) -> Encoded {
    Encoded {
        data: vec![1, 2, 3],
        keyframe,
        timestamp_100ns,
        is_new: true,
        timing: None,
        meta: None,
        ltr: Default::default(),
        format: Format::AVC,
        color: SDR,
    }
}

/// A member whose frames arrive on the returned receiver.
fn joining(clock: Instant) -> (Joining, mpsc::Receiver<Encoded>) {
    let (frames, received) = mpsc::channel(1);
    (
        Joining {
            frames,
            clock,
            av1_visible_size: true,
            start: Start {
                source: crate::media::capture::Source::Screen(crate::media::capture::Screen {
                    id: 0,
                    device_name: "D1".into(),
                    display_name: "Display".into(),
                    width: 1920,
                    height: 1080,
                    left: 0,
                    top: 0,
                    primary: true,
                    fps: 60,
                    dpi_scale: None,
                    hdr: false,
                    adapter: 1,
                    render_adapter: None,
                    identity: None,
                }),
                gpu_compatibility: false,
            },
        },
        received,
    )
}

fn join(
    registry: &Arc<Registry>,
    key: Key,
    size: (u32, u32),
) -> (Membership, mpsc::Receiver<Encoded>) {
    let (joining, frames) = joining(Instant::now());
    (registry.join(key, size, MAX_ENCODERS, joining), frames)
}

#[test]
fn same_key_shares_and_different_key_opens_another() {
    let registry = Arc::new(Registry::default());
    let (a, _) = join(&registry, key("D1", 2), (1920, 1080));
    let (b, _) = join(&registry, key("D1", 2), (1920, 1080));
    assert_eq!(a.group_serial(), b.group_serial());
    assert_eq!(registry.len(), 1);
    let (c, _) = join(&registry, key("D1", 3), (2560, 1440));
    assert_ne!(c.group_serial(), a.group_serial());
    assert_eq!(registry.len(), 2);
    // A member's request is the pipeline's next keyframe.
    let group = a.group.clone();
    assert!(!group.take_keyframe(Instant::now()));
    b.request_keyframe();
    assert!(group.take_keyframe(Instant::now()));
    assert!(!group.take_keyframe(Instant::now()));
}

#[test]
fn a_member_alone_retunes_its_pipeline_in_place() {
    let registry = Arc::new(Registry::default());
    let (mut a, _) = join(&registry, key("D1", 2), (1920, 1080));
    let serial = a.group_serial();
    // Taking control: the cursor leaves the picture, the stream stays.
    let uncursored = Key {
        cursor: false,
        ..key("D1", 3)
    };
    assert!(registry.retune(&mut a, &uncursored));
    assert_eq!(
        (a.group_serial(), a.group_key()),
        (serial, uncursored.clone())
    );
    assert_eq!(a.wanted, uncursored);
    // Another encoder or format is another pipeline.
    let other = Key {
        format: Format {
            chroma: 3,
            ..Format::AVC
        },
        ..uncursored.clone()
    };
    assert!(!registry.retune(&mut a, &other));
    let lossless = Key {
        target: Target::Lossless,
        ..uncursored.clone()
    };
    assert!(!registry.retune(&mut a, &lossless));
    // Shared: the others keep their stream.
    let (b, _) = join(&registry, uncursored.clone(), (1920, 1080));
    assert_eq!(b.group_serial(), serial);
    assert!(!registry.retune(&mut a, &key("D1", 2)));
    drop(b);
    // A group that already has the key takes the member instead.
    let (_c, _) = join(&registry, key("D1", 4), (1920, 1080));
    assert!(!registry.retune(&mut a, &key("D1", 4)));
    assert!(registry.retune(&mut a, &key("D1", 1)));
}

#[test]
fn limit_of_four_encoders_shares_the_closest() {
    let registry = Arc::new(Registry::default());
    let held: Vec<_> = (1..=4)
        .map(|quality| {
            let size =
                [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)][quality as usize - 1];
            join(&registry, key("D1", quality), size)
        })
        .collect();
    assert_eq!(registry.len(), 4);
    let (extra, _) = join(&registry, key("D1", 6), (2560, 1440));
    assert_eq!(registry.len(), 4);
    assert_eq!(extra.group_key().target, target(3));
    // Another screen cannot share: over the limit.
    let (other, _) = join(&registry, key("D2", 2), (1920, 1080));
    assert_eq!(other.group_key().source, "D2");
    assert_eq!(registry.len(), 5);
    drop(held);
}

#[test]
fn closest_prefers_same_encoder_then_not_larger_then_nearest() {
    let wanted = key("D1", 3);
    let mut other_encoder = key("D1", 2);
    other_encoder.backend = Backend::Software;
    let groups = vec![
        (other_encoder, (2560, 1440)),
        (key("D1", 4), (3840, 2160)),
        (key("D1", 1), (1280, 720)),
        (key("D2", 3), (2560, 1440)),
    ];
    assert_eq!(
        choose(&groups, &wanted, (2560, 1440), 4),
        Choice::Closest(2)
    );
    // Nothing smaller: the nearest larger one.
    let groups = vec![(key("D1", 4), (3840, 2160)), (key("D1", 5), (5120, 2880))];
    assert_eq!(
        choose(&groups, &wanted, (2560, 1440), 2),
        Choice::Closest(0)
    );
    // Below the limit a new encoder opens; an exact key always joins.
    assert_eq!(choose(&groups, &wanted, (2560, 1440), 4), Choice::Create);
    assert_eq!(
        choose(&groups, &key("D1", 5), (5120, 2880), 1),
        Choice::Exact(1)
    );
    let mut hevc = key("D1", 3);
    hevc.format = Format {
        codec: crate::media::encoding::Codec::H265,
        ..Format::AVC
    };
    assert_eq!(choose(&groups, &hevc, (2560, 1440), 2), Choice::OverLimit);
}

#[test]
fn closest_of_equal_size_prefers_the_nearest_frame_rate() {
    let at = |fps: u32, quality: i32| Key {
        fps,
        ..key("D1", quality)
    };
    let groups = vec![
        (at(30, 2), (1920, 1080)),
        (at(144, 3), (1920, 1080)),
        (at(60, 4), (1920, 1080)),
        (at(144, 2), (2560, 1440)),
    ];
    assert_eq!(
        choose(&groups, &at(90, 5), (1920, 1080), 4),
        Choice::Closest(2)
    );
    assert_eq!(
        choose(&groups, &at(120, 5), (1920, 1080), 4),
        Choice::Closest(1)
    );
}

#[test]
fn frames_reach_active_members_from_a_keyframe_on_their_clocks() {
    let registry = Arc::new(Registry::default());
    let clock = Instant::now();
    let (a, mut a_frames) = join(&registry, key("D1", 2), (1920, 1080));
    let (b_joining, mut b_frames) = joining(clock + Duration::from_micros(500));
    let b = registry.join(key("D1", 2), (1920, 1080), MAX_ENCODERS, b_joining);
    let group = a.group.clone();
    a.vote(Some(vote(5_000_000, 0.0, 60)));
    b.vote(Some(vote(2_000_000, 0.0, 60)));
    assert_eq!(group.aggregate().unwrap().peak, 2_000_000);
    // Waiting members want a keyframe; a delta frame reaches nobody.
    assert!(group.take_keyframe(Instant::now()));
    group.publish(&frame(false, 10_000), clock);
    assert!(a_frames.try_recv().is_err());
    group.publish(&frame(true, 10_000), clock);
    assert_eq!(b_frames.try_recv().unwrap().timestamp_100ns, 5_000);
    let at_a = a_frames.try_recv().unwrap();
    assert!(at_a.keyframe);
    // Both queues hold one frame: a single member would be waited for,
    // two are left behind only after the patience runs out.
    group.publish(&frame(false, 20_000), clock);
    let now = Instant::now();
    assert!(group.backpressure(now, Duration::from_millis(100)));
    assert!(!group.backpressure(now + Duration::from_millis(200), Duration::from_millis(100)));
    // A full queue loses the frame: that member starts over.
    a_frames.try_recv().unwrap();
    group.publish(&frame(false, 30_000), clock);
    assert!(b_frames.try_recv().is_ok());
    assert!(
        b_frames.try_recv().is_err(),
        "b missed the frame while full"
    );
    group.publish(&frame(false, 40_000), clock);
    assert!(b_frames.try_recv().is_err(), "b waits for a keyframe");
    group.publish(&frame(true, 50_000), clock);
    assert!(b_frames.try_recv().unwrap().keyframe);
    drop(a);
    drop(b);
    assert_eq!(registry.len(), 0);
}

#[test]
fn rebase_moves_frames_between_clocks() {
    let clock = Instant::now();
    let encoded = rebase(&frame(true, 10_000), clock, clock).unwrap();
    assert_eq!(encoded.timestamp_100ns, 10_000);
    let later = clock + Duration::from_micros(500);
    assert_eq!(
        rebase(&frame(true, 10_000), clock, later)
            .unwrap()
            .timestamp_100ns,
        5_000
    );
    assert!(rebase(&frame(true, 10_000), clock, clock + Duration::from_secs(1)).is_none());
}

#[test]
fn observers_take_frames_but_do_not_keep_the_pipeline() {
    let registry = Arc::new(Registry::default());
    let (a, _) = join(&registry, key("D1", 2), (1920, 1080));
    let (b, _) = join(&registry, key("D1", 2), (1920, 1080));
    assert!(registry.forwarded().is_empty());
    assert!(b.set_forwarded(Some((7, 0))));
    assert!(!b.set_forwarded(Some((7, 0))));
    let forwarded = registry.forwarded();
    assert_eq!(forwarded.len(), 1);
    assert_eq!(forwarded[0].members, [(7, 0)]);
    let (frames, mut received) = mpsc::channel(1);
    let observer = registry.observe(&forwarded[0].group, frames, Instant::now());
    assert_eq!(observer.group_serial(), a.group_serial());
    observer.vote(Some(vote(4_000_000, 0.0, 0)));
    let group = a.group.clone();
    assert!(
        group.take_keyframe(Instant::now()),
        "the observer waits for a keyframe"
    );
    group.publish(&frame(true, 1), Instant::now());
    assert!(received.try_recv().is_ok());
    drop(a);
    assert!(observer.ended().is_none());
    // Only the observer is left: the pipeline stops.
    drop(b);
    assert!(observer.ended().is_some());
    assert!(group.stopped());
    assert_eq!(registry.len(), 0);
    assert!(registry.forwarded().is_empty());
    drop(observer);
}

#[test]
fn a_forwarded_member_reuses_the_pipeline_until_it_ends() {
    let (spawned, starts) = std::sync::mpsc::channel();
    let registry = Arc::new(Registry::new(move |group, start| {
        spawned.send((group, start)).unwrap();
    }));
    let (a, _) = join(&registry, key("D1", 2), (1920, 1080));
    let (first, start) = starts.try_recv().unwrap();
    assert_eq!(first.serial(), a.group_serial());
    assert_eq!(start.source.key(), first.key().source);
    let (joining, _) = joining(Instant::now());
    let b = registry.join_forwarded(key("D1", 3), (2560, 1440), joining);
    assert_eq!(a.group_serial(), b.group_serial());
    assert!(starts.try_recv().is_err());
    first.end(End::Candidate);
    assert!(matches!(a.ended(), Some(End::Candidate)));
    assert!(matches!(b.ended(), Some(End::Candidate)));

    let (c, _) = join(&registry, key("D1", 2), (1920, 1080));
    let (next, _) = starts.try_recv().unwrap();
    assert_ne!(first.serial(), next.serial());
    assert_eq!(next.serial(), c.group_serial());
    drop(a);
    assert!(!first.stopped());
    drop(b);
    assert!(first.stopped());
    assert!(!next.stopped());
    assert_eq!(registry.len(), 1);
}

#[test]
fn feedback_consumes_requests_once_and_stops_counting_a_departed_member() {
    let registry = Arc::new(Registry::default());
    let (a, _) = join(&registry, key("D1", 2), (1920, 1080));
    let (b, _) = join(&registry, key("D1", 2), (1920, 1080));
    let ask = recovery::Request {
        epoch: 1,
        decoded: 41,
        held: vec![40],
        request: 2,
    };
    let short = Duration::from_millis(25);
    let long = Duration::from_millis(120);
    a.report(None, Some(ask.clone()), Some(short));
    b.report(None, None, Some(long));
    assert_eq!(a.group.take_feedback(), (vec![], vec![ask], Some(long)));
    drop(b);
    assert_eq!(a.group.take_feedback(), (vec![], vec![], Some(short)));
}
