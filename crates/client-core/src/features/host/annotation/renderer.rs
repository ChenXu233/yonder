//! Keep drawing state and per-screen damage for one bound session.
use super::{Context, Outcome, Refusal, model::Model};
use crate::protocol::annotation::Op;
use anyhow::Result;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

#[cfg(test)]
mod tests;

/// The overlay runs entirely on the drawing thread. A missing session or
/// an unavailable user at open time refuses the request as signed out.
pub trait Overlay: Sized + 'static {
    type Session;
    fn session() -> Result<Option<Self::Session>>;
    fn open(session: Self::Session) -> Result<Option<Self>>;
    fn desktop(&self) -> Outcome;
    fn pump(&self);
    fn hide(&self);
    fn needs_refresh(&self) -> bool;
    fn render(&mut self, context: &Context, model: &Model, selected: Option<i32>) -> Result<()>;
    fn maintain_visibility(&mut self) -> Result<()>;
}

pub(super) struct Renderer<O> {
    local: Option<Local<O>>,
}
impl<O> Default for Renderer<O> {
    fn default() -> Self {
        Self { local: None }
    }
}

impl<O: Overlay> Renderer<O> {
    /// Apply `ops` (none: only keep the overlay current) and show the
    /// result once; one outcome per op. Only a run of `Draw`s comes more
    /// than one at a time.
    pub fn exchange(
        &mut self,
        context: Context,
        ops: &[&Op],
        cancel: &CancellationToken,
    ) -> Result<Vec<Outcome>> {
        let all = |outcome: Outcome| vec![outcome; ops.len().max(1)];
        if !context.allowed || cancel.is_cancelled() {
            self.local = None;
            return Ok(all(Err(Refusal::NotAllowed)));
        }
        let op = ops.first().copied();
        let Some(session) = O::session()? else {
            self.local = None;
            return Ok(all(Err(Refusal::SignedOut)));
        };
        let opening = matches!(op, Some(Op::Show(true)));
        let closing = matches!(op, Some(Op::Show(false)));
        if self.local.is_none() && !opening {
            return Ok(all(if closing || op.is_none() {
                Ok(())
            } else {
                Err(Refusal::Off)
            }));
        }
        if self.local.is_none() {
            let Some(overlay) = O::open(session)? else {
                return Ok(all(Err(Refusal::SignedOut)));
            };
            self.local = Some(Local::new(overlay));
        }
        let outcomes = self.local.as_mut().unwrap().exchange(context, ops)?;
        if closing {
            self.local = None;
        }
        Ok(outcomes)
    }
}

struct Local<O> {
    model: Model,
    context: Context,
    overlay: O,
    shown: bool,
    revision: u64,
    desktop: Option<(Instant, Outcome)>,
}
impl<O: Overlay> Local<O> {
    fn new(overlay: O) -> Self {
        Self {
            model: Model::default(),
            context: Context::default(),
            overlay,
            shown: false,
            revision: u64::MAX,
            desktop: None,
        }
    }
    fn exchange(&mut self, context: Context, ops: &[&Op]) -> Result<Vec<Outcome>> {
        self.overlay.pump();
        self.model.reconcile(&self.context, &context);
        self.context = context;
        let desktop = match self
            .desktop
            .filter(|(at, _)| ops.is_empty() && at.elapsed() < Duration::from_millis(50))
        {
            Some((_, desktop)) => desktop,
            None => {
                let desktop = self.overlay.desktop();
                self.desktop = Some((Instant::now(), desktop));
                desktop
            }
        };
        if !self.context.allowed {
            self.model.clear();
        }
        let outcomes: Vec<Outcome> = if ops.is_empty() {
            vec![Ok(())]
        } else {
            ops.iter()
                .map(|op| self.model.apply(&self.context, op, desktop))
                .collect()
        };
        let visible = self.model.enabled && self.context.allowed && desktop.is_ok();
        if !visible {
            self.overlay.hide();
        } else if !self.shown
            || self.revision != self.model.revision
            || self.overlay.needs_refresh()
        {
            if !self.shown {
                self.model
                    .dirty
                    .extend(self.context.screens.iter().map(|s| s.id));
            }
            self.overlay.render(
                &self.context,
                &self.model,
                Model::screen(&self.context, None),
            )?;
            self.model.dirty.clear();
            self.model.appended.clear();
        }
        if visible {
            self.overlay.maintain_visibility()?;
        }
        self.shown = visible;
        self.revision = self.model.revision;
        Ok(outcomes)
    }
}
