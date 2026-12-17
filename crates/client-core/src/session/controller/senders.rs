//! The senders of a controller's session: what the stream controls ask of
//! the host on the session channel, the handshake on the control channel,
//! and keyboard and mouse input over the control transport.
use crate::features::stream_control::controller::handle::{
    OutgoingControlMessage, StreamControlHandle,
};
use crate::features::stream_control::controller::handshake::{HelloAttempt, HelloRetry};
use bytes::Bytes;
use farwing_net::channel::Channel;
use farwing_net::fct::FctControl;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// The session channel's sender: requests, annotation strokes and receiver
/// statistics, through its outbox.
pub async fn send_session_messages(
    text_channel: Channel,
    mut messages: mpsc::UnboundedReceiver<OutgoingControlMessage>,
    stream_control: StreamControlHandle,
) {
    let mut annotation_tick = tokio::time::interval(Duration::from_millis(16));
    annotation_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut stats_tick = tokio::time::interval(Duration::from_secs(1));
    stats_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    while !text_channel.is_closed() {
        tokio::select! {
            _ = annotation_tick.tick() => stream_control.annotation_tick(),
            _ = stats_tick.tick() => {
                if let Some(frame) = stream_control.receiver_stats_frame()
                    && let Err(error) = crate::transport::outbox::send(&text_channel, Bytes::from(frame)).await
                {
                    tracing::debug!(%error, "receiver statistics send failed");
                }
            }
            message = messages.recv() => {
                let Some(message) = message else { break; };
                if let Some(generation) = message.annotation_generation {
                    if !stream_control.annotation_message_current(message.sequence, generation) { continue; }
                }
                let is_annotation = message.annotation_generation.is_some();
                let bytes = message.payload.len();
                let is_screen_request = message.completion.is_some();
                match crate::transport::outbox::send(&text_channel, Bytes::from(message.payload)).await {
                    Ok(()) => {
                        if let Some(done) = message.completion { let _ = done.send(Ok(())); }
                        if is_annotation { tracing::debug!(sequence = message.sequence, bytes, "annotation request sent"); }
                        else { tracing::info!(sequence = message.sequence, bytes, is_screen_request, "viewing control request sent"); }
                    }
                    Err(error) => {
                        let description = error.to_string();
                        if let Some(done) = message.completion { let _ = done.send(Err(description.clone())); }
                        if is_annotation { stream_control.annotation_send_failed(message.sequence, &description); }
                        else if !is_screen_request { stream_control.mark_send_failed(message.sequence, &description); }
                        tracing::warn!(sequence = message.sequence, %error, "runtime viewer request send failed");
                    }
                }
            }
        }
    }
}

/// The control channel's sender (over FCT): HELLO until it is answered,
/// HELLO responses and the cursor colour.
pub async fn send_control_messages(
    control_channel: Channel,
    mut echo_responses: mpsc::UnboundedReceiver<Vec<u8>>,
    stream_control: StreamControlHandle,
    fct: FctControl,
) {
    let notifications = stream_control.protocol_notifications();
    let mut retry = HelloRetry::default();
    let mut profile_tick = tokio::time::interval(Duration::from_secs(1));
    profile_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let local = stream_control.local().clone();
    let mut pointer_color = local.pointer_color();
    while !control_channel.is_closed() {
        let changed = notifications.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let status = stream_control.handshake_status();
        tokio::select! {
            _ = &mut changed => continue,
            _ = profile_tick.tick() => {
                // A cursor colour changed in settings applies at once.
                if status.connected
                    && let color = local.pointer_color()
                    && color != pointer_color
                {
                    pointer_color = color;
                    let hello = stream_control.profile_update(color);
                    match fct.send_control(&control_channel, hello).await {
                        Ok(_) => tracing::info!("cursor colour change sent"),
                        Err(error) => tracing::warn!(%error, "cursor colour change send failed"),
                    }
                }
            }
            _ = retry.tick(status) => {
                let attempt = match retry.attempt(stream_control.transport_connected()) {
                    HelloAttempt::Wait => continue,
                    HelloAttempt::TimedOut => {
                        stream_control.mark_hello_timeout();
                        tracing::warn!("peer HELLO timed out; no feature level was negotiated");
                        continue;
                    }
                    HelloAttempt::Send(attempt) => attempt,
                };
                let color = Some(local.pointer_color()).filter(|color| *color != 0);
                let Some(hello) = stream_control.hello_request(color) else { continue };
                match fct.send_control(&control_channel, hello).await {
                    Ok(bytes) => tracing::debug!(attempt, bytes, "sent peer HELLO"),
                    Err(error) => tracing::warn!(attempt, %error, "peer HELLO send failed"),
                }
            }
            response = echo_responses.recv() => {
                let Some(response) = response else { break; };
                match fct.send_control(&control_channel, response).await {
                    Ok(bytes) => tracing::debug!(bytes, "sent peer HELLO response"),
                    Err(error) => tracing::warn!(%error, "peer HELLO response send failed"),
                }
            }
        }
    }
}

pub async fn send_remote_input(
    channel: Channel,
    kcp: FctControl,
    stream_control: StreamControlHandle,
) {
    let mouse = stream_control.mouse().clone();
    let mut heartbeat = tokio::time::interval(Duration::from_millis(15));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut keyboard_submission_seen = false;
    loop {
        let work = tokio::select! {
            event = mouse.next() => event,
            _ = heartbeat.tick() => { mouse.heartbeat(); continue; }
        };
        let mut event = match work {
            crate::features::remote_input::InputWork::Event(event) => event,
            crate::features::remote_input::InputWork::Recovery(recovery) => {
                stream_control.reconcile_mouse_failure();
                recover_remote_input(&channel, &kcp, &mouse, recovery).await;
                continue;
            }
        };
        if !mouse.is_current(&event) {
            mouse.discard(&event);
            continue;
        }
        let mut timed_out = false;
        let epoch = event.epoch;
        let result = tokio::select! {
            biased;
            _ = mouse.epoch_cancelled(epoch) => Err(anyhow::anyhow!("{}", crate::i18n::t().session.mouse_channel_replaced)),
            result = tokio::time::timeout(event.event.send_timeout(),
                async {
                    let release=event.event.releases();
                    anyhow::ensure!(kcp.is_negotiated(), "control transport not negotiated");
                    if !release {
                        kcp.wait_input_capacity().await?;
                    }
                    anyhow::ensure!(mouse.refresh_pending(&mut event), "input no longer current before submission");
                    let state = mouse.clone();
                    let guarded = event.clone();
                    kcp.send_input(channel.id(), event.event.encode(), Arc::new(move || state.is_current(&guarded)), release).await
                }) => result
                .map_err(|_| { timed_out = true; match kcp.send_failure_reason() {
                    Some(reason) => anyhow::anyhow!("{}", (crate::i18n::t().session.input_send_timeout_reason)(&reason.to_string())),
                    None => anyhow::anyhow!("{}", crate::i18n::t().session.input_send_timeout),
                } })
                .and_then(|result| result.map(|_| ())),
        };
        if let Err(error) = &result
            && let Some(recovery) = mouse.pause_transport(&event)
        {
            tracing::warn!(
                %error,
                timed_out,
                worker_stage = kcp.worker_stage(),
                "remote input send interrupted; suspending until reliable release acknowledgement"
            );
            stream_control.reconcile_mouse_failure();
            recover_remote_input(&channel, &kcp, &mouse, recovery).await;
            continue;
        }
        if let Err(error) = &result
            && mouse.is_current(&event)
        {
            use crate::features::remote_input::InputEvent;
            let kind = match event.event {
                InputEvent::Key { .. } => "keyboard",
                InputEvent::Button { .. } | InputEvent::AssistButton { .. } => "button",
                InputEvent::Relative { .. }
                | InputEvent::Absolute { .. }
                | InputEvent::Correction { .. } => "movement",
                InputEvent::Wheel { .. } => "wheel",
                InputEvent::Heartbeat => "keyboard_heartbeat",
                InputEvent::Pointer { .. } => "touch_pen",
            };
            tracing::warn!(target: "farwing::transport::rtc::input", %error, input_kind=kind,
                carrier=if kcp.is_negotiated(){"fct"}else{"sctp"},
                worker_stage=kcp.worker_stage(), "remote input transport failed");
        }
        if !keyboard_submission_seen
            && result.is_ok()
            && matches!(
                event.event,
                crate::features::remote_input::InputEvent::Key { .. }
            )
        {
            keyboard_submission_seen = true;
            tracing::debug!(target: "farwing::transport::rtc::input",
                down = matches!(event.event, crate::features::remote_input::InputEvent::Key { down: true, .. }),
                "keyboard event submitted to the control transport");
        }
        mouse.complete(&event, result);
    }
}

async fn recover_remote_input(
    channel: &Channel,
    kcp: &FctControl,
    mouse: &crate::features::remote_input::RemoteInput,
    recovery: crate::features::remote_input::InputRecovery,
) {
    use crate::features::remote_input::InputEvent;
    let epoch = recovery.epoch;
    let recover = async {
        // One release pass followed by a harmless, reliably acknowledged probe.
        // Never resubmit the failed press/motion or switch carriers on failure.
        anyhow::ensure!(kcp.is_negotiated(), "control transport not negotiated");
        for event in recovery.releases.into_iter().chain([InputEvent::Heartbeat]) {
            anyhow::ensure!(mouse.recovery_current(epoch), "input recovery cancelled");
            let state = mouse.clone();
            kcp.send_input(
                channel.id(),
                event.encode(),
                Arc::new(move || state.recovery_current(epoch)),
                true,
            )
            .await?;
        }
        kcp.drain().await?;
        Ok(())
    };
    tokio::select! {
        biased;
        _ = mouse.epoch_cancelled(epoch) => {},
        result = recover => mouse.finish_transport_recovery(epoch, result),
    }
}

