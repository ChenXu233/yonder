//! Read display inventory away from the capture deadline. One outstanding read;
//! the capture owner consumes changes and owns both cancellation and joining.
use super::Screen;
use anyhow::{Context, Result};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};

/// The frontend supplies error text in its current language.
pub enum Failure {
    Start,
    Stopped,
    Submit,
    Ended,
}

pub struct Refresh {
    message: fn(Failure) -> &'static str,
    requests: Option<SyncSender<Screen>>,
    results: Receiver<Result<Screen>>,
    thread: Option<std::thread::JoinHandle<()>>,
    pending: bool,
}
impl Refresh {
    pub fn new(
        query: impl Fn(&Screen) -> Result<Screen> + Send + 'static,
        message: fn(Failure) -> &'static str,
    ) -> Result<Self> {
        let (requests, incoming) = mpsc::sync_channel::<Screen>(1);
        let (completed, results) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("capture-inventory".into())
            .spawn(move || {
                while let Ok(screen) = incoming.recv() {
                    let result = query(&screen);
                    if completed.try_send(result).is_err() {
                        break;
                    }
                }
            })
            .with_context(|| message(Failure::Start))?;
        Ok(Self {
            message,
            requests: Some(requests),
            results,
            thread: Some(thread),
            pending: false,
        })
    }
    pub fn request(&mut self, screen: &Screen) -> Result<()> {
        if !self.pending {
            self.requests
                .as_ref()
                .with_context(|| (self.message)(Failure::Stopped))?
                .try_send(screen.clone())
                .with_context(|| (self.message)(Failure::Submit))?;
            self.pending = true;
        }
        Ok(())
    }
    pub fn poll(&mut self) -> Result<Option<Result<Screen>>> {
        match self.results.try_recv() {
            Ok(result) => {
                self.pending = false;
                Ok(Some(result))
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => {
                anyhow::bail!("{}", (self.message)(Failure::Ended))
            }
        }
    }
}
impl Drop for Refresh {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[test]
fn one_query_is_outstanding_until_polled_and_drop_joins_the_worker() -> Result<()> {
    use std::thread;
    use std::time::{Duration, Instant};

    let (sent, queries) = mpsc::channel();
    let mut refresh = Refresh::new(
        move |screen| {
            sent.send((screen.id, thread::current().id())).unwrap();
            Ok(screen.clone())
        },
        |_| "inventory worker failed",
    )?;
    let mut screen = Screen {
        id: 1,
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
        adapter: 0,
        render_adapter: None,
        identity: None,
    };
    assert!(refresh.poll()?.is_none());
    refresh.request(&screen)?;
    screen.id = 2;
    refresh.request(&screen)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(result) = refresh.poll()? {
            assert_eq!(result?.id, 1);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "inventory worker did not respond"
        );
        thread::yield_now();
    }
    screen.id = 3;
    refresh.request(&screen)?;
    drop(refresh);

    let (id, worker) = queries.try_recv()?;
    assert_eq!(id, 1);
    assert_ne!(worker, thread::current().id());
    assert_eq!(queries.try_recv()?, (3, worker));
    assert_eq!(queries.try_recv(), Err(TryRecvError::Disconnected));
    Ok(())
}
