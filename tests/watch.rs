//! Real FSEvents integration tests for `findside serve`.
//!
//! These run on macOS in CI. They deliberately do not set
//! `FINDSIDE_NO_WATCH`, so the daemon creates actual streams for the
//! throwaway folder.

#![cfg(target_os = "macos")]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

fn unique_path(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "findside-watch-{label}-{}-{nanos}-{serial}",
        std::process::id()
    ))
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = unique_path(label);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Daemon {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
}

impl Daemon {
    fn start(db: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_findside"))
            .arg("--db")
            .arg(db)
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn findside serve");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        writeln!(
            self.stdin,
            "{}",
            json!({"id": id, "method": method, "params": params})
        )
        .unwrap();
        self.stdin.flush().unwrap();
        id
    }

    fn wait(&mut self, id: i64) -> Value {
        loop {
            let mut line = String::new();
            let read = self.stdout.read_line(&mut line).expect("read daemon line");
            assert!(read > 0, "daemon closed stdout");
            let value: Value = serde_json::from_str(&line).unwrap();
            if value["id"] == id && (value.get("result").is_some() || value.get("error").is_some())
            {
                return value;
            }
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.request(method, params);
        self.wait(id)
    }

    fn status_total(&mut self) -> i64 {
        let status = self.call("status", json!({}));
        status["result"]["files"]["total"].as_i64().unwrap_or(-1)
    }

    fn search_count(&mut self, query: &str) -> i64 {
        let result = self.call("search", json!({"query": query, "limit": 20}));
        result["result"]["count"].as_i64().unwrap_or(-1)
    }

    fn wait_for_event_id(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let status = self.call("status", json!({}));
            let saved = status["result"]["folders"]
                .as_array()
                .and_then(|folders| folders.first())
                .and_then(|folder| folder["last_event_id"].as_i64())
                .unwrap_or(0);
            if saved > 0 {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the watcher event id to persist"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn wait_for_search(&mut self, query: &str, expected: i64) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if self.search_count(query) == expected {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {expected} hits for {query:?}"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn wait_for_total(&mut self, expected: i64) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if self.status_total() == expected {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {expected} files (last {})",
                self.status_total()
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn indexes_created_and_deleted_files_without_a_manual_reindex() {
    let dir = TempDir::new("create-delete");
    let db = unique_path("create-delete-db");
    fs::create_dir_all(dir.0.join("nested")).unwrap();
    fs::write(dir.0.join("nested/notes.txt"), "initial note").unwrap();

    let mut daemon = Daemon::start(&db);
    let added = daemon.call(
        "addFolder",
        json!({"folder": dir.0.to_str().unwrap(), "excludePatterns": []}),
    );
    assert!(added["result"]["started"].as_bool().unwrap_or(false));
    daemon.wait_for_total(1);

    let created = dir.0.join("nested/report.md");
    fs::write(&created, "created while the daemon was running").unwrap();
    daemon.wait_for_total(2);

    fs::remove_file(&created).unwrap();
    daemon.wait_for_total(1);

    let _ = fs::remove_file(&db);
}

#[test]
fn findsideignore_changes_trigger_a_full_reconciliation() {
    let dir = TempDir::new("ignore-change");
    let db = unique_path("ignore-change-db");
    fs::write(dir.0.join("keep.txt"), "keep").unwrap();
    fs::write(dir.0.join("skip.txt"), "skip").unwrap();

    let mut daemon = Daemon::start(&db);
    let added = daemon.call(
        "addFolder",
        json!({"folder": dir.0.to_str().unwrap(), "excludePatterns": []}),
    );
    assert!(added["result"]["started"].as_bool().unwrap_or(false));
    daemon.wait_for_total(2);

    fs::write(dir.0.join(".findsideignore"), "skip.txt\n").unwrap();
    daemon.wait_for_total(1);

    let _ = fs::remove_file(&db);
}

#[test]
fn replays_changes_that_happened_while_the_daemon_was_stopped() {
    let dir = TempDir::new("restart-replay");
    let db = unique_path("restart-replay-db");
    fs::write(dir.0.join("notes.txt"), "initial").unwrap();

    {
        let mut daemon = Daemon::start(&db);
        daemon.call(
            "addFolder",
            json!({"folder": dir.0.to_str().unwrap(), "excludePatterns": []}),
        );
        daemon.wait_for_total(1);

        fs::write(dir.0.join("first.md"), "prestartword").unwrap();
        daemon.wait_for_total(2);
        // The stream resumes from this id after the process dies.
        daemon.wait_for_event_id();
    }

    fs::write(dir.0.join("second.md"), "poststopword").unwrap();

    let mut daemon = Daemon::start(&db);
    daemon.wait_for_total(3);
    daemon.wait_for_search("poststopword", 1);

    let _ = fs::remove_file(&db);
}

#[test]
fn edited_and_renamed_text_is_reconciled_in_place() {
    let dir = TempDir::new("edit-rename");
    let db = unique_path("edit-rename-db");
    fs::write(dir.0.join("notes.txt"), "original wording").unwrap();

    let mut daemon = Daemon::start(&db);
    let added = daemon.call(
        "addFolder",
        json!({"folder": dir.0.to_str().unwrap(), "excludePatterns": []}),
    );
    assert!(added["result"]["started"].as_bool().unwrap_or(false));
    daemon.wait_for_search("original", 1);

    fs::write(dir.0.join("notes.txt"), "replacement wording").unwrap();
    daemon.wait_for_search("replacement", 1);
    daemon.wait_for_search("original", 0);

    fs::rename(dir.0.join("notes.txt"), dir.0.join("renamed.txt")).unwrap();
    daemon.wait_for_search("renamed", 1);
    daemon.wait_for_search("notes", 0);

    let status = daemon.call("status", json!({}));
    assert_eq!(status["result"]["files"]["total"], 1);

    let _ = fs::remove_file(&db);
}
