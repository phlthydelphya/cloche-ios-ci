//! The host-held room state, as a guest's app keeps it (app.js
//! `freshDirectives`, `applyDirectiveState`, `onHostDirective`,
//! `isModerator`): who the host and the co-hosts are, the spotlight, the
//! lock, guest share and chat, the cover, the room rules and who may speak.
//!
//! Each part keeps the order (`seq`) it came with: the snapshot at the
//! Welcome counts from its own seq, and a live directive older than or as old
//! as what is held is ignored. Moderation (mute, guest share and chat, cover)
//! is taken from the host or a co-host; every other change from the host
//! alone. Host-only parts (the grants, co-hosts' answers to knocks) and the
//! PWA's multi-pin grants, which its layout never reads, are left out.

use rustwinui_engine::protocol::{Directive, DirectiveState, RoomRules};

/// What the shell is shown of the room's state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoomState {
    /// Who directs the room; `None` before the server says, or once the
    /// host's seat has ended.
    pub host: Option<String>,
    /// The stage the host set, in the host's order.
    pub spotlight: Vec<String>,
    pub cohosts: Vec<String>,
    /// The room takes no new knocks.
    pub locked: bool,
    /// A moderator turned guests' screen share or chat off.
    pub guest_share_off: bool,
    pub guest_chat_off: bool,
    /// A moderator covered the room (cover for all).
    pub covered: bool,
    pub rules: RoomRules,
    /// Guests the host let speak in a mics-off room.
    pub speakers: Vec<String>,
    /// The room was opened with a verified host token (Together): room
    /// rules, Let speak and seat pictures work here. Only the server's
    /// `joined` says it; a Welcome or a directive never can.
    pub paid: bool,
}

/// What a directive asks of this member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// Nothing changed: stale, not allowed, or not for this member.
    Nothing,
    /// The room's state changed: show it again.
    Changed,
    /// A moderator asks this member to mute. The mic is this member's: its
    /// own app turns it off; the server holds no mute state.
    MuteMe,
}

#[derive(Debug, Default)]
struct Part<T> {
    value: T,
    seq: u64,
}

impl<T: PartialEq> Part<T> {
    /// From a snapshot: as new as what is held, or newer.
    fn snapshot(&mut self, value: T, seq: u64) -> bool {
        if seq < self.seq {
            return false;
        }
        let changed = self.value != value;
        *self = Part { value, seq };
        changed
    }

    /// From a live directive: strictly newer than what is held.
    fn live(&mut self, value: T, seq: u64) -> bool {
        if seq <= self.seq {
            return false;
        }
        let changed = self.value != value;
        *self = Part { value, seq };
        changed
    }
}

/// The room's state as the server last told this member.
#[derive(Debug, Default)]
pub struct Directives {
    self_id: String,
    host: Option<String>,
    spotlight: Part<Vec<String>>,
    cohosts: Part<Vec<String>>,
    locked: Part<bool>,
    guest_share: Part<bool>,
    guest_chat: Part<bool>,
    covered: Part<bool>,
    rules: Part<RoomRules>,
    speakers: Part<Vec<String>>,
    paid: bool,
}

/// `ids` with `id` added or taken away, sorted as the server keeps them.
fn with(ids: &[String], id: &str, on: bool) -> Vec<String> {
    let mut out: Vec<String> = ids.iter().filter(|i| *i != id).cloned().collect();
    if on {
        out.push(id.to_owned());
        out.sort();
    }
    out
}

impl Directives {
    pub fn new(self_id: &str) -> Self {
        Self {
            self_id: self_id.to_owned(),
            ..Self::default()
        }
    }

    /// The server's `joined` says whether the room is paid. True if that changed.
    pub fn set_paid(&mut self, paid: bool) -> bool {
        std::mem::replace(&mut self.paid, paid) != paid
    }

    /// The snapshot at `joined` or the Welcome. True if anything changed.
    pub fn snapshot(&mut self, s: &DirectiveState) -> bool {
        let mut changed = false;
        if !s.host.is_empty() && self.host.as_deref() != Some(&s.host) {
            self.host = Some(s.host.clone());
            changed = true;
        }
        let seq = s.seq;
        changed |= self.spotlight.snapshot(s.spotlight.clone(), seq);
        changed |= self.cohosts.snapshot(s.cohosts.clone(), seq);
        changed |= self.locked.snapshot(s.locked, seq);
        changed |= self.guest_share.snapshot(s.guest_share_disabled, seq);
        changed |= self.guest_chat.snapshot(s.guest_chat_disabled, seq);
        changed |= self.covered.snapshot(s.covered, seq);
        changed |= self.rules.snapshot(s.rules.unwrap_or_default(), seq);
        changed |= self.speakers.snapshot(s.speakers.clone(), seq);
        changed
    }

    /// One `host-directive` from `from`.
    pub fn directive(&mut self, from: &str, d: &Directive) -> Applied {
        let changed = |c: bool| {
            if c {
                Applied::Changed
            } else {
                Applied::Nothing
            }
        };
        match d.action.as_str() {
            "mute_participant" | "mute_all" => {
                if from != self.self_id && self.is_moderator(from) {
                    Applied::MuteMe
                } else {
                    Applied::Nothing
                }
            }
            "disable_guest_share" | "disable_guest_chat" | "cover_all" => {
                let (Some(on), true) = (d.enabled, self.is_moderator(from)) else {
                    return Applied::Nothing;
                };
                let part = match d.action.as_str() {
                    "disable_guest_share" => &mut self.guest_share,
                    "disable_guest_chat" => &mut self.guest_chat,
                    _ => &mut self.covered,
                };
                changed(part.live(on, d.seq))
            }
            _ if self.host.as_deref() != Some(from) || d.seq < 1 => Applied::Nothing,
            "spotlight" => changed(self.spotlight.live(d.spotlight.clone(), d.seq)),
            "promote_cohost" | "demote_cohost" if !d.target.is_empty() => {
                let ids = with(&self.cohosts.value, &d.target, d.action == "promote_cohost");
                changed(self.cohosts.live(ids, d.seq))
            }
            "lock_room" => match d.enabled {
                Some(on) => changed(self.locked.live(on, d.seq)),
                None => Applied::Nothing,
            },
            "set_room_rules" => changed(self.rules.live(d.rules.unwrap_or_default(), d.seq)),
            "let_speak" if !d.target.is_empty() => match d.enabled {
                Some(on) => {
                    let ids = with(&self.speakers.value, &d.target, on);
                    changed(self.speakers.live(ids, d.seq))
                }
                None => Applied::Nothing,
            },
            _ => Applied::Nothing,
        }
    }

    /// `host-departed`: nobody directs the room now.
    pub fn host_departed(&mut self) -> bool {
        self.host.take().is_some()
    }

    /// The group is `members` now: a co-host who left loses the role with
    /// its seat (app.js `dropDepartedRole`; the server drops it too).
    pub fn keep_members(&mut self, members: &[String]) -> bool {
        let before = self.cohosts.value.len();
        self.cohosts.value.retain(|c| members.contains(c));
        before != self.cohosts.value.len()
    }

    /// The host the server named, or a co-host the host promoted.
    pub fn is_moderator(&self, id: &str) -> bool {
        !id.is_empty()
            && (self.host.as_deref() == Some(id) || self.cohosts.value.iter().any(|c| c == id))
    }

    /// A message from `from` is dropped: guest chat is off, and `from` is a
    /// guest (app.js `onChat` `textOff`).
    pub fn drops_chat_from(&self, from: &str) -> bool {
        self.guest_chat.value && !self.is_moderator(from)
    }

    pub fn state(&self) -> RoomState {
        RoomState {
            host: self.host.clone(),
            spotlight: self.spotlight.value.clone(),
            cohosts: self.cohosts.value.clone(),
            locked: self.locked.value,
            guest_share_off: self.guest_share.value,
            guest_chat_off: self.guest_chat.value,
            covered: self.covered.value,
            rules: self.rules.value,
            speakers: self.speakers.value.clone(),
            paid: self.paid,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustwinui_engine::protocol::Rule;

    fn room() -> Directives {
        let mut d = Directives::new("me");
        d.snapshot(&DirectiveState {
            host: "h".into(),
            seq: 5,
            cohosts: vec!["co".into()],
            ..DirectiveState::default()
        });
        d
    }

    fn dir(action: &str, seq: u64) -> Directive {
        Directive {
            action: action.into(),
            seq,
            ..Directive::default()
        }
    }

    #[test]
    fn the_snapshot_names_the_host_and_its_state() {
        let d = room();
        let s = d.state();
        assert_eq!(s.host.as_deref(), Some("h"));
        assert_eq!(s.cohosts, ["co"]);
        assert!(d.is_moderator("h") && d.is_moderator("co") && !d.is_moderator("g"));
    }

    #[test]
    fn only_the_host_directs_and_only_forward() {
        let mut d = room();
        let spot = Directive {
            spotlight: vec!["g".into()],
            ..dir("spotlight", 6)
        };
        assert_eq!(
            d.directive("co", &spot),
            Applied::Nothing,
            "co-hosts don't spotlight"
        );
        assert_eq!(d.directive("h", &spot), Applied::Changed);
        assert_eq!(d.state().spotlight, ["g"]);
        let old = Directive {
            spotlight: vec![],
            ..dir("spotlight", 6)
        };
        assert_eq!(d.directive("h", &old), Applied::Nothing, "as old as held");
        let lock = Directive {
            enabled: Some(true),
            ..dir("lock_room", 7)
        };
        assert_eq!(d.directive("h", &lock), Applied::Changed);
        assert!(d.state().locked);
    }

    #[test]
    fn moderators_mute_and_turn_guest_chat_off() {
        let mut d = room();
        assert_eq!(d.directive("co", &dir("mute_all", 0)), Applied::MuteMe);
        assert_eq!(
            d.directive("g", &dir("mute_participant", 0)),
            Applied::Nothing
        );
        assert_eq!(d.directive("me", &dir("mute_all", 0)), Applied::Nothing);
        let off = Directive {
            enabled: Some(true),
            ..dir("disable_guest_chat", 6)
        };
        assert_eq!(d.directive("g", &off), Applied::Nothing, "a guest can't");
        assert_eq!(d.directive("co", &off), Applied::Changed);
        assert!(d.drops_chat_from("g"));
        assert!(!d.drops_chat_from("h") && !d.drops_chat_from("co"));
    }

    #[test]
    fn rules_speakers_and_roles_follow_the_host() {
        let mut d = room();
        let rules = Directive {
            rules: Some(RoomRules {
                camera: Rule::Any,
                mic: Rule::Off,
            }),
            ..dir("set_room_rules", 6)
        };
        assert_eq!(d.directive("h", &rules), Applied::Changed);
        assert_eq!(d.state().rules.mic, Rule::Off);
        let speak = Directive {
            target: "me".into(),
            enabled: Some(true),
            ..dir("let_speak", 7)
        };
        assert_eq!(d.directive("h", &speak), Applied::Changed);
        assert_eq!(d.state().speakers, ["me"]);
        let promote = Directive {
            target: "g".into(),
            ..dir("promote_cohost", 8)
        };
        assert_eq!(d.directive("h", &promote), Applied::Changed);
        assert_eq!(d.state().cohosts, ["co", "g"]);
        assert!(d.keep_members(&["h".into(), "co".into(), "me".into()]));
        assert!(!d.is_moderator("g"));
        assert!(d.host_departed());
        assert_eq!(d.directive("h", &dir("lock_room", 9)), Applied::Nothing);
    }
}
