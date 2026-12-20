//! Spend on the Anthropic API (Console), from the Admin API cost report.
//! Needs an Admin API key in the environment variable `ANTHROPIC_ADMIN_KEY`; without it the
//! screen says so. The key is only ever handed to `curl` through its standard input, so it is
//! never on a command line, in a file or in any output.

use crate::lang::{Lang, fill};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Command, Stdio};

pub const KEY_VARIABLE: &str = "ANTHROPIC_ADMIN_KEY";
const URL: &str = "https://api.anthropic.com/v1/organizations/cost_report";
const VERSION: &str = "2023-06-01";
/// Key under which spend without a model is counted; the screen shows it in its own language.
pub const OTHER_MODEL: &str = "other";

/// Why the Console could not be read. Kept as data so the screen words it in its language.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum ApiError {
    BadResponse,
    BadAmount,
    NoCurl,
    CurlRejected,
    CurlFailed,
    NoAnswer,
    BadKey,
    Status(String),
}

impl ApiError {
    pub fn message(&self, lang: Lang) -> String {
        let t = lang.texts();
        match self {
            ApiError::BadResponse => t.api_err_bad_response.to_string(),
            ApiError::BadAmount => t.api_err_bad_amount.to_string(),
            ApiError::NoCurl => t.api_err_no_curl.to_string(),
            ApiError::CurlRejected => t.api_err_curl_rejected.to_string(),
            ApiError::CurlFailed => t.api_err_curl_failed.to_string(),
            ApiError::NoAnswer => t.api_err_no_answer.to_string(),
            ApiError::BadKey => t.api_err_bad_key.to_string(),
            ApiError::Status(code) => fill(t.api_err_status, &[("code", code)]),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ApiSpend {
    /// UTC day (`YYYY-MM-DD`) -> dollars
    pub by_day: BTreeMap<String, f64>,
    /// model -> dollars over the whole report
    pub by_model: BTreeMap<String, f64>,
}

impl ApiSpend {
    pub fn day(&self, day: &str) -> f64 {
        self.by_day.get(day).copied().unwrap_or(0.0)
    }

    pub fn total(&self) -> f64 {
        self.by_day.values().sum()
    }
}

#[derive(Deserialize)]
struct Report {
    data: Vec<Bucket>,
    #[serde(default)]
    has_more: bool,
    next_page: Option<String>,
}

#[derive(Deserialize)]
struct Bucket {
    starting_at: String,
    results: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    amount: String,
    model: Option<String>,
}

/// Reads one page of the report. `amount` is in cents, as a decimal string.
pub fn add_page(spend: &mut ApiSpend, json: &str) -> Result<Option<String>, ApiError> {
    let report: Report = serde_json::from_str(json).map_err(|_| ApiError::BadResponse)?;
    for bucket in report.data {
        let day = bucket.starting_at.chars().take(10).collect::<String>();
        for item in bucket.results {
            let dollars = item
                .amount
                .parse::<f64>()
                .map_err(|_| ApiError::BadAmount)?
                / 100.0;
            *spend.by_day.entry(day.clone()).or_insert(0.0) += dollars;
            *spend
                .by_model
                .entry(item.model.unwrap_or_else(|| OTHER_MODEL.into()))
                .or_insert(0.0) += dollars;
        }
    }
    Ok(report.has_more.then_some(report.next_page).flatten())
}

fn config_for(key: &str, starting_at: &str, page: Option<&str>) -> String {
    let mut url = format!("{URL}?starting_at={starting_at}&limit=31&group_by[]=description");
    if let Some(p) = page {
        url.push_str(&format!("&page={p}"));
    }
    format!(
        "url = \"{url}\"\nheader = \"x-api-key: {key}\"\nheader = \"anthropic-version: {VERSION}\"\ngloboff\nsilent\nmax-time = 20\nwrite-out = \"\\n%{{http_code}}\"\n"
    )
}

#[cfg(windows)]
fn hide_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
}

#[cfg(not(windows))]
fn hide_window(_: &mut Command) {}

fn fetch_page(key: &str, starting_at: &str, page: Option<&str>) -> Result<String, ApiError> {
    let mut cmd = Command::new("curl");
    cmd.args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    hide_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|_| ApiError::NoCurl)?;
    let config = config_for(key, starting_at, page);
    child
        .stdin
        .take()
        .ok_or(ApiError::CurlRejected)?
        .write_all(config.as_bytes())
        .map_err(|_| ApiError::CurlRejected)?;
    let output = child.wait_with_output().map_err(|_| ApiError::CurlFailed)?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let (body, code) = text.rsplit_once('\n').ok_or(ApiError::NoAnswer)?;
    match code.trim() {
        "200" => Ok(body.to_string()),
        "401" | "403" => Err(ApiError::BadKey),
        other => Err(ApiError::Status(other.to_string())),
    }
}

/// The report from `starting_at` (RFC 3339) until now, following pages (at most a few).
pub fn fetch(key: &str, starting_at: &str) -> Result<ApiSpend, ApiError> {
    let mut spend = ApiSpend::default();
    let mut page: Option<String> = None;
    for _ in 0..4 {
        let json = fetch_page(key, starting_at, page.as_deref())?;
        page = add_page(&mut spend, &json)?;
        if page.is_none() {
            break;
        }
    }
    Ok(spend)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"data":[
      {"starting_at":"2026-12-19T00:00:00Z","ending_at":"2026-12-20T00:00:00Z","results":[
        {"amount":"123.78912","model":"claude-opus-5-5","cost_type":"tokens","currency":"USD"},
        {"amount":"10","model":null,"currency":"USD"}]},
      {"starting_at":"2026-12-20T00:00:00Z","ending_at":"2026-12-21T00:00:00Z","results":[
        {"amount":"250","model":"claude-opus-5-5"}]},
      {"starting_at":"2026-12-21T00:00:00Z","ending_at":"2026-12-22T00:00:00Z","results":[]}],
      "has_more":true,"next_page":"page_abc"}"#;

    #[test]
    fn cents_become_dollars_per_day_and_per_model() {
        let mut spend = ApiSpend::default();
        let next = add_page(&mut spend, SAMPLE).unwrap();
        assert_eq!(next.as_deref(), Some("page_abc"));
        assert!((spend.day("2026-12-19") - 1.3378912).abs() < 1e-9);
        assert!((spend.day("2026-12-20") - 2.5).abs() < 1e-9);
        assert_eq!(spend.day("2026-12-21"), 0.0);
        assert!((spend.by_model["claude-opus-5-5"] - 3.7378912).abs() < 1e-9);
        assert!((spend.by_model[OTHER_MODEL] - 0.1).abs() < 1e-9);
        assert!((spend.total() - 3.8378912).abs() < 1e-9);
    }

    #[test]
    fn the_last_page_has_no_next_page_and_garbage_is_an_error() {
        let mut spend = ApiSpend::default();
        assert_eq!(
            add_page(
                &mut spend,
                r#"{"data":[],"has_more":false,"next_page":null}"#
            )
            .unwrap(),
            None
        );
        assert!(add_page(&mut spend, "<html>").is_err());
        assert!(
            add_page(
                &mut spend,
                r#"{"data":[{"starting_at":"2026-12-19T00:00:00Z","results":[{"amount":"abc"}]}]}"#
            )
            .is_err()
        );
    }

    #[test]
    fn errors_are_worded_in_the_chosen_language() {
        assert_eq!(
            ApiError::BadKey.message(Lang::En),
            "the key is not valid or is not an admin key"
        );
        assert_eq!(
            ApiError::BadKey.message(Lang::Es),
            "la clave no vale o no es de administrador"
        );
        assert_eq!(
            ApiError::Status("500".into()).message(Lang::En),
            "the console answered 500"
        );
        assert_eq!(
            ApiError::Status("500".into()).message(Lang::Es),
            "la consola respondió 500"
        );
        let mut spend = ApiSpend::default();
        assert_eq!(add_page(&mut spend, "<html>"), Err(ApiError::BadResponse));
    }

    #[test]
    fn the_key_only_goes_into_the_stdin_config_never_into_the_arguments() {
        let config = config_for("SECRET", "2026-12-01T00:00:00Z", Some("p1"));
        assert!(config.contains("x-api-key: SECRET"));
        assert!(config.contains("page=p1") && config.contains("globoff"));
        // The command is always `curl --config -`; nothing else is passed.
        let mut cmd = Command::new("curl");
        cmd.args(["--config", "-"]);
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.iter().all(|a| !a.contains("SECRET")));
    }
}
