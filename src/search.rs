//! Keyword search over the full text of every session.
//!
//! A table of which sessions contain which (hashed) three-byte sequences rules
//! out almost all of them; only the rest is searched for the actual keywords.

use memchr::memmem::Finder;
use rayon::prelude::*;
use std::collections::HashMap;

use crate::session::Session;

const SLOTS: usize = 1 << 16;

fn slot(gram: &[u8]) -> usize {
    let n = u32::from_le_bytes([gram[0], gram[1], gram[2], 0]);
    (n.wrapping_mul(0x9E37_79B1) >> 16) as usize
}

/// 64 sessions: bit `i` of `slots[h]` is set if session `i` has a sequence
/// that hashes to `h`.
struct Block<'a> {
    sessions: &'a [Session],
    /// Lowercase title, directory and tool of each session.
    meta: Vec<String>,
    slots: Vec<u64>,
}

pub struct Searcher<'a> {
    blocks: Vec<Block<'a>>,
    /// Lowercase nicknames by session id.
    nicknames: HashMap<String, String>,
}

impl<'a> Searcher<'a> {
    pub fn new(sessions: &'a [Session], nicknames: &HashMap<String, String>) -> Self {
        let blocks = sessions
            .par_chunks(64)
            .map(|sessions| {
                let mut slots = vec![0u64; SLOTS];
                let mut meta = Vec::with_capacity(sessions.len());
                for (i, s) in sessions.iter().enumerate() {
                    let m = format!("{}\n{}\n{}", s.title, s.cwd.display(), s.backend);
                    let m = m.to_lowercase();
                    for text in [&m, &s.text] {
                        for gram in text.as_bytes().windows(3) {
                            slots[slot(gram)] |= 1 << i;
                        }
                    }
                    meta.push(m);
                }
                Block {
                    sessions,
                    meta,
                    slots,
                }
            })
            .collect();
        let mut searcher = Self {
            blocks,
            nicknames: HashMap::new(),
        };
        searcher.set_nicknames(nicknames);
        searcher
    }

    pub fn set_nicknames(&mut self, nicknames: &HashMap<String, String>) {
        self.nicknames = nicknames
            .iter()
            .map(|(id, name)| (id.clone(), name.to_lowercase()))
            .collect();
    }

    /// Sessions, in their original order, that contain EVERY space-separated
    /// keyword of `query` somewhere: conversation, title, directory, tool or
    /// nickname. Case-insensitive.
    pub fn search(&self, query: &str) -> Vec<&'a Session> {
        let query = query.to_lowercase();
        let keywords: Vec<Finder> = query.split_whitespace().map(Finder::new).collect();
        let mut out = Vec::new();
        for b in &self.blocks {
            let mut candidates = u64::MAX >> (64 - b.sessions.len());
            for k in &keywords {
                for gram in k.needle().windows(3) {
                    candidates &= b.slots[slot(gram)];
                }
            }
            // The table does not know nicknames, so named sessions always count.
            if !self.nicknames.is_empty() {
                for (i, s) in b.sessions.iter().enumerate() {
                    candidates |= u64::from(self.nicknames.contains_key(&s.id)) << i;
                }
            }
            while candidates != 0 {
                let i = candidates.trailing_zeros() as usize;
                candidates &= candidates - 1;
                let s = &b.sessions[i];
                let nick = self.nicknames.get(&s.id);
                if keywords.iter().all(|k| {
                    k.find(b.meta[i].as_bytes()).is_some()
                        || k.find(s.text.as_bytes()).is_some()
                        || nick.is_some_and(|n| k.find(n.as_bytes()).is_some())
                }) {
                    out.push(s);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Role, Turn};

    fn sess(id: &str, title: &str, cwd: &str, backend: &'static str, text: &str) -> Session {
        let mut s = Session::new(backend, id.into(), cwd.into(), "<test>".into());
        let turn = Turn {
            role: Role::Assistant,
            text: text.into(),
        };
        s.push(turn, true);
        s.title = title.into();
        s
    }

    fn found(sessions: &[Session], nicks: &[(&str, &str)], query: &str) -> Vec<String> {
        let nicks = nicks.iter().map(|(k, v)| (k.to_string(), v.to_string()));
        let searcher = Searcher::new(sessions, &nicks.collect());
        let found = searcher.search(query);
        found.iter().map(|s| s.id.clone()).collect()
    }

    #[test]
    fn every_keyword_must_match_in_any_field() {
        let s = [
            sess("a", "Panic Hotfix", "/home/me/proj", "claude", "race on X"),
            sess("b", "other", "/home/me/web", "codex", "PANIC in ÜBER"),
        ];
        for (query, ids) in [
            ("", vec!["a", "b"]),
            ("   ", vec!["a", "b"]),
            ("panic", vec!["a", "b"]),
            ("HOTFIX panic", vec!["a"]),
            ("claude proj race", vec!["a"]),
            ("codex proj", vec![]),
            ("claud", vec!["a"]),
            ("über", vec!["b"]),
            ("x", vec!["a", "b"]),
            ("me", vec!["a", "b"]),
            ("missing", vec![]),
        ] {
            assert_eq!(found(&s, &[], query), ids, "{query:?}");
        }
    }

    #[test]
    fn nicknames_match_together_with_other_fields() {
        let s = [
            sess("a", "t", "/x", "claude", "hello"),
            sess("b", "t", "/x", "codex", "hello"),
        ];
        let nicks = [("a", "Submission prep")];
        assert_eq!(found(&s, &nicks, "submission"), ["a"]);
        assert_eq!(found(&s, &nicks, "claude SUBMISSION hello"), ["a"]);
        assert!(found(&s, &nicks, "submission codex").is_empty());
        assert_eq!(found(&s, &nicks, "hello"), ["a", "b"]);
    }

    #[test]
    fn more_than_one_block_keeps_order() {
        let s: Vec<Session> = (0..200)
            .map(|i| sess(&i.to_string(), "t", "/x", "claude", &format!("needle{i}x")))
            .collect();
        for i in [0, 63, 64, 127, 128, 199] {
            assert_eq!(found(&s, &[], &format!("needle{i}x")), [i.to_string()]);
        }
        let all: Vec<String> = (0..200).map(|i| i.to_string()).collect();
        assert_eq!(found(&s, &[], "needle"), all);
        assert!(found(&[], &[], "x").is_empty());
    }

    /// Searches this machine's own sessions for every prompt saved in them and
    /// for phrases from all over each conversation, and checks the results:
    /// `cargo test --release bench_search -- --ignored --nocapture`
    #[test]
    #[ignore = "reads the real session stores"]
    fn bench_search() {
        use crate::backends::{all, by_name, scan_all};
        use std::time::Instant;

        fn report(label: &str, mut ms: Vec<f64>) {
            ms.sort_by(f64::total_cmp);
            let at = |p: f64| ms[((ms.len() - 1) as f64 * p) as usize];
            let (p50, p99, max) = (at(0.5), at(0.99), at(1.0));
            let n = ms.len();
            println!("{label:<22} n={n:<6} p50 {p50:.4}  p99 {p99:.4}  max {max:.4} ms");
        }
        let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
        let backends = all();
        let mut scans = Vec::new();
        let mut builds = Vec::new();
        for _ in 0..20 {
            let t = Instant::now();
            let sessions = scan_all(&backends);
            scans.push(ms(t));
            let t = Instant::now();
            std::hint::black_box(Searcher::new(&sessions, &HashMap::new()));
            builds.push(ms(t));
        }
        report("load all sessions", scans);
        report("build search table", builds);

        let sessions = scan_all(&backends);
        let searcher = Searcher::new(&sessions, &HashMap::new());
        let phrase = |text: &str, skip: usize| {
            let words: Vec<&str> = text.split_whitespace().skip(skip).take(6).collect();
            words.join(" ")
        };
        let mut queries = Vec::new();
        for s in &sessions {
            let turns = by_name(&backends, s.backend).unwrap().all_turns(s).unwrap();
            for t in turns.iter().filter(|t| t.role == Role::User) {
                queries.push(("saved prompts", Some(s), phrase(&t.text, 0)));
            }
            let text: Vec<&str> = turns.iter().map(|t| t.text.as_str()).collect();
            let text = text.join("\n");
            let words = text.split_whitespace().count();
            for tenth in 1..10 {
                queries.push(("deep phrases", Some(s), phrase(&text, words * tenth / 10)));
            }
        }
        for (file, field) in [
            (".claude/history.jsonl", "display"),
            (".codex/history.jsonl", "text"),
        ] {
            let path = dirs::home_dir().unwrap().join(file);
            for line in std::fs::read_to_string(path).unwrap_or_default().lines() {
                let v: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
                if let Some(text) = v[field].as_str() {
                    queries.push(("prompt history", None, phrase(text, 0)));
                }
            }
        }

        let mut missing = 0;
        for kind in ["saved prompts", "deep phrases", "prompt history"] {
            let mut times = Vec::new();
            for (_, source, query) in queries.iter().filter(|q| q.0 == kind) {
                let t = Instant::now();
                let found = searcher.search(query);
                times.push(ms(t));
                missing +=
                    usize::from(source.is_some_and(|s| !found.iter().any(|f| std::ptr::eq(*f, s))));
            }
            report(kind, times);
        }
        let mut times = Vec::new();
        for (_, _, query) in queries.iter().step_by(40) {
            for (at, c) in query.char_indices() {
                let t = Instant::now();
                std::hint::black_box(searcher.search(&query[..at + c.len_utf8()]));
                times.push(ms(t));
            }
        }
        report("each typed character", times);
        assert_eq!(
            missing, 0,
            "queries that did not find the session they came from"
        );
    }
}
