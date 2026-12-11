//! Gentle Shell's notification policy (`<gentle-ai config home>/notifications.json`,
//! owned by `lib/notification-policy.ts`), so the terminal and the app share
//! one file. Mirrored rules:
//! - Schema `gentle-shell.notifications/v1`, validated exactly (unknown keys,
//!   bad timings or sounds make the whole file invalid → the default preset,
//!   whose master switch is off: silence).
//! - A missing event key is silent; `null` is off; `builtin:<id>` plays the
//!   bundled tone; `file:<absolute path>` plays that file.
//! - Context high is a fixed product threshold (`CONTEXT_HIGH_PERCENT`, 90 %,
//!   `>=`).
//!
//! Reading, writing and playing the file is the app's (`alerts`).

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    TurnEnded,
    NeedsYou,
    ContextHigh,
}

impl Alert {
    pub const ALL: [Alert; 3] = [Alert::TurnEnded, Alert::NeedsYou, Alert::ContextHigh];

    /// Gentle Shell's event name for this moment.
    pub fn event(self) -> &'static str {
        match self {
            Alert::TurnEnded => "agent.completed",
            Alert::NeedsYou => "agent.attention",
            Alert::ContextHigh => "context.high",
        }
    }

    /// Its title, in the interface language: the same key the
    /// Configuration › Notifications row draws (`language::text`).
    pub fn label_key(self) -> &'static str {
        match self {
            Alert::TurnEnded => "settings.notifications.alert_turn_finished",
            Alert::NeedsYou => "settings.notifications.alert_needs_you",
            Alert::ContextHigh => "settings.notifications.alert_context_high",
        }
    }

    pub fn priority(self) -> u8 {
        priority(self.event())
    }
}

/// The bundled tones the Notifications selector can choose. A typed value
/// keeps an unknown `builtin:` id out of both the file and the Desktop store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltInTone {
    Success,
    Error,
    Attention,
}

impl BuiltInTone {
    pub const ALL: [BuiltInTone; 3] = [
        BuiltInTone::Success,
        BuiltInTone::Error,
        BuiltInTone::Attention,
    ];

    pub fn sound(self) -> &'static str {
        match self {
            BuiltInTone::Success => "builtin:success",
            BuiltInTone::Error => "builtin:error",
            BuiltInTone::Attention => "builtin:attention",
        }
    }

    pub fn from_sound(sound: &str) -> Option<Self> {
        match sound {
            "builtin:success" => Some(BuiltInTone::Success),
            "builtin:error" => Some(BuiltInTone::Error),
            "builtin:attention" => Some(BuiltInTone::Attention),
            _ => None,
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            BuiltInTone::Success => "settings.notifications.tone_success",
            BuiltInTone::Error => "settings.notifications.tone_error",
            BuiltInTone::Attention => "settings.notifications.tone_attention",
        }
    }
}

/// What an alert's selector shows. `Custom` covers both the file's `file:`
/// path and the Desktop store's path-free [`FILE_MARKER`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertSound {
    Off,
    BuiltIn(BuiltInTone),
    Custom,
}

pub const SCHEMA: &str = "gentle-shell.notifications/v1";
/// `lib/context-threshold.ts`: fixed, not part of notifications.json.
pub const CONTEXT_HIGH_PERCENT: f64 = 90.;

const EVENTS: [&str; 15] = [
    "session.started",
    "session.shutdown",
    "agent.started",
    "agent.completed",
    "agent.failed",
    "agent.cancelled",
    "agent.attention",
    "subagent.queued",
    "subagent.running",
    "subagent.waiting",
    "subagent.completed",
    "subagent.failed",
    "subagent.cancelled",
    "subagent.timed_out",
    "context.high",
];

/// `NOTIFICATION_PRIORITY`: belongs to the event, never the sound.
fn priority(event: &str) -> u8 {
    if event.ends_with(".failed") || event.ends_with(".timed_out") {
        3
    } else if event == "agent.attention" || event == "context.high" {
        2
    } else if event.ends_with(".completed") {
        1
    } else {
        0
    }
}

/// The preset sound for `event` (`DEFAULT_NOTIFICATION_SETTINGS`).
fn preset_sound(event: &str) -> Value {
    match priority(event) {
        3 => "builtin:error".into(),
        2 => "builtin:attention".into(),
        1 => "builtin:success".into(),
        _ => Value::Null,
    }
}

/// The whole default file, in Gentle Shell's key order.
pub fn default_file() -> Value {
    let events: Map<String, Value> = EVENTS
        .iter()
        .map(|e| ((*e).to_string(), preset_sound(e)))
        .collect();
    json!({
        "schema": SCHEMA,
        "enabled": false,
        "audio": {
            "backend": "auto",
            "minimumIntervalMs": 1000,
            "coalesceWindowMs": 300,
            "events": events,
        }
    })
}

fn keys_match(map: &Map<String, Value>, keys: &[&str]) -> bool {
    map.len() == keys.len() && keys.iter().all(|k| map.contains_key(*k))
}

fn integer_within(value: &Value, min: f64, max: f64) -> bool {
    value
        .as_f64()
        .is_some_and(|n| n.fract() == 0. && (min..=max).contains(&n))
}

/// `/[\x00-\x1f\x7f$`]|%[^%]+%/`: control characters, shell expansion, `%VAR%`.
fn unsafe_path(path: &str) -> bool {
    if path
        .chars()
        .any(|c| c.is_ascii_control() || c == '$' || c == '`')
    {
        return true;
    }
    let percents: Vec<usize> = path.match_indices('%').map(|(i, _)| i).collect();
    percents.windows(2).any(|w| w[1] > w[0] + 1)
}

/// What Gentle Shell's Desktop `notifications` store sends in place of a
/// `file:` sound, so no path crosses the wire; sent back where it was, it
/// keeps that file.
pub const FILE_MARKER: &str = "file";

/// `isNotificationSound`: syntax only, no stat. `marker` also accepts the
/// Desktop store's [`FILE_MARKER`].
fn valid_sound(value: &Value, windows: bool, marker: bool) -> bool {
    let Some(sound) = value.as_str() else {
        return value.is_null();
    };
    if marker && sound == FILE_MARKER {
        return true;
    }
    if sound.starts_with("builtin:") {
        return BuiltInTone::from_sound(sound).is_some();
    }
    let Some(path) = sound.strip_prefix("file:") else {
        return false;
    };
    if path.is_empty() || unsafe_path(path) || path.contains("://") {
        return false;
    }
    if windows {
        let b = path.as_bytes();
        b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2] == b'\\' || b[2] == b'/')
            && !path[2..].contains(':')
    } else {
        path.starts_with('/') && !path.starts_with("//")
    }
}

/// `parseNotificationSettingsFile`: the whole file, or `None` when Gentle
/// Shell would reject it. The preset is never merged in.
pub fn parse(raw: &str, windows: bool) -> Option<Value> {
    validate(serde_json::from_str(raw).ok()?, windows, false)
}

fn validate(value: Value, windows: bool, marker: bool) -> Option<Value> {
    let root = value.as_object()?;
    if root.get("schema").and_then(Value::as_str) != Some(SCHEMA)
        || !keys_match(root, &["schema", "enabled", "audio"])
        || !root["enabled"].is_boolean()
    {
        return None;
    }
    let audio = root["audio"].as_object()?;
    if !keys_match(
        audio,
        &["backend", "minimumIntervalMs", "coalesceWindowMs", "events"],
    ) || audio["backend"] != "auto"
        || !integer_within(&audio["minimumIntervalMs"], 0., 60_000.)
        || !integer_within(&audio["coalesceWindowMs"], 0., 2000.)
    {
        return None;
    }
    let events = audio["events"].as_object()?;
    events
        .iter()
        .all(|(event, sound)| {
            EVENTS.contains(&event.as_str()) && valid_sound(sound, windows, marker)
        })
        .then_some(value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    /// No file: the default preset.
    Missing,
    Valid,
    /// Present but rejected: the default preset, as Gentle Shell does.
    Invalid,
    Unreadable,
}

/// What the policy is right now (`resolveNotificationSettings`).
#[derive(Clone, Debug, PartialEq)]
pub struct Policy {
    pub file: PathBuf,
    pub state: FileState,
    /// A validated file (or the default preset), `schema` included.
    pub value: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestBlock {
    /// The file is not usable, so the real player would use the silent preset.
    FileMissing,
    FileInvalid,
    FileUnreadable,
    /// The master switch is off.
    SoundsOff,
    /// This alert has no sound.
    AlertOff,
}

impl Policy {
    /// Why a Test cannot play `alert`. File state comes first: a missing or
    /// invalid file also reads as `enabled: false`, but the file is the cause.
    pub fn test_block(&self, alert: Alert) -> Option<TestBlock> {
        match self.state {
            FileState::Missing => return Some(TestBlock::FileMissing),
            FileState::Invalid => return Some(TestBlock::FileInvalid),
            FileState::Unreadable => return Some(TestBlock::FileUnreadable),
            FileState::Valid => {}
        }
        if !self.enabled() {
            return Some(TestBlock::SoundsOff);
        }
        self.sound(alert).is_none().then_some(TestBlock::AlertOff)
    }

    pub fn from_read(file: PathBuf, read: std::io::Result<String>) -> Self {
        let (state, value) = match read {
            Ok(raw) => match parse(&raw, cfg!(windows)) {
                Some(value) => (FileState::Valid, value),
                None => (FileState::Invalid, default_file()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (FileState::Missing, default_file())
            }
            Err(_) => (FileState::Unreadable, default_file()),
        };
        Self { file, state, value }
    }

    /// The policy Gentle Shell's Desktop `notifications` store reported:
    /// `store` is its status (`Valid` for `ok`, `Missing`, `Invalid`) and
    /// `value` its settings without `schema`, file sounds as the marker. A
    /// value Gentle Shell would not have sent reads as `Invalid`, like a
    /// rejected file. `sound` then answers the marker for a file sound: this
    /// shows the switches, it never plays (playing needs the file's path).
    pub fn from_store(file: PathBuf, store: FileState, value: Option<&Value>) -> Self {
        let validated = match (store, value) {
            (FileState::Valid, Some(Value::Object(settings))) => {
                let mut with_schema = Map::new();
                with_schema.insert("schema".into(), SCHEMA.into());
                with_schema.extend(settings.clone());
                validate(Value::Object(with_schema), cfg!(windows), true)
            }
            _ => None,
        };
        let (state, value) = match (store, validated) {
            (FileState::Valid, Some(value)) => (FileState::Valid, value),
            (FileState::Missing, _) => (FileState::Missing, default_file()),
            _ => (FileState::Invalid, default_file()),
        };
        Self { file, state, value }
    }

    pub fn enabled(&self) -> bool {
        self.value["enabled"].as_bool().unwrap_or(false)
    }

    /// The sound for `alert`, `None` when that event is off or missing.
    pub fn sound(&self, alert: Alert) -> Option<&str> {
        self.value["audio"]["events"][alert.event()].as_str()
    }

    /// What the alert's tone selector shows: off, one bundled tone, or a
    /// custom file (including the Desktop store's path-free marker).
    pub fn alert_sound(&self, alert: Alert) -> AlertSound {
        match self.sound(alert) {
            None => AlertSound::Off,
            Some(sound) => BuiltInTone::from_sound(sound)
                .map(AlertSound::BuiltIn)
                .unwrap_or(AlertSound::Custom),
        }
    }

    /// Whether `alert` plays: the master switch and its event's sound.
    pub fn plays(&self, alert: Alert) -> bool {
        self.enabled() && self.sound(alert).is_some()
    }

    pub fn minimum_interval(&self) -> Duration {
        Duration::from_millis(
            self.value["audio"]["minimumIntervalMs"]
                .as_u64()
                .unwrap_or(1000),
        )
    }

    /// The file after `change`. An invalid or unreadable file is replaced by
    /// the preset (an explicit user action, as `/gentle:customize` confirms).
    pub fn changed(&self, change: Change) -> Value {
        let mut value = match self.state {
            FileState::Valid => self.value.clone(),
            _ => default_file(),
        };
        match change {
            Change::Enabled(on) => value["enabled"] = on.into(),
            Change::Event(alert, on) => {
                let event = alert.event();
                value["audio"]["events"][event] = if on {
                    // Keep a sound the user picked; otherwise the preset.
                    match self.sound(alert) {
                        Some(s) if self.state == FileState::Valid => s.into(),
                        _ => preset_sound(event),
                    }
                } else {
                    Value::Null
                };
            }
            Change::Tone(alert, tone) => {
                value["audio"]["events"][alert.event()] = tone.sound().into();
            }
        }
        value
    }

    /// The Desktop `notifications` store after `change`: [`Self::changed`]
    /// without `schema`, the content `set_config` takes. A file sound stays
    /// the marker, which keeps that file.
    pub fn store_data(&self, change: Change) -> Value {
        let mut value = self.changed(change);
        if let Some(object) = value.as_object_mut() {
            object.remove("schema");
        }
        value
    }
}

/// The first non-empty player-output line, trimmed to 200 Unicode scalar
/// values. Error details stay readable without filling the settings section.
pub fn player_error_line(output: &str) -> &str {
    const LIMIT: usize = 200;
    output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| {
            line.char_indices()
                .nth(LIMIT)
                .map(|(end, _)| &line[..end])
                .unwrap_or(line)
        })
        .unwrap_or("")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Enabled(bool),
    Event(Alert, bool),
    /// Explicitly replace one alert's sound with a bundled tone. Other
    /// changes keep a custom file; only this user choice replaces it.
    Tone(Alert, BuiltInTone),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An absolute `file:` sound Gentle Shell accepts on this OS (Windows
    /// needs a drive letter).
    fn sound_file(name: &str) -> String {
        if cfg!(windows) {
            format!("file:C:\\s\\{name}")
        } else {
            format!("file:/s/{name}")
        }
    }

    fn policy_of(raw: &str) -> Policy {
        Policy::from_read(PathBuf::from("n.json"), Ok(raw.to_string()))
    }

    #[test]
    fn every_alert_is_titled_in_every_language_instead_of_showing_its_key() {
        let catalog = crate::locale::Catalog::builtin();
        for language in crate::locale::LANGUAGES {
            for alert in Alert::ALL {
                let key = alert.label_key();
                assert_ne!(catalog.text(language.code(), key), key);
            }
        }
    }

    /// The doc's `notifications` read: no `schema`, a file sound as the
    /// marker. It shows as valid, and a change keeps the marker in place.
    #[test]
    fn the_desktop_store_reads_and_writes_without_paths() {
        let read = json!({
            "enabled": true,
            "audio": {
                "backend": "auto",
                "minimumIntervalMs": 1000,
                "coalesceWindowMs": 300,
                "events": { "agent.completed": "file", "agent.attention": "builtin:attention" }
            }
        });
        let policy = Policy::from_store(PathBuf::from("n.json"), FileState::Valid, Some(&read));
        assert_eq!(policy.state, FileState::Valid);
        assert!(policy.enabled());
        assert_eq!(policy.sound(Alert::TurnEnded), Some(FILE_MARKER));
        assert!(policy.sound(Alert::ContextHigh).is_none());

        let off = policy.store_data(Change::Enabled(false));
        assert!(off.get("schema").is_none());
        assert_eq!(off["enabled"], false);
        assert_eq!(off["audio"]["events"]["agent.completed"], FILE_MARKER);
        // Turned back on, the file sound stays the marker: Gentle Shell
        // keeps the file it already had.
        let kept = policy.store_data(Change::Event(Alert::TurnEnded, true));
        assert_eq!(kept["audio"]["events"]["agent.completed"], FILE_MARKER);
        let context = policy.store_data(Change::Event(Alert::ContextHigh, true));
        assert_eq!(
            context["audio"]["events"]["context.high"],
            "builtin:attention"
        );

        // A marker is never valid in the file itself.
        let file = json!({ "schema": SCHEMA, "enabled": true, "audio": read["audio"] });
        assert_eq!(parse(&file.to_string(), false), None);
    }

    #[test]
    fn missing_and_invalid_stores_read_as_the_preset() {
        let missing = Policy::from_store(PathBuf::from("n.json"), FileState::Missing, None);
        assert_eq!(missing.state, FileState::Missing);
        assert_eq!(missing.value, default_file());
        let created = missing.store_data(Change::Enabled(true));
        let mut expected = default_file();
        expected["enabled"] = true.into();
        expected.as_object_mut().unwrap().remove("schema");
        assert_eq!(created, expected);

        let invalid = Policy::from_store(PathBuf::from("n.json"), FileState::Invalid, None);
        assert_eq!(invalid.state, FileState::Invalid);
        // An `ok` answer Gentle Shell would never send is not trusted.
        let odd = json!({ "enabled": "yes", "audio": {} });
        let odd = Policy::from_store(PathBuf::from("n.json"), FileState::Valid, Some(&odd));
        assert_eq!(odd.state, FileState::Invalid);
        assert!(!odd.enabled());
    }

    fn file_with(enabled: bool, events: Value) -> String {
        json!({
            "schema": SCHEMA,
            "enabled": enabled,
            "audio": {"backend": "auto", "minimumIntervalMs": 1000, "coalesceWindowMs": 300, "events": events}
        })
        .to_string()
    }

    #[test]
    fn missing_file_is_the_silent_preset() {
        let missing = Policy::from_read(
            PathBuf::from("n.json"),
            Err(std::io::ErrorKind::NotFound.into()),
        );
        assert_eq!(missing.state, FileState::Missing);
        assert!(!missing.enabled());
        assert_eq!(missing.sound(Alert::TurnEnded), Some("builtin:success"));
        assert_eq!(missing.sound(Alert::NeedsYou), Some("builtin:attention"));
        assert_eq!(missing.sound(Alert::ContextHigh), Some("builtin:attention"));
        assert!(Alert::ALL.iter().all(|a| !missing.plays(*a)));
        let events = &missing.value["audio"]["events"];
        assert_eq!(events["agent.failed"], "builtin:error");
        assert_eq!(events["subagent.timed_out"], "builtin:error");
        assert_eq!(events["agent.started"], Value::Null);
        // Round-trips through Gentle Shell's own validation.
        assert!(parse(&missing.value.to_string(), false).is_some());
    }

    #[test]
    fn player_error_uses_the_first_non_empty_line_and_a_unicode_safe_limit() {
        assert_eq!(
            player_error_line("\n  \n  first line  \nsecond"),
            "first line"
        );
        assert_eq!(player_error_line(" \n\t\n"), "");
        let long = "ñ".repeat(201);
        assert_eq!(player_error_line(&long), "ñ".repeat(200));
        let exact = "a".repeat(200);
        assert_eq!(player_error_line(&exact), exact);
    }

    #[test]
    fn test_reports_the_file_state_before_the_silent_default_preset() {
        for (state, read, expected) in [
            (
                FileState::Missing,
                Err(std::io::ErrorKind::NotFound.into()),
                TestBlock::FileMissing,
            ),
            (
                FileState::Invalid,
                Ok("not json".into()),
                TestBlock::FileInvalid,
            ),
            (
                FileState::Unreadable,
                Err(std::io::ErrorKind::PermissionDenied.into()),
                TestBlock::FileUnreadable,
            ),
        ] {
            let policy = Policy::from_read(PathBuf::from("notifications.json"), read);
            assert_eq!(policy.state, state);
            assert!(!policy.enabled());
            for alert in Alert::ALL {
                assert_eq!(policy.test_block(alert), Some(expected));
            }
        }
    }

    #[test]
    fn test_distinguishes_master_off_from_an_alert_without_a_sound() {
        let off = policy_of(&file_with(false, json!({})));
        assert_eq!(off.test_block(Alert::TurnEnded), Some(TestBlock::SoundsOff));

        let on = policy_of(&file_with(true, json!({})));
        for alert in Alert::ALL {
            assert_eq!(on.test_block(alert), Some(TestBlock::AlertOff));
        }
        let ready = policy_of(&file_with(
            true,
            json!({"agent.completed": "builtin:success"}),
        ));
        assert_eq!(ready.test_block(Alert::TurnEnded), None);
        assert_eq!(ready.test_block(Alert::NeedsYou), Some(TestBlock::AlertOff));
    }

    #[test]
    fn partial_events_are_silent_not_merged() {
        let p = policy_of(&file_with(
            true,
            json!({"agent.attention": "builtin:error"}),
        ));
        assert_eq!(p.state, FileState::Valid);
        assert!(p.plays(Alert::NeedsYou));
        assert_eq!(p.sound(Alert::NeedsYou), Some("builtin:error"));
        assert!(!p.plays(Alert::TurnEnded));
        assert!(!p.plays(Alert::ContextHigh));
    }

    #[test]
    fn per_event_enablement_follows_master_and_null() {
        let events = json!({"agent.completed": null, "context.high": sound_file("x.wav")});
        let on = policy_of(&file_with(true, events.clone()));
        assert!(!on.plays(Alert::TurnEnded));
        assert!(on.plays(Alert::ContextHigh));
        let off = policy_of(&file_with(false, events));
        assert!(!off.plays(Alert::ContextHigh));
    }

    #[test]
    fn malformed_files_fall_back_to_defaults() {
        let bad: [&str; 13] = [
            "not json",
            "[]",
            &file_with(true, json!({"agent.bogus": null})),
            &file_with(true, json!({"agent.completed": "builtin:nope"})),
            &file_with(true, json!({"agent.completed": "file:relative.wav"})),
            &file_with(true, json!({"agent.completed": "file:/a/$HOME.wav"})),
            &file_with(true, json!({"agent.completed": "file://host/x.wav"})),
            &file_with(true, json!({"agent.completed": "file:/%USER%/x.wav"})),
            r#"{"schema":"other","enabled":true,"audio":{"backend":"auto","minimumIntervalMs":1000,"coalesceWindowMs":300,"events":{}}}"#,
            r#"{"schema":"gentle-shell.notifications/v1","enabled":true,"extra":1,"audio":{"backend":"auto","minimumIntervalMs":1000,"coalesceWindowMs":300,"events":{}}}"#,
            r#"{"schema":"gentle-shell.notifications/v1","enabled":true,"audio":{"backend":"auto","minimumIntervalMs":1000.5,"coalesceWindowMs":300,"events":{}}}"#,
            r#"{"schema":"gentle-shell.notifications/v1","enabled":true,"audio":{"backend":"auto","minimumIntervalMs":1000,"coalesceWindowMs":2001,"events":{}}}"#,
            r#"{"schema":"gentle-shell.notifications/v1","enabled":"yes","audio":{"backend":"auto","minimumIntervalMs":1000,"coalesceWindowMs":300,"events":{}}}"#,
        ];
        for raw in bad {
            let p = policy_of(raw);
            assert_eq!(p.state, FileState::Invalid, "{raw}");
            assert_eq!(p.value, default_file());
            assert!(!p.enabled());
        }
        // Integral floats and `%` alone are still valid, as in JS.
        let ok = json!({
            "schema": SCHEMA,
            "enabled": true,
            "audio": {"backend": "auto", "minimumIntervalMs": 1000.0, "coalesceWindowMs": 0,
                "events": {"agent.completed": sound_file("100%.wav")}},
        });
        assert_eq!(policy_of(&ok.to_string()).state, FileState::Valid);
    }

    #[test]
    fn windows_paths_need_a_drive() {
        assert!(valid_sound(&json!("file:C:\\Sounds\\a.wav"), true, false));
        assert!(valid_sound(&json!("file:d:/a.wav"), true, false));
        assert!(!valid_sound(&json!("file:/a.wav"), true, false));
        assert!(!valid_sound(&json!("file:C:a.wav"), true, false));
        assert!(!valid_sound(&json!("file:C:\\a:b.wav"), true, false));
        assert!(!valid_sound(&json!("file://a.wav"), false, false));
    }

    #[test]
    fn alert_sound_distinguishes_built_in_custom_and_off() {
        let p = policy_of(&file_with(
            true,
            json!({
                "agent.completed": "builtin:success",
                "agent.attention": sound_file("attention.wav"),
                "context.high": null
            }),
        ));
        assert_eq!(
            p.alert_sound(Alert::TurnEnded),
            AlertSound::BuiltIn(BuiltInTone::Success)
        );
        assert_eq!(p.alert_sound(Alert::NeedsYou), AlertSound::Custom);
        assert_eq!(p.alert_sound(Alert::ContextHigh), AlertSound::Off);

        let read = json!({
            "enabled": true,
            "audio": {
                "backend": "auto",
                "minimumIntervalMs": 1000,
                "coalesceWindowMs": 300,
                "events": { "agent.completed": FILE_MARKER }
            }
        });
        let stored = Policy::from_store(PathBuf::from("n.json"), FileState::Valid, Some(&read));
        assert_eq!(stored.alert_sound(Alert::TurnEnded), AlertSound::Custom);
        assert_eq!(stored.alert_sound(Alert::NeedsYou), AlertSound::Off);
        assert_eq!(BuiltInTone::from_sound("builtin:unknown"), None);
    }

    #[test]
    fn built_in_tone_changes_the_file_and_still_validates() {
        let raw = file_with(
            true,
            json!({
                "agent.completed": sound_file("done.wav"),
                "agent.attention": "builtin:error",
                "subagent.failed": "builtin:error"
            }),
        );
        let p = policy_of(&raw);
        for alert in Alert::ALL {
            for tone in BuiltInTone::ALL {
                let changed = p.changed(Change::Tone(alert, tone));
                assert_eq!(changed["audio"]["events"][alert.event()], tone.sound());
                assert_eq!(
                    changed["audio"]["events"]["subagent.failed"],
                    "builtin:error"
                );
                assert_eq!(changed["enabled"], true);
                assert_eq!(
                    parse(&changed.to_string(), cfg!(windows)),
                    Some(changed.clone())
                );
            }
        }
        // Explicit selection replaces this alert's custom file, and nothing else.
        let changed = p.changed(Change::Tone(Alert::TurnEnded, BuiltInTone::Attention));
        assert_eq!(
            changed["audio"]["events"]["agent.completed"],
            "builtin:attention"
        );
        assert_eq!(
            changed["audio"]["events"]["agent.attention"],
            "builtin:error"
        );

        // An unusable file becomes the preset plus the chosen tone.
        let replaced = policy_of("{").changed(Change::Tone(Alert::NeedsYou, BuiltInTone::Error));
        assert_eq!(
            replaced["audio"]["events"]["agent.attention"],
            "builtin:error"
        );
        assert!(parse(&replaced.to_string(), cfg!(windows)).is_some());
    }

    #[test]
    fn built_in_tone_changes_the_store_and_keeps_other_custom_sounds() {
        let read = json!({
            "enabled": true,
            "audio": {
                "backend": "auto",
                "minimumIntervalMs": 1000,
                "coalesceWindowMs": 300,
                "events": {
                    "agent.completed": "file",
                    "agent.attention": "builtin:attention",
                    "context.high": null
                }
            }
        });
        let p = Policy::from_store(PathBuf::from("n.json"), FileState::Valid, Some(&read));
        let data = p.store_data(Change::Tone(Alert::NeedsYou, BuiltInTone::Success));
        assert!(data.get("schema").is_none());
        assert_eq!(
            data["audio"]["events"]["agent.attention"],
            "builtin:success"
        );
        assert_eq!(data["audio"]["events"]["agent.completed"], FILE_MARKER);
        assert_eq!(data["audio"]["events"]["context.high"], Value::Null);
        let round_trip = Policy::from_store(PathBuf::from("n.json"), FileState::Valid, Some(&data));
        assert_eq!(round_trip.state, FileState::Valid);
        assert_eq!(
            round_trip.alert_sound(Alert::NeedsYou),
            AlertSound::BuiltIn(BuiltInTone::Success)
        );
        assert_eq!(round_trip.alert_sound(Alert::TurnEnded), AlertSound::Custom);

        // Other changes still preserve a custom sound on a different alert.
        for change in [
            Change::Enabled(false),
            Change::Event(Alert::TurnEnded, true),
            Change::Tone(Alert::NeedsYou, BuiltInTone::Error),
        ] {
            assert_eq!(
                p.store_data(change)["audio"]["events"]["agent.completed"],
                FILE_MARKER
            );
        }
    }

    #[test]
    fn changes_keep_the_rest_of_the_file() {
        let raw = file_with(
            true,
            json!({"agent.completed": sound_file("done.wav"), "subagent.failed": "builtin:error"}),
        );
        let p = policy_of(&raw);
        let off = p.changed(Change::Event(Alert::TurnEnded, false));
        assert_eq!(off["audio"]["events"]["agent.completed"], Value::Null);
        assert_eq!(off["audio"]["events"]["subagent.failed"], "builtin:error");
        let on = p.changed(Change::Event(Alert::TurnEnded, true));
        assert_eq!(
            on["audio"]["events"]["agent.completed"],
            sound_file("done.wav")
        );
        let attention = p.changed(Change::Event(Alert::NeedsYou, true));
        assert_eq!(
            attention["audio"]["events"]["agent.attention"],
            "builtin:attention"
        );
        let disabled = p.changed(Change::Enabled(false));
        assert_eq!(disabled["enabled"], false);
        assert_eq!(
            disabled["audio"]["events"]["agent.completed"],
            sound_file("done.wav")
        );
        for value in [off, on, attention, disabled] {
            assert!(parse(&value.to_string(), cfg!(windows)).is_some());
        }
        // An invalid file is replaced by the preset plus the change.
        let replaced = policy_of("{").changed(Change::Enabled(true));
        let mut expected = default_file();
        expected["enabled"] = true.into();
        assert_eq!(replaced, expected);
    }
}
