//! A machine-owned fallback outlives the last viewer. Native code pins the
//! device and runs this maintenance policy only while no session owns the handoff.
use super::{SavedTarget, SavedTopology, validate_modes};
use crate::i18n::t;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
}

impl Mode {
    pub fn resolve(saved: Option<Self>, width: u32, height: u32) -> Result<Self> {
        let mode = saved.unwrap_or(Self {
            width: width.clamp(2, 16384),
            height: height.clamp(2, 16384),
            hz: 144,
        });
        validate_modes(&[(mode.width, mode.height)])?;
        ensure!(
            (1..=144).contains(&mode.hz),
            "{}",
            t().features.screen_fallback_refresh_invalid
        );
        Ok(mode)
    }

    /// Work on the fresh layout after arrival. If the driver activated this
    /// output already, preserve its placement and avoid another mode switch.
    pub fn place(
        self,
        layout: &mut SavedTopology,
        identity: &str,
        source_group: String,
    ) -> Result<bool> {
        if layout.target(identity).is_some() {
            return Ok(false);
        }
        let left = i32::try_from(layout.right_edge())?;
        layout.targets.push(SavedTarget {
            identity: identity.to_owned(),
            source_group,
            left,
            top: 0,
            width: self.width,
            height: self.height,
            rotation: 1,
            refresh_numerator: self.hz,
            refresh_denominator: 1,
            scan_line_ordering: 1,
        });
        Ok(true)
    }
}

#[derive(Clone, Copy)]
pub struct Output<'a> {
    pub identity: &'a str,
    pub active: bool,
    pub available: bool,
    pub foreign: bool,
}

/// Initial selection accepts an available local display. Retirement requires
/// an active replacement and never counts the outputs about to be removed.
pub fn needed<'a>(mut outputs: impl Iterator<Item = Output<'a>>) -> bool {
    !outputs.any(|o| o.available && !o.foreign)
}

pub fn replacement<'a>(
    mut outputs: impl Iterator<Item = Output<'a>>,
    own: Option<&str>,
    leaving: &[String],
    requested: Option<&str>,
) -> Option<&'a str> {
    outputs
        .find(|o| {
            o.active
                && o.available
                && !o.foreign
                && Some(o.identity) != own
                && !leaving.iter().any(|id| id == o.identity)
                && requested.is_none_or(|id| id == o.identity)
        })
        .map(|o| o.identity)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action<'a> {
    Keep,
    Ensure,
    Retire(&'a str),
}

#[derive(Default)]
pub struct Maintenance {
    returning: Option<(String, Instant)>,
}

impl Maintenance {
    pub fn observe<'a>(
        &mut self,
        own: Option<&str>,
        mut outputs: impl Iterator<Item = Output<'a>> + Clone,
        now: Instant,
    ) -> Action<'a> {
        if let Some(other) = replacement(outputs.clone(), own, &[], None) {
            let (identity, since) = self
                .returning
                .get_or_insert_with(|| (other.to_owned(), now));
            if identity.as_str() != other {
                *identity = other.to_owned();
                *since = now;
            }
            if now.duration_since(*since) >= Duration::from_secs(2) {
                return Action::Retire(other);
            }
            return Action::Keep;
        }
        self.returning = None;
        let active = own.is_some_and(|id| {
            outputs
                .find(|o| o.identity == id)
                .is_some_and(|o| o.active && o.available)
        });
        if active { Action::Keep } else { Action::Ensure }
    }
}
