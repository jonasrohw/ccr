use anyhow::{Context, Result};
use memchr::memmem;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use rayon::prelude::*;

use crate::backends::Backend;
use crate::index::Index;
use crate::jsonl;
use crate::session::{Role, Session, Turn, UNKNOWN_CWD};

pub struct CodexBackend;

impl CodexBackend {
    const NAME: &'static str = "codex";

    /// Resolve the Codex `sessions/` directory.
    ///
    /// Precedence:
    /// 1. `CCR_CODEX_DIR` — full path to the `sessions/` dir
    /// 2. `~/.codex/sessions` — default
    fn sessions_dir() -> Result<PathBuf> {
        if let Ok(dir) = std::env::var("CCR_CODEX_DIR") {
            return Ok(PathBuf::from(dir));
        }
        let home = dirs::home_dir().context("no home dir")?;
        Ok(home.join(".codex").join("sessions"))
    }
}

impl Backend for CodexBackend {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn scan(&self, index: &Index) -> Result<Vec<Session>> {
        let root = Self::sessions_dir()?;
        if !root.exists() {
            return Ok(Vec::new());
        }
        let mut files = Vec::new();
        walk_jsonl(&root, &mut files)?;
        // Parallel parse — see claude backend comment on HPC latency.
        let out = files
            .par_iter()
            .filter_map(|p| scan_one(index, p))
            .collect();
        Ok(out)
    }

    fn resume(&self, s: &Session) -> Command {
        let mut cmd = Command::new("codex");
        cmd.arg("resume").arg(&s.id).current_dir(&s.cwd);
        cmd
    }

    fn open_with_prompt(&self, cwd: &Path, prompt: &str) -> Command {
        let mut cmd = Command::new("codex");
        cmd.arg(prompt).current_dir(cwd);
        cmd
    }

    fn all_turns_at(&self, origin: &Path) -> Result<Vec<Turn>> {
        let mut turns = Vec::new();
        jsonl::for_each_line(origin, |line| turns.extend(turn(line)))
            .with_context(|| format!("read {}", origin.display()))?;
        Ok(turns)
    }
}

fn walk_jsonl(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        if entry.file_type()?.is_dir() {
            walk_jsonl(&p, out)?;
        } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            out.push(p);
        }
    }
    Ok(())
}

fn scan_one(index: &Index, path: &Path) -> Option<Session> {
    jsonl::scan(index, path, || blank(path), apply)
}

/// The id stays empty until the `session_meta` record supplies it.
fn blank(path: &Path) -> Session {
    Session::new(
        CodexBackend::NAME,
        String::new(),
        UNKNOWN_CWD.into(),
        path.into(),
    )
}

/// Fold one record into the session.
fn apply(s: &mut Session, line: &[u8]) {
    if let Some(t) = timestamp(line) {
        jsonl::set_time(s, t);
    }
    // Only the first `session_meta` describes this file: a forked session
    // repeats its parent's afterwards.
    if s.id.is_empty()
        && memmem::find(line, b"\"session_meta\"").is_some()
        && let Ok(v) = serde_json::from_slice::<Value>(line)
        && v["type"] == "session_meta"
        && let Some(id) = v["payload"]["id"].as_str()
    {
        s.id = id.into();
        if let Some(cwd) = v["payload"]["cwd"].as_str() {
            s.cwd = cwd.into();
        }
    }
    if let Some(turn) = turn(line) {
        s.push(turn, true);
    }
}

/// Codex starts every record with its timestamp, so there is no need to parse
/// the (often huge) rest of the line for it.
fn timestamp(line: &[u8]) -> Option<&str> {
    const KEY: &[u8] = b"\"timestamp\":\"";
    let head = &line[..line.len().min(256)];
    let rest = &head[memmem::find(head, KEY)? + KEY.len()..];
    std::str::from_utf8(&rest[..memchr::memchr(b'"', rest)?]).ok()
}

fn turn(line: &[u8]) -> Option<Turn> {
    // Nearly all of a rollout is tool output. Quotes inside JSON strings are
    // escaped, so this finds only a real "message" value, without parsing.
    memmem::find(line, b"\"message\"")?;
    let v: Value = serde_json::from_slice(line).ok()?;
    let payload = &v["payload"];
    if v["type"] != "response_item" || payload["type"] != "message" {
        return None;
    }
    let role = Role::parse(payload["role"].as_str()?)?;
    let text = extract_codex_text(&payload["content"]);
    (!text.trim().is_empty() && !is_system_prefix(&text)).then_some(Turn { role, text })
}

fn extract_codex_text(content: &Value) -> String {
    let Value::Array(arr) = content else {
        return String::new();
    };
    arr.iter()
        .filter_map(|c| match c.get("type").and_then(|t| t.as_str()) {
            Some("input_text") | Some("output_text") | Some("text") => {
                c.get("text").and_then(|t| t.as_str()).map(String::from)
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_system_prefix(text: &str) -> bool {
    text.starts_with("<environment_context>") || text.starts_with("<permissions instructions>")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(jsonl: &str) -> Option<Session> {
        let mut s = blank(Path::new("<test>"));
        jsonl.lines().for_each(|l| apply(&mut s, l.as_bytes()));
        (!s.id.is_empty()).then_some(s)
    }

    #[test]
    fn forked_session_keeps_its_own_id() {
        let jsonl = r#"{"timestamp":"2026-04-01T19:28:35Z","type":"session_meta","payload":{"id":"fork","cwd":"/a"}}
{"timestamp":"2026-04-01T19:28:36Z","type":"session_meta","payload":{"id":"parent","cwd":"/b"}}
{"timestamp":"2026-04-01T19:28:40Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hello"}]}}
"#;
        let s = parse(jsonl).expect("session");
        assert_eq!((s.id.as_str(), s.cwd.to_str()), ("fork", Some("/a")));
        assert_eq!(s.last_activity.timestamp(), 1775071720);
    }

    #[test]
    fn open_with_prompt_passes_prompt_positionally() {
        let cmd = CodexBackend.open_with_prompt(Path::new("/proj"), "continue this");
        assert_eq!(cmd.get_program(), "codex");
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), vec!["continue this"]);
        assert_eq!(cmd.get_current_dir(), Some(Path::new("/proj")));
    }

    #[test]
    fn extracts_session_id_and_cwd_from_meta() {
        let jsonl = r#"{"type":"session_meta","timestamp":"2026-04-01T19:28:35.898Z","payload":{"id":"abc-123","cwd":"/my/proj","timestamp":"2026-04-01T19:28:35.898Z"}}
{"type":"response_item","timestamp":"2026-04-01T19:28:40Z","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hello"}]}}
"#;
        let s = parse(jsonl).expect("session");
        assert_eq!(s.id, "abc-123");
        assert_eq!(s.cwd, PathBuf::from("/my/proj"));
        assert_eq!(s.title, "hello");
        assert_eq!(s.backend, "codex");
    }

    #[test]
    fn skips_environment_and_permissions_blocks() {
        let jsonl = r#"{"type":"session_meta","timestamp":"2026-04-01T19:28:35.898Z","payload":{"id":"abc","cwd":"/x"}}
{"type":"response_item","timestamp":"2026-04-01T19:28:40Z","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>cwd=/x</environment_context>"}]}}
{"type":"response_item","timestamp":"2026-04-01T19:28:41Z","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"real question"}]}}
"#;
        let s = parse(jsonl).expect("session");
        assert_eq!(s.title, "real question");
    }

    #[test]
    fn no_meta_means_no_session() {
        let jsonl = r#"{"type":"response_item","timestamp":"2026-04-01T19:28:40Z","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]}}
"#;
        assert!(parse(jsonl).is_none());
    }

    #[test]
    fn developer_role_is_skipped() {
        let jsonl = r#"{"type":"session_meta","timestamp":"2026-04-01T19:28:35.898Z","payload":{"id":"abc","cwd":"/x"}}
{"type":"response_item","timestamp":"2026-04-01T19:28:40Z","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"system prompt"}]}}
{"type":"response_item","timestamp":"2026-04-01T19:28:41Z","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"actual"}]}}
"#;
        let s = parse(jsonl).expect("session");
        assert_eq!(s.title, "actual");
        assert_eq!(s.message_count, 1);
    }
}
