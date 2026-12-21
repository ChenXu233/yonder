//! Stable notification tickets tied to one login generation.
use super::assist;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Allow,
    /// Allow and trust the asking device from now on.
    Trust,
    Reject,
    Open,
    Dismiss,
    OpenFolder,
    Disconnect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    Scheme,
    Parameters,
    Ticket,
    Verb,
}

pub fn parse_uri(scheme: &str, uri: &str) -> Result<(String, Verb), Invalid> {
    let value = uri
        .strip_prefix(scheme)
        .and_then(|s| s.strip_prefix("://"))
        .ok_or(Invalid::Scheme)?;
    let (verb, ticket) = value.split_once('/').ok_or(Invalid::Parameters)?;
    if ticket.len() != 32 || !ticket.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(Invalid::Ticket);
    }
    let verb = match verb {
        "allow" => Verb::Allow,
        "trust" => Verb::Trust,
        "reject" => Verb::Reject,
        "open" => Verb::Open,
        "folder" => Verb::OpenFolder,
        "disconnect" => Verb::Disconnect,
        _ => return Err(Invalid::Verb),
    };
    Ok((ticket.to_owned(), verb))
}

pub fn uri(scheme: &str, ticket: &str, verb: Verb) -> String {
    let verb = match verb {
        Verb::Allow => "allow",
        Verb::Trust => "trust",
        Verb::Reject => "reject",
        Verb::OpenFolder => "folder",
        Verb::Disconnect => "disconnect",
        Verb::Dismiss | Verb::Open => "open",
    };
    format!("{scheme}://{verb}/{ticket}")
}

#[derive(Default)]
pub struct Target {
    pub disconnect: Option<String>,
    pub folder: Option<PathBuf>,
    pub request: Option<assist::Confirmation>,
    pub chat: Option<i64>,
}

pub enum Route {
    Disconnect(String),
    Dismiss,
    OpenFolder(PathBuf),
    Open(Option<i64>),
    Answer(assist::Action),
}

pub struct Ticket {
    pub id: String,
    pub at: i64,
    pub busy: bool,
}

#[derive(Default)]
pub struct Tickets {
    generation: u64,
    keys: HashMap<String, (String, i64)>,
    targets: HashMap<String, Target>,
    claimed: HashSet<String>,
}

impl Tickets {
    /// A new login invalidates every ticket, including a still-visible card.
    pub fn set_generation(&mut self, generation: u64) -> bool {
        if generation == self.generation {
            return false;
        }
        self.generation = generation;
        self.keys.clear();
        self.targets.clear();
        self.claimed.clear();
        true
    }

    /// Keep the first timestamp and ticket while the same item is present.
    pub fn refresh<T>(
        &mut self,
        now: i64,
        items: impl IntoIterator<Item = (String, Target, T)>,
    ) -> Vec<(Ticket, T)> {
        self.targets.clear();
        let mut result = Vec::new();
        for (key, target, item) in items {
            let (id, at) = self
                .keys
                .entry(key)
                .or_insert_with(|| (uuid::Uuid::new_v4().simple().to_string(), now));
            self.targets.insert(id.clone(), target);
            let ticket = Ticket {
                id: id.clone(),
                at: *at,
                busy: self.claimed.contains(id),
            };
            result.push((ticket, item));
        }
        self.keys.retain(|_, (id, _)| self.targets.contains_key(id));
        self.claimed.retain(|id| self.targets.contains_key(id));
        result
    }

    pub fn contains(&self, ticket: &str) -> bool {
        self.targets.contains_key(ticket)
    }

    pub fn route(&mut self, ticket: &str, verb: Verb, generation: u64, now: i64) -> Option<Route> {
        if self.generation != generation {
            return None;
        }
        let target = self.targets.get(ticket)?;
        Some(match verb {
            Verb::Disconnect => Route::Disconnect(target.disconnect.clone()?),
            Verb::Dismiss => Route::Dismiss,
            Verb::OpenFolder => Route::OpenFolder(target.folder.clone()?),
            Verb::Open => Route::Open(target.chat),
            Verb::Allow | Verb::Trust | Verb::Reject => {
                let request = target.request.as_ref()?;
                if request.responding
                    || request.expires_at <= now
                    || !self.claimed.insert(ticket.to_owned())
                {
                    return None;
                }
                let answer = assist::Action::Answer {
                    id: request.id.clone(),
                    token: request.token.clone(),
                    allow: verb != Verb::Reject,
                    trust: verb == Verb::Trust,
                };
                self.targets.remove(ticket);
                Route::Answer(answer)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_round_trip_only_in_their_profile() {
        let id = uuid::Uuid::new_v4().simple().to_string();
        for verb in [
            Verb::Allow,
            Verb::Trust,
            Verb::Reject,
            Verb::Open,
            Verb::OpenFolder,
            Verb::Disconnect,
        ] {
            let encoded = uri("test", &id, verb);
            assert_eq!(parse_uri("test", &encoded), Ok((id.clone(), verb)));
            assert_eq!(parse_uri("other", &encoded), Err(Invalid::Scheme));
        }
        assert_eq!(
            parse_uri("test", "test://open/invalid"),
            Err(Invalid::Ticket)
        );
        assert_eq!(
            parse_uri("test", &format!("test://unknown/{id}")),
            Err(Invalid::Verb)
        );
    }

    fn confirmation() -> Target {
        Target {
            request: Some(assist::Confirmation {
                id: "request".into(),
                token: "token".into(),
                name: "viewer".into(),
                expires_at: 120,
                responding: false,
                device_id: String::new(),
                public_key: String::new(),
                caps_limit: None,
                pairing: None,
                control: false,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn stale_and_replayed_answers_do_not_reach_the_host() {
        let mut tickets = Tickets::default();
        assert!(tickets.set_generation(1));
        let issue = |tickets: &mut Tickets, now| {
            tickets
                .refresh(now, [("confirm".into(), confirmation(), ())])
                .remove(0)
                .0
        };
        let first = issue(&mut tickets, 10);
        assert!(tickets.route(&first.id, Verb::Allow, 2, 10).is_none());
        assert!(matches!(
            tickets.route(&first.id, Verb::Trust, 1, 11),
            Some(Route::Answer(assist::Action::Answer {
                allow: true,
                trust: true,
                ..
            }))
        ));
        assert!(tickets.route(&first.id, Verb::Reject, 1, 12).is_none());
        let next = issue(&mut tickets, 14);
        assert_eq!(next.id, first.id);
        assert_eq!(next.at, 10);
        assert!(next.busy);
        assert!(tickets.route(&first.id, Verb::Allow, 1, 15).is_none());
        tickets.set_generation(2);
        let fresh = issue(&mut tickets, 17);
        assert_ne!(fresh.id, first.id);
        assert!(!fresh.busy);
        assert!(tickets.route(&first.id, Verb::Trust, 2, 17).is_none());
        assert!(tickets.route(&fresh.id, Verb::Trust, 2, 120).is_none());
    }

    #[test]
    fn disappearing_items_retire_their_action_targets() {
        let mut tickets = Tickets::default();
        let target = Target {
            chat: Some(8),
            ..Default::default()
        };
        let (ticket, _) = tickets
            .refresh(0, [("chat:8".into(), target, ())])
            .remove(0);
        assert!(matches!(
            tickets.route(&ticket.id, Verb::Open, 0, 0),
            Some(Route::Open(Some(8)))
        ));
        assert!(tickets.route(&ticket.id, Verb::Disconnect, 0, 0).is_none());
        tickets.refresh::<()>(1, []);
        assert!(!tickets.contains(&ticket.id));
        assert!(tickets.route(&ticket.id, Verb::Open, 0, 1).is_none());
    }
}
