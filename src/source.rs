//! The part that touches the machine: lists the transcripts, reads what is new, keeps the
//! store up to date and hands out a `Snapshot` after every step. Runs on a background thread
//! so the screen never waits for a file.

use crate::api::{self, KEY_VARIABLE};
use crate::classify::Rules;
use crate::collect::{ApiState, Inputs, Snapshot, build_snapshot};
use crate::lang::Lang;
use crate::parse::Event;
use crate::plan::Plan;
use crate::records::RecordIndex;
use crate::scan::{Scanner, transcript_files};
use crate::store::{Store, StoreDump, hour_of};
use chrono::{Datelike, Local, TimeZone, Utc};
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Neutral weekly reset used until the user sets their own: Monday 2026-01-05 00:00:00 UTC.
/// Real users set `reset_anchor` in `plan.json` (`--reset-at` writes it, and so does
/// `--calibrate`); any past or future reset of their subscription works, because every
/// week resets at the same weekday and time.
pub const DEFAULT_RESET: i64 = 1_767_571_200;
const API_EVERY: Duration = Duration::from_secs(300);
const CACHE_VERSION: u32 = 2;
const RECORDS_EVERY_STEPS: u32 = 5;
const LIST_EVERY_STEPS: u32 = 3;
/// A file with news in the last minutes is looked at every step; the rest only now and then.
const HOT_FOR: Duration = Duration::from_secs(600);
const COLD_EVERY_STEPS: u32 = 10;
/// Hours older than this are dropped from the cache so it cannot grow for ever.
const CACHE_KEEP_SECS: i64 = 45 * 24 * 3600;

pub struct Config {
    /// `~/.claude/projects`
    pub projects: PathBuf,
    /// `%LOCALAPPDATA%/Claude-Data`
    pub desktop: PathBuf,
    /// Where this program keeps its own small files (plan calibration, category rules).
    pub home: PathBuf,
    /// How many days of transcripts to read.
    pub days: u32,
    /// Language of the labels the snapshot carries (fallback session names).
    pub lang: Lang,
}

pub struct Source {
    cfg: Config,
    scanner: Scanner,
    store: Store,
    records: RecordIndex,
    rules: Rules,
    plan: Plan,
    api: Arc<Mutex<ApiState>>,
    known: HashSet<PathBuf>,
    pending: VecDeque<PathBuf>,
    /// Files already read, each with the last time it had something new.
    done: Vec<(PathBuf, Instant)>,
    initial_total: usize,
    steps: u32,
}

/// What is saved between runs, so reopening the screen does not read 30 days again.
#[derive(serde::Serialize, serde::Deserialize)]
struct Cache {
    version: u32,
    files: Vec<(PathBuf, u64)>,
    store: StoreDump,
}

fn cache_file(home: &std::path::Path) -> PathBuf {
    home.join("cache.json")
}

pub fn plan_file(home: &std::path::Path) -> PathBuf {
    home.join("plan.json")
}

pub fn default_plan() -> Plan {
    Plan {
        reset_anchor: DEFAULT_RESET,
        cap_usd: None,
    }
}

fn local_midnight(now: i64) -> i64 {
    let local = Local
        .timestamp_opt(now, 0)
        .single()
        .unwrap_or_else(Local::now);
    let midnight = local
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .expect("midnight exists");
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(now - 24 * 3600, |t| t.timestamp())
}

/// Starts the thread that asks the Console for the month's spend, if a key is configured.
fn start_api_thread() -> Arc<Mutex<ApiState>> {
    let Ok(key) = std::env::var(KEY_VARIABLE) else {
        return Arc::new(Mutex::new(ApiState::NoKey));
    };
    let state = Arc::new(Mutex::new(ApiState::Loading));
    let shared = Arc::clone(&state);
    std::thread::spawn(move || {
        loop {
            let now = Utc::now();
            let month_start = format!("{:04}-{:02}-01T00:00:00Z", now.year(), now.month());
            let result = match api::fetch(&key, &month_start) {
                Ok(spend) => ApiState::from_spend(&spend, &now.format("%Y-%m-%d").to_string()),
                Err(message) => ApiState::Failed(message),
            };
            if let Ok(mut slot) = shared.lock() {
                *slot = result;
            }
            std::thread::sleep(API_EVERY);
        }
    });
    state
}

impl Source {
    pub fn new(cfg: Config, with_api: bool) -> Source {
        let rules = Rules::load(&cfg.home.join("categories.json"));
        let plan = Plan::load(&plan_file(&cfg.home), default_plan());
        let api = if with_api {
            start_api_thread()
        } else {
            Arc::new(Mutex::new(ApiState::NoKey))
        };
        let mut source = Source {
            cfg,
            scanner: Scanner::default(),
            store: Store::default(),
            records: RecordIndex::default(),
            rules,
            plan,
            api,
            known: HashSet::new(),
            pending: VecDeque::new(),
            done: Vec::new(),
            initial_total: 0,
            steps: 0,
        };
        source.load_cache();
        source
    }

    fn load_cache(&mut self) {
        let Some(cache) = std::fs::read_to_string(cache_file(&self.cfg.home))
            .ok()
            .and_then(|text| serde_json::from_str::<Cache>(&text).ok())
            .filter(|c| c.version == CACHE_VERSION)
        else {
            return;
        };
        let keep_from = hour_of(Utc::now().timestamp() - CACHE_KEEP_SECS);
        let files: Vec<_> = cache
            .files
            .into_iter()
            .filter(|(path, _)| path.exists())
            .collect();
        self.known = files.iter().map(|(path, _)| path.clone()).collect();
        let cold = Instant::now() - HOT_FOR;
        self.done = files.iter().map(|(path, _)| (path.clone(), cold)).collect();
        self.scanner = Scanner::restore(files);
        self.store = Store::restore(cache.store, keep_from);
    }

    /// Writes the cache next to the other small files (atomically: a copy, then a rename).
    pub fn save_cache(&self) -> std::io::Result<()> {
        let cache = Cache {
            version: CACHE_VERSION,
            files: self.scanner.resume_points(),
            store: self.store.dump(),
        };
        std::fs::create_dir_all(&self.cfg.home)?;
        let file = cache_file(&self.cfg.home);
        let temp = file.with_extension(format!("tmp{}", std::process::id()));
        std::fs::write(
            &temp,
            serde_json::to_vec(&cache).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(temp, file)
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    fn ingest(store: &mut Store, event: Event) {
        match event {
            Event::Message(m) => store.add(m),
            Event::Title { session, title } => store.set_title(&session, title),
        }
    }

    /// Reads for at most about `budget`, then returns what is known so far.
    pub fn step(&mut self, budget: Duration) -> Snapshot {
        let started = Instant::now();
        let since = SystemTime::now() - Duration::from_secs(u64::from(self.cfg.days) * 24 * 3600);
        // Walking thousands of session folders is the costly part: do it now and then, not on
        // every step (a new transcript is picked up a few seconds late at most).
        if self.steps.is_multiple_of(LIST_EVERY_STEPS) {
            for path in transcript_files(&self.cfg.projects, since) {
                if self.known.insert(path.clone()) {
                    self.pending.push_back(path);
                    self.initial_total += 1;
                }
            }
        }
        // Files already read: only their new bytes.
        let everything = self.steps.is_multiple_of(COLD_EVERY_STEPS);
        for (path, last_news) in &mut self.done {
            if !everything && last_news.elapsed() >= HOT_FOR {
                continue;
            }
            if self
                .scanner
                .read_new(path, |e| Self::ingest(&mut self.store, e))
                .is_ok_and(|n| n > 0)
            {
                *last_news = Instant::now();
            }
        }
        // New files, oldest first, until the time budget is used.
        while let Some(path) = self.pending.pop_front() {
            let _ = self
                .scanner
                .read_new(&path, |e| Self::ingest(&mut self.store, e));
            self.done.push((path, Instant::now()));
            if started.elapsed() >= budget {
                break;
            }
        }
        // Titles hardly ever change, and the records of live sessions are big: look now and then.
        if self.steps.is_multiple_of(RECORDS_EVERY_STEPS) {
            self.records.refresh(&self.cfg.desktop);
        }
        self.steps = self.steps.wrapping_add(1);
        self.snapshot()
    }

    pub fn snapshot(&self) -> Snapshot {
        let now = Utc::now().timestamp();
        let api = self
            .api
            .lock()
            .map(|s| s.clone())
            .unwrap_or(ApiState::NoKey);
        let loading = (!self.pending.is_empty())
            .then(|| (self.initial_total - self.pending.len(), self.initial_total));
        let inputs = Inputs {
            store: &self.store,
            rules: &self.rules,
            plan: &self.plan,
            now,
            today_start: local_midnight(now),
            api,
            loading,
            history_days: self.cfg.days,
            lang: self.cfg.lang,
        };
        build_snapshot(&inputs, &|id| self.records.get(id).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn line(session: &str, id: &str, ts: &str, output: u64) -> String {
        format!(
            r#"{{"type":"assistant","sessionId":"{session}","cwd":"C:\\Users\\dev\\proj","timestamp":"{ts}","message":{{"id":"{id}","model":"claude-opus-5-5","usage":{{"input_tokens":1,"output_tokens":{output}}}}}}}"#
        )
    }

    #[test]
    fn the_default_reset_is_a_neutral_monday_midnight_utc() {
        use chrono::{TimeZone, Timelike, Weekday};
        let reset = Utc.timestamp_opt(DEFAULT_RESET, 0).single().unwrap();
        assert_eq!(reset.weekday(), Weekday::Mon);
        assert_eq!((reset.hour(), reset.minute(), reset.second()), (0, 0, 0));
        assert_eq!(reset.format("%Y-%m-%d").to_string(), "2026-01-05");
        assert_eq!(default_plan().cap_usd, None);
    }

    #[test]
    fn a_fake_machine_goes_all_the_way_to_a_snapshot_and_picks_up_new_messages() {
        let root = std::env::temp_dir().join(format!("token-monitor-src-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let projects = root.join("projects");
        let desktop = root.join("desktop");
        fs::create_dir_all(projects.join("p1")).unwrap();
        fs::create_dir_all(&desktop).unwrap();
        let now = Utc::now();
        let ts = now.format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let file = projects.join("p1").join("sess.jsonl");
        fs::write(&file, format!("{}\n{{\"type\":\"custom-title\",\"customTitle\":\"Edit the demo video\",\"sessionId\":\"sess\"}}\n", line("sess", "m1", &ts, 1_000_000))).unwrap();

        let cfg = Config {
            projects,
            desktop,
            home: root.join("home"),
            days: 2,
            lang: Lang::En,
        };
        let mut source = Source::new(cfg, false);
        let snap = source.step(Duration::from_secs(5));
        assert!(snap.loading.is_none(), "everything was read in one step");
        assert_eq!(snap.rows.len(), 1);
        assert_eq!(snap.rows[0].label, "Edit the demo video");
        assert_eq!(snap.rows[0].totals[2].msgs, 1);
        assert!(snap.rows[0].active, "its last message is from just now");

        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        std::io::Write::write_all(
            &mut f,
            format!("{}\n", line("sess", "m2", &ts, 500)).as_bytes(),
        )
        .unwrap();
        let snap = source.step(Duration::from_secs(5));
        assert_eq!(snap.rows[0].totals[2].msgs, 2);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_budget_splits_the_first_read_into_visible_progress() {
        let root =
            std::env::temp_dir().join(format!("token-monitor-budget-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let projects = root.join("projects").join("p1");
        fs::create_dir_all(&projects).unwrap();
        let ts = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        for n in 0..3 {
            fs::write(
                projects.join(format!("s{n}.jsonl")),
                format!("{}\n", line(&format!("s{n}"), &format!("m{n}"), &ts, 10)),
            )
            .unwrap();
        }
        let cfg = Config {
            projects: root.join("projects"),
            desktop: root.join("desktop"),
            home: root.join("home"),
            days: 2,
            lang: Lang::En,
        };
        let mut source = Source::new(cfg, false);
        let first = source.step(Duration::ZERO); // reads one file, then stops
        assert_eq!(first.loading, Some((1, 3)));
        let last = source.step(Duration::from_secs(5));
        assert_eq!(last.loading, None);
        assert_eq!(last.rows.len(), 3);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_saved_cache_lets_the_next_run_start_where_the_last_one_stopped() {
        let root = std::env::temp_dir().join(format!("token-monitor-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let projects = root.join("projects");
        fs::create_dir_all(projects.join("p1")).unwrap();
        let ts = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        // Lines without a message id are never deduplicated, so a second read would show up as a double count.
        let file = projects.join("p1").join("sess.jsonl");
        fs::write(&file, format!("{}\n", line("sess", "", &ts, 1_000))).unwrap();
        let cfg = || Config {
            projects: projects.clone(),
            desktop: root.join("desktop"),
            home: root.join("home"),
            days: 2,
            lang: Lang::En,
        };

        let mut first = Source::new(cfg(), false);
        assert_eq!(first.step(Duration::from_secs(5)).rows[0].totals[2].msgs, 1);
        first.save_cache().unwrap();

        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        std::io::Write::write_all(
            &mut f,
            format!("{}\n", line("sess", "", &ts, 2_000)).as_bytes(),
        )
        .unwrap();
        let mut second = Source::new(cfg(), false);
        let snap = second.step(Duration::from_secs(5));
        assert_eq!(snap.loading, None);
        assert_eq!(
            snap.rows[0].totals[2].msgs, 2,
            "one from the cache, one new, none read twice"
        );

        fs::write(root.join("home").join("cache.json"), "not json").unwrap();
        let mut third = Source::new(cfg(), false);
        assert_eq!(
            third.step(Duration::from_secs(5)).rows[0].totals[2].msgs,
            2,
            "a broken cache is ignored"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_with_no_recent_news_is_only_looked_at_every_tenth_step() {
        let root = std::env::temp_dir().join(format!("token-monitor-cold-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let projects = root.join("projects");
        fs::create_dir_all(projects.join("p1")).unwrap();
        let ts = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let file = projects.join("p1").join("sess.jsonl");
        fs::write(&file, format!("{}\n", line("sess", "", &ts, 1_000))).unwrap();
        let cfg = || Config {
            projects: projects.clone(),
            desktop: root.join("desktop"),
            home: root.join("home"),
            days: 2,
            lang: Lang::En,
        };
        let mut first = Source::new(cfg(), false);
        first.step(Duration::from_secs(5));
        first.save_cache().unwrap();

        // From the cache every file starts cold. Step 0 is a full look and finds nothing new.
        let mut source = Source::new(cfg(), false);
        source.step(Duration::from_secs(5));
        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        std::io::Write::write_all(
            &mut f,
            format!("{}\n", line("sess", "", &ts, 2_000)).as_bytes(),
        )
        .unwrap();
        for _ in 1..COLD_EVERY_STEPS {
            assert_eq!(
                source.step(Duration::from_secs(5)).rows[0].totals[2].msgs,
                1,
                "still cold"
            );
        }
        assert_eq!(
            source.step(Duration::from_secs(5)).rows[0].totals[2].msgs,
            2,
            "the full look finds it"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
