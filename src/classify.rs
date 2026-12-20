//! Puts a session in a category ("what was it for") by looking for keywords in its title,
//! its working folder and the scheduled task that started it. The rules live in
//! `categories.json` (a copy next to the program overrides the one built in); the first rule
//! that matches wins.

use serde::Deserialize;
use std::path::Path;

const BUILT_IN: &str = include_str!("../etc/categories.json");

#[derive(Deserialize, Clone, Debug)]
pub struct Rule {
    pub name: String,
    pub any: Vec<String>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Rules {
    pub scheduled: String,
    pub fallback: String,
    pub rules: Vec<Rule>,
}

impl Rules {
    pub fn built_in() -> Rules {
        serde_json::from_str(BUILT_IN).expect("the built-in categories.json is valid")
    }

    /// The file next to the program when it exists and is valid, else the built-in rules.
    pub fn load(override_file: &Path) -> Rules {
        std::fs::read_to_string(override_file)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_else(Rules::built_in)
    }

    pub fn classify(&self, title: &str, folder: &str, scheduled_task: Option<&str>) -> &str {
        if scheduled_task.is_some() {
            return &self.scheduled;
        }
        let haystack = format!("{title} {folder}").to_lowercase();
        self.rules
            .iter()
            .find(|rule| {
                rule.any
                    .iter()
                    .any(|k| haystack.contains(&k.to_lowercase()))
            })
            .map_or(self.fallback.as_str(), |rule| rule.name.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(title: &str) -> String {
        Rules::built_in().classify(title, "proj", None).to_string()
    }

    #[test]
    fn real_titles_land_in_their_category() {
        assert_eq!(kind("Edit the demo video"), "Video, image and audio");
        assert_eq!(kind("Voz para el podcast"), "Video, image and audio");
        assert_eq!(kind("Fix the parser"), "Code and builds");
        assert_eq!(kind("Weekly report draft"), "Research and writing");
        assert_eq!(kind("Revenue spreadsheet"), "Data and spreadsheets");
        assert_eq!(kind("Review the MCP workflow"), "Agents and automation");
        assert_eq!(kind("Install and setup"), "Tooling and setup");
        assert_eq!(kind("Nothing to go on"), "Other");
    }

    #[test]
    fn a_scheduled_task_always_goes_to_its_own_category() {
        let rules = Rules::built_in();
        assert_eq!(
            rules.classify("Edit the demo video", "x", Some("nightly-digest")),
            "Scheduled tasks"
        );
    }

    #[test]
    fn the_folder_counts_and_matching_ignores_case() {
        assert_eq!(
            Rules::built_in().classify("Weekly notes", "CARGO-tools", None),
            "Code and builds"
        );
    }

    #[test]
    fn the_built_in_rules_are_generic() {
        let rules = Rules::built_in();
        assert_eq!(
            (rules.scheduled.as_str(), rules.fallback.as_str()),
            ("Scheduled tasks", "Other")
        );
        assert_eq!(rules.rules.len(), 6);
        assert!(rules.rules.iter().all(|r| !r.any.is_empty()));
    }

    #[test]
    fn a_broken_override_file_falls_back_to_the_built_in_rules() {
        let dir = std::env::temp_dir().join(format!("token-monitor-cat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("categories.json");
        std::fs::write(&file, "{ not json").unwrap();
        assert_eq!(Rules::load(&file).fallback, "Other");
        std::fs::write(
            &file,
            r#"{"scheduled":"Custom","fallback":"Rest","rules":[]}"#,
        )
        .unwrap();
        assert_eq!(Rules::load(&file).fallback, "Rest");
        assert_eq!(Rules::load(&dir.join("missing.json")).fallback, "Other");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
