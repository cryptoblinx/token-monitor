//! Estimate of how much of the subscription's weekly allowance is used.
//!
//! The real percentage is not readable from outside the app, so it is calibrated once: tell the
//! program the percentage the app shows right now (`--calibrate 39`) and it works out how many
//! dollars of API-priced usage make 100 %. After that the week's cost gives an estimate (`≈`).
//! The week resets every 7 days at the same moment; tell the program when with `--reset-at`.

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const WEEK_SECS: i64 = 7 * 24 * 3600;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Plan {
    /// Unix time of any weekly reset (past or future).
    pub reset_anchor: i64,
    /// API-priced dollars that make 100 % of the week, once calibrated.
    pub cap_usd: Option<f64>,
}

impl Plan {
    /// Start of the week that contains `now`.
    pub fn week_start(&self, now: i64) -> i64 {
        now - (now - self.reset_anchor).rem_euclid(WEEK_SECS)
    }

    pub fn next_reset(&self, now: i64) -> i64 {
        self.week_start(now) + WEEK_SECS
    }

    pub fn percent(&self, week_cost: f64) -> Option<f64> {
        self.cap_usd
            .filter(|cap| *cap > 0.0)
            .map(|cap| week_cost / cap * 100.0)
    }

    /// The same plan with another weekly reset moment (the cap is kept).
    pub fn with_reset_anchor(&self, reset_anchor: i64) -> Plan {
        Plan {
            reset_anchor,
            ..self.clone()
        }
    }

    /// Learns the cap from what the app shows now. `None` when the numbers cannot give one.
    pub fn calibrated(&self, week_cost: f64, shown_percent: f64) -> Option<Plan> {
        (week_cost > 0.0 && shown_percent > 0.0 && shown_percent <= 100.0).then(|| Plan {
            cap_usd: Some(week_cost / (shown_percent / 100.0)),
            ..self.clone()
        })
    }

    pub fn load(file: &Path, default: Plan) -> Plan {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(default)
    }

    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(
            file,
            serde_json::to_string_pretty(self).map_err(std::io::Error::other)?,
        )
    }
}

/// Writes a new weekly reset moment into the plan file (creating it when missing) and keeps the
/// cap that was already there. Returns the plan that was saved.
pub fn set_reset(file: &Path, anchor: i64, default: Plan) -> std::io::Result<Plan> {
    let plan = Plan::load(file, default).with_reset_anchor(anchor);
    plan.save(file)?;
    Ok(plan)
}

/// Reads the value of `--reset-at`: an ISO 8601 / RFC 3339 date and time that carries its zone
/// (`2026-12-25T13:00:00Z`). Returns the unix time, or `None` when it cannot be read.
pub fn parse_reset_at(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text.trim())
        .ok()
        .map(|t| t.timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANCHOR: i64 = 1_798_203_600; // 2026-12-25T13:00:00Z, an arbitrary test reset

    fn plan(cap: Option<f64>) -> Plan {
        Plan {
            reset_anchor: ANCHOR,
            cap_usd: cap,
        }
    }

    #[test]
    fn the_week_runs_from_the_previous_reset_to_the_next() {
        let now = ANCHOR - 4 * 24 * 3600 - 20 * 3600; // 4 d 20 h before the reset
        assert_eq!(plan(None).week_start(now), ANCHOR - WEEK_SECS);
        assert_eq!(plan(None).next_reset(now), ANCHOR);
        // Exactly at a reset the new week has just started.
        assert_eq!(plan(None).week_start(ANCHOR), ANCHOR);
        // An anchor in the future and one in the past describe the same weeks.
        let past = Plan {
            reset_anchor: ANCHOR - 3 * WEEK_SECS,
            cap_usd: None,
        };
        assert_eq!(past.week_start(now), ANCHOR - WEEK_SECS);
    }

    #[test]
    fn a_reset_time_is_read_from_iso_8601_and_bad_input_is_refused() {
        assert_eq!(parse_reset_at("2026-12-25T13:00:00Z"), Some(ANCHOR));
        assert_eq!(parse_reset_at(" 2026-12-25T13:00:00Z "), Some(ANCHOR));
        assert_eq!(
            parse_reset_at("2026-12-25T15:00:00+02:00"),
            Some(ANCHOR),
            "a zone offset is converted to UTC"
        );
        assert_eq!(parse_reset_at("2026-12-25"), None, "no time of day");
        assert_eq!(parse_reset_at("2026-12-25T13:00:00"), None, "no zone");
        assert_eq!(parse_reset_at("tomorrow"), None);
        assert_eq!(parse_reset_at(""), None);
    }

    #[test]
    fn set_reset_writes_the_plan_file_and_keeps_the_saved_cap() {
        let dir = std::env::temp_dir().join(format!("token-monitor-reset-{}", std::process::id()));
        let file = dir.join("plan.json");
        let _ = std::fs::remove_dir_all(&dir);
        // No file yet: the default plan gets the new anchor.
        let first = set_reset(&file, ANCHOR, plan(None)).unwrap();
        assert_eq!(first, plan(None));
        assert_eq!(Plan::load(&file, plan(Some(1.0))), plan(None));
        // A calibrated plan keeps its cap when only the reset moves.
        plan(Some(200.0)).save(&file).unwrap();
        let moved = set_reset(&file, ANCHOR + WEEK_SECS, plan(None)).unwrap();
        assert_eq!(moved.cap_usd, Some(200.0));
        assert_eq!(
            Plan::load(&file, plan(None)).reset_anchor,
            ANCHOR + WEEK_SECS
        );
        // The file keeps the two field names existing installs rely on.
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("reset_anchor") && text.contains("cap_usd"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn moving_the_reset_keeps_the_cap() {
        let moved = plan(Some(42.0)).with_reset_anchor(ANCHOR + WEEK_SECS);
        assert_eq!(moved.reset_anchor, ANCHOR + WEEK_SECS);
        assert_eq!(moved.cap_usd, Some(42.0));
    }

    #[test]
    fn calibrating_with_the_shown_percentage_makes_that_percentage_come_back() {
        let learned = plan(None).calibrated(78.0, 39.0).unwrap();
        assert!((learned.cap_usd.unwrap() - 200.0).abs() < 1e-9);
        assert!((learned.percent(78.0).unwrap() - 39.0).abs() < 1e-9);
        assert!((learned.percent(100.0).unwrap() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn without_a_cap_or_with_silly_numbers_there_is_no_estimate() {
        assert_eq!(plan(None).percent(50.0), None);
        assert_eq!(plan(None).calibrated(0.0, 39.0), None);
        assert_eq!(plan(None).calibrated(10.0, 0.0), None);
        assert_eq!(plan(None).calibrated(10.0, 140.0), None);
    }

    #[test]
    fn the_plan_survives_a_save_and_a_broken_file_falls_back_to_the_default() {
        let dir = std::env::temp_dir().join(format!("token-monitor-plan-{}", std::process::id()));
        let file = dir.join("sub").join("plan.json");
        let saved = plan(Some(123.0));
        saved.save(&file).unwrap();
        assert_eq!(Plan::load(&file, plan(None)), saved);
        std::fs::write(&file, "garbage").unwrap();
        assert_eq!(Plan::load(&file, plan(None)), plan(None));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
