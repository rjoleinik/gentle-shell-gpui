//! A machine's private bots as the sidebar shows them: what each assignment
//! does now, read from the bot's assignment list and the machine's sessions,
//! and the two small sheets that create a bot and show one's settings. The
//! sidebar's rows themselves live with the workspace
//! (`workspace/sidebars/bots.rs`), which owns [`Bots`].

mod assignments;
mod daily;
mod new_bot;
mod settings;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use gpui_kit::component::input::TextareaState;
use gpui_kit::*;

use crate::features::remote::{self, Machine};

pub(crate) use assignments::{Doing, bot_doing, daily_on, doing, reason, startable, title};
pub(crate) use new_bot::{NewBotEvent, NewBotSheet};
pub(crate) use settings::{BotSheet, BotSheetEvent};

/// How many of a bot's assignments list before "Show all".
pub(crate) const VISIBLE_ASSIGNMENTS: usize = 8;

/// How many folders the new-bot sheet offers in one click.
pub(crate) const RECENT_FOLDERS: usize = 5;

pub(crate) fn machine<'a>(target: &str, cx: &'a App) -> Option<&'a Machine> {
    remote::get(cx)?
        .machines()
        .iter()
        .find(|m| m.saved.fingerprint == target)
}

/// A bot on a machine: the machine's key and the bot's id.
pub(crate) type BotKey = (String, String);

/// The folders a remote machine's sessions and bots already use, each once,
/// in that order.
pub(crate) fn used_folders(machine: &Machine) -> Vec<String> {
    let sessions = machine
        .sessions
        .iter()
        .filter_map(|session| session.cwd.as_deref());
    let bots = machine
        .bots
        .listed
        .iter()
        .flatten()
        .map(|bot| bot.spec.cwd.as_str());
    unique(sessions.chain(bots))
}

fn unique<'a>(folders: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = HashSet::new();
    folders
        .map(str::trim)
        .filter(|folder| !folder.is_empty() && seen.insert(folder.to_string()))
        .map(str::to_string)
        .collect()
}

/// A new assignment typed under a bot, until its server queued it.
pub(crate) struct Composer {
    pub(crate) key: BotKey,
    pub(crate) editor: Entity<TextareaState>,
    /// The submission sent from it, while it waits to see it queued.
    pub(crate) sent: Option<String>,
    pub(crate) error: Option<&'static str>,
}

/// Work the owner asked to run: the submission until it is queued, then
/// its start, then its session, which opens once it is there.
pub(crate) struct Launch {
    pub(crate) key: BotKey,
    /// The submission it waits to see queued; `None` once it has.
    pub(crate) submission: Option<String>,
    pub(crate) assignment: Option<String>,
    /// Its start was sent.
    pub(crate) started: bool,
}

/// What the sidebar's bots remember for this app run.
#[derive(Default)]
pub(crate) struct Bots {
    /// The bots whose assignments show.
    pub(crate) expanded: HashSet<BotKey>,
    /// The expanded bots that list every assignment.
    pub(crate) show_all: HashSet<BotKey>,
    /// For each expanded bot, the machine's session list its assignments
    /// were last read with.
    pub(crate) read_with: HashMap<BotKey, u64>,
    pub(crate) composer: Option<Composer>,
    pub(crate) launches: Vec<Launch>,
    /// The new-bot sheet, and the machine it creates on.
    pub(crate) new_bot: Option<(Entity<NewBotSheet>, Subscription)>,
    /// A bot's settings sheet.
    pub(crate) sheet: Option<(Entity<BotSheet>, Subscription)>,
    /// The machine whose group the switcher asked to show.
    pub(crate) reveal: Option<String>,
    /// Each focusable row's handle, by its key, and each machine's rows in
    /// the order they were last drawn (the arrows follow it).
    pub(crate) focus: RefCell<HashMap<String, FocusHandle>>,
    pub(crate) order: RefCell<HashMap<String, Vec<String>>>,
}

impl Bots {
    /// The focus handle of the row keyed `key`, made on first use.
    pub(crate) fn focus_handle(&self, key: &str, cx: &App) -> FocusHandle {
        self.focus
            .borrow_mut()
            .entry(key.to_string())
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }

    /// The row of machine `target` drawn `step` rows from the one keyed
    /// `key`.
    pub(crate) fn neighbour(&self, target: &str, key: &str, step: isize) -> Option<FocusHandle> {
        let order = self.order.borrow();
        let order = order.get(target)?;
        let at = order.iter().position(|drawn| drawn == key)? as isize + step;
        let next = order.get(usize::try_from(at).ok()?)?;
        self.focus.borrow().get(next).cloned()
    }
}

#[cfg(test)]
mod tests {
    // Not a glob: GPUI exports a `test` attribute that would shadow `#[test]`.
    use super::unique;

    #[test]
    fn folders_list_once_in_order() {
        assert_eq!(
            unique(["/a", " /b ", "", "/a", "/c", "/b"].into_iter()),
            vec!["/a", "/b", "/c"]
        );
    }
}
