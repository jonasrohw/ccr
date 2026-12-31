//! Incremental reader for the append-only JSONL stores (Claude, Codex).

use chrono::{DateTime, Local, TimeZone};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use crate::index::{Index, Row, stamp};
use crate::session::Session;

const TAIL_BYTES: u64 = 256;

pub fn set_time(s: &mut Session, timestamp: &str) {
    if let Ok(t) = DateTime::parse_from_rfc3339(timestamp) {
        s.last_activity = t.with_timezone(&Local);
    }
}

/// The session in `path`, reading only the bytes added since the index last
/// saw it. `apply` folds one line into the session; a session it leaves
/// without an id is not a session.
pub fn scan(
    index: &Index,
    path: &Path,
    blank: impl Fn() -> Session,
    apply: impl Fn(&mut Session, &[u8]),
) -> Option<Session> {
    let key = path.to_string_lossy();
    // Taken before reading, so lines added meanwhile show up as a change.
    let stamp = stamp(path)?;
    let mut s = match index.get(&key, &stamp) {
        Ok(found) => found.into_iter().next()?,
        Err(old) => {
            let mut file = File::open(path).ok()?;
            let (mut s, mut offset) = old
                .and_then(|row| resume(&mut file, &row))
                .unwrap_or_else(|| (blank(), 0));
            offset = read_from(&mut file, offset, |line| apply(&mut s, line)).ok()?;
            let tail = tail_before(&mut file, offset).unwrap_or_default();
            let found = (!s.id.is_empty()).then_some(s);
            // Without a session there is nothing to continue from.
            let offset = if found.is_some() { offset } else { 0 };
            index.put(&key, stamp, offset, tail, found.as_slice());
            found?
        }
    };
    if s.last_activity == Local.timestamp_opt(0, 0).unwrap() {
        s.last_activity = crate::util::file_mtime(path);
    }
    Some(s)
}

/// Continue `row` if the file still has the same bytes before its offset.
fn resume(file: &mut File, row: &Row) -> Option<(Session, u64)> {
    if row.offset == 0 || tail_before(file, row.offset).ok()? != row.tail {
        return None;
    }
    Some((row.sessions()?.pop()?, row.offset))
}

fn tail_before(file: &mut File, offset: u64) -> std::io::Result<Vec<u8>> {
    let mut buf = vec![0; offset.min(TAIL_BYTES) as usize];
    file.seek(SeekFrom::Start(offset - buf.len() as u64))?;
    file.read_exact(&mut buf)?;
    Ok(buf)
}

/// Feed every line from `offset` on to `f`. Returns where to continue next
/// time: the end, or 0 (start over) if the last line may still be growing.
fn read_from(file: &mut File, offset: u64, mut f: impl FnMut(&[u8])) -> std::io::Result<u64> {
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let (mut end, mut line) = (offset, Vec::new());
    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line)?;
        if n == 0 {
            return Ok(end);
        }
        f(&line);
        if line.last() != Some(&b'\n') {
            return Ok(0);
        }
        end += n as u64;
    }
}

/// Every line of `path`.
pub fn for_each_line(path: &Path, f: impl FnMut(&[u8])) -> std::io::Result<()> {
    read_from(&mut File::open(path)?, 0, f).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Role, Turn};
    use std::cell::Cell;
    use std::path::PathBuf;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn dir(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("ccr-jsonl-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    /// Scan through a freshly opened index; returns the text and lines parsed.
    fn scan_once(d: &Dir) -> (String, usize) {
        let index = Index::open_at(&d.0.join("index.db")).unwrap();
        let path = d.0.join("s.jsonl");
        let parsed = Cell::new(0);
        let s = scan(
            &index,
            &path,
            || Session::new("t", "id".into(), "/x".into(), path.clone()),
            |s, line| {
                parsed.set(parsed.get() + 1);
                let text = String::from_utf8_lossy(line).trim_end().to_string();
                let role = Role::User;
                s.push(Turn { role, text }, true);
            },
        )
        .unwrap();
        index.save().unwrap();
        (s.text, parsed.get())
    }

    #[test]
    fn only_new_lines_are_parsed() {
        let d = dir("append");
        let f = d.0.join("s.jsonl");
        std::fs::write(&f, "one\ntwo\n").unwrap();
        assert_eq!(scan_once(&d), ("one\ntwo".into(), 2));
        assert_eq!(scan_once(&d), ("one\ntwo".into(), 0));
        std::fs::write(&f, "one\ntwo\nthree\n").unwrap();
        assert_eq!(scan_once(&d), ("one\ntwo\nthree".into(), 1));
    }

    #[test]
    fn rewritten_and_shrunk_files_are_read_again() {
        let d = dir("rewrite");
        let f = d.0.join("s.jsonl");
        std::fs::write(&f, "one\ntwo\n").unwrap();
        scan_once(&d);
        std::fs::write(&f, "one\nTWO changed\nthree\n").unwrap();
        assert_eq!(scan_once(&d), ("one\ntwo changed\nthree".into(), 3));
        std::fs::write(&f, "x\n").unwrap();
        assert_eq!(scan_once(&d), ("x".into(), 1));
    }

    #[test]
    fn half_written_last_line_is_not_counted_twice() {
        let d = dir("partial");
        let f = d.0.join("s.jsonl");
        std::fs::write(&f, "one\ntw").unwrap();
        assert_eq!(scan_once(&d), ("one\ntw".into(), 2));
        std::fs::write(&f, "one\ntwo\n").unwrap();
        assert_eq!(scan_once(&d), ("one\ntwo".into(), 2));
    }

    #[test]
    fn deleted_files_leave_the_index() {
        let d = dir("deleted");
        std::fs::write(d.0.join("s.jsonl"), "secret\n").unwrap();
        scan_once(&d);
        // A scan that never asks for the file: it is gone.
        Index::open_at(&d.0.join("index.db"))
            .unwrap()
            .save()
            .unwrap();
        let index = Index::open_at(&d.0.join("index.db")).unwrap();
        let key = d.0.join("s.jsonl");
        assert!(matches!(index.get(&key.to_string_lossy(), ""), Err(None)));
    }
}
