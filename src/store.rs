//! Everything read so far, folded into per-session, per-day, per-model totals.
//! Totals are kept per hour (UTC), so any window (today, the subscription's week, 30 days) is
//! just a range of hours. Pure data: no files, no clock, so it is tested as plain text.

use crate::parse::Message;
use crate::usage::{Tokens, cost_usd};
use std::collections::{HashMap, HashSet, VecDeque};

/// A session counts as live while its last message is newer than this.
pub const ACTIVE_SECS: i64 = 600;
/// Window used for the "tokens per minute" of a live session.
pub const RATE_SECS: i64 = 300;
/// Newest events kept per session for the rate: a bit more than the window.
const RECENT_KEEP_SECS: i64 = 900;

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Totals {
    pub tokens: Tokens,
    pub cost: f64,
    pub msgs: u32,
    /// Messages of a model with no known price: counted in tokens, not in `cost`.
    pub unpriced: u32,
}

impl Totals {
    pub fn add(&mut self, other: &Totals) {
        self.tokens.add(&other.tokens);
        self.cost += other.cost;
        self.msgs += other.msgs;
        self.unpriced += other.unpriced;
    }

    fn of(msg: &Message) -> Totals {
        let cost = cost_usd(&msg.model, &msg.tokens, msg.fast);
        Totals {
            tokens: msg.tokens,
            cost: cost.unwrap_or(0.0),
            msgs: 1,
            unpriced: u32::from(cost.is_none()),
        }
    }
}

#[derive(Default)]
pub struct Session {
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub first_ts: i64,
    pub last_ts: i64,
    /// (hour since 1970 UTC, model) -> totals
    by_hour: HashMap<(i64, String), Totals>,
    /// (hour, title in effect when the message was written) -> totals: the "phases"
    by_phase: HashMap<(i64, String), Totals>,
    /// title -> time of its first message
    phase_first: HashMap<String, i64>,
    /// (time, fresh tokens, cost) of its newest messages
    recent: VecDeque<(i64, u64, f64)>,
}

/// An inclusive range of hours since 1970 (UTC).
pub type Hours = std::ops::RangeInclusive<i64>;

/// Hour bucket of a Unix time.
pub fn hour_of(ts: i64) -> i64 {
    ts.div_euclid(3600)
}

#[derive(Default)]
pub struct Store {
    sessions: HashMap<String, Session>,
    seen: HashSet<String>,
    pub duplicates: u64,
}

/// A session as written to the cache file (map keys cannot be tuples in JSON).
#[derive(serde::Serialize, serde::Deserialize)]
struct SessionDump {
    id: String,
    title: Option<String>,
    cwd: Option<String>,
    first_ts: i64,
    last_ts: i64,
    hours: Vec<(i64, String, Totals)>,
    phase_hours: Vec<(i64, String, Totals)>,
    phase_first: Vec<(String, i64)>,
    recent: Vec<(i64, u64, f64)>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct StoreDump {
    sessions: Vec<SessionDump>,
    seen: Vec<String>,
}

impl Store {
    pub fn dump(&self) -> StoreDump {
        StoreDump {
            sessions: self
                .sessions
                .iter()
                .map(|(id, s)| SessionDump {
                    id: id.clone(),
                    title: s.title.clone(),
                    cwd: s.cwd.clone(),
                    first_ts: s.first_ts,
                    last_ts: s.last_ts,
                    hours: s
                        .by_hour
                        .iter()
                        .map(|((h, m), t)| (*h, m.clone(), *t))
                        .collect(),
                    phase_hours: s
                        .by_phase
                        .iter()
                        .map(|((h, p), t)| (*h, p.clone(), *t))
                        .collect(),
                    phase_first: s.phase_first.iter().map(|(p, t)| (p.clone(), *t)).collect(),
                    recent: s.recent.iter().copied().collect(),
                })
                .collect(),
            seen: self.seen.iter().cloned().collect(),
        }
    }

    /// Rebuilds a store from its dump, leaving out hours older than `keep_from_hour`
    /// (the cache must not grow for ever).
    pub fn restore(dump: StoreDump, keep_from_hour: i64) -> Store {
        let sessions = dump
            .sessions
            .into_iter()
            .map(|d| {
                let session = Session {
                    title: d.title,
                    cwd: d.cwd,
                    first_ts: d.first_ts,
                    last_ts: d.last_ts,
                    by_hour: d
                        .hours
                        .into_iter()
                        .filter(|(h, _, _)| *h >= keep_from_hour)
                        .map(|(h, m, t)| ((h, m), t))
                        .collect(),
                    by_phase: d
                        .phase_hours
                        .into_iter()
                        .filter(|(h, _, _)| *h >= keep_from_hour)
                        .map(|(h, p, t)| ((h, p), t))
                        .collect(),
                    phase_first: d.phase_first.into_iter().collect(),
                    recent: d.recent.into_iter().collect(),
                };
                (d.id, session)
            })
            .collect();
        Store {
            sessions,
            seen: dump.seen.into_iter().collect(),
            duplicates: 0,
        }
    }

    /// Adds one message. A message id seen before is ignored (a resumed session copies its old
    /// messages into the new file).
    pub fn add(&mut self, msg: Message) {
        if !msg.id.is_empty() && !self.seen.insert(msg.id.clone()) {
            self.duplicates += 1;
            return;
        }
        let totals = Totals::of(&msg);
        let s = self.sessions.entry(msg.session).or_default();
        s.first_ts = if s.first_ts == 0 {
            msg.ts
        } else {
            s.first_ts.min(msg.ts)
        };
        s.last_ts = s.last_ts.max(msg.ts);
        if s.cwd.is_none() {
            s.cwd = msg.cwd;
        }
        let phase = s.title.clone().unwrap_or_default();
        let first = s.phase_first.entry(phase.clone()).or_insert(msg.ts);
        *first = (*first).min(msg.ts);
        s.by_phase
            .entry((hour_of(msg.ts), phase))
            .or_default()
            .add(&totals);
        s.by_hour
            .entry((hour_of(msg.ts), msg.model))
            .or_default()
            .add(&totals);
        s.recent
            .push_back((msg.ts, totals.tokens.fresh(), totals.cost));
        let newest = s.last_ts;
        s.recent
            .retain(|(ts, _, _)| *ts >= newest - RECENT_KEEP_SECS);
    }

    pub fn set_title(&mut self, session: &str, title: String) {
        self.sessions.entry(session.to_string()).or_default().title = Some(title);
    }

    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    pub fn sessions(&self) -> impl Iterator<Item = (&String, &Session)> {
        self.sessions.iter()
    }
}

impl Session {
    pub fn totals(&self, hours: &Hours) -> Totals {
        let mut sum = Totals::default();
        for ((hour, _), t) in &self.by_hour {
            if hours.contains(hour) {
                sum.add(t);
            }
        }
        sum
    }

    pub fn models(&self, hours: &Hours) -> HashMap<&str, Totals> {
        let mut out: HashMap<&str, Totals> = HashMap::new();
        for ((hour, model), t) in &self.by_hour {
            if hours.contains(hour) {
                out.entry(model.as_str()).or_default().add(t);
            }
        }
        out
    }

    /// What was spent under each title the session has had, oldest first, as
    /// `(title, time of its first message, totals)`. Messages written before the app gave the
    /// session its first title count under that first title. A session that never had a title
    /// has one phase with an empty name.
    pub fn phases(&self, hours: &Hours) -> Vec<(String, i64, Totals)> {
        let first_title = self
            .phase_first
            .iter()
            .filter(|(name, _)| !name.is_empty())
            .min_by_key(|(_, ts)| **ts)
            .map(|(name, _)| name.as_str());
        let mut merged: HashMap<&str, Totals> = HashMap::new();
        for ((hour, phase), t) in &self.by_phase {
            if !hours.contains(hour) {
                continue;
            }
            let name = match (phase.is_empty(), first_title) {
                (true, Some(first)) => first,
                _ => phase.as_str(),
            };
            merged.entry(name).or_default().add(t);
        }
        let mut out: Vec<_> = merged
            .into_iter()
            .map(|(name, t)| {
                let mut first = self.phase_first.get(name).copied().unwrap_or(0);
                if first_title == Some(name)
                    && let Some(&early) = self.phase_first.get("")
                {
                    first = first.min(early);
                }
                (name.to_string(), first, t)
            })
            .collect();
        out.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        out
    }

    pub fn is_active(&self, now: i64) -> bool {
        self.last_ts > 0 && now - self.last_ts <= ACTIVE_SECS
    }

    /// (fresh tokens per minute, dollars per hour) over the last few minutes.
    pub fn rate(&self, now: i64) -> (f64, f64) {
        let (mut tokens, mut cost) = (0u64, 0.0);
        for (ts, fresh, c) in &self.recent {
            if now - ts <= RATE_SECS {
                tokens += fresh;
                cost += c;
            }
        }
        let minutes = RATE_SECS as f64 / 60.0;
        (tokens as f64 / minutes, cost / minutes * 60.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(session: &str, id: &str, model: &str, ts: i64, output: u64) -> Message {
        Message {
            session: session.into(),
            id: id.into(),
            model: model.into(),
            ts,
            tokens: Tokens {
                output,
                ..Tokens::default()
            },
            fast: false,
            cwd: Some("proj".into()),
        }
    }

    #[test]
    fn totals_are_split_by_day_and_summed_over_the_asked_range() {
        let mut s = Store::default();
        s.add(msg("a", "1", "claude-opus-5-5", 10 * 3600 + 5, 1_000_000));
        s.add(msg("a", "2", "claude-opus-5-5", 11 * 3600 + 59, 1_000_000));
        s.add(msg("a", "3", "claude-opus-5-5", 12 * 3600, 1_000_000));
        let (_, a) = s.sessions().next().unwrap();
        assert_eq!(a.totals(&(11..=12)).tokens.output, 2_000_000);
        assert_eq!(a.totals(&(11..=12)).msgs, 2);
        assert!((a.totals(&(10..=10)).cost - 20.0).abs() < 1e-9);
        assert_eq!(a.totals(&(20..=30)).msgs, 0);
    }

    #[test]
    fn a_message_id_seen_twice_is_counted_once_even_across_sessions() {
        let mut s = Store::default();
        s.add(msg("a", "same", "claude-opus-5-5", 100, 5));
        s.add(msg("b", "same", "claude-opus-5-5", 100, 5));
        assert_eq!(s.duplicates, 1);
        assert_eq!(s.session_count(), 1);
    }

    #[test]
    fn a_model_without_price_is_counted_in_tokens_but_flagged() {
        let mut s = Store::default();
        s.add(msg("a", "1", "claude-mystery-9", 100, 7));
        let (_, a) = s.sessions().next().unwrap();
        let t = a.totals(&(0..=0));
        assert_eq!((t.tokens.output, t.cost, t.unpriced), (7, 0.0, 1));
    }

    #[test]
    fn a_session_is_active_only_for_ten_minutes_after_its_last_message() {
        let mut s = Store::default();
        s.add(msg("a", "1", "claude-opus-5-5", 1000, 5));
        let (_, a) = s.sessions().next().unwrap();
        assert!(a.is_active(1000 + ACTIVE_SECS));
        assert!(!a.is_active(1000 + ACTIVE_SECS + 1));
    }

    #[test]
    fn the_rate_only_looks_at_the_last_five_minutes() {
        let mut s = Store::default();
        s.add(msg("a", "1", "claude-opus-5-5", 1_000, 50_000)); // too old
        s.add(msg("a", "2", "claude-opus-5-5", 1_800, 1_000));
        s.add(msg("a", "3", "claude-opus-5-5", 1_900, 4_000));
        let (_, a) = s.sessions().next().unwrap();
        let (tokens_per_min, usd_per_hour) = a.rate(2_000);
        assert!((tokens_per_min - 1_000.0).abs() < 1e-9, "{tokens_per_min}");
        assert!(
            (usd_per_hour - (5_000.0 * 20.0 / 1e6) / 5.0 * 60.0).abs() < 1e-9,
            "{usd_per_hour}"
        );
    }

    #[test]
    fn per_model_totals_keep_models_apart() {
        let mut s = Store::default();
        s.add(msg("a", "1", "claude-opus-5-5", 100, 10));
        s.add(msg("a", "2", "claude-sonnet-5-5", 100, 20));
        let (_, a) = s.sessions().next().unwrap();
        let m = a.models(&(0..=0));
        assert_eq!(m["claude-opus-5-5"].tokens.output, 10);
        assert_eq!(m["claude-sonnet-5-5"].tokens.output, 20);
    }

    #[test]
    fn titles_attach_to_a_session_even_before_its_first_message() {
        let mut s = Store::default();
        s.set_title("a", "Edit the demo video".into());
        s.add(msg("a", "1", "claude-opus-5-5", 100, 1));
        let (_, a) = s.sessions().next().unwrap();
        assert_eq!(a.title.as_deref(), Some("Edit the demo video"));
        assert_eq!(a.cwd.as_deref(), Some("proj"));
    }

    #[test]
    fn a_store_survives_a_dump_and_old_hours_are_dropped_on_restore() {
        let mut s = Store::default();
        s.set_title("a", "Edit the demo video".into());
        s.add(msg("a", "1", "claude-opus-5-5", 5 * 3600, 1_000_000));
        s.add(msg("a", "2", "claude-opus-5-5", 50 * 3600, 2_000_000));
        let json = serde_json::to_string(&s.dump()).unwrap();
        let back = Store::restore(serde_json::from_str(&json).unwrap(), 0);
        let (_, a) = back.sessions().next().unwrap();
        assert_eq!(a.title.as_deref(), Some("Edit the demo video"));
        assert_eq!(a.totals(&(0..=100)).tokens.output, 3_000_000);
        assert!(a.is_active(50 * 3600 + 10));
        // A message already counted before the dump is still ignored after it.
        let mut back = back;
        back.add(msg("a", "2", "claude-opus-5-5", 50 * 3600, 2_000_000));
        assert_eq!(back.duplicates, 1);
        // Hours before the cut-off are forgotten.
        let cut = Store::restore(serde_json::from_str(&json).unwrap(), 40);
        let (_, a) = cut.sessions().next().unwrap();
        assert_eq!(a.totals(&(0..=100)).tokens.output, 2_000_000);
    }

    #[test]
    fn messages_are_credited_to_the_title_in_effect_when_they_were_written() {
        let mut s = Store::default();
        s.set_title("a", "Video: demo · sketch 1".into());
        s.add(msg("a", "1", "claude-opus-5-5", 100, 1_000_000));
        s.add(msg("a", "2", "claude-opus-5-5", 200, 1_000_000));
        s.set_title("a", "Video: demo · sketch 2".into());
        s.add(msg("a", "3", "claude-opus-5-5", 300, 3_000_000));
        let (_, a) = s.sessions().next().unwrap();
        let phases = a.phases(&(0..=10));
        let names: Vec<_> = phases.iter().map(|p| p.0.as_str()).collect();
        assert_eq!(names, ["Video: demo · sketch 1", "Video: demo · sketch 2"]);
        assert_eq!(phases[0].2.tokens.output, 2_000_000);
        assert_eq!(phases[1].2.tokens.output, 3_000_000);
        assert_eq!(
            a.title.as_deref(),
            Some("Video: demo · sketch 2"),
            "the latest title stays the session's title"
        );
    }

    #[test]
    fn what_was_written_before_any_title_joins_the_first_title() {
        let mut s = Store::default();
        s.add(msg("a", "1", "claude-opus-5-5", 100, 1_000_000)); // the app titles a session after its first reply
        s.set_title("a", "Edit the demo video".into());
        s.add(msg("a", "2", "claude-opus-5-5", 200, 2_000_000));
        let (_, a) = s.sessions().next().unwrap();
        let phases = a.phases(&(0..=10));
        assert_eq!(phases.len(), 1);
        assert_eq!(
            (phases[0].0.as_str(), phases[0].2.tokens.output),
            ("Edit the demo video", 3_000_000)
        );
    }

    #[test]
    fn phases_respect_the_window_and_a_session_that_never_got_a_title_has_none_named() {
        let mut s = Store::default();
        s.set_title("a", "Trabajo".into());
        s.add(msg("a", "1", "claude-opus-5-5", 100, 1_000_000));
        s.add(msg("a", "2", "claude-opus-5-5", 10 * 3600, 5_000_000));
        s.add(msg("b", "3", "claude-opus-5-5", 100, 7));
        let a = s.sessions().find(|(id, _)| id.as_str() == "a").unwrap().1;
        assert_eq!(a.phases(&(10..=10))[0].2.tokens.output, 5_000_000);
        assert!(a.phases(&(5..=6)).is_empty());
        let b = s.sessions().find(|(id, _)| id.as_str() == "b").unwrap().1;
        assert_eq!(
            b.phases(&(0..=10))[0].0,
            "",
            "no title: an empty name, the caller labels it"
        );
    }

    #[test]
    fn phases_survive_the_cache() {
        let mut s = Store::default();
        s.set_title("a", "Video: x · sketch 1".into());
        s.add(msg("a", "1", "claude-opus-5-5", 5 * 3600, 1_000_000));
        s.set_title("a", "Video: x · sketch 2".into());
        s.add(msg("a", "2", "claude-opus-5-5", 6 * 3600, 2_000_000));
        let json = serde_json::to_string(&s.dump()).unwrap();
        let back = Store::restore(serde_json::from_str(&json).unwrap(), 0);
        let (_, a) = back.sessions().next().unwrap();
        let phases = a.phases(&(0..=100));
        assert_eq!(phases.len(), 2);
        assert_eq!(phases[1].2.tokens.output, 2_000_000);
        // A new message after the restore goes to the title that was in effect when it was saved.
        let mut back = back;
        back.add(msg("a", "3", "claude-opus-5-5", 7 * 3600, 4_000_000));
        let (_, a) = back.sessions().next().unwrap();
        assert_eq!(a.phases(&(0..=100))[1].2.tokens.output, 6_000_000);
    }
}
