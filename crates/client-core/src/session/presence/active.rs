//! Lifetime of a presence task for one account generation, including resident observers.
use super::{PresenceEvent, Profile};
use crate::account::client::AccountClient;
use anyhow::Result;
use std::sync::{
    Arc,
    mpsc::{self, Receiver, Sender},
};
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const CLOSE_WAIT: Duration = Duration::from_secs(6);

pub struct ActivePresence {
    cancel: CancellationToken,
    ended: CancellationToken,
    pub task: JoinHandle<Result<()>>,
    pub events: Receiver<PresenceEvent>,
}

impl ActivePresence {
    /// For an application owning its account connection in this process.
    pub fn start_account<C: AccountClient>(client: Arc<C>, profile: Profile) -> Self {
        let saved = Arc::clone(&client);
        Self::spawn(
            client.account().ended(),
            move || saved.account().clear_saved_generation(),
            move |events, cancel| async move { profile.serve_account(client, &events, &cancel).await },
        )
    }

    /// Use when a platform must first reserve the device or observe an existing owner.
    pub fn spawn<F: Future<Output = Result<()>> + Send + 'static>(
        ended: CancellationToken,
        clear_saved_generation: impl FnOnce() -> Result<()> + Send + 'static,
        run: impl FnOnce(Sender<PresenceEvent>, CancellationToken) -> F + Send + 'static,
    ) -> Self {
        let cancel = CancellationToken::new();
        let task_cancel = cancel.clone();
        let (events, receiver) = mpsc::channel();
        let login = ended.clone();
        let task = tokio::spawn(async move {
            let run = run(events.clone(), task_cancel.clone());
            tokio::pin!(run);
            let result = tokio::select! {
                biased;
                _ = login.cancelled() => None,
                result = &mut run => Some(result),
            };
            // The last request in the presence task can itself retire the login.
            if login.is_cancelled() {
                task_cancel.cancel();
                if let Err(error) = clear_saved_generation() {
                    let _ = events.send(PresenceEvent::Warning((crate::i18n::t()
                        .session
                        .warning_clear_credentials_failed)(
                        &format!("{error:#}")
                    )));
                }
                let _ = events.send(PresenceEvent::AccountEnded);
            }
            match result {
                Some(result) => result,
                None => run.await,
            }
        });
        Self {
            cancel,
            ended,
            task,
            events: receiver,
        }
    }

    /// A standalone viewer ends with the login. Stopping the viewer does not retire it.
    pub async fn run_viewer(self, stop: CancellationToken, cancel: CancellationToken) {
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tokio::select! {
                biased;
                _ = self.ended.cancelled() => {
                    cancel.cancel();
                    break;
                },
                _ = stop.cancelled() => break,
                _ = cancel.cancelled() => break,
                _ = tick.tick() => {
                    while let Ok(event) = self.events.try_recv() {
                        if let PresenceEvent::Warning(message) = event {
                            tracing::warn!(%message, "standalone device presence");
                        }
                    }
                }
            }
        }
        self.close().await;
    }

    pub async fn close(mut self) {
        self.cancel.cancel();
        // Exit, pause and sign-out wait here. A handler still waiting on an
        // unreachable server must not keep them waiting for good.
        match tokio::time::timeout(CLOSE_WAIT, &mut self.task).await {
            Ok(Err(error)) => tracing::warn!(%error, "device presence task ended unexpectedly"),
            Ok(Ok(_)) => (),
            Err(_) => {
                tracing::warn!(
                    seconds = CLOSE_WAIT.as_secs(),
                    "device presence did not close in time; stopping it"
                );
                self.task.abort();
                let _ = (&mut self.task).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn retirement_during_the_last_request_reports_cleanup_before_ending() {
        let ended = CancellationToken::new();
        let active = ActivePresence::spawn(
            ended.clone(),
            || anyhow::bail!("generation cleanup failed"),
            move |_, _| async move {
                ended.cancel();
                anyhow::bail!("last request")
            },
        );
        let error = active.task.await.unwrap().unwrap_err();
        assert_eq!(error.to_string(), "last request");
        let mut events = active.events.try_iter();
        assert!(
            matches!(events.next(), Some(PresenceEvent::Warning(message)) if message.contains("generation cleanup failed"))
        );
        assert!(matches!(events.next(), Some(PresenceEvent::AccountEnded)));
        assert!(events.next().is_none());
    }

    #[tokio::test]
    async fn viewer_stop_and_login_retirement_are_distinct() {
        for retire in [false, true] {
            let ended = CancellationToken::new();
            let stop = CancellationToken::new();
            let viewer = CancellationToken::new();
            let (cleared, cleared_rx) = tokio::sync::oneshot::channel();
            let (closed, closed_rx) = tokio::sync::oneshot::channel();
            let active = ActivePresence::spawn(
                ended.clone(),
                move || {
                    cleared.send(()).unwrap();
                    Ok(())
                },
                move |_, cancel| async move {
                    cancel.cancelled().await;
                    closed.send(()).unwrap();
                    Ok(())
                },
            );
            if retire {
                ended.cancel();
            } else {
                stop.cancel();
            }
            tokio::time::timeout(
                Duration::from_secs(2),
                active.run_viewer(stop, viewer.clone()),
            )
            .await
            .unwrap();
            closed_rx.await.unwrap();
            assert_eq!(viewer.is_cancelled(), retire);
            assert_eq!(ended.is_cancelled(), retire);
            assert_eq!(cleared_rx.await.is_ok(), retire);
        }
    }
}
