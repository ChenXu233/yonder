use super::*;
use crate::media::publish::recovery::{Inbox, TrackFeedback};

#[test]
fn forwarding_uses_an_allowed_mode_and_honors_the_host_requirement() {
    let rooms = Rooms::<()>::new();
    let mut server = Forwarding {
        threshold: 2,
        modes: vec![Mode::Compatible, Mode::E2ee],
    };
    assert_eq!(rooms.mode(&server, false), Some(Mode::E2ee));
    rooms.set_mode(Mode::Compatible);
    assert_eq!(rooms.mode(&server, false), Some(Mode::Compatible));
    assert_eq!(rooms.mode(&server, true), Some(Mode::E2ee));
    server.modes.truncate(1);
    assert_eq!(rooms.mode(&server, true), None);
    rooms.set_mode(Mode::E2ee);
    assert_eq!(rooms.mode(&server, false), Some(Mode::Compatible));
}

#[test]
fn forwarding_answers_are_scoped_to_the_instruction_and_direct_recovery_drops_the_old_track() {
    let rooms = Rooms::<()>::new();
    let flags = Arc::new(Flags::default());
    flags.in_room.store(true, Ordering::Release);
    flags.low.store(true, Ordering::Release);
    let recovery = Arc::new(Inbox::default());
    let feedback = Arc::new(TrackFeedback::default());
    recovery.register(101, 0, &feedback);
    recovery.forward(&[(202, 0)]);
    let (instruction, receiver) = watch::channel(None);
    let registration = Registration {
        key: 5,
        rooms: rooms.clone(),
        instruction: receiver,
    };
    let entry = Entry {
        session_id: "viewer".into(),
        forwarded: flags.clone(),
        eligible: true,
        allowed: true,
        e2ee_only: true,
        excluded_until: None,
        instruction,
        audio: Arc::new(|| false),
        recovery,
        told: Some(("room".into(), vec![(0, "video_0".into())], 1, String::new())),
        generation: 7,
        confirmed: 0,
    };
    assert!(entry.candidate(Instant::now(), Mode::E2ee));
    assert!(!entry.candidate(Instant::now(), Mode::Compatible));
    rooms.state().generation = 7;
    rooms.state().entries.insert(5, entry);

    let status = |generation, receiving| ForwardStatus {
        generation,
        receiving,
        ..Default::default()
    };
    registration.status(&status(6, true));
    assert!(!flags.receiving.load(Ordering::Acquire));
    registration.status(&status(7, true));
    assert!(flags.receiving.load(Ordering::Acquire));
    rooms.repair_refused(202);
    assert!(feedback.take_refused());
    registration.status(&status(7, false));
    assert!(!flags.receiving.load(Ordering::Acquire));
    assert!(!flags.in_room.load(Ordering::Acquire));
    assert!(!flags.low.load(Ordering::Acquire));
    let next = registration.instructions().borrow().clone().unwrap();
    assert_eq!((next.session.as_str(), next.generation), ("viewer", 8));
    assert!(next.room.is_empty());
    registration.status(&status(7, true));
    assert!(!flags.receiving.load(Ordering::Acquire));
    rooms.repair_refused(202);
    assert!(!feedback.take_refused());
    let now = Instant::now();
    assert!(!rooms.state().entries[&5].candidate(now, Mode::E2ee));
    assert!(rooms.state().entries[&5].candidate(now + EXCLUDED, Mode::E2ee));
    rooms.set_allowed(5, false);
    assert!(!rooms.state().entries[&5].candidate(now + EXCLUDED, Mode::E2ee));
    rooms.set_allowed(5, true);
    rooms.set_eligible(5, false);
    assert!(!rooms.state().entries[&5].candidate(now + EXCLUDED, Mode::E2ee));
    drop(registration);
    assert!(rooms.state().entries.is_empty());
}
