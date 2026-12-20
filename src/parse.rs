//! One transcript line -> what the monitor cares about. Only `assistant` lines (they carry the
//! token usage) and `custom-title` lines (the session's name) are looked at; every other line
//! is skipped with a cheap byte search before any JSON is parsed.

use crate::usage::Tokens;
use serde::Deserialize;

#[derive(Debug, PartialEq)]
pub enum Event {
    Message(Message),
    Title { session: String, title: String },
}

#[derive(Debug, PartialEq)]
pub struct Message {
    pub session: String,
    pub id: String,
    pub model: String,
    pub ts: i64,
    pub tokens: Tokens,
    pub fast: bool,
    pub cwd: Option<String>,
}

const ASSISTANT_MARK: &[u8] = b"\"type\":\"assistant\"";
const TITLE_MARK: &[u8] = b"\"type\":\"custom-title\"";

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "sessionId")]
    session: Option<String>,
    cwd: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "customTitle")]
    title: Option<String>,
    message: Option<Body>,
}

#[derive(Deserialize)]
struct Body {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    cache_creation: Option<CacheSplit>,
    speed: Option<String>,
}

#[derive(Deserialize)]
struct CacheSplit {
    #[serde(default)]
    ephemeral_5m_input_tokens: u64,
    #[serde(default)]
    ephemeral_1h_input_tokens: u64,
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    memchr::memmem::find(haystack, needle).is_some()
}

pub fn parse_line(line: &[u8]) -> Option<Event> {
    let is_message = contains(line, ASSISTANT_MARK);
    if !is_message && !contains(line, TITLE_MARK) {
        return None;
    }
    let parsed: Line = serde_json::from_slice(line).ok()?;
    let session = parsed.session.filter(|s| !s.is_empty())?;
    match (parsed.kind.as_str(), is_message) {
        ("custom-title", _) => {
            let title = parsed.title?.trim().to_string();
            (!title.is_empty()).then_some(Event::Title { session, title })
        }
        ("assistant", true) => {
            let body = parsed.message?;
            let model = body.model.filter(|m| !m.starts_with('<'))?;
            let usage = body.usage?;
            let (w5, w1) = match &usage.cache_creation {
                Some(split)
                    if split.ephemeral_5m_input_tokens + split.ephemeral_1h_input_tokens > 0 =>
                {
                    (
                        split.ephemeral_5m_input_tokens,
                        split.ephemeral_1h_input_tokens,
                    )
                }
                _ => (usage.cache_creation_input_tokens, 0),
            };
            let tokens = Tokens {
                input: usage.input_tokens,
                output: usage.output_tokens,
                cache_read: usage.cache_read_input_tokens,
                cache_write_5m: w5,
                cache_write_1h: w1,
            };
            if tokens == Tokens::default() {
                return None;
            }
            let ts = chrono::DateTime::parse_from_rfc3339(&parsed.timestamp?)
                .ok()?
                .timestamp();
            Some(Event::Message(Message {
                session,
                id: body.id.unwrap_or_default(),
                model,
                ts,
                tokens,
                fast: usage.speed.as_deref() == Some("fast"),
                cwd: parsed.cwd,
            }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASSISTANT: &str = r#"{"type":"assistant","sessionId":"s1","cwd":"C:\\Users\\dev\\proj","timestamp":"2026-12-20T16:19:29.129Z","message":{"id":"msg_1","model":"claude-opus-5-5","usage":{"input_tokens":2,"cache_creation_input_tokens":7913,"cache_read_input_tokens":294686,"output_tokens":864,"cache_creation":{"ephemeral_1h_input_tokens":7000,"ephemeral_5m_input_tokens":913},"speed":"standard"}}}"#;

    fn message(line: &str) -> Message {
        match parse_line(line.as_bytes()) {
            Some(Event::Message(m)) => m,
            other => panic!("expected a message, got {other:?}"),
        }
    }

    #[test]
    fn reads_usage_model_session_and_time_of_an_assistant_line() {
        let m = message(ASSISTANT);
        assert_eq!(m.session, "s1");
        assert_eq!(m.id, "msg_1");
        assert_eq!(m.model, "claude-opus-5-5");
        assert_eq!(m.ts, 1_797_783_569);
        assert_eq!(
            m.tokens,
            Tokens {
                input: 2,
                output: 864,
                cache_read: 294_686,
                cache_write_5m: 913,
                cache_write_1h: 7000
            }
        );
        assert!(!m.fast);
        assert_eq!(m.cwd.as_deref(), Some(r"C:\Users\dev\proj"));
    }

    #[test]
    fn a_cache_write_without_lifetime_split_counts_as_five_minutes() {
        let line = ASSISTANT.replace(r#","cache_creation":{"ephemeral_1h_input_tokens":7000,"ephemeral_5m_input_tokens":913}"#, "");
        let m = message(&line);
        assert_eq!(
            (m.tokens.cache_write_5m, m.tokens.cache_write_1h),
            (7913, 0)
        );
    }

    #[test]
    fn fast_speed_is_detected() {
        assert!(message(&ASSISTANT.replace("standard", "fast")).fast);
    }

    #[test]
    fn a_custom_title_line_names_the_session() {
        let line =
            r#"{"type":"custom-title","customTitle":"Edit the demo video","sessionId":"s9"}"#;
        assert_eq!(
            parse_line(line.as_bytes()),
            Some(Event::Title {
                session: "s9".into(),
                title: "Edit the demo video".into()
            })
        );
    }

    #[test]
    fn other_lines_and_broken_json_are_skipped() {
        assert_eq!(parse_line(br#"{"type":"user","sessionId":"s1"}"#), None);
        assert_eq!(parse_line(b"{\"type\":\"assistant\",\"sessionId\":"), None);
        assert_eq!(parse_line(b""), None);
    }

    #[test]
    fn synthetic_and_empty_usage_messages_are_skipped() {
        let synth = ASSISTANT.replace("claude-opus-5-5", "<synthetic>");
        assert_eq!(parse_line(synth.as_bytes()), None);
        let empty = r#"{"type":"assistant","sessionId":"s1","timestamp":"2026-12-20T16:19:29Z","message":{"id":"m","model":"claude-opus-5-5","usage":{"input_tokens":0,"output_tokens":0}}}"#;
        assert_eq!(parse_line(empty.as_bytes()), None);
    }

    #[test]
    fn text_that_only_mentions_the_type_is_not_confused_with_a_real_line() {
        let line = r#"{"type":"user","message":{"content":"the {\"type\":\"assistant\"} line"}}"#;
        assert_eq!(parse_line(line.as_bytes()), None);
    }
}
