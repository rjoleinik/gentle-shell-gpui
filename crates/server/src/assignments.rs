//! Manual intake, replies and durable run intent for an existing bot.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use pi_rpc::remote::relay::{
    AssignmentState, BOT_ASSIGNMENT_BYTES_LIMIT, BOT_ASSIGNMENT_LIMIT,
    BOT_ASSIGNMENT_REPLY_BYTES_LIMIT, BOT_ASSIGNMENT_REPLY_LIMIT, BotAssignment,
    BotAssignmentReply, BotDefinition, saved_id,
};

use crate::{bots, paths::Paths, saved};

const READ_ERROR: &str = "could not read private bot assignments";
const INVALID: &str = "private bot assignment storage is invalid";
const SAVE_ERROR: &str = "could not save private bot assignment";

pub fn history_path(paths: &Paths, bot_id: &str) -> Result<PathBuf, String> {
    definition(paths, bot_id)?;
    Ok(paths.bot_assignments(bot_id))
}

pub fn definition(paths: &Paths, bot_id: &str) -> Result<BotDefinition, String> {
    if !paths.dir.is_dir() {
        return Err(READ_ERROR.into());
    }
    // Definitions are append-only and replaced atomically.
    bots::list(&paths.bots())?
        .into_iter()
        .find(|bot| bot.id == bot_id)
        .ok_or_else(|| bots::NOT_FOUND.into())
}

/// Whether the bot may be deleted: none of its assignments is being launched
/// (`launching`, held under the assignment lock) and none has an unconfirmed
/// delivery. What can't be read is not guessed at: it refuses.
pub fn check_deletable(
    paths: &Paths,
    bot_id: &str,
    launching: &HashMap<String, String>,
) -> Result<(), String> {
    definition(paths, bot_id)?;
    let history = paths.bot_assignments(bot_id);
    for assignment in list(&history, bot_id)? {
        if launching.contains_key(&assignment.id) {
            return Err(
                "a private bot assignment is being launched; try again once it has started".into(),
            );
        }
        if let Some(Run {
            outcome: Outcome::Unconfirmed,
            ..
        }) = run(&history, &assignment.id)?
        {
            return Err("a private bot assignment's delivery is unconfirmed; check its session before deleting the bot".into());
        }
    }
    Ok(())
}

pub(crate) fn read_history(
    path: &Path,
    limit: usize,
    read_error: &str,
    invalid: &str,
) -> Result<Option<Vec<u8>>, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() => return Err(read_error.into()),
        Ok(_) => {}
        Err(error)
            if error.kind() == ErrorKind::NotFound && path.parent().is_some_and(Path::is_dir) =>
        {
            return Ok(None);
        }
        Err(_) => return Err(read_error.into()),
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| read_error)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| read_error)?;
    if bytes.len() > limit {
        return Err(invalid.into());
    }
    Ok(Some(bytes))
}

pub fn list(path: &Path, bot_id: &str) -> Result<Vec<BotAssignment>, String> {
    let Some(bytes) = read_history(path, BOT_ASSIGNMENT_BYTES_LIMIT, READ_ERROR, INVALID)? else {
        return Ok(Vec::new());
    };
    let assignments: Vec<BotAssignment> = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    let mut ids = HashSet::new();
    let mut submissions = HashSet::new();
    if assignments.len() > BOT_ASSIGNMENT_LIMIT
        || !assignments.iter().all(|assignment| {
            assignment.valid_for(bot_id)
                && ids.insert(&assignment.id)
                && submissions.insert(&assignment.submission_id)
        })
    {
        return Err(INVALID.into());
    }
    Ok(assignments)
}

/// The host serializes these read-modify-write operations. A replay neither
/// writes the file nor looks at the text to identify the original work.
///
/// A full history makes room by dropping its oldest assignment that is not
/// `running` (`running(assignment id, its run's session id)`, which the host
/// answers) and whose delivery is not unconfirmed, with its replies and run
/// record; its conversation stays in the account's sessions. With none to
/// drop, the new work is refused.
pub fn submit(
    path: &Path,
    bot_id: String,
    submission_id: String,
    text: String,
    running: &dyn Fn(&str, Option<&str>) -> bool,
) -> Result<BotAssignment, String> {
    let mut assignments = list(path, &bot_id)?;
    if let Some(position) = assignments
        .iter()
        .position(|assignment| assignment.submission_id == submission_id)
    {
        return Ok(assignments.swap_remove(position));
    }
    let dropped = if assignments.len() == BOT_ASSIGNMENT_LIMIT {
        let position = assignments
            .iter()
            .position(|assignment| match run(path, &assignment.id) {
                Ok(None) => !running(&assignment.id, None),
                Ok(Some(run)) => {
                    !matches!(run.outcome, Outcome::Unconfirmed)
                        && !running(&assignment.id, run.session_id.as_deref())
                }
                // Keep what can't be read rather than guess.
                Err(_) => false,
            })
            .ok_or_else(|| {
                format!("at most {BOT_ASSIGNMENT_LIMIT} assignments can be stored per private bot")
            })?;
        // Its replies go first: a reply left for an assignment no longer
        // listed would make the reply storage invalid.
        let id = assignments[position].id.clone();
        let mut replies = read_replies(path, &bot_id, &id)?;
        let count = replies.len();
        replies.retain(|reply| reply.assignment_id != id);
        if replies.len() != count {
            save_replies(path, &replies)?;
        }
        Some(assignments.remove(position))
    } else {
        None
    };
    let mut id = saved::new_id();
    while assignments.iter().any(|assignment| assignment.id == id) {
        id = saved::new_id();
    }
    assignments.push(BotAssignment {
        id,
        bot_id,
        submission_id,
        text,
        state: AssignmentState::Queued,
    });
    let json = serde_json::to_string(&assignments).map_err(|_| SAVE_ERROR)?;
    saved::write_private(path, &json).map_err(|_| SAVE_ERROR)?;
    if let Some(dropped) = dropped {
        // Nothing reads the run of an unlisted assignment; one left behind
        // by a failure here is harmless.
        let _ = fs::remove_file(run_path(path, &dropped.id));
    }
    Ok(assignments
        .pop()
        .expect("the new assignment was just added"))
}

/// The launch reservation is written before spawn. Its presence always
/// prohibits another launch via the assignment API, including after a crash.
pub struct Run {
    pub session_id: Option<String>,
    pub outcome: Outcome,
}

pub enum Outcome {
    NotDelivered(String),
    Unconfirmed,
    Delivered,
}

impl Outcome {
    pub fn status(&self) -> (&'static str, Option<&str>) {
        match self {
            Self::NotDelivered(reason) => ("notDelivered", Some(reason)),
            Self::Unconfirmed => ("unconfirmed", None),
            Self::Delivered => ("delivered", None),
        }
    }
}

fn run_path(history: &Path, assignment_id: &str) -> PathBuf {
    history.with_extension(format!("{assignment_id}.run.json"))
}

pub fn run(history: &Path, assignment_id: &str) -> Result<Option<Run>, String> {
    let invalid = "private bot run storage is invalid";
    let Some(bytes) = read_history(
        &run_path(history, assignment_id),
        2048,
        "could not read private bot run",
        invalid,
    )?
    else {
        return Ok(None);
    };
    let record: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
    let session_id = match record.get("sessionId") {
        Some(serde_json::Value::Null) => None,
        Some(id) => Some(
            id.as_str()
                .filter(|id| saved_id(id))
                .ok_or(invalid)?
                .to_owned(),
        ),
        None => return Err(invalid.into()),
    };
    let outcome = match record["state"].as_str() {
        Some("notDelivered") => Outcome::NotDelivered(
            record["reason"]
                .as_str()
                .filter(|text| !text.is_empty())
                .ok_or(invalid)?
                .to_owned(),
        ),
        Some("unconfirmed") if session_id.is_some() => Outcome::Unconfirmed,
        Some("delivered") if session_id.is_some() => Outcome::Delivered,
        _ => return Err(invalid.into()),
    };
    Ok(Some(Run {
        session_id,
        outcome,
    }))
}

/// Called under the assignment lock, either to reserve an absent run or
/// to record the acknowledgement for that very reservation.
pub fn save_run(history: &Path, assignment_id: &str, run: &Run) -> Result<(), String> {
    let path = run_path(history, assignment_id);
    let (state, reason) = run.outcome.status();
    let json = serde_json::json!({"sessionId": run.session_id, "state": state, "reason": reason});
    saved::write_private(&path, &json.to_string())
        .and_then(|()| saved::sync_parent(&path))
        .map_err(|_| "could not save private bot run".into())
}

const REPLY_READ_ERROR: &str = "could not read private bot assignment replies";
const REPLY_INVALID: &str = "private bot assignment reply storage is invalid";
const REPLY_SAVE_ERROR: &str = "could not save private bot assignment reply";

fn reply_path(history: &Path) -> PathBuf {
    history.with_extension("replies.json")
}

// Call under the assignment lock: both snapshots must agree on which
// assignments exist, including when another client submits and then replies.
fn read_replies(
    history: &Path,
    bot_id: &str,
    assignment_id: &str,
) -> Result<Vec<BotAssignmentReply>, String> {
    let assignments = list(history, bot_id)?;
    let ids: HashSet<_> = assignments
        .iter()
        .map(|assignment| assignment.id.as_str())
        .collect();
    if !ids.contains(assignment_id) {
        return Err("private bot assignment not found".into());
    }
    let Some(bytes) = read_history(
        &reply_path(history),
        BOT_ASSIGNMENT_REPLY_BYTES_LIMIT,
        REPLY_READ_ERROR,
        REPLY_INVALID,
    )?
    else {
        return Ok(Vec::new());
    };
    let replies: Vec<BotAssignmentReply> =
        serde_json::from_slice(&bytes).map_err(|_| REPLY_INVALID)?;
    let mut keys = HashSet::new();
    if replies.len() > BOT_ASSIGNMENT_REPLY_LIMIT
        || !replies.iter().all(|reply| {
            reply.valid_for(bot_id)
                && ids.contains(reply.assignment_id.as_str())
                && keys.insert((&reply.assignment_id, &reply.reply_id))
        })
    {
        return Err(REPLY_INVALID.into());
    }
    Ok(replies)
}

pub fn list_replies(
    history: &Path,
    bot_id: &str,
    assignment_id: &str,
) -> Result<Vec<BotAssignmentReply>, String> {
    let mut replies = read_replies(history, bot_id, assignment_id)?;
    replies.retain(|reply| reply.assignment_id == assignment_id);
    Ok(replies)
}

pub fn append_reply(
    history: &Path,
    reply: BotAssignmentReply,
) -> Result<BotAssignmentReply, String> {
    let mut replies = read_replies(history, &reply.bot_id, &reply.assignment_id)?;
    if let Some(position) = replies.iter().position(|saved| {
        saved.assignment_id == reply.assignment_id && saved.reply_id == reply.reply_id
    }) {
        return Ok(replies.swap_remove(position));
    }
    // Full: the bot's oldest reply makes room.
    if replies.len() == BOT_ASSIGNMENT_REPLY_LIMIT {
        replies.remove(0);
    }
    replies.push(reply);
    save_replies(history, &replies)?;
    Ok(replies.pop().expect("the new reply was just added"))
}

fn save_replies(history: &Path, replies: &[BotAssignmentReply]) -> Result<(), String> {
    let json = serde_json::to_string(replies).map_err(|_| REPLY_SAVE_ERROR)?;
    saved::write_private(&reply_path(history), &json).map_err(|_| REPLY_SAVE_ERROR.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pi_rpc::remote::relay::BotSpec;

    #[test]
    fn a_bot_whose_assignment_is_being_launched_cannot_be_deleted() {
        let dir = std::env::temp_dir().join(format!("gss-assignments-del-{}", std::process::id()));
        let paths = Paths::in_dir(&dir);
        paths.create().unwrap();
        let spec = BotSpec {
            name: "Notes".into(),
            instructions: "Summarize notes.".into(),
            cwd: dir.to_str().unwrap().into(),
        };
        let bot = bots::create(&paths.bots(), spec).unwrap().id;
        let history = paths.bot_assignments(&bot);
        let assignment = submit(
            &history,
            bot.clone(),
            "one".into(),
            "work".into(),
            &|_, _| false,
        )
        .unwrap();
        let mut launching = HashMap::new();
        assert_eq!(check_deletable(&paths, &bot, &launching), Ok(()));
        launching.insert(assignment.id, "fedcba0987654321".into());
        assert_eq!(
            check_deletable(&paths, &bot, &launching),
            Err("a private bot assignment is being launched; try again once it has started".into())
        );
        assert_eq!(
            check_deletable(&paths, "0123456789abcdef", &HashMap::new()),
            Err("private bot not found".into())
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
