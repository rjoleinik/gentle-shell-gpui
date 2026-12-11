//! Definitions are separate from agent sessions and never launch anything.
//! The host holds its state lock while reading or replacing this list.

use std::fs;
use std::io::{ErrorKind, Read};
use std::path::Path;

use pi_rpc::remote::relay::{
    BOT_LIMIT, BOT_LIST_BYTES_LIMIT, BotDefinition, BotSpec, parse_bot_definitions,
};

use crate::saved;

const READ_ERROR: &str = "could not read private bots";
const INVALID: &str = "private bot storage is invalid";
const SAVE_ERROR: &str = "could not save private bot";
pub const NOT_FOUND: &str = "private bot not found";
const DELETE_ERROR: &str = "could not delete private bot";

pub fn list(path: &Path) -> Result<Vec<BotDefinition>, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() => return Err(READ_ERROR.into()),
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(READ_ERROR.into()),
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| READ_ERROR)?
        .take(BOT_LIST_BYTES_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| READ_ERROR)?;
    if bytes.len() > BOT_LIST_BYTES_LIMIT {
        return Err(INVALID.into());
    }
    let json = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    let bots = parse_bot_definitions(&json).ok_or(INVALID)?;
    // Do not require previously saved workspaces to still exist to list them.
    if bots
        .iter()
        .any(|bot| !Path::new(&bot.spec.cwd).is_absolute())
    {
        return Err(INVALID.into());
    }
    Ok(bots)
}

/// Drop one definition, atomically. The host holds its state lock.
pub fn remove(path: &Path, id: &str) -> Result<(), String> {
    let mut bots = list(path)?;
    let count = bots.len();
    bots.retain(|bot| bot.id != id);
    if bots.len() == count {
        return Err(NOT_FOUND.into());
    }
    let json = serde_json::to_string(&bots).map_err(|_| DELETE_ERROR)?;
    saved::write_private(path, &json).map_err(|_| DELETE_ERROR.into())
}

pub fn create(path: &Path, spec: BotSpec) -> Result<BotDefinition, String> {
    let mut bots = list(path)?;
    if bots.len() == BOT_LIMIT {
        return Err(format!("at most {BOT_LIMIT} private bots can be stored"));
    }
    let mut id = saved::new_id();
    while bots.iter().any(|bot| bot.id == id) {
        id = saved::new_id();
    }
    bots.push(BotDefinition { id, spec });
    let json = serde_json::to_string(&bots).map_err(|_| SAVE_ERROR)?;
    saved::write_private(path, &json).map_err(|_| SAVE_ERROR)?;
    Ok(bots.pop().expect("the new bot was just added"))
}
