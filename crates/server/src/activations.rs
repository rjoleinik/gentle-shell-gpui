//! Owner-configured daily intake and owner-admitted events. They only queue
//! work; the host then starts it once through the owner's start path.
//!
//! A rule with a `time` runs on the machine's own clock (its local time
//! zone, daylight saving included), on its `days`; one without runs at
//! 00:00 UTC every day, as rules always did. Each run is one day's
//! occurrence, `local-<day>` or `utc-<day>`, the day counted since 1970-01-01
//! on that clock.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use pi_rpc::remote::relay::{BotAssignment, BotDailyActivation, MachineClock, minute_of_day};
use serde_json::{Value, json};

use crate::{assignments, paths::Paths, saved};

const READ_ERROR: &str = "could not read private bot daily activation";
const INVALID: &str = "private bot daily activation storage is invalid";
const SAVE_ERROR: &str = "could not save private bot daily activation";

/// A moment: seconds since the epoch, and the machine's UTC offset then.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    pub secs: u64,
    pub offset: i64,
}

impl Clock {
    pub fn now() -> Self {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Self {
            secs,
            offset: utc_offset(secs),
        }
    }

    fn local(self) -> u64 {
        self.secs.saturating_add_signed(self.offset)
    }

    /// What a rule read reports, so the owner sees the machine's time.
    pub fn wire(self) -> MachineClock {
        let local = self.local();
        MachineClock {
            time: format!("{:02}:{:02}", local / 3600 % 24, local / 60 % 60),
            utc_offset_minutes: (self.offset / 60) as i32,
        }
    }
}

/// The local time zone's offset at `secs`, from the C library.
#[cfg(unix)]
fn utc_offset(secs: u64) -> i64 {
    let Ok(time) = libc::time_t::try_from(secs) else {
        return 0;
    };
    // SAFETY: `localtime_r` only writes the `tm` it is given.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&time, &mut tm) }.is_null() {
        return 0;
    }
    tm.tm_gmtoff as i64
}

/// Without the C library's zone, the machine's clock is UTC.
#[cfg(not(unix))]
fn utc_offset(_: u64) -> i64 {
    0
}

/// The first day whose run is still ahead at `clock`, on the rule's clock.
fn first_day(daily: &BotDailyActivation, clock: Clock) -> u64 {
    let (secs, at) = match &daily.time {
        Some(time) => (clock.local(), minute_of_day(time).unwrap_or(0)),
        None => (clock.secs, 0),
    };
    let day = secs / 86_400;
    if secs % 86_400 / 60 < u64::from(at) {
        day
    } else {
        day + 1
    }
}

fn runs_on(daily: &BotDailyActivation, day: u64) -> bool {
    // 1970-01-01 was a Thursday; 0 is Sunday.
    let weekday = ((day + 4) % 7) as u8;
    daily
        .days
        .as_ref()
        .is_none_or(|days| days.contains(&weekday))
}

fn occurrence(daily: &BotDailyActivation, day: u64) -> String {
    let clock = if daily.time.is_some() { "local" } else { "utc" };
    format!("{clock}-{day}")
}

fn read_daily(path: &Path) -> Result<Option<(BotDailyActivation, u64)>, String> {
    // The existing assignment limit allows up to 6 bytes per escaped text byte.
    let Some(bytes) = assignments::read_history(path, 64 * 1024, READ_ERROR, INVALID)? else {
        return Ok(None);
    };
    let record: Value = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if record.is_null() {
        return Ok(None);
    }
    let daily = BotDailyActivation::parse(&record["daily"]).map_err(|_| INVALID)?;
    let next_day = record["nextDay"].as_u64().ok_or(INVALID)?;
    Ok(Some((daily, next_day)))
}

fn save_daily(path: &Path, daily: Option<(&BotDailyActivation, u64)>) -> Result<(), String> {
    let json = daily.map_or(
        Value::Null,
        |(daily, next_day)| json!({"daily": daily, "nextDay": next_day}),
    );
    saved::write_private(path, &json.to_string())
        .and_then(|()| saved::sync_parent(path))
        .map_err(|_| SAVE_ERROR.into())
}

// The host holds the assignment lock for the entry points below.
pub fn current(paths: &Paths, bot_id: &str) -> Result<Option<BotDailyActivation>, String> {
    assignments::definition(paths, bot_id)?;
    Ok(read_daily(&paths.bot_daily(bot_id))?.map(|(daily, _)| daily))
}

/// Save the rule. A new rule, work key, time or set of days starts with the
/// first run still ahead: never at once for a time already past today.
pub fn configure(
    paths: &Paths,
    bot_id: &str,
    daily: Option<&BotDailyActivation>,
    clock: Clock,
) -> Result<(), String> {
    assignments::definition(paths, bot_id)?;
    let path = paths.bot_daily(bot_id);
    let stored = read_daily(&path)?;
    let record = daily.map(|daily| {
        let first = first_day(daily, clock);
        let next_day = match stored {
            // Editing text for the same work doesn't reset the checkpoint.
            Some((old, next_day))
                if old.work_key == daily.work_key
                    && old.time == daily.time
                    && old.days == daily.days =>
            {
                next_day
            }
            // On the same clock, a day that already ran doesn't run again.
            Some((old, next_day))
                if old.work_key == daily.work_key && old.time.is_some() == daily.time.is_some() =>
            {
                first.max(next_day)
            }
            _ => first,
        };
        (daily, next_day)
    });
    save_daily(&path, record)
}

fn queue(
    history: &Path,
    bot_id: &str,
    work_key: &str,
    occurrence_id: &str,
    text: String,
    running: &dyn Fn(&str, Option<&str>) -> bool,
) -> Result<BotAssignment, String> {
    // The occurrence and assignment are one atomic record. This submission
    // key is shared by the daily pass and event intake, not derived from text.
    let assignment = assignments::submit(
        history,
        bot_id.to_owned(),
        format!("activation:{work_key}:{occurrence_id}"),
        text,
        running,
    )?;
    // In particular, sync a replay as well: the previous process may have
    // stopped after rename and before syncing the directory.
    saved::sync_parent(history).map_err(|_| "could not sync private bot activation assignment")?;
    Ok(assignment)
}

pub fn admit_event(
    paths: &Paths,
    bot_id: &str,
    work_key: &str,
    occurrence_id: &str,
    text: String,
    running: &dyn Fn(&str, Option<&str>) -> bool,
) -> Result<BotAssignment, String> {
    let history = assignments::history_path(paths, bot_id)?;
    queue(&history, bot_id, work_key, occurrence_id, text, running)
}

/// Reconcile a configured bot oldest first, adding each due day's work to
/// `queued` and passing days the rule doesn't run on. On error, leave the
/// first unfinished day's checkpoint in place. A crash between the history
/// save and checkpoint save replays the same submission key, not another job.
pub fn reconcile(
    paths: &Paths,
    bot_id: &str,
    clock: Clock,
    queued: &mut Vec<BotAssignment>,
    running: &dyn Fn(&str, Option<&str>) -> bool,
) -> Result<(), String> {
    // A bot deleted since the pass began has no work to queue, whatever is
    // left of its rule.
    if assignments::definition(paths, bot_id).is_err_and(|error| error == crate::bots::NOT_FOUND) {
        return Ok(());
    }
    let path = paths.bot_daily(bot_id);
    let Some((daily, next_day)) = read_daily(&path)? else {
        return Ok(());
    };
    let history = paths.bot_assignments(bot_id);
    for day in next_day..first_day(&daily, clock) {
        if runs_on(&daily, day) {
            queued.push(queue(
                &history,
                bot_id,
                &daily.work_key,
                &occurrence(&daily, day),
                daily.text.clone(),
                running,
            )?);
        }
        save_daily(&path, Some((&daily, day + 1)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pi_rpc::remote::relay::BotSpec;

    /// A bot in a fresh state folder, removed when dropped.
    struct Bot(Paths, String);

    impl Bot {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("gss-activations-{name}-{}", std::process::id()));
            let paths = Paths::in_dir(&dir);
            paths.create().unwrap();
            let spec = BotSpec {
                name: "Notes".into(),
                instructions: "Summarize notes.".into(),
                cwd: dir.to_str().unwrap().into(),
            };
            let id = crate::bots::create(&paths.bots(), spec).unwrap().id;
            Self(paths, id)
        }

        fn set(&self, daily: &Value, clock: Clock) {
            let daily = BotDailyActivation::parse(daily).unwrap();
            configure(&self.0, &self.1, Some(&daily), clock).unwrap();
        }

        /// The occurrences a pass at `clock` queues.
        fn pass(&self, clock: Clock) -> Vec<String> {
            let mut queued = Vec::new();
            reconcile(&self.0, &self.1, clock, &mut queued, &|_, _| false).unwrap();
            queued
                .into_iter()
                .map(|assignment| assignment.submission_id)
                .collect()
        }
    }

    impl Drop for Bot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0.dir);
        }
    }

    // Day 20003 since 1970-01-01 is Monday 2024-10-07.
    const MONDAY: u64 = 20_003;

    /// `hh:mm` of local day `day`, `offset_hours` from UTC.
    fn at(day: u64, time: &str, offset_hours: i64) -> Clock {
        let local = day * 86_400 + u64::from(minute_of_day(time).unwrap()) * 60;
        Clock {
            secs: local.checked_add_signed(-offset_hours * 3600).unwrap(),
            offset: offset_hours * 3600,
        }
    }

    fn ran(work: &str, days: &[u64]) -> Vec<String> {
        days.iter()
            .map(|day| format!("activation:{work}:local-{day}"))
            .collect()
    }

    #[test]
    fn a_deleted_bot_queues_nothing_even_with_its_rule_left_behind() {
        let bot = Bot::new("deleted");
        bot.set(
            &json!({"workKey": "notes", "text": "Notes."}),
            at(MONDAY, "08:00", 0),
        );
        crate::bots::remove(&bot.0.bots(), &bot.1).unwrap();
        assert!(bot.pass(at(MONDAY + 3, "08:00", 0)).is_empty());
        assert!(!bot.0.bot_assignments(&bot.1).exists());
    }

    #[test]
    fn a_chosen_time_runs_once_that_day_on_the_machine_clock() {
        let bot = Bot::new("time");
        let rule = json!({"workKey": "notes", "text": "Notes.", "time": "09:00"});
        bot.set(&rule, at(MONDAY, "08:00", 2));
        assert!(bot.pass(at(MONDAY, "08:59", 2)).is_empty());
        assert_eq!(bot.pass(at(MONDAY, "09:00", 2)), ran("notes", &[MONDAY]));
        assert!(bot.pass(at(MONDAY, "23:59", 2)).is_empty());
        // 09:00 at UTC+2 is 07:00 UTC: the machine's clock decides.
        assert!(bot.pass(at(MONDAY + 1, "08:59", 2)).is_empty());
        assert_eq!(
            bot.pass(at(MONDAY + 1, "09:00", 2)),
            ran("notes", &[MONDAY + 1])
        );
        assert_eq!(
            at(MONDAY, "09:05", 2).wire(),
            MachineClock {
                time: "09:05".into(),
                utc_offset_minutes: 120
            }
        );
    }

    #[test]
    fn days_not_chosen_are_passed_and_a_restart_catches_up_the_rest_once() {
        let bot = Bot::new("days");
        // Monday to Friday, saved on Friday morning.
        let friday = MONDAY + 4;
        let rule = json!({"workKey": "notes", "text": "Notes.", "time": "09:00",
            "days": [1, 2, 3, 4, 5]});
        bot.set(&rule, at(friday, "08:00", -5));
        // Down until Tuesday 10:00: Friday, Monday and Tuesday, oldest first.
        let tuesday = MONDAY + 8;
        assert_eq!(
            bot.pass(at(tuesday, "10:00", -5)),
            ran("notes", &[friday, MONDAY + 7, tuesday])
        );
        assert!(bot.pass(at(tuesday, "10:00", -5)).is_empty());
        assert!(bot.pass(at(tuesday + 1, "08:59", -5)).is_empty());
        // Down from Wednesday to Monday noon: Saturday and Sunday never run.
        assert_eq!(
            bot.pass(at(tuesday + 6, "12:00", -5)),
            ran(
                "notes",
                &[tuesday + 1, tuesday + 2, tuesday + 3, tuesday + 6]
            )
        );
    }

    #[test]
    fn a_daylight_saving_change_runs_the_day_once() {
        // Spring forward: 02:00 at UTC+1 becomes 03:00 at UTC+2; 02:30
        // never shows, so it runs as the clock passes it.
        let bot = Bot::new("dst-forward");
        let rule = json!({"workKey": "notes", "text": "Notes.", "time": "02:30"});
        bot.set(&rule, at(MONDAY, "01:00", 1));
        assert!(bot.pass(at(MONDAY, "01:59", 1)).is_empty());
        assert_eq!(bot.pass(at(MONDAY, "03:00", 2)), ran("notes", &[MONDAY]));
        assert!(bot.pass(at(MONDAY, "04:00", 2)).is_empty());
        // Fall back: 02:30 shows twice, at UTC+2 and an hour later at UTC+1.
        let bot = Bot::new("dst-back");
        bot.set(&rule, at(MONDAY, "01:00", 2));
        assert_eq!(bot.pass(at(MONDAY, "02:30", 2)), ran("notes", &[MONDAY]));
        assert!(bot.pass(at(MONDAY, "02:30", 1)).is_empty());
        assert!(bot.pass(at(MONDAY, "03:30", 1)).is_empty());
    }

    #[test]
    fn edits_keep_or_move_the_next_run_without_running_twice_or_at_once() {
        let bot = Bot::new("edits");
        let rule = |text: &str, time: &str| json!({"workKey": "notes", "text": text, "time": time, "days": [1, 2]});
        bot.set(&rule("Notes.", "09:00"), at(MONDAY, "08:00", 0));
        assert_eq!(bot.pass(at(MONDAY, "09:00", 0)), ran("notes", &[MONDAY]));
        // Later the same day, after it ran: neither new text nor a later
        // time runs it again today.
        bot.set(&rule("New notes.", "09:00"), at(MONDAY, "10:00", 0));
        bot.set(&rule("New notes.", "17:00"), at(MONDAY, "10:00", 0));
        assert!(bot.pass(at(MONDAY, "17:00", 0)).is_empty());
        // Tuesday before it ran: a time still ahead runs today.
        let tuesday = MONDAY + 1;
        bot.set(&rule("New notes.", "10:00"), at(tuesday, "09:00", 0));
        assert_eq!(bot.pass(at(tuesday, "10:00", 0)), ran("notes", &[tuesday]));
        // Next Monday before it ran: a time already past waits for the next
        // chosen day instead of running at once.
        let monday = MONDAY + 7;
        bot.set(&rule("New notes.", "08:00"), at(monday, "09:00", 0));
        assert!(bot.pass(at(monday, "23:00", 0)).is_empty());
        assert_eq!(
            bot.pass(at(monday + 1, "08:00", 0)),
            ran("notes", &[monday + 1])
        );
        // Changing only the text keeps a catch-up still owed.
        bot.set(&rule("Newer notes.", "08:00"), at(monday + 8, "11:00", 0));
        assert_eq!(
            bot.pass(at(monday + 8, "11:00", 0)),
            ran("notes", &[monday + 7, monday + 8])
        );
    }

    #[test]
    fn a_rule_without_a_time_runs_at_utc_midnight_every_day_as_before() {
        let bot = Bot::new("legacy");
        // A record saved before rules had a time.
        let checkpoint = MONDAY + 1;
        std::fs::write(
            bot.0.bot_daily(&bot.1),
            json!({"daily": {"workKey": "notes", "text": "Notes."}, "nextDay": checkpoint})
                .to_string(),
        )
        .unwrap();
        assert_eq!(
            current(&bot.0, &bot.1).unwrap(),
            Some(
                BotDailyActivation::parse(&json!({"workKey": "notes", "text": "Notes."})).unwrap()
            )
        );
        // 03:00 at UTC+5 is still the day before in UTC.
        assert!(bot.pass(at(checkpoint, "03:00", 5)).is_empty());
        let utc = |day: u64| Clock {
            secs: day * 86_400,
            offset: 5 * 3600,
        };
        assert_eq!(
            bot.pass(utc(checkpoint + 2)),
            [checkpoint, checkpoint + 1, checkpoint + 2]
                .map(|day| format!("activation:notes:utc-{day}"))
        );
        // A new one starts at the next UTC midnight, as before.
        let other = json!({"workKey": "other", "text": "Notes."});
        let before = Clock {
            secs: utc(checkpoint + 3).secs - 1,
            offset: 5 * 3600,
        };
        bot.set(&other, before);
        assert!(bot.pass(before).is_empty());
        assert_eq!(
            bot.pass(utc(checkpoint + 3)),
            [format!("activation:other:utc-{}", checkpoint + 3)]
        );
    }
}
