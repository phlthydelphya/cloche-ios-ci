//! Who may make notes, and who is shown that notes are on.

/// Everything that decides whether this device makes notes. Checked here, on the device, before
/// a single line is kept.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Switch {
    /// The room is paid for (the server's `joined` says so; it also refuses the host's switch in
    /// a free room).
    pub room_paid: bool,
    /// The host has turned notes on for the room. Everyone is told.
    pub host_on: bool,
    /// An administrator has turned notes off for the whole organisation on this device.
    pub org_off: bool,
    /// This person wants a summary at the end of the call.
    pub wanted: bool,
}

impl Switch {
    /// Whether the room shows that notes are on. Shown to everyone, whether or not their own
    /// device makes notes, because anyone's device might.
    pub fn notes_on_mark(&self) -> bool {
        self.room_paid && self.host_on
    }

    /// Whether this device keeps the call's words for notes.
    pub fn may_make_notes(&self) -> bool {
        self.notes_on_mark() && !self.org_off && self.wanted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_need_every_part() {
        let all = Switch {
            room_paid: true,
            host_on: true,
            org_off: false,
            wanted: true,
        };
        assert!(all.notes_on_mark());
        assert!(all.may_make_notes());
        let free = Switch {
            room_paid: false,
            ..all
        };
        assert!(!free.notes_on_mark() && !free.may_make_notes());
        let host_off = Switch {
            host_on: false,
            ..all
        };
        assert!(!host_off.notes_on_mark() && !host_off.may_make_notes());
        let org = Switch {
            org_off: true,
            ..all
        };
        assert!(org.notes_on_mark(), "the room is still told");
        assert!(!org.may_make_notes());
        let not_wanted = Switch {
            wanted: false,
            ..all
        };
        assert!(not_wanted.notes_on_mark());
        assert!(!not_wanted.may_make_notes());
        assert!(!Switch::default().notes_on_mark());
    }
}
