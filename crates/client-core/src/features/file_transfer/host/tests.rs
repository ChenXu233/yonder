use super::*;

#[test]
fn hello_does_not_expire_frames_but_revoking_and_restoring_permission_does() {
    let mut policy = Policy::default();
    let files = Capabilities::from_feature(true);
    assert!(policy.update(true, Capabilities::default()));
    let revision = policy.revision;
    assert!(policy.update(true, files));
    assert!(!policy.update(true, files));
    assert_eq!(policy.revision, revision);
    assert!(policy.update(false, files));
    assert!(policy.update(true, files));
    assert_ne!(policy.revision, revision);
}

#[test]
fn revocation_only_replies_once_and_never_replies_to_responses_or_bulk_data() -> Result<()> {
    let request = wire::request(
        71,
        Body::Exists(wire::Exists {
            dir: "files".into(),
            names: (0..8000).map(|i| format!("document-{i:05}.txt")).collect(),
        }),
    );
    assert!(request.len() > 1);
    let denied = Failure::new(code::DENIED, "local reason");
    let (last, leading) = request.split_last().unwrap();
    for frame in leading {
        assert!(reject(frame, &denied).is_empty());
    }
    let packets = reject(last, &denied);
    assert_eq!(packets.len(), 1);
    let reply = &packets[0];
    assert!(!reply.bulk && is_failure(reply));
    let message = wire::decode(&reply.data)?.unwrap();
    assert_eq!(message.request_id, 71);
    assert!(message.response);
    assert!(matches!(message.body, Err(f) if f.code == code::DENIED));
    assert!(reject(&reply.data, &denied).is_empty());
    let flow = Packet::bulk(wire::flow(7, INITIAL_WINDOW));
    assert!(!is_failure(&flow));
    assert!(reject(&flow.data, &denied).is_empty());
    let item = |code| Packet::session(wire::item_done(wire::ItemDone::new(7, 0, code)));
    assert!(is_failure(&item(code::DENIED)));
    assert!(!is_failure(&item(code::OK)));
    assert!(reject(&item(code::DENIED).data, &denied).is_empty());
    Ok(())
}

#[test]
fn notices_keep_the_last_state_and_mark_only_unfinished_transfers_interrupted() {
    let journal = notices::Journal::default();
    let mut upload = journal.begin(true);
    let download = journal.begin(false);
    upload.describe(
        &[FileInfo::file("report.bin".into(), 17, 0)],
        Path::new("docs"),
    );
    upload.advance(17);
    upload.saved();
    upload.terminal(notices::COMPLETE, String::new());
    drop((upload, download));
    let updates = journal.take();
    assert_eq!(updates.len(), 2);
    assert_eq!(updates[0].state, notices::COMPLETE);
    assert_eq!((updates[0].done, updates[0].saved), (17, 1));
    assert_eq!(updates[1].state, notices::INTERRUPTED);
    assert!(journal.take().is_empty());
}
