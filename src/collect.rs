//! Turns the raw store into what the screen shows: one row per session (scheduled runs of the
//! same task are folded into one row), with its category, its totals for today, for the
//! subscription's week and for the last 30 days, and its live rate.
//! `build_snapshot` is pure (everything it needs is passed in), so it is tested without files.

use crate::api::{ApiError, ApiSpend};
use crate::classify::Rules;
use crate::lang::{Lang, fill};
use crate::plan::Plan;
use crate::records::RecordInfo;
use crate::store::{Hours, Store, Totals, hour_of};
use serde::Serialize;
use std::collections::HashMap;

pub const MONTH_SECS: i64 = 30 * 24 * 3600;

/// The three windows every number is given for.
pub const WINDOWS: usize = 3;
pub type ByWindow = [Totals; WINDOWS];

#[derive(Clone, Debug, Serialize)]
pub struct Row {
    pub label: String,
    pub category: String,
    pub scheduled: bool,
    /// How many sessions were folded into this row (scheduled runs of one task).
    pub runs: u32,
    pub totals: ByWindow,
    pub active: bool,
    pub tokens_per_min: f64,
    pub usd_per_hour: f64,
    pub last_ts: i64,
}

/// One phase of a job (what comes after the " · " in a session title).
#[derive(Clone, Debug, Serialize)]
pub struct Phase {
    /// Empty when the title has no phase.
    pub name: String,
    pub totals: ByWindow,
}

/// A job: every session whose title starts the same, with what each phase of it cost.
#[derive(Clone, Debug, Serialize)]
pub struct Work {
    pub name: String,
    pub sessions: u32,
    pub totals: ByWindow,
    /// In the order they started.
    pub phases: Vec<Phase>,
    pub active: bool,
    pub last_ts: i64,
}

/// Separates a job from its phase in a session title: `Video: demo · sketch 2`.
const PHASE_SEPARATOR: &str = " · ";

pub fn split_title(title: &str) -> (&str, &str) {
    title
        .split_once(PHASE_SEPARATOR)
        .map_or((title.trim(), ""), |(work, phase)| {
            (work.trim(), phase.trim())
        })
}

#[derive(Clone, Debug, Serialize)]
pub enum ApiState {
    /// No admin key in the environment.
    NoKey,
    Loading,
    Failed(ApiError),
    Ready {
        today: f64,
        month: f64,
        by_model: Vec<(String, f64)>,
    },
}

impl ApiState {
    pub fn from_spend(spend: &ApiSpend, today_utc: &str) -> ApiState {
        let mut by_model: Vec<_> = spend
            .by_model
            .iter()
            .map(|(m, c)| (m.clone(), *c))
            .collect();
        by_model.sort_by(|a, b| b.1.total_cmp(&a.1));
        ApiState::Ready {
            today: spend.day(today_utc),
            month: spend.total(),
            by_model,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub now: i64,
    pub rows: Vec<Row>,
    pub models: Vec<(String, ByWindow)>,
    pub works: Vec<Work>,
    pub total: ByWindow,
    /// Estimated share of the subscription's week used (needs calibration).
    pub week_percent: Option<f64>,
    pub resets_in_secs: i64,
    pub api: ApiState,
    /// (files read, files to read) while the history is still being read.
    pub loading: Option<(usize, usize)>,
    pub history_days: u32,
    pub sessions: usize,
    pub duplicates: u64,
}

pub struct Inputs<'a> {
    pub store: &'a Store,
    pub rules: &'a Rules,
    pub plan: &'a Plan,
    pub now: i64,
    /// Unix time of today's local midnight.
    pub today_start: i64,
    pub api: ApiState,
    pub loading: Option<(usize, usize)>,
    pub history_days: u32,
    /// Language of the fallback labels for sessions that have no title.
    pub lang: Lang,
}

/// What a session without a title is called: after its working folder when it has one.
fn fallback_label(lang: Lang, folder: &str) -> String {
    let t = lang.texts();
    if folder.is_empty() {
        t.unnamed_session.to_string()
    } else {
        fill(t.session_in, &[("folder", folder)])
    }
}

fn folder_name(cwd: &str) -> &str {
    cwd.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(cwd)
}

fn windows(i: &Inputs) -> [Hours; WINDOWS] {
    [
        hour_of(i.today_start)..=i64::MAX,
        hour_of(i.plan.week_start(i.now))..=i64::MAX,
        hour_of(i.now - MONTH_SECS)..=i64::MAX,
    ]
}

struct WorkAcc {
    sessions: std::collections::HashSet<String>,
    phases: HashMap<String, (i64, ByWindow)>,
    active: bool,
    last_ts: i64,
}

/// Jobs and their phases, from the titles the transcripts carried while each message was written.
fn build_works(
    i: &Inputs,
    ranges: &[Hours; WINDOWS],
    record_of: &dyn Fn(&str) -> Option<RecordInfo>,
) -> Vec<Work> {
    let mut acc: HashMap<String, WorkAcc> = HashMap::new();
    for (id, session) in i.store.sessions() {
        let fallback = || {
            record_of(id).and_then(|r| r.title).unwrap_or_else(|| {
                let folder = session.cwd.as_deref().map(folder_name).unwrap_or("");
                fallback_label(i.lang, folder)
            })
        };
        let current_work = session
            .title
            .as_deref()
            .map(|t| split_title(t).0.to_string());
        for (w, range) in ranges.iter().enumerate() {
            for (title, first_ts, totals) in session.phases(range) {
                let (work, phase) = if title.is_empty() {
                    (fallback(), String::new())
                } else {
                    let (a, b) = split_title(&title);
                    (a.to_string(), b.to_string())
                };
                let entry = acc.entry(work.clone()).or_insert_with(|| WorkAcc {
                    sessions: Default::default(),
                    phases: HashMap::new(),
                    active: false,
                    last_ts: 0,
                });
                entry.sessions.insert(id.clone());
                entry.last_ts = entry.last_ts.max(session.last_ts);
                entry.active |=
                    session.is_active(i.now) && current_work.as_deref().is_none_or(|c| c == work);
                let slot = entry
                    .phases
                    .entry(phase)
                    .or_insert((first_ts, ByWindow::default()));
                slot.0 = slot.0.min(first_ts);
                slot.1[w].add(&totals);
            }
        }
    }
    let mut works: Vec<Work> = acc
        .into_iter()
        .map(|(name, a)| {
            let mut phases: Vec<(String, i64, ByWindow)> = a
                .phases
                .into_iter()
                .map(|(n, (ts, t))| (n, ts, t))
                .collect();
            phases.sort_by(|x, y| x.1.cmp(&y.1).then_with(|| x.0.cmp(&y.0)));
            let mut totals = ByWindow::default();
            for (_, _, t) in &phases {
                for w in 0..WINDOWS {
                    totals[w].add(&t[w]);
                }
            }
            Work {
                name,
                sessions: a.sessions.len() as u32,
                totals,
                phases: phases
                    .into_iter()
                    .map(|(name, _, totals)| Phase { name, totals })
                    .collect(),
                active: a.active,
                last_ts: a.last_ts,
            }
        })
        .filter(|w| w.totals[2].msgs > 0)
        .collect();
    works.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then(b.totals[0].cost.total_cmp(&a.totals[0].cost))
            .then(b.last_ts.cmp(&a.last_ts))
    });
    works
}

pub fn build_snapshot(i: &Inputs, record_of: &dyn Fn(&str) -> Option<RecordInfo>) -> Snapshot {
    let ranges = windows(i);
    let mut rows: HashMap<String, Row> = HashMap::new();
    let mut models: HashMap<String, ByWindow> = HashMap::new();

    for (id, session) in i.store.sessions() {
        let info = record_of(id).unwrap_or_default();
        let totals: ByWindow = std::array::from_fn(|w| session.totals(&ranges[w]));
        if totals[2].msgs == 0 {
            continue;
        }
        let folder = session.cwd.as_deref().map(folder_name).unwrap_or("");
        let title = info
            .title
            .clone()
            .or_else(|| session.title.clone())
            .unwrap_or_else(|| fallback_label(i.lang, folder));
        let category = i
            .rules
            .classify(&title, folder, info.scheduled_task.as_deref())
            .to_string();
        let (rate_tokens, rate_usd) = session.rate(i.now);
        let active = session.is_active(i.now);
        let key = info.scheduled_task.clone().unwrap_or_else(|| id.clone());

        let row = rows.entry(key).or_insert_with(|| Row {
            label: title.clone(),
            category: category.clone(),
            scheduled: info.scheduled_task.is_some(),
            runs: 0,
            totals: ByWindow::default(),
            active: false,
            tokens_per_min: 0.0,
            usd_per_hour: 0.0,
            last_ts: 0,
        });
        row.runs += 1;
        row.active |= active;
        if active {
            row.tokens_per_min += rate_tokens;
            row.usd_per_hour += rate_usd;
        }
        if session.last_ts > row.last_ts {
            row.last_ts = session.last_ts;
            row.label = title;
        }
        for w in 0..WINDOWS {
            row.totals[w].add(&totals[w]);
            for (model, t) in session.models(&ranges[w]) {
                models.entry(model.to_string()).or_default()[w].add(&t);
            }
        }
    }

    let works = build_works(i, &ranges, record_of);
    let mut rows: Vec<Row> = rows.into_values().collect();
    rows.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then(b.totals[0].cost.total_cmp(&a.totals[0].cost))
            .then(b.last_ts.cmp(&a.last_ts))
    });
    let mut models: Vec<_> = models.into_iter().collect();
    models.sort_by(|a, b| b.1[1].cost.total_cmp(&a.1[1].cost));
    let mut total = ByWindow::default();
    for row in &rows {
        for w in 0..WINDOWS {
            total[w].add(&row.totals[w]);
        }
    }

    Snapshot {
        now: i.now,
        week_percent: i.plan.percent(total[1].cost),
        resets_in_secs: i.plan.next_reset(i.now) - i.now,
        rows,
        models,
        works,
        total,
        api: i.api.clone(),
        loading: i.loading,
        history_days: i.history_days,
        sessions: i.store.session_count(),
        duplicates: i.store.duplicates,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::Message;
    use crate::usage::Tokens;

    const NOW: i64 = 1_797_783_569; // 2026-12-20T16:19:29Z
    const TODAY: i64 = NOW - 16 * 3600;
    const PLAN: Plan = Plan {
        reset_anchor: 1_798_203_600,
        cap_usd: Some(100.0),
    };

    fn msg(session: &str, id: &str, ts: i64, output: u64) -> Message {
        Message {
            session: session.into(),
            id: id.into(),
            model: "claude-opus-5-5".into(),
            ts,
            tokens: Tokens {
                output,
                ..Tokens::default()
            },
            fast: false,
            cwd: Some(r"C:\Users\dev\proj".into()),
        }
    }

    fn snapshot(store: &Store, records: &[(&str, &str, Option<&str>)]) -> Snapshot {
        snapshot_in(Lang::En, store, records)
    }

    fn snapshot_in(lang: Lang, store: &Store, records: &[(&str, &str, Option<&str>)]) -> Snapshot {
        let rules = Rules::built_in();
        let inputs = Inputs {
            store,
            rules: &rules,
            plan: &PLAN,
            now: NOW,
            today_start: TODAY,
            api: ApiState::NoKey,
            loading: None,
            history_days: 30,
            lang,
        };
        let table: HashMap<String, RecordInfo> = records
            .iter()
            .map(|(id, title, task)| {
                (
                    id.to_string(),
                    RecordInfo {
                        title: Some(title.to_string()),
                        scheduled_task: task.map(String::from),
                    },
                )
            })
            .collect();
        build_snapshot(&inputs, &|id| table.get(id).cloned())
    }

    #[test]
    fn windows_split_today_the_subscription_week_and_the_month() {
        let mut s = Store::default();
        s.add(msg("a", "1", NOW - 3600, 1_000_000)); // today
        s.add(msg("a", "2", NOW - 2 * 24 * 3600, 1_000_000)); // this week, not today
        s.add(msg("a", "3", NOW - 20 * 24 * 3600, 1_000_000)); // this month only
        let snap = snapshot(&s, &[("a", "Edit the demo video", None)]);
        let t = &snap.rows[0].totals;
        assert_eq!((t[0].msgs, t[1].msgs, t[2].msgs), (1, 2, 3));
        assert!((snap.total[0].cost - 20.0).abs() < 1e-9);
        // Week cost 40 $ of a 100 $ cap, and 4 d 20 h 40 min to the reset announced by the app.
        assert!((snap.week_percent.unwrap() - 40.0).abs() < 1e-9);
        assert_eq!(snap.resets_in_secs, 1_798_203_600 - NOW);
    }

    #[test]
    fn scheduled_runs_of_one_task_become_a_single_row() {
        let mut s = Store::default();
        for (i, run) in ["r1", "r2", "r3"].iter().enumerate() {
            s.add(msg(run, run, NOW - 100 * (i as i64 + 1), 1_000));
        }
        s.add(msg("manual", "m", NOW - 50, 1_000));
        let snap = snapshot(
            &s,
            &[
                ("r1", "Nightly digest", Some("nightly")),
                ("r2", "Nightly digest", Some("nightly")),
                ("r3", "Nightly digest", Some("nightly")),
                ("manual", "Demo video render", None),
            ],
        );
        assert_eq!(snap.rows.len(), 2);
        let nightly = snap.rows.iter().find(|r| r.scheduled).unwrap();
        assert_eq!((nightly.runs, nightly.totals[0].msgs), (3, 3));
        assert_eq!(nightly.category, "Scheduled tasks");
        let video = snap.rows.iter().find(|r| !r.scheduled).unwrap();
        assert_eq!(video.category, "Video, image and audio");
    }

    #[test]
    fn live_sessions_come_first_with_their_rate_and_idle_ones_have_none() {
        let mut s = Store::default();
        s.add(msg("old", "1", NOW - 3 * 3600, 9_000_000)); // expensive but idle
        s.add(msg("live", "2", NOW - 60, 600_000));
        let snap = snapshot(&s, &[("old", "Old", None), ("live", "Now", None)]);
        assert_eq!(snap.rows[0].label, "Now");
        assert!(snap.rows[0].active && snap.rows[0].tokens_per_min > 0.0);
        assert!(!snap.rows[1].active && snap.rows[1].tokens_per_min == 0.0);
    }

    #[test]
    fn a_session_without_any_title_is_named_after_its_folder_and_old_ones_are_left_out() {
        let mut s = Store::default();
        s.add(msg("nameless", "1", NOW - 60, 10));
        s.add(msg("ancient", "2", NOW - 90 * 24 * 3600, 10));
        let snap = snapshot(&s, &[]);
        assert_eq!(snap.rows.len(), 1);
        assert_eq!(snap.rows[0].label, "Session in proj");
    }

    #[test]
    fn fallback_labels_follow_the_language() {
        let mut s = Store::default();
        s.add(msg("nameless", "1", NOW - 60, 10));
        assert_eq!(
            snapshot_in(Lang::Es, &s, &[]).rows[0].label,
            "Sesión en proj"
        );
        let mut no_folder = msg("bare", "2", NOW - 60, 10);
        no_folder.cwd = None;
        let mut s = Store::default();
        s.add(no_folder);
        assert_eq!(snapshot(&s, &[]).rows[0].label, "Unnamed session");
        assert_eq!(
            snapshot_in(Lang::Es, &s, &[]).rows[0].label,
            "Sesión sin nombre"
        );
        // Jobs get the same fallback names.
        assert_eq!(snapshot(&s, &[]).works[0].name, "Unnamed session");
    }

    #[test]
    fn the_models_table_adds_up_across_sessions() {
        let mut s = Store::default();
        s.add(msg("a", "1", NOW - 60, 1_000_000));
        s.add(msg("b", "2", NOW - 60, 1_000_000));
        let snap = snapshot(&s, &[]);
        assert_eq!(snap.models.len(), 1);
        assert_eq!(snap.models[0].1[0].tokens.output, 2_000_000);
    }

    fn titled(store: &mut Store, session: &str, title: &str, id: &str, ts: i64, output: u64) {
        store.set_title(session, title.into());
        store.add(msg(session, id, ts, output));
    }

    #[test]
    fn works_split_a_title_into_the_job_and_its_phases_in_order() {
        let mut s = Store::default();
        titled(
            &mut s,
            "a",
            "Video: demo · sketch 1",
            "1",
            NOW - 5000,
            1_000_000,
        );
        titled(
            &mut s,
            "a",
            "Video: demo · sketch 2",
            "2",
            NOW - 4000,
            2_000_000,
        );
        titled(
            &mut s,
            "a",
            "Video: demo · tests",
            "3",
            NOW - 3000,
            3_000_000,
        );
        let snap = snapshot(&s, &[]);
        assert_eq!(snap.works.len(), 1);
        let w = &snap.works[0];
        assert_eq!(w.name, "Video: demo");
        let phases: Vec<_> = w
            .phases
            .iter()
            .map(|p| (p.name.as_str(), p.totals[0].tokens.output))
            .collect();
        assert_eq!(
            phases,
            [
                ("sketch 1", 1_000_000),
                ("sketch 2", 2_000_000),
                ("tests", 3_000_000)
            ]
        );
        assert!(
            (w.totals[0].cost - 120.0).abs() < 1e-9,
            "the job is the sum of its phases"
        );
        assert_eq!(w.sessions, 1);
    }

    #[test]
    fn sessions_with_the_same_job_are_folded_and_a_plain_title_has_no_phases() {
        let mut s = Store::default();
        titled(&mut s, "r1", "Nightly digest", "1", NOW - 300, 1_000);
        titled(&mut s, "r2", "Nightly digest", "2", NOW - 200, 1_000);
        titled(
            &mut s,
            "b",
            "Video: other · sketch 1",
            "3",
            NOW - 100,
            1_000,
        );
        titled(&mut s, "c", "Video: other · sketch 1", "4", NOW - 90, 1_000);
        let snap = snapshot(&s, &[]);
        let nightly = snap
            .works
            .iter()
            .find(|w| w.name == "Nightly digest")
            .unwrap();
        assert_eq!((nightly.sessions, nightly.totals[0].msgs), (2, 2));
        assert!(
            nightly.phases.len() == 1 && nightly.phases[0].name.is_empty(),
            "no phase name when the title has no ·"
        );
        let video = snap
            .works
            .iter()
            .find(|w| w.name == "Video: other")
            .unwrap();
        assert_eq!(video.sessions, 2);
        assert_eq!(
            video.phases.len(),
            1,
            "the same phase in two sessions is one phase"
        );
        assert_eq!(video.phases[0].totals[0].msgs, 2);
    }

    #[test]
    fn works_are_ordered_live_first_then_by_todays_cost_and_idle_old_ones_are_left_out() {
        let mut s = Store::default();
        titled(
            &mut s,
            "old",
            "Ancient",
            "1",
            NOW - 90 * 24 * 3600,
            9_000_000,
        );
        titled(&mut s, "big", "Big", "2", NOW - 3 * 3600, 9_000_000);
        titled(&mut s, "live", "Running", "3", NOW - 30, 1_000);
        let snap = snapshot(&s, &[]);
        let names: Vec<_> = snap.works.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["Running", "Big"]);
        assert!(snap.works[0].active);
    }
}
