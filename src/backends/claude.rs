use anyhow::{Context, Result};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use rayon::prelude::*;

use crate::backends::Backend;
use crate::index::Index;
use crate::jsonl;
use crate::session::{Role, Session, Turn, UNKNOWN_CWD};

pub struct ClaudeBackend;

impl ClaudeBackend {
    const NAME: &'static str = "claude";

    /// Resolve the Claude Code `projects/` directory.
    /// Precedence: `CCR_CLAUDE_DIR` > `CLAUDE_CONFIG_DIR` + `/projects` > `~/.claude/projects`.
    fn projects_dir() -> Result<PathBuf> {
        if let Ok(dir) = std::env::var("CCR_CLAUDE_DIR") {
            return Ok(PathBuf::from(dir));
        }
        if let Ok(config) = std::env::var("CLAUDE_CONFIG_DIR") {
            return Ok(PathBuf::from(config).join("projects"));
        }
        let home = dirs::home_dir().context("no home dir")?;
        Ok(home.join(".claude").join("projects"))
    }
}

impl Backend for ClaudeBackend {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn scan(&self, index: &Index) -> Result<Vec<Session>> {
        let root = Self::projects_dir()?;
        if !root.exists() {
            return Ok(Vec::new());
        }
        let mut files = Vec::new();
        for entry in fs::read_dir(&root).with_context(|| format!("read_dir {}", root.display()))? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            for f in fs::read_dir(entry.path())? {
                let f = f?;
                let p = f.path();
                if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                    continue;
                }
                files.push(p);
            }
        }
        // Parallel parse — dominates on NFS / shared filesystems where
        // per-file latency is the bottleneck (HPC home dirs, etc.).
        let out = files
            .par_iter()
            .filter_map(|p| scan_one(index, p))
            .collect();
        Ok(out)
    }

    fn resume(&self, s: &Session) -> Command {
        let mut cmd = Command::new("claude");
        cmd.arg("--resume").arg(&s.id).current_dir(&s.cwd);
        cmd
    }

    fn open_with_prompt(&self, cwd: &Path, prompt: &str) -> Command {
        let mut cmd = Command::new("claude");
        cmd.arg(prompt).current_dir(cwd);
        cmd
    }

    fn all_turns_at(&self, origin: &Path) -> Result<Vec<Turn>> {
        let mut turns = Vec::new();
        jsonl::for_each_line(origin, |line| {
            turns.extend(serde_json::from_slice(line).ok().and_then(|v| turn(&v)));
        })
        .with_context(|| format!("read {}", origin.display()))?;
        Ok(turns)
    }
}

fn scan_one(index: &Index, path: &Path) -> Option<Session> {
    let id = path.file_stem()?.to_str()?;
    jsonl::scan(index, path, || blank(id, path), apply)
}

fn blank(id: &str, path: &Path) -> Session {
    Session::new(
        ClaudeBackend::NAME,
        id.into(),
        UNKNOWN_CWD.into(),
        path.into(),
    )
}

/// Fold one record into the session.
fn apply(s: &mut Session, line: &[u8]) {
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    // The first cwd is where the session was launched. `claude --resume` only
    // looks in the store slot of the directory it runs in, so later ones
    // (after a `cd`) must not replace it.
    if s.cwd.as_os_str() == UNKNOWN_CWD
        && let Some(cwd) = v["cwd"].as_str()
    {
        s.cwd = cwd.into();
    }
    if let Some(t) = v["timestamp"].as_str() {
        jsonl::set_time(s, t);
    }
    if let Some(turn) = turn(&v) {
        s.push(turn, v["isMeta"] != true && v["isCompactSummary"] != true);
    }
}

fn turn(v: &Value) -> Option<Turn> {
    let role = Role::parse(v["type"].as_str()?)?;
    let text = extract_text(&v["message"]["content"]);
    (!text.trim().is_empty()).then_some(Turn { role, text })
}

fn extract_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.to_string(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|c| {
                if c.get("type").and_then(|t| t.as_str()) == Some("text") {
                    c.get("text").and_then(|t| t.as_str()).map(String::from)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::PREVIEW_TURNS;

    fn parse(jsonl: &str) -> Session {
        let mut s = blank("abc-123", Path::new("<test>"));
        jsonl.lines().for_each(|l| apply(&mut s, l.as_bytes()));
        s
    }

    #[test]
    fn last_user_message_becomes_title() {
        let jsonl = r#"{"type":"user","cwd":"/home/me/proj","timestamp":"2026-04-19T10:00:00Z","message":{"content":"hello world"}}
{"type":"assistant","timestamp":"2026-04-19T10:00:01Z","message":{"content":"hi back"}}
{"type":"user","cwd":"/home/me/proj","timestamp":"2026-04-19T10:00:02Z","message":{"content":"follow up question"}}
"#;
        let s = parse(jsonl);
        assert_eq!(s.id, "abc-123");
        assert_eq!(s.backend, "claude");
        assert_eq!(s.cwd, PathBuf::from("/home/me/proj"));
        assert_eq!(s.title, "follow up question");
        assert_eq!(s.message_count, 3);
        assert_eq!(s.preview.len(), 3);
        assert_eq!(s.preview[0].role, Role::User);
        assert_eq!(s.preview[1].role, Role::Assistant);
        assert_eq!(s.preview[2].role, Role::User);
    }

    #[test]
    fn empty_content_is_skipped_for_title() {
        let jsonl = r#"{"type":"user","cwd":"/x","timestamp":"2026-04-19T10:00:00Z","message":{"content":""}}
{"type":"user","cwd":"/x","timestamp":"2026-04-19T10:00:01Z","message":{"content":"real"}}
"#;
        let s = parse(jsonl);
        assert_eq!(s.title, "real");
        assert_eq!(s.message_count, 1);
    }

    #[test]
    fn array_content_extracts_text_parts() {
        let jsonl = r#"{"type":"user","cwd":"/x","timestamp":"2026-04-19T10:00:00Z","message":{"content":[{"type":"text","text":"hi there"},{"type":"image","source":"..."}]}}
"#;
        let s = parse(jsonl);
        assert_eq!(s.title, "hi there");
    }

    #[test]
    fn no_user_messages_gives_placeholder_title() {
        let jsonl = r#"{"type":"permission-mode","sessionId":"x"}
{"type":"file-history-snapshot"}
"#;
        let s = parse(jsonl);
        assert_eq!(s.title, "(no user message)");
        assert_eq!(s.message_count, 0);
    }

    #[test]
    fn malformed_lines_do_not_abort_parse() {
        let jsonl = "not json\n\n{\"type\":\"user\",\"cwd\":\"/x\",\"timestamp\":\"2026-04-19T10:00:00Z\",\"message\":{\"content\":\"ok\"}}\n";
        let s = parse(jsonl);
        assert_eq!(s.title, "ok");
        assert_eq!(s.message_count, 1);
    }

    #[test]
    fn long_title_is_truncated() {
        let long = "x".repeat(200);
        let jsonl = format!(
            r#"{{"type":"user","cwd":"/x","timestamp":"2026-04-19T10:00:00Z","message":{{"content":"{long}"}}}}
"#
        );
        let s = parse(&jsonl);
        assert!(s.title.chars().count() <= crate::session::TITLE_MAX + 1);
        assert!(s.title.ends_with('…'));
    }

    #[test]
    fn cwd_comes_from_first_record_that_has_it() {
        let jsonl = r#"{"type":"permission-mode","sessionId":"x"}
{"type":"user","cwd":"/first","timestamp":"2026-04-19T10:00:00Z","message":{"content":"hi"}}
{"type":"user","cwd":"/second","timestamp":"2026-04-19T10:00:01Z","message":{"content":"hey"}}
"#;
        let s = parse(jsonl);
        assert_eq!(s.cwd, PathBuf::from("/first"));
    }

    #[test]
    fn preview_is_capped_at_last_preview_turns() {
        let mut jsonl = String::new();
        for i in 0..20 {
            jsonl.push_str(&format!(
                r#"{{"type":"user","cwd":"/x","timestamp":"2026-04-19T10:00:00Z","message":{{"content":"msg {i}"}}}}
"#
            ));
        }
        let s = parse(&jsonl);
        assert_eq!(s.message_count, 20);
        assert_eq!(s.preview.len(), PREVIEW_TURNS);
        assert_eq!(s.preview.last().unwrap().text, "msg 19");
    }

    #[test]
    fn scan_searches_and_counts_the_whole_file() {
        let path = std::env::temp_dir().join(format!("ccr-claude-{}.jsonl", std::process::id()));
        let mut jsonl = String::new();
        for i in 0..2_000 {
            let pad = "padding ".repeat(20);
            jsonl.push_str(&format!(
                r#"{{"type":"user","cwd":"/p","timestamp":"2026-04-19T10:00:00Z","message":{{"content":"needle{i}x {pad}"}}}}"#
            ));
            jsonl.push('\n');
        }
        fs::write(&path, jsonl).unwrap();
        let s = scan_one(&Index::default(), &path).expect("session");
        assert_eq!(s.message_count, 2_000);
        for i in 0..2_000 {
            assert!(s.text.contains(&format!("needle{i}x")));
        }
        assert_eq!(ClaudeBackend.all_turns(&s).unwrap().len(), 2_000);
        fs::remove_file(&path).ok();
    }

    #[test]
    fn resume_runs_from_launch_cwd_not_latest_cwd() {
        let s = parse(
            r#"{"type":"user","cwd":"/launch/root","timestamp":"2026-04-19T10:00:00Z","message":{"content":"start"}}
{"type":"user","cwd":"/launch/root/sub","timestamp":"2026-04-19T10:00:01Z","message":{"content":"later"}}
"#,
        );
        assert_eq!(
            ClaudeBackend.resume(&s).get_current_dir(),
            Some(Path::new("/launch/root"))
        );
    }

    #[test]
    fn meta_records_are_not_prompts() {
        let s = parse(
            r#"{"type":"user","isMeta":true,"cwd":"/x","message":{"content":"Base directory for this skill"}}
{"type":"user","cwd":"/x","message":{"content":"real"}}
{"type":"user","isCompactSummary":true,"cwd":"/x","message":{"content":"This session is being continued"}}
"#,
        );
        assert_eq!(
            (s.first_prompt.as_str(), s.title.as_str()),
            ("real", "real")
        );
        assert_eq!(s.message_count, 3);
    }

    #[test]
    fn open_with_prompt_passes_prompt_positionally() {
        let cmd = ClaudeBackend.open_with_prompt(Path::new("/proj"), "continue this");
        assert_eq!(cmd.get_program(), "claude");
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), vec!["continue this"]);
        assert_eq!(cmd.get_current_dir(), Some(Path::new("/proj")));
    }
}
