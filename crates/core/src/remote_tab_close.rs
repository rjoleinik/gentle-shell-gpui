//! What closing a tab whose agent runs on another machine does: ask, end it
//! there, or leave it running. The person's choice in Configuration ›
//! Remote, saved in the app's `settings.json` ([`SETTINGS_KEY`]). A session
//! this app's own server runs, or a server that offers the undo window,
//! keeps its own close and is never asked about.

use serde_json::Value;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RemoteTabClose {
    /// Ask each time, with a way to remember the answer.
    #[default]
    Ask,
    /// End the agent on its machine.
    End,
    /// Leave the agent running there and only detach.
    Leave,
}

impl RemoteTabClose {
    /// Key of the app's `settings.json`.
    pub const SETTINGS_KEY: &'static str = "remoteTabClose";
    pub const ALL: [Self; 3] = [Self::Ask, Self::End, Self::Leave];

    /// What the settings file calls it.
    pub fn id(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::End => "end",
            Self::Leave => "leave",
        }
    }

    /// The saved value; anything unreadable asks, so a typo never ends
    /// another machine's agent on its own.
    pub fn from_json(value: &Value) -> Self {
        value
            .as_str()
            .and_then(|id| {
                Self::ALL
                    .into_iter()
                    .find(|choice| choice.id().eq_ignore_ascii_case(id.trim()))
            })
            .unwrap_or_default()
    }

    pub fn to_json(self) -> Value {
        Value::String(self.id().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_choices_round_trip_and_unknown_ones_ask() {
        for choice in RemoteTabClose::ALL {
            assert_eq!(RemoteTabClose::from_json(&choice.to_json()), choice);
        }
        assert_eq!(
            RemoteTabClose::from_json(&Value::from(" Leave ")),
            RemoteTabClose::Leave
        );
        assert_eq!(
            RemoteTabClose::from_json(&Value::from("end")),
            RemoteTabClose::End
        );
        assert_eq!(
            RemoteTabClose::from_json(&Value::from("close")),
            RemoteTabClose::Ask
        );
        assert_eq!(RemoteTabClose::from_json(&Value::Null), RemoteTabClose::Ask);
    }
}
