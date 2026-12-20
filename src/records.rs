//! The desktop app's own session records (`local_*.json`): the real title of a session and, when
//! a scheduled task started it, that task's name. Only `title`, `scheduledTaskId` and
//! `cliSessionId` are read out; nothing else from a record is kept.
//! A record is re-read only when its modification time changes.

use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct RecordInfo {
    pub title: Option<String>,
    pub scheduled_task: Option<String>,
}

#[derive(Deserialize)]
struct Raw {
    #[serde(rename = "cliSessionId")]
    cli_session_id: Option<String>,
    title: Option<String>,
    #[serde(rename = "scheduledTaskId")]
    scheduled_task_id: Option<String>,
}

fn clean(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// `(cliSessionId, info)` of one record, or `None` when it is not a usable record.
pub fn parse_record(text: &str) -> Option<(String, RecordInfo)> {
    let raw: Raw = serde_json::from_str(text).ok()?;
    let id = clean(raw.cli_session_id)?;
    Some((
        id,
        RecordInfo {
            title: clean(raw.title),
            scheduled_task: clean(raw.scheduled_task_id),
        },
    ))
}

fn subdirs(path: &Path) -> Vec<PathBuf> {
    fs::read_dir(path)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default()
}

/// Every `local_*.json` under `<root>/claude_*/claude-code-sessions/<account>/<org>/`.
fn record_files(root: &Path) -> Vec<(PathBuf, SystemTime)> {
    let mut files = Vec::new();
    let apps = subdirs(root).into_iter().filter(|p| {
        p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("claude_"))
    });
    for app in apps {
        for account in subdirs(&app.join("claude-code-sessions")) {
            for org in subdirs(&account) {
                let Ok(entries) = fs::read_dir(&org) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with("local_") && name.ends_with(".json") {
                        let modified = entry
                            .metadata()
                            .and_then(|m| m.modified())
                            .unwrap_or(SystemTime::UNIX_EPOCH);
                        files.push((entry.path(), modified));
                    }
                }
            }
        }
    }
    files
}

#[derive(Default)]
pub struct RecordIndex {
    /// file -> (modified, what it said)
    files: HashMap<PathBuf, (SystemTime, Option<(String, RecordInfo)>)>,
    by_session: HashMap<String, RecordInfo>,
}

impl RecordIndex {
    /// Looks at the records again; only new or changed files are read.
    pub fn refresh(&mut self, root: &Path) {
        let current = record_files(root);
        let mut changed = false;
        for (path, modified) in &current {
            if self
                .files
                .get(path)
                .is_some_and(|(seen, _)| seen == modified)
            {
                continue;
            }
            let parsed = fs::read_to_string(path).ok().and_then(|t| parse_record(&t));
            self.files.insert(path.clone(), (*modified, parsed));
            changed = true;
        }
        let before = self.files.len();
        self.files
            .retain(|path, _| current.iter().any(|(p, _)| p == path));
        if changed || self.files.len() != before {
            self.by_session = self
                .files
                .values()
                .filter_map(|(_, rec)| rec.clone())
                .collect();
        }
    }

    pub fn get(&self, session: &str) -> Option<&RecordInfo> {
        self.by_session.get(session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "6d4447d8-bde3-4e76-9e35-5457c6afcef2";

    fn record(cli: &str, extra: &str) -> String {
        format!(r#"{{"cliSessionId":"{cli}","cliSessionIdsLeftSinceAnswer":["x"]{extra}}}"#)
    }

    #[test]
    fn reads_title_and_scheduled_task_and_trims_them() {
        let text = record(
            ID,
            r#","title":"  Nightly digest ","scheduledTaskId":"nightly-digest","other":1"#,
        );
        let (id, info) = parse_record(&text).unwrap();
        assert_eq!(id, ID);
        assert_eq!(info.title.as_deref(), Some("Nightly digest"));
        assert_eq!(info.scheduled_task.as_deref(), Some("nightly-digest"));
    }

    #[test]
    fn a_normal_session_has_no_scheduled_task_and_blank_titles_are_dropped() {
        let (_, info) = parse_record(&record(ID, r#","title":"   ""#)).unwrap();
        assert_eq!(info, RecordInfo::default());
    }

    #[test]
    fn broken_or_idless_records_are_ignored() {
        assert_eq!(parse_record("not json"), None);
        assert_eq!(parse_record(r#"{"title":"no id"}"#), None);
    }

    fn app_tree(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("token-monitor-rec-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(
            root.join("claude_abc")
                .join("claude-code-sessions")
                .join("acct")
                .join("org"),
        )
        .unwrap();
        root
    }

    fn org(root: &Path) -> PathBuf {
        root.join("claude_abc")
            .join("claude-code-sessions")
            .join("acct")
            .join("org")
    }

    #[test]
    fn the_index_finds_records_picks_up_changes_and_ignores_other_files() {
        let root = app_tree("index");
        fs::write(
            org(&root).join("local_a.json"),
            record(ID, r#","title":"first""#),
        )
        .unwrap();
        fs::write(
            org(&root).join("notes.json"),
            record("zzz", r#","title":"wrong file""#),
        )
        .unwrap();
        let mut index = RecordIndex::default();
        index.refresh(&root);
        assert_eq!(index.get(ID).unwrap().title.as_deref(), Some("first"));
        assert!(index.get("zzz").is_none());
        // A rewritten record is read again once its modification time moves on.
        let file = org(&root).join("local_a.json");
        fs::write(&file, record(ID, r#","title":"second""#)).unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(later)
            .unwrap();
        index.refresh(&root);
        assert_eq!(index.get(ID).unwrap().title.as_deref(), Some("second"));
        // A deleted record disappears.
        fs::remove_file(&file).unwrap();
        index.refresh(&root);
        assert!(index.get(ID).is_none());
        let _ = fs::remove_dir_all(&root);
    }
}
