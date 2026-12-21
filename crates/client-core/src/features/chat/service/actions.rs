//! Group, channel and message operations shared by desktop and headless clients.
use super::{ChatService, ChatState, Frontend, urlencode};
use farwing_protocol::chat::{Channel, ChannelKind, GroupState, Id, Role};
use reqwest::Method;
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub enum SearchScope {
    Channel(Id),
    Group(Id),
    All,
}

/// Keep the filters from the submitted search while the next page loads.
#[derive(Default)]
pub struct Search(String);

impl Search {
    pub fn new(text: &str, files: bool, scope: SearchScope) -> Self {
        let mut q = format!("q={}", urlencode(text.trim()));
        if files {
            q.push_str("&has=attachment");
        }
        match scope {
            SearchScope::Channel(id) => q.push_str(&format!("&channel={id}")),
            SearchScope::Group(id) => q.push_str(&format!("&group={id}")),
            SearchScope::All => {}
        }
        Self(q)
    }

    fn path(&self, before: Option<Id>) -> String {
        let mut path = format!("/api/v2/chat/search?{}", self.0);
        if let Some(id) = before {
            path.push_str(&format!("&before={id}"));
        }
        path
    }
}

#[derive(Clone, Copy)]
pub enum GroupList {
    Invites,
    Bans,
    Requests,
    Audit,
}

impl GroupList {
    pub fn key(self) -> &'static str {
        match self {
            Self::Invites => "s-invites",
            Self::Bans => "s-bans",
            Self::Requests => "s-requests",
            Self::Audit => "s-audit",
        }
    }

    fn resource(self) -> &'static str {
        match self {
            Self::Invites => "invites",
            Self::Bans => "bans",
            Self::Requests => "requests",
            Self::Audit => "audit",
        }
    }
}

pub fn invite_code(text: &str) -> Option<String> {
    let value = text.trim();
    let code = match value.split_once("/chat/invite/") {
        Some((_, suffix)) => suffix
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect(),
        None => value.to_owned(),
    };
    (code.len() == 10 && code.bytes().all(|c| c.is_ascii_alphanumeric())).then_some(code)
}

pub fn invite_link(base: &str, code: &str) -> String {
    format!("{base}/chat/invite/{code}")
}

impl ChatState {
    pub fn can_change_voice_compat(&self, group: &GroupState) -> bool {
        self.snap.as_ref().is_some_and(|s| s.limits.voice_compat)
            && self.me().is_some_and(|u| u.user_id == group.group.owner_id)
    }
}

impl<B: Frontend> ChatService<B> {
    pub fn load_pins(&self, channel: Id) {
        self.ask(
            &format!("pins:{channel}"),
            Method::GET,
            format!("/api/v2/chat/channels/{channel}/pins"),
            None,
        );
    }

    pub fn search_messages(&self, search: &Search, before: Option<Id>) {
        let key = if before.is_some() {
            "search_more"
        } else {
            "search"
        };
        self.ask(key, Method::GET, search.path(before), None);
    }

    pub fn load_friends(&self) {
        self.ask("friends", Method::GET, "/api/v2/friends".into(), None);
    }

    pub fn open_dm(&self, user: &str, call: bool) {
        self.ask(
            if call { "call_dm" } else { "open_dm" },
            Method::POST,
            "/api/v2/chat/dm".into(),
            Some(json!({"user": user})),
        );
    }

    pub fn upload_avatar(&self, bytes: Vec<u8>) {
        self.upload_square("/api/v2/me/avatar".into(), bytes);
    }

    pub fn delete_avatar(&self) {
        self.fire(Method::DELETE, "/api/v2/me/avatar".into(), None);
    }

    pub fn create_group(&self, name: &str, description: &str) {
        let c = &crate::i18n::t().chat;
        self.ask(
            "create",
            Method::POST,
            "/api/v2/chat/groups".into(),
            Some(json!({
                "name": name.trim(),
                "description": description.trim(),
                "admin_role": c.starter_admin,
                "category": c.starter_category,
                "text_channel": c.starter_text,
                "voice_channel": c.starter_voice,
            })),
        );
    }

    pub fn discover_groups(&self, query: &str) {
        self.ask(
            "discover",
            Method::GET,
            format!("/api/v2/chat/discover?q={}", urlencode(query.trim())),
            None,
        );
    }

    pub fn join_group(&self, group: Id) {
        self.ask(
            "join",
            Method::POST,
            format!("/api/v2/chat/groups/{group}/join"),
            None,
        );
    }

    pub fn leave_group(&self, group: Id) {
        self.fire(
            Method::DELETE,
            format!("/api/v2/chat/groups/{group}/members/@me"),
            None,
        );
    }

    pub fn dissolve_group(&self, group: Id) {
        self.fire(Method::DELETE, format!("/api/v2/chat/groups/{group}"), None);
    }

    pub fn preview_invite(&self, code: &str) {
        self.ask(
            &format!("invite:{code}"),
            Method::GET,
            format!("/api/v2/chat/invites/{code}"),
            None,
        );
    }

    pub fn join_invite(&self, code: &str) {
        self.ask(
            "join",
            Method::POST,
            format!("/api/v2/chat/invites/{code}/join"),
            None,
        );
    }

    pub fn create_invite(&self, group: Id, uses: u32, expires: Option<u64>) {
        self.ask(
            "invite",
            Method::POST,
            format!("/api/v2/chat/groups/{group}/invites"),
            Some(json!({"max_uses": (uses > 0).then_some(uses), "expires_s": expires})),
        );
    }

    pub fn revoke_invite(&self, code: &str) {
        self.fire(Method::DELETE, format!("/api/v2/chat/invites/{code}"), None);
    }

    pub fn invite_friend(&self, group: Id, user: &str) {
        self.ask(
            &format!("add:{group}:{user}"),
            Method::POST,
            format!("/api/v2/chat/groups/{group}/add"),
            Some(json!({"user": user})),
        );
    }

    pub fn answer_group_invite(&self, invite: Id, accept: bool) {
        if accept {
            self.ask(
                "join",
                Method::POST,
                format!("/api/v2/chat/group-invites/{invite}/accept"),
                None,
            );
        } else {
            self.fire(
                Method::POST,
                format!("/api/v2/chat/group-invites/{invite}/reject"),
                None,
            );
        }
    }

    pub fn load_group_list(&self, group: Id, list: GroupList) {
        self.ask(
            list.key(),
            Method::GET,
            format!("/api/v2/chat/groups/{group}/{}", list.resource()),
            None,
        );
    }

    pub fn answer_join_request(&self, group: Id, user: &str, approve: bool) {
        let answer = if approve { "approve" } else { "reject" };
        self.fire(
            Method::POST,
            format!("/api/v2/chat/groups/{group}/requests/{user}/{answer}"),
            None,
        );
    }

    pub fn upload_group_icon(&self, group: Id, bytes: Vec<u8>) {
        self.upload_square(format!("/api/v2/chat/groups/{group}/icon"), bytes);
    }

    pub fn delete_group_icon(&self, group: Id) {
        self.fire(
            Method::DELETE,
            format!("/api/v2/chat/groups/{group}/icon"),
            None,
        );
    }

    pub fn edit_group(&self, group: Id, name: &str, description: &str) {
        self.fire(
            Method::PATCH,
            format!("/api/v2/chat/groups/{group}"),
            Some(json!({"name": name.trim(), "description": description.trim()})),
        );
    }

    pub fn set_nickname(&self, group: Id, nickname: &str) {
        self.fire(
            Method::PATCH,
            format!("/api/v2/chat/groups/{group}/members/@me"),
            Some(json!({"nickname": nickname.trim()})),
        );
    }

    pub fn set_group_public(&self, group: Id, public: bool) {
        self.fire(
            Method::PATCH,
            format!("/api/v2/chat/groups/{group}"),
            Some(json!({"public": public})),
        );
    }

    pub fn set_join_approval(&self, group: Id, approval: bool) {
        self.fire(
            Method::PATCH,
            format!("/api/v2/chat/groups/{group}"),
            Some(json!({"join_approval": approval})),
        );
    }

    pub fn transfer_group(&self, group: Id, user: &str) {
        self.ask(
            "transfer",
            Method::POST,
            format!("/api/v2/chat/groups/{group}/transfer"),
            Some(json!({"user": user})),
        );
    }

    pub fn create_role(&self, group: Id, name: &str) {
        self.fire(
            Method::POST,
            format!("/api/v2/chat/groups/{group}/roles"),
            Some(json!({"name": name, "permissions": 0})),
        );
    }

    pub fn order_roles(&self, group: Id, order: &[Id]) {
        self.fire(
            Method::PUT,
            format!("/api/v2/chat/groups/{group}/roles/order"),
            Some(json!({"roles": order})),
        );
    }

    pub fn edit_role(&self, group: Id, draft: &Role) {
        self.fire(
            Method::PATCH,
            format!("/api/v2/chat/groups/{group}/roles/{}", draft.id),
            Some(role_update(group, draft)),
        );
    }

    pub fn delete_role(&self, group: Id, role: Id) {
        self.fire(
            Method::DELETE,
            format!("/api/v2/chat/groups/{group}/roles/{role}"),
            None,
        );
    }

    pub fn create_channel(&self, group: Id, kind: ChannelKind, name: &str, parent: Option<Id>) {
        self.fire(
            Method::POST,
            "/api/v2/chat/channels".into(),
            Some(json!({
                "group_id": group,
                "kind": kind.as_str(),
                "name": name.trim(),
                "parent_id": if kind == ChannelKind::Category { None } else { parent },
            })),
        );
    }

    pub fn edit_channel(&self, state: &ChatState, group: &GroupState, draft: &Channel) {
        self.fire(
            Method::PATCH,
            format!("/api/v2/chat/channels/{}", draft.id),
            Some(channel_update(state, group, draft)),
        );
    }

    pub fn overwrite_channel(&self, channel: Id, role: Id, allow: i64, deny: i64) {
        self.fire(
            Method::PUT,
            format!("/api/v2/chat/channels/{channel}/overwrites/{role}"),
            Some(json!({"allow": allow, "deny": deny})),
        );
    }

    pub fn delete_channel(&self, channel: Id) {
        self.fire(
            Method::DELETE,
            format!("/api/v2/chat/channels/{channel}"),
            None,
        );
    }

    pub fn mute_member(&self, group: Id, user: &str, until: Option<i64>) {
        self.fire(
            Method::PATCH,
            format!("/api/v2/chat/groups/{group}/members/{user}"),
            Some(json!({"muted_until": until})),
        );
    }

    pub fn set_member_roles(&self, group: Id, user: &str, roles: &[Id]) {
        self.fire(
            Method::PATCH,
            format!("/api/v2/chat/groups/{group}/members/{user}"),
            Some(json!({"roles": roles})),
        );
    }

    pub fn kick_member(&self, group: Id, user: &str) {
        self.fire(
            Method::DELETE,
            format!("/api/v2/chat/groups/{group}/members/{user}"),
            None,
        );
    }

    pub fn ban_member(&self, group: Id, user: &str, reason: &str, hours: u32) {
        self.fire(
            Method::PUT,
            format!("/api/v2/chat/groups/{group}/bans/{user}"),
            Some(json!({"reason": reason, "delete_hours": hours})),
        );
    }

    pub fn unban_member(&self, group: Id, user: &str) {
        self.fire(
            Method::DELETE,
            format!("/api/v2/chat/groups/{group}/bans/{user}"),
            None,
        );
    }
}

fn role_update(group: Id, draft: &Role) -> Value {
    json!({
        "name": (draft.id != group).then_some(&draft.name),
        "color": draft.color,
        "mentionable": draft.mentionable,
        "permissions": draft.permissions,
    })
}

fn channel_update(state: &ChatState, group: &GroupState, draft: &Channel) -> Value {
    let category = draft.kind == ChannelKind::Category;
    let voice = draft.kind == ChannelKind::Voice;
    let can_set_compat = voice && state.can_change_voice_compat(group);
    json!({
        "name": draft.name.trim(),
        "topic": (!category).then_some(&draft.topic),
        "parent_id": if category { None } else { draft.parent_id },
        "slow_mode_s": (!category).then_some(draft.slow_mode_s),
        "voice_bitrate": voice.then_some(draft.voice_bitrate),
        "voice_limit": voice.then_some(draft.voice_limit),
        "voice_compat": can_set_compat.then_some(draft.voice_compat),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use farwing_protocol::chat::Snapshot;

    #[test]
    fn search_keeps_scope_and_encoded_terms_when_paging() {
        let search = Search::new(" a+b &c ", true, SearchScope::Channel(Id(39)));
        assert_eq!(
            search.path(None),
            "/api/v2/chat/search?q=a%2Bb%20%26c&has=attachment&channel=39"
        );
        assert_eq!(
            search.path(Some(Id(15))),
            "/api/v2/chat/search?q=a%2Bb%20%26c&has=attachment&channel=39&before=15"
        );
        assert_eq!(
            Search::new("", true, SearchScope::All).path(None),
            "/api/v2/chat/search?q=&has=attachment"
        );
    }

    #[test]
    fn invite_links_and_codes_resolve_to_the_same_group_preview() {
        let code = "ab12v9dG5Y";
        let link = invite_link("https://example.test", code);
        assert_eq!(
            invite_code(&format!("{link}?from=chat")).as_deref(),
            Some(code)
        );
        assert_eq!(invite_code("  ab12v9dG5Y ").as_deref(), Some(code));
        assert!(invite_code("ab12v9dG5Y!").is_none());
        assert!(invite_code("ab12v9dG5").is_none());
    }

    #[test]
    fn role_and_channel_patches_keep_inapplicable_fields_null() {
        let role = Role {
            id: Id(4),
            name: "team".to_owned(),
            ..Default::default()
        };
        assert_eq!(role_update(Id(4), &role)["name"], Value::Null);
        assert_eq!(role_update(Id(9), &role)["name"], "team");

        let mut snap = Snapshot::default();
        snap.me.user_id = "owner".into();
        snap.limits.voice_compat = true;
        let state = ChatState {
            snap: Some(snap),
            ..Default::default()
        };
        let mut group = GroupState::default();
        let mut draft = Channel {
            parent_id: Some(Id(12)),
            kind: ChannelKind::Voice,
            voice_compat: true,
            ..Default::default()
        };
        assert_eq!(
            channel_update(&state, &group, &draft)["voice_compat"],
            Value::Null
        );
        group.group.owner_id = "owner".into();
        let voice = channel_update(&state, &group, &draft);
        assert_eq!(voice["voice_compat"], true);
        assert_eq!(voice["parent_id"], "12");
        draft.kind = ChannelKind::Category;
        let category = channel_update(&state, &group, &draft);
        for field in [
            "parent_id",
            "topic",
            "slow_mode_s",
            "voice_bitrate",
            "voice_limit",
            "voice_compat",
        ] {
            assert_eq!(category.get(field), Some(&Value::Null));
        }
    }
}
