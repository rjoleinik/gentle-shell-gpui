//! The sessions a server brings back when it starts again: `sessions.json`
//! in its state folder (owner only, like the folder), an array of
//! [`Saved`]. A session is saved when it opens, its conversation file kept
//! up to date while it runs, and removed only when a client closes it or
//! its agent exits with 0: a server that stops, is restarted or loses its
//! machine keeps them all.

use std::path::Path;

use anyhow::{Context as _, Result};
use pi_rpc::remote::relay::Launch;
use serde_json::{Value, json};

/// One session to bring back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    /// Its id, the same after every restart.
    pub id: String,
    pub title: String,
    pub cwd: String,
    /// Its conversation (`get_state`'s `sessionFile`), once it has one.
    pub session_file: Option<String>,
    /// How its agent was started, when a client on this machine chose.
    pub launch: Option<Launch>,
    /// A bot session resumes only its own conversation, including after a restart.
    pub bot_id: Option<String>,
    /// It was asleep when the server stopped, so it comes back listed and
    /// with no agent of its own, until a client attaches to it or writes to
    /// it. A server from before this field loads it as one that was awake.
    pub hibernated: bool,
}

impl Saved {
    fn to_json(&self) -> Value {
        let mut value = json!({
            "id": self.id,
            "title": self.title,
            "cwd": self.cwd,
            "sessionFile": self.session_file,
            "launch": self.launch.as_ref().map(Launch::to_json),
        });
        if let Some(bot_id) = &self.bot_id {
            value["botId"] = json!(bot_id);
        }
        if self.hibernated {
            value["hibernated"] = json!(true);
        }
        value
    }

    fn from_json(value: &Value) -> Option<Self> {
        let text = |field: &str| value[field].as_str().map(str::to_string);
        let launch = match value.get("launch").filter(|launch| !launch.is_null()) {
            None => None,
            // One that can't be read starts as the server chooses.
            Some(launch) => Launch::parse(launch).ok(),
        };
        let bot_id = match value.get("botId") {
            None => None,
            Some(id) => Some(
                id.as_str()
                    .filter(|id| pi_rpc::remote::relay::saved_id(id))?
                    .to_owned(),
            ),
        };
        Some(Self {
            id: text("id").filter(|id| !id.is_empty())?,
            title: text("title")?,
            cwd: text("cwd")?,
            session_file: text("sessionFile"),
            launch,
            bot_id,
            hibernated: value["hibernated"] == true,
        })
    }
}

/// The saved sessions; none when the file is missing. Entries that can't
/// be read are skipped, and a file that isn't a list says why.
pub fn read(path: &Path) -> Result<Vec<Saved>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("could not read {}", path.display()));
        }
    };
    let list: Value = serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON", path.display()))?;
    let entries = list
        .as_array()
        .with_context(|| format!("{} is not a list of sessions", path.display()))?;
    Ok(entries.iter().filter_map(Saved::from_json).collect())
}

/// Replace the saved sessions with `list`: written beside the file and
/// renamed over it, so a crash leaves the old list or the new one, owner
/// only.
pub fn write(path: &Path, list: &[Saved]) -> Result<()> {
    write_private(
        path,
        &Value::Array(list.iter().map(Saved::to_json).collect()).to_string(),
    )
}

/// Replace the file at `path` with `text` through a fresh, owner-only
/// sibling. An interrupted save may leave its staging file, but later
/// saves neither reuse nor remove it.
pub fn write_private(path: &Path, text: &str) -> Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", crate::local::token()?));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    use std::io::Write as _;
    let mut file = options
        .open(&temporary)
        .with_context(|| format!("could not write {}", temporary.display()))?;

    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let result = written.map_err(anyhow::Error::from).and_then(|()| {
        std::fs::rename(&temporary, path)
            .with_context(|| format!("could not replace {}", path.display()))
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// Sync the directory entry after an atomic save that must precede an
/// external effect, not just the temporary file's contents.
pub fn sync_parent(path: &Path) -> Result<()> {
    #[cfg(unix)]
    std::fs::File::open(path.parent().context("missing state directory")?)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// A new session id: 64 random bits in hex. Never reused, so a client
/// following a session that is gone can't land on another one.
pub fn new_id() -> String {
    use ring::rand::SecureRandom as _;
    let mut bytes = [0u8; 8];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .expect("the system has randomness");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gss-saved-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_list_round_trips_owner_only_and_a_missing_file_is_empty() {
        let dir = scratch("trip");
        let path = dir.join("sessions.json");
        assert_eq!(read(&path).unwrap(), []);
        let list = [
            Saved {
                id: "a1".into(),
                title: "web".into(),
                cwd: "/home/me/web".into(),
                session_file: Some("/home/me/.pi/s.jsonl".into()),
                launch: Some(Launch {
                    env: vec![("GENTLE_UI_MODE".into(), "full".into())],
                    system_prompt: Some("/app/agent-instructions.md".into()),
                    extensions: vec!["/app/extensions/gentle-ui.ts".into()],
                    path: vec!["/app/toolchain/bin".into()],
                }),
                bot_id: None,
                hibernated: true,
            },
            Saved {
                id: "b2".into(),
                title: "api".into(),
                cwd: "/home/me/api".into(),
                session_file: None,
                launch: None,
                bot_id: Some("0123456789abcdef".into()),
                hibernated: false,
            },
        ];
        write(&path, &list).unwrap();
        assert_eq!(read(&path).unwrap(), list);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unreadable_entries_are_skipped_and_a_damaged_file_says_why() {
        let dir = scratch("damaged");
        let path = dir.join("sessions.json");
        std::fs::write(
            &path,
            r#"[{"id":"a","title":"t","cwd":"/x"},{"id":"","title":"t","cwd":"/x"},{"title":"no id"}]"#,
        )
        .unwrap();
        let read_back = read(&path).unwrap();
        assert_eq!(read_back.len(), 1);
        assert_eq!(read_back[0].id, "a");
        std::fs::write(&path, "{not json").unwrap();
        assert!(read(&path).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_list_from_before_hibernation_loads_as_a_session_that_was_awake() {
        let dir = scratch("older");
        let path = dir.join("sessions.json");
        std::fs::write(
            &path,
            r#"[{"id":"a1","title":"web","cwd":"/home/me/web","sessionFile":"/home/me/.pi/s.jsonl","launch":null}]"#,
        )
        .unwrap();
        let loaded = read(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert!(!loaded[0].hibernated, "an old entry is not asleep");
        assert_eq!(
            loaded[0].session_file.as_deref(),
            Some("/home/me/.pi/s.jsonl")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn private_bots_and_other_stores_keep_the_destination_on_failed_rename() {
        let dir = scratch("rename");
        let target = dir.join("store.json");
        std::fs::create_dir(&target).unwrap();
        let sentinel = target.join("sentinel");
        std::fs::write(&sentinel, b"existing data").unwrap();

        // A regular file cannot replace a nonempty directory. The failure
        // occurs at publication, after the temporary file was written.
        let result = write_private(&target, "{}");
        let kept = std::fs::read(&sentinel);
        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(
            result.unwrap_err().to_string(),
            format!("could not replace {}", target.display())
        );
        assert_eq!(kept.unwrap(), b"existing data");
        assert_eq!(entries, [target]);
    }

    #[test]
    fn ids_are_random_and_never_repeat() {
        let ids: std::collections::HashSet<String> = (0..1000).map(|_| new_id()).collect();
        assert_eq!(ids.len(), 1000);
        assert!(ids.iter().all(|id| id.len() == 16));
    }
}
