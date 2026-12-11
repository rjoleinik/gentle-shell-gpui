//! What a bot's assignments do now, in words a row can show: each run as
//! its server last reported it and, once delivered, what its session does
//! in the machine's list.

use pi_rpc::remote::relay::{Activity, BotAssignment};

use crate::features::remote::{AssignmentDelivery, AssignmentRun, Machine};

/// What one assignment does now, as its row says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Doing {
    Working,
    NeedsYou,
    Idle,
    Queued,
    /// Its start was asked for and not answered yet.
    Starting,
    NotDelivered,
    /// Whether it was delivered, or started, isn't known.
    Unconfirmed,
    /// Its session isn't there any more.
    Ended,
    /// Its session stopped, failing.
    Failed,
}

impl Doing {
    /// The word its row shows.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Doing::Working => "bots.state.working",
            Doing::NeedsYou => "bots.state.needs_you",
            Doing::Idle => "bots.state.idle",
            Doing::Queued => "bots.state.queued",
            Doing::Starting => "bots.state.starting",
            Doing::NotDelivered => "bots.state.not_delivered",
            Doing::Unconfirmed => "bots.state.unconfirmed",
            Doing::Ended => "bots.state.ended",
            Doing::Failed => "bots.state.failed",
        }
    }

    /// Names it in a row's selector, for tests.
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Doing::Working => "working",
            Doing::NeedsYou => "needs-you",
            Doing::Idle => "idle",
            Doing::Queued => "queued",
            Doing::Starting => "starting",
            Doing::NotDelivered => "not-delivered",
            Doing::Unconfirmed => "unconfirmed",
            Doing::Ended => "ended",
            Doing::Failed => "failed",
        }
    }
}

/// What `record` of `bot` does now: its run as the server last reported it
/// and, once delivered, what its session does in the machine's list.
pub(crate) fn doing(machine: &Machine, bot: &str, record: &BotAssignment) -> Doing {
    if !machine.assignment_runs_online() {
        return Doing::Queued;
    }
    let run = match machine.assignment_run(bot, &record.id) {
        None => return Doing::Queued,
        Some(AssignmentRun::Pending(_)) => return Doing::Starting,
        Some(AssignmentRun::Unconfirmed(_)) => return Doing::Unconfirmed,
        Some(AssignmentRun::Confirmed(run)) => run,
    };
    match run.state {
        AssignmentDelivery::Queued => Doing::Queued,
        AssignmentDelivery::NotDelivered => Doing::NotDelivered,
        AssignmentDelivery::Unconfirmed => Doing::Unconfirmed,
        AssignmentDelivery::Delivered if !run.session_available => Doing::Ended,
        AssignmentDelivery::Delivered => match machine.assignment_activity(bot, &record.id) {
            Some(Activity::Working) => Doing::Working,
            Some(Activity::Waiting) => Doing::NeedsYou,
            Some(Activity::Error) => Doing::Failed,
            Some(Activity::Idle) | None => Doing::Idle,
        },
    }
}

/// Why `assignment` isn't running, when its server said.
pub(crate) fn reason(machine: &Machine, bot: &str, assignment: &str) -> Option<String> {
    match machine.assignment_run(bot, assignment)? {
        AssignmentRun::Unconfirmed(why) => why.clone(),
        AssignmentRun::Confirmed(run) => run.reason.clone().or_else(|| {
            if run.session_available {
                None
            } else {
                run.unavailable_reason.clone()
            }
        }),
        AssignmentRun::Pending(_) => None,
    }
}

/// Whether a click may start `assignment`: its run says it can launch.
pub(crate) fn startable(machine: &Machine, bot: &str, assignment: &str) -> bool {
    machine.assignment_runs_online()
        && matches!(
            machine.assignment_run(bot, assignment),
            Some(AssignmentRun::Confirmed(run)) if run.startable()
        )
}

/// A bot at a glance: how many of its assignments work now, and whether
/// one waits for its owner.
pub(crate) fn bot_doing(machine: &Machine, bot: &str) -> (usize, bool) {
    let records = machine
        .assignments(bot)
        .map_or(&[][..], |inbox| &inbox.records[..]);
    let doing: Vec<Doing> = records
        .iter()
        .map(|record| doing(machine, bot, record))
        .collect();
    (
        doing.iter().filter(|d| **d == Doing::Working).count(),
        doing.contains(&Doing::NeedsYou),
    )
}

/// Whether the bot's daily work is on, as its server last said.
pub(crate) fn daily_on(machine: &Machine, bot: &str) -> bool {
    machine
        .bot_daily(bot)
        .and_then(|daily| daily.rule.as_ref())
        .is_some_and(Option::is_some)
}

/// An assignment's one-line title: its first line with text, its spaces
/// collapsed, at most [`TITLE_CHARS`] characters.
pub(crate) fn title(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let words = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.chars().count() <= TITLE_CHARS {
        words
    } else {
        let cut: String = words.chars().take(TITLE_CHARS - 1).collect();
        format!("{}…", cut.trim_end())
    }
}

/// The longest title a row keeps (its tooltip shows it whole).
const TITLE_CHARS: usize = 160;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_the_first_line_with_text_on_one_line() {
        assert_eq!(title("\n\n  Fix   issue #12  \nthen more"), "Fix issue #12");
        assert_eq!(title("   "), "");
        let long = "word ".repeat(60);
        let short = title(&long);
        assert!(short.ends_with('…'));
        assert_eq!(short.chars().count(), TITLE_CHARS);
    }
}
