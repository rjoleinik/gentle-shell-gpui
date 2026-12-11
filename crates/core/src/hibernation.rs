//! Sessions that sleep: what a tab may ask on its own, and how it says so.
//!
//! A server puts an idle session to sleep: no agent of its own runs, its
//! conversation stays, and it lists it `hibernated`. Anything a client
//! delivers to it starts the agent again, so a tab that asked on its own —
//! a poll, a pump, a read a screen wanted — would wake it for nobody. Only
//! the person wakes it: writing to it, answering it, or showing its tab.

/// How the tab's session stands, as its server last listed it and as the
/// tab's own ask for a wake went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sleep {
    /// Awake, or where nothing sleeps it: the tab's own process, a command
    /// backend, or a server from before hibernation (which never says).
    #[default]
    Awake,
    /// Listed asleep: only the person wakes it.
    Asleep,
    /// Listed asleep and the tab has asked it to wake, the answer still on
    /// its way.
    Waking,
}

/// The keys of the line a tab shows while its session sleeps.
pub const ASLEEP_KEY: &str = "session.sleep.asleep";
pub const WAKING_KEY: &str = "session.sleep.waking";

impl Sleep {
    /// What the server's last listing of the session says: `None` when it
    /// says nothing of hibernation (a server from before it, or a session
    /// that isn't a server's at all), and whether the tab has a wake of it
    /// on the way.
    pub fn listed(hibernated: Option<bool>, waking: bool) -> Self {
        match (hibernated, waking) {
            (Some(true), true) => Self::Waking,
            (Some(true), false) => Self::Asleep,
            _ => Self::Awake,
        }
    }

    /// Whether a request the tab makes on its own may be sent: a poll, a
    /// pump, a read a screen asks for, a follow-up to what a backend said.
    /// One more message wakes a sleeping session, and nobody asked.
    pub fn asks_on_its_own(self) -> bool {
        matches!(self, Self::Awake)
    }

    /// Whether the session sleeps, or is on its way up from sleep: what the
    /// tab draws quiet, with no agent of its own running.
    pub fn sleeps(self) -> bool {
        !matches!(self, Self::Awake)
    }

    /// Whether showing the tab is what wakes it now: once it sleeps, and not
    /// again while the wake it asked for is on its way.
    pub fn wakes_on_show(self) -> bool {
        matches!(self, Self::Asleep)
    }

    /// The line the tab shows of it under the conversation; none while it is
    /// awake, where a tab says nothing.
    pub fn label_key(self) -> Option<&'static str> {
        match self {
            Self::Awake => None,
            Self::Asleep => Some(ASLEEP_KEY),
            Self::Waking => Some(WAKING_KEY),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Sleep;

    #[test]
    fn a_tab_asks_on_its_own_only_while_its_session_is_awake() {
        assert!(Sleep::Awake.asks_on_its_own());
        assert!(!Sleep::Asleep.asks_on_its_own());
        assert!(!Sleep::Waking.asks_on_its_own());
    }

    #[test]
    fn a_tab_draws_a_sleeping_or_waking_session_quiet() {
        assert!(!Sleep::Awake.sleeps());
        assert!(Sleep::Asleep.sleeps());
        assert!(Sleep::Waking.sleeps());
    }

    #[test]
    fn showing_a_sleeping_tab_wakes_it_and_a_wake_on_its_way_is_not_asked_twice() {
        assert!(!Sleep::Awake.wakes_on_show());
        assert!(Sleep::Asleep.wakes_on_show());
        assert!(!Sleep::Waking.wakes_on_show());
    }

    #[test]
    fn a_server_that_never_says_leaves_the_tab_as_it_was() {
        assert_eq!(Sleep::listed(None, false), Sleep::Awake);
        assert_eq!(Sleep::listed(None, true), Sleep::Awake);
        // An old server never sends the field; one that does and says awake.
        assert_eq!(Sleep::listed(Some(false), false), Sleep::Awake);
        assert_eq!(Sleep::listed(Some(false), true), Sleep::Awake);
        assert_eq!(Sleep::listed(Some(true), false), Sleep::Asleep);
        assert_eq!(Sleep::listed(Some(true), true), Sleep::Waking);
    }

    #[test]
    fn a_tab_says_its_session_sleeps_or_is_waking_and_nothing_while_awake() {
        assert_eq!(Sleep::Awake.label_key(), None);
        assert_eq!(Sleep::Asleep.label_key(), Some("session.sleep.asleep"));
        assert_eq!(Sleep::Waking.label_key(), Some("session.sleep.waking"));
    }
}
