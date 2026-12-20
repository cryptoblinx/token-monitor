//! Finds the transcript files and reads each one incrementally: first all of it, then only the
//! bytes added since. Reading is the only thing done here, and only to files modified recently.

use crate::parse::{Event, parse_line};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const CHUNK: usize = 1 << 20;

#[derive(Default)]
struct FileState {
    offset: u64,
    carry: Vec<u8>,
}

impl FileState {
    /// Feeds the next bytes of the file; every complete line goes to `on_event`.
    fn feed(&mut self, chunk: &[u8], on_event: &mut impl FnMut(Event)) {
        self.offset += chunk.len() as u64;
        let mut buf = std::mem::take(&mut self.carry);
        buf.extend_from_slice(chunk);
        let mut start = 0;
        while let Some(rel) = memchr::memchr(b'\n', &buf[start..]) {
            if let Some(event) = parse_line(&buf[start..start + rel]) {
                on_event(event);
            }
            start += rel + 1;
        }
        self.carry = buf[start..].to_vec();
    }
}

#[derive(Default)]
pub struct Scanner {
    files: HashMap<PathBuf, FileState>,
}

impl Scanner {
    /// Where to resume each file: the start of its last unfinished line.
    pub fn resume_points(&self) -> Vec<(PathBuf, u64)> {
        self.files
            .iter()
            .map(|(path, state)| (path.clone(), state.offset - state.carry.len() as u64))
            .collect()
    }

    pub fn restore(points: Vec<(PathBuf, u64)>) -> Scanner {
        let files = points
            .into_iter()
            .map(|(path, offset)| {
                (
                    path,
                    FileState {
                        offset,
                        carry: Vec::new(),
                    },
                )
            })
            .collect();
        Scanner { files }
    }

    /// Reads what is new in `path`. Returns how many bytes were read.
    pub fn read_new(&mut self, path: &Path, mut on_event: impl FnMut(Event)) -> io::Result<u64> {
        let len = fs::metadata(path)?.len();
        let state = self.files.entry(path.to_path_buf()).or_default();
        if len < state.offset {
            *state = FileState::default(); // truncated or replaced: start over
        }
        if len == state.offset {
            return Ok(0);
        }
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(state.offset))?;
        let mut buf = vec![0u8; CHUNK];
        let mut read = 0u64;
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                return Ok(read);
            }
            state.feed(&buf[..n], &mut on_event);
            read += n as u64;
        }
    }
}

fn subdirs(path: &Path) -> Vec<PathBuf> {
    fs::read_dir(path)
        .map(|entries| {
            entries
                .flatten()
                // `file_type` comes with the directory listing: no extra call per entry.
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default()
}

fn jsonl_in(dir: &Path, since: SystemTime, out: &mut Vec<(SystemTime, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "jsonl")
            && let Ok(modified) = entry.metadata().and_then(|m| m.modified())
            && modified >= since
        {
            out.push((modified, path));
        }
    }
}

/// Every `<root>/<project>/<session>.jsonl` and `<root>/<project>/<session>/subagents/*.jsonl`
/// modified since `since`, oldest first (so a message copied into a resumed session is credited
/// to the session that wrote it first).
pub fn transcript_files(root: &Path, since: SystemTime) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for project in subdirs(root) {
        jsonl_in(&project, since, &mut found);
        for session in subdirs(&project) {
            // A subagent folder gets a new modification time whenever a file is added to it, so
            // an untouched one holds nothing new: one cheap check instead of listing it.
            let subagents = session.join("subagents");
            let touched = fs::metadata(&subagents)
                .and_then(|m| m.modified())
                .is_ok_and(|m| m >= since);
            if touched {
                jsonl_in(&subagents, since, &mut found);
            }
        }
    }
    found.sort_by_key(|(modified, _)| *modified);
    found.into_iter().map(|(_, path)| path).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::Duration;

    fn line(session: &str, id: &str, output: u64) -> String {
        format!(
            r#"{{"type":"assistant","sessionId":"{session}","timestamp":"2026-12-20T10:00:00Z","message":{{"id":"{id}","model":"claude-opus-5-5","usage":{{"input_tokens":1,"output_tokens":{output}}}}}}}"#
        )
    }

    fn outputs(events: &[Event]) -> Vec<u64> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Message(m) => Some(m.tokens.output),
                Event::Title { .. } => None,
            })
            .collect()
    }

    fn collect(chunks: &[&[u8]]) -> Vec<Event> {
        let mut state = FileState::default();
        let mut events = Vec::new();
        for c in chunks {
            state.feed(c, &mut |e| events.push(e));
        }
        events
    }

    #[test]
    fn a_line_split_across_two_reads_is_parsed_once_when_complete() {
        let text = format!("{}\n{}\n", line("s", "1", 11), line("s", "2", 22));
        let bytes = text.as_bytes();
        for cut in [1, 10, 40, bytes.len() / 2, bytes.len() - 1] {
            let events = collect(&[&bytes[..cut], &bytes[cut..]]);
            assert_eq!(outputs(&events), vec![11, 22], "cut at {cut}");
        }
    }

    #[test]
    fn a_half_written_last_line_waits_for_its_newline() {
        let text = format!("{}\n{}", line("s", "1", 11), line("s", "2", 22));
        assert_eq!(outputs(&collect(&[text.as_bytes()])), vec![11]);
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("token-monitor-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_new_bytes_are_read_and_a_truncated_file_starts_over() {
        let dir = temp_dir("incremental");
        let file = dir.join("t.jsonl");
        fs::write(&file, format!("{}\n", line("s", "1", 1))).unwrap();
        let mut scanner = Scanner::default();
        let mut got = Vec::new();
        assert!(scanner.read_new(&file, |e| got.push(e)).unwrap() > 0);
        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        writeln!(f, "{}", line("s", "2", 2)).unwrap();
        scanner.read_new(&file, |e| got.push(e)).unwrap();
        assert_eq!(outputs(&got), vec![1, 2]);
        assert_eq!(
            scanner.read_new(&file, |e| got.push(e)).unwrap(),
            0,
            "nothing new"
        );
        fs::write(&file, format!("{}\n", line("s", "3", 3))).unwrap();
        scanner.read_new(&file, |e| got.push(e)).unwrap();
        assert_eq!(outputs(&got), vec![1, 2, 3]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_main_and_subagent_transcripts_and_skips_old_or_other_files() {
        let root = temp_dir("find");
        let project = root.join("proj");
        fs::create_dir_all(project.join("sess1").join("subagents")).unwrap();
        fs::write(project.join("sess1.jsonl"), "x").unwrap();
        fs::write(
            project
                .join("sess1")
                .join("subagents")
                .join("agent-a.jsonl"),
            "x",
        )
        .unwrap();
        fs::write(project.join("notes.txt"), "x").unwrap();
        let past = SystemTime::now() - Duration::from_secs(3600);
        assert_eq!(transcript_files(&root, past).len(), 2);
        let future = SystemTime::now() + Duration::from_secs(3600);
        assert!(
            transcript_files(&root, future).is_empty(),
            "everything is older than `since`"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resuming_from_saved_points_reads_only_what_came_after_and_never_twice() {
        let dir = temp_dir("resume");
        let file = dir.join("t.jsonl");
        // The second line is half written when the points are saved.
        let half = line("s", "2", 2);
        fs::write(&file, format!("{}\n{}", line("s", "1", 1), &half[..20])).unwrap();
        let mut first = Scanner::default();
        let mut got = Vec::new();
        first.read_new(&file, |e| got.push(e)).unwrap();
        assert_eq!(outputs(&got), vec![1]);
        let mut second = Scanner::restore(first.resume_points());
        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        writeln!(f, "{}", &half[20..]).unwrap();
        writeln!(f, "{}", line("s", "3", 3)).unwrap();
        let mut more = Vec::new();
        second.read_new(&file, |e| more.push(e)).unwrap();
        assert_eq!(
            outputs(&more),
            vec![2, 3],
            "the half line is completed, line 1 is not read again"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
