//! Key ownership across focus changes, activation snapshots and ordered input.
//! A backend supplies stable local slots, a wrapping event clock, and an
//! optional physical code. Only the backend translates this code to HID.
//!
//! Dispatch slots are local to an input backend. Sample keys and buttons
//! into distinct slots on acquisition. Only sample physical keys with paired releases.
//! Keep IME composition and text packets out of the neutral-state check.
//! For separate capture and window
//! streams, enqueue current observations and drain ready edges in order.
//! A window-only backend can start directly with [`KeyRoute::window`].
use std::collections::VecDeque;

pub const MAX_PENDING_KEYS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Local,
    Window(u64),
    Captured(u64),
}

#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub key: u8,
    pub code: Option<u16>,
    pub down: bool,
    pub injected: bool,
    pub time: u32,
    /// The event originated in the local host of this application.
    pub own: bool,
}

/// The latest native observation is independent of the dispatched state.
/// A scope identifies one acquisition even when the same window regains focus.
#[derive(Clone, Copy, Default)]
struct Observation {
    route: Option<Route>,
    scope: u64,
    time: Option<u32>,
    window_owner: Option<u64>,
    own: bool,
}

impl Observation {
    fn record(edge: Edge, route: Route, scope: u64) -> Self {
        Self {
            route: edge.down.then_some(route),
            scope,
            time: Some(edge.time),
            window_owner: match route {
                Route::Window(owner) => Some(owner),
                _ => None,
            },
            own: edge.own,
        }
    }

    fn newer_than(self, edge: Edge) -> bool {
        self.time
            .is_some_and(|time| (edge.time.wrapping_sub(time) as i32) < 0)
    }
}

/// Fields needed by local shortcuts and the application input policy.
#[derive(Clone, Copy, Default)]
pub struct Key {
    observed: Observation,
    down: bool,
    sampled: bool,
    isolated: bool,
    pub blocked: bool,
    pub consumed: bool,
}

impl Key {
    pub fn down(&self) -> bool {
        self.down
    }

    /// Physical state before dispatch has caught up with the native stream.
    pub fn held(&self) -> bool {
        if self.sampled {
            self.down
        } else {
            self.observed.route.is_some()
        }
    }

    /// Sample before accepting input. A captured press can be absent from
    /// the device snapshot. Isolate such ordinary keys until their release
    /// without making them a global activation barrier.
    pub fn sample(&mut self, down: bool, modifier: bool) -> bool {
        let captured = matches!(self.observed.route, Some(Route::Captured(_)));
        self.down = down || captured;
        self.sampled = down && !captured;
        self.isolated = captured && !down && !modifier;
        self.blocked = self.down;
        captured
    }

    /// Buttons participate in the same neutral barrier as keys.
    pub fn button(&mut self, down: bool, sampled: bool) {
        self.down = down;
        self.sampled = sampled && down;
    }

    pub fn dispatch(&mut self, down: bool) -> Dispatch {
        let prior = Dispatch {
            was_down: self.down,
            isolated: self.isolated,
            consumed: self.consumed,
        };
        self.down = down;
        self.sampled = false;
        if !down {
            self.consumed = false;
            self.isolated = false;
        }
        prior
    }

    pub fn retire(&mut self) {
        self.down = false;
        self.sampled = false;
        self.isolated = false;
        self.blocked = false;
        self.consumed = false;
    }
}

pub struct Dispatch {
    pub was_down: bool,
    pub isolated: bool,
    pub consumed: bool,
}

struct Pending {
    edge: Edge,
    route: Route,
    owner: u64,
    ready: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum WindowAction {
    /// An earlier observation has now reached its window.
    Drain,
    /// No earlier observation. Dispatch directly after any ready edges.
    Dispatch,
    /// Only retire a release belonging to the old owner.
    Release,
    Ignore,
    /// A delayed message cannot supersede a newer observation.
    Stale,
    /// Ordering is ambiguous. The owner must pause control for recovery.
    Interrupt,
}

pub struct KeyRoute {
    keys: [Key; 256],
    scope: u64,
    scope_started: u32,
    pending: VecDeque<Pending>,
}

impl KeyRoute {
    pub fn new(now: u32) -> Self {
        Self {
            keys: [Key::default(); 256],
            scope: 1,
            scope_started: now,
            pending: VecDeque::new(),
        }
    }

    pub fn key(&self, slot: u8) -> &Key {
        &self.keys[usize::from(slot)]
    }

    pub fn key_mut(&mut self, slot: u8) -> &mut Key {
        &mut self.keys[usize::from(slot)]
    }

    pub fn scope(&self) -> u64 {
        self.scope
    }

    /// Invalidate every pending event while preserving physical release ownership.
    pub fn deactivate(&mut self, now: u32) {
        self.scope = self.scope.wrapping_add(1);
        self.scope_started = now;
        self.pending.clear();
        self.block_held();
    }

    pub fn block_held(&mut self) {
        for key in &mut self.keys {
            key.blocked |= key.down;
        }
    }

    /// A fresh press belongs to the resumed generation. Only earlier
    /// physical holds must wait for a release before being forwarded.
    pub fn change_generation(&mut self, slot: u8, prior: &Dispatch) {
        self.block_held();
        if !prior.was_down {
            self.key_mut(slot).blocked = false;
        }
    }

    pub fn neutral(&self) -> bool {
        !self.keys.iter().any(|key| key.down && !key.isolated)
    }

    pub fn isolated_count(&self) -> usize {
        self.keys.iter().filter(|key| key.isolated).count()
    }

    /// Only the original activation snapshot can be reconciled. A live
    /// observation or an earlier queued edge takes precedence over a poll.
    pub fn reconcile(&mut self, mut down: impl FnMut(u8) -> bool) -> Option<usize> {
        if !self.pending.is_empty() {
            return None;
        }
        let mut released = 0;
        for (slot, key) in self.keys.iter_mut().enumerate() {
            if key.sampled && !down(slot as u8) {
                key.sampled = false;
                key.down = false;
                key.blocked = false;
                released += 1;
            }
        }
        Some(released)
    }

    pub fn pending(&self) -> impl Iterator<Item = &Edge> {
        self.pending.iter().map(|p| &p.edge)
    }

    /// Resolve a generic window key from the side-specific native observation.
    pub fn pending_side(
        &self,
        owner: u64,
        time: u32,
        down: bool,
        left: u8,
        right: u8,
    ) -> Option<u8> {
        self.pending
            .iter()
            .find(|p| {
                p.owner == owner
                    && !p.ready
                    && p.edge.time == time
                    && p.edge.down == down
                    && (p.edge.key == left || p.edge.key == right)
            })
            .map(|p| p.edge.key)
    }

    /// Route selection happens once per press. Repeats and releases retain
    /// that decision even if another viewer acquired focus in the meantime.
    pub fn observe(&mut self, edge: Edge, choose: impl FnOnce(&Self) -> Route) -> (Route, bool) {
        self.key_mut(edge.key).sampled = false;
        let key = self.key(edge.key);
        let previous = key.observed;
        let continuing = previous.route.is_some()
            && (previous.scope == self.scope
                || matches!(previous.route, Some(Route::Captured(_)))
                || key.down);
        let (route, scope) = if edge.down && !continuing {
            (choose(self), self.scope)
        } else {
            (previous.route.unwrap_or(Route::Local), previous.scope)
        };
        self.key_mut(edge.key).observed = Observation::record(edge, route, scope);
        (route, scope == self.scope)
    }

    /// Reject application-generated input while honoring an earlier accepted
    /// press. Only its own acquisition may forward the release.
    pub fn release_own(&mut self, edge: Edge) -> Option<bool> {
        let previous = self.key(edge.key).observed;
        if edge.down || !previous.own || previous.newer_than(edge) {
            return None;
        }
        let route = previous.route?;
        let key = self.key_mut(edge.key);
        key.observed = Observation::record(edge, route, previous.scope);
        key.retire();
        Some(previous.scope == self.scope)
    }

    pub fn enqueue(&mut self, edge: Edge, route: Route, local_owner: u64) -> bool {
        if self.pending.len() >= MAX_PENDING_KEYS {
            return false;
        }
        self.pending.push_back(Pending {
            edge,
            route,
            owner: match route {
                Route::Window(owner) | Route::Captured(owner) => owner,
                Route::Local => local_owner,
            },
            ready: matches!(route, Route::Captured(_)),
        });
        true
    }

    pub fn pop_ready(&mut self) -> Option<(Route, Edge)> {
        if !self.pending.front().is_some_and(|key| key.ready) {
            return None;
        }
        self.pending.pop_front().map(|p| (p.route, p.edge))
    }

    /// Match a window event against the observed stream. The boolean records
    /// whether this window owns the message even when it cannot be forwarded.
    pub fn window(
        &mut self,
        owner: u64,
        edge: Edge,
        coalesced: bool,
        active: bool,
        state_key: impl Fn(u8) -> bool,
    ) -> (WindowAction, bool) {
        let previous = self.key(edge.key).observed;
        let owned = previous.window_owner == Some(owner);
        if let Some(mut position) = self.pending.iter().position(|p| {
            p.owner == owner
                && !p.ready
                && p.edge.key == edge.key
                && p.edge.down == edge.down
                && (p.edge.time == edge.time || coalesced)
        }) {
            // Later window input proves that unclaimed ordinary markers were
            // consumed locally. Never skip a modifier or local state update.
            if self
                .pending
                .iter()
                .take(position)
                .any(|p| !p.ready && (p.route == Route::Local || state_key(p.edge.key)))
            {
                return (WindowAction::Interrupt, owned);
            }
            for earlier in (0..position).rev() {
                if !self.pending[earlier].ready {
                    self.pending.remove(earlier);
                    position -= 1;
                }
            }
            let pending = &mut self.pending[position];
            pending.edge = Edge {
                injected: pending.edge.injected,
                code: edge.code.or(pending.edge.code),
                ..edge
            };
            pending.ready = true;
            return (
                WindowAction::Drain,
                matches!(pending.route, Route::Window(_)),
            );
        }
        if previous.newer_than(edge) || (edge.time.wrapping_sub(self.scope_started) as i32) < 0 {
            return (
                WindowAction::Stale,
                owned || previous.route == Some(Route::Captured(owner)),
            );
        }
        let action = if active {
            if self
                .pending
                .iter()
                .any(|p| !p.ready || p.edge.key == edge.key)
            {
                WindowAction::Interrupt
            } else {
                WindowAction::Dispatch
            }
        } else if !edge.down && !self.pending.iter().any(|p| p.edge.key == edge.key) {
            WindowAction::Release
        } else {
            WindowAction::Ignore
        };
        (action, owned)
    }

    pub fn record_window(&mut self, edge: Edge, route: Route, scope: u64) {
        self.key_mut(edge.key).observed = Observation::record(edge, route, scope);
    }

    pub fn release_window(&mut self, owner: u64, edge: Edge) -> bool {
        let previous = self.key(edge.key).observed;
        let Some(route @ (Route::Captured(id) | Route::Window(id))) = previous.route else {
            return false;
        };
        if previous.newer_than(edge) || (id != owner && previous.scope == self.scope) {
            return false;
        }
        let key = self.key_mut(edge.key);
        key.observed = Observation::record(edge, route, previous.scope);
        key.retire();
        matches!(route, Route::Captured(_))
    }

    pub fn finish_window(&mut self, edge: Edge) {
        let observed = &mut self.key_mut(edge.key).observed;
        if !edge.down && observed.route.is_none() && !observed.newer_than(edge) {
            observed.window_owner = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u8 = 9;
    const B: u8 = 10;
    const MODIFIER: u8 = 31;
    const BUTTON: u8 = 2;
    const OWNER: u64 = 1;

    fn edge(key: u8, down: bool, time: u32) -> Edge {
        Edge {
            key,
            code: None,
            down,
            injected: false,
            time,
            own: false,
        }
    }

    #[test]
    fn a_generation_change_quarantines_held_keys_but_not_a_fresh_press() {
        let mut route = KeyRoute::new(0);
        route.key_mut(A).dispatch(true);
        let fresh = route.key_mut(B).dispatch(true);
        route.change_generation(B, &fresh);
        assert!(route.key(A).blocked);
        assert!(!route.key(B).blocked);
        let repeat = route.key_mut(A).dispatch(true);
        route.change_generation(A, &repeat);
        assert!(route.key(A).blocked);
        assert!(route.key(B).blocked);
    }

    #[test]
    fn captured_keys_wait_for_earlier_window_state() {
        let mut route = KeyRoute::new(0);
        let modifier = Edge {
            code: Some(43),
            injected: true,
            ..edge(MODIFIER, true, 1)
        };
        let press = edge(A, true, 2);
        let (first, _) = route.observe(modifier, |_| Route::Window(OWNER));
        assert!(route.enqueue(modifier, first, OWNER));
        let (second, _) = route.observe(press, |keys| {
            assert!(keys.key(MODIFIER).held());
            assert!(!keys.key(MODIFIER).down());
            Route::Captured(OWNER)
        });
        assert!(route.enqueue(press, second, OWNER));
        assert!(route.pop_ready().is_none());
        assert_eq!(
            route.pending_side(OWNER, 1, true, MODIFIER - 1, MODIFIER),
            Some(MODIFIER)
        );
        let window = edge(MODIFIER, true, 1);
        assert_eq!(
            route.window(OWNER, window, false, true, |_| true),
            (WindowAction::Drain, true)
        );
        let (_, merged) = route.pop_ready().unwrap();
        assert_eq!(merged.code, modifier.code);
        assert!(merged.injected);
        assert_eq!(route.pop_ready().unwrap().1.key, A);
        assert!(route.pop_ready().is_none());
    }

    #[test]
    fn lost_ordinary_marker_can_be_skipped_but_state_and_local_markers_cannot() {
        for (marker, first, expected) in [
            (Route::Window(OWNER), A, WindowAction::Drain),
            (Route::Local, A, WindowAction::Interrupt),
            (Route::Window(OWNER), MODIFIER, WindowAction::Interrupt),
        ] {
            let mut route = KeyRoute::new(0);
            route.enqueue(edge(first, true, 1), marker, OWNER);
            route.enqueue(edge(B, true, 2), Route::Window(OWNER), OWNER);
            let (action, _) =
                route.window(OWNER, edge(B, true, 3), true, true, |key| key == MODIFIER);
            assert_eq!(action, expected);
            if action == WindowAction::Drain {
                assert_eq!(route.pop_ready().unwrap().1.key, B);
            } else {
                assert!(route.pop_ready().is_none());
            }
        }
    }

    #[test]
    fn changing_focus_discards_pending_work_but_keeps_the_original_release() {
        let mut route = KeyRoute::new(0);
        let press = edge(A, true, 1);
        let original = Route::Captured(OWNER);
        route.observe(press, |_| original);
        route.enqueue(press, original, OWNER);
        route.deactivate(2);
        assert!(route.pop_ready().is_none());
        let key = route.key_mut(A);
        assert!(key.sample(false, false));
        assert!(key.blocked);
        assert!(route.neutral());
        assert_eq!(route.isolated_count(), 1);
        for down in [true, false] {
            assert_eq!(
                route.observe(edge(A, down, 3), |_| panic!("not a new press")),
                (original, false)
            );
        }
        route.key_mut(A).retire();
        let next = Route::Window(OWNER + 1);
        assert_eq!(route.observe(edge(A, true, 4), |_| next), (next, true));
        assert!(!route.release_window(OWNER, edge(A, false, 5)));
        assert!(route.key(A).held());
    }

    #[test]
    fn sampling_cannot_jump_a_queue_or_release_a_captured_modifier() {
        let mut route = KeyRoute::new(0);
        route.observe(edge(MODIFIER, true, 1), |_| Route::Captured(OWNER));
        route.deactivate(2);
        route.key_mut(MODIFIER).sample(false, true);
        route.key_mut(BUTTON).button(true, true);
        let other = edge(B, true, 3);
        route.enqueue(other, Route::Captured(OWNER), OWNER);
        assert_eq!(route.reconcile(|_| false), None);
        assert!(route.key(BUTTON).down());
        route.pop_ready().unwrap();
        assert_eq!(route.reconcile(|_| false), Some(1));
        assert!(!route.key(BUTTON).down());
        assert!(!route.neutral());
        route.key_mut(MODIFIER).retire();
        assert!(route.neutral());
    }

    #[test]
    fn stale_window_events_do_not_displace_a_new_press_across_clock_wrap() {
        let mut route = KeyRoute::new(u32::MAX - 3);
        let press = edge(A, true, 1);
        let captured = Route::Captured(OWNER);
        route.observe(press, |_| captured);
        let old = edge(A, false, u32::MAX);
        assert_eq!(
            route.window(OWNER, old, false, true, |_| false),
            (WindowAction::Stale, true)
        );
        assert!(!route.release_window(OWNER, old));
        assert!(route.key(A).held());
        assert!(route.release_window(OWNER, edge(A, false, 2)));
        assert!(!route.key(A).held());
    }

    #[test]
    fn revocation_releases_own_press_only_in_its_original_acquisition() {
        for changed in [false, true] {
            let mut route = KeyRoute::new(0);
            let press = Edge {
                own: true,
                ..edge(A, true, 1)
            };
            route.observe(press, |_| Route::Window(OWNER));
            route.key_mut(A).dispatch(true);
            if changed {
                route.deactivate(2);
            }
            let release = Edge {
                own: true,
                ..edge(A, false, 3)
            };
            assert_eq!(route.release_own(release), Some(!changed));
            assert_eq!(route.release_own(release), None);
            assert!(route.neutral());
        }
    }
}
