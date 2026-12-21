use super::*;
use farwing_protocol::error::reason;

fn host(locked: Option<bool>) -> Handle {
    Handle::new(
        store::Store::new(|| panic!("a control request must not change trust")),
        move || locked,
    )
}

#[tokio::test]
async fn confirmation_requires_an_unlocked_desktop_and_a_live_ui() {
    for (locked, expected) in [
        (None, reason::HOST_LOCKED),
        (Some(true), reason::HOST_LOCKED),
        (Some(false), reason::HOST_APP_CLOSED),
    ] {
        let handle = host(locked);
        assert_eq!(
            handle.confirm_control("viewer".into(), "id".into()).await,
            Decision::Unavailable(expected)
        );
        assert!(handle.snapshot().pending.is_none());
    }
}

#[tokio::test]
async fn one_pending_confirmation_owns_its_reply_and_control_does_not_grant_trust() -> Result<()> {
    let handle = host(Some(false));
    handle.touch_ui();
    let request = handle.confirm_control("viewer".into(), "id".into());
    tokio::pin!(request);
    tokio::select! {
        biased;
        result = &mut request => panic!("unexpected response {result:?}"),
        _ = std::future::ready(()) => {}
    }
    let pending = handle.snapshot().pending.unwrap();
    assert_eq!(
        handle
            .confirm_control("another".into(), "other".into())
            .await,
        Decision::Unavailable(reason::HOST_BUSY)
    );
    assert!(
        handle
            .answer(pending.id.clone(), "stale".into(), true, true)
            .is_err()
    );
    handle.answer(pending.id.clone(), pending.token.clone(), true, true)?;
    assert_eq!(request.await, Decision::Allow);
    assert!(handle.snapshot().pending.is_none());
    assert!(
        handle
            .answer(pending.id, pending.token, true, true)
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn cancellation_releases_the_prompt_and_retiring_revokes_admission() {
    let handle = host(Some(false));
    handle.touch_ui();
    tokio::select! {
        biased;
        result = handle.confirm_control("viewer".into(), "id".into()) => panic!("unexpected response {result:?}"),
        _ = std::future::ready(()) => {}
    }
    assert!(handle.snapshot().pending.is_none());
    let admission = handle.admission();
    handle.unavailable();
    assert!(admission.is_cancelled());
    assert!(!handle.admission().is_cancelled());
}
