//! End-to-end contracts for `findside serve`.
//!
//! These spawn the real binary against a throwaway database so the NDJSON
//! request/event shapes exercised here are the same ones the GUI consumes.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

fn unique_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "findside-serve-{label}-{}-{nanos}-{serial}",
        std::process::id()
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        Self(unique_dir(label))
    }

    fn path(&self) -> &Path {
        &self.0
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
            .env("FINDSIDE_NO_WATCH", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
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

    fn send(&mut self, id: i64, method: &str, params: Value) {
        let request = json!({"id": id, "method": method, "params": params});
        writeln!(self.stdin, "{request}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send(id, method, params);
        id
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        let read = self.stdout.read_line(&mut line).expect("read daemon line");
        assert!(read > 0, "daemon closed stdout");
        serde_json::from_str(&line).expect("daemon emitted valid JSON")
    }

    /// Read until the terminal `result`/`error` for `id`, returning every
    /// intermediate line (events included).
    fn wait(&mut self, id: i64) -> (Vec<Value>, Value) {
        let mut lines = Vec::new();
        loop {
            let line = self.read();
            assert_eq!(line["id"], id, "unexpected response: {line}");
            if line.get("result").is_some() || line.get("error").is_some() {
                return (lines, line);
            }
            lines.push(line);
        }
    }

    fn ping(&mut self) -> bool {
        let id = self.request("ping", json!({}));
        let (_, result) = self.wait(id);
        result["result"] == "pong"
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn write_text(folder: &Path, name: &str, text: &str) {
    fs::write(folder.join(name), text).unwrap();
}

#[test]
fn index_search_reindex_and_remove_round_trip() {
    let temp = TempDir::new("roundtrip");
    let folder = temp.path().join("documents");
    fs::create_dir_all(&folder).unwrap();
    write_text(&folder, "invoice.txt", "alpha invoice paid");
    write_text(&folder, "notes.txt", "beta notes");

    let mut daemon = Daemon::start(&temp.path().join("index.sqlite"));
    assert!(daemon.ping());

    let id = daemon.request(
        "indexFolder",
        json!({"folder": folder, "allowNetwork": false, "skipProblems": false}),
    );
    let (events, result) = daemon.wait(id);
    assert!(result.get("error").is_none(), "index failed: {result}");
    assert_eq!(result["result"]["indexed"], 2);

    let kinds: Vec<&str> = events
        .iter()
        .filter_map(|line| line.get("event").and_then(Value::as_str))
        .collect();
    assert!(kinds.contains(&"start"), "missing start: {events:?}");
    assert!(
        kinds.contains(&"discovered"),
        "missing discovered: {events:?}"
    );
    assert!(kinds.contains(&"file"), "missing file: {events:?}");
    assert!(kinds.contains(&"done"), "missing done: {events:?}");

    let id = daemon.request("status", json!({}));
    let (_, status) = daemon.wait(id);
    assert_eq!(status["result"]["folders"].as_array().unwrap().len(), 1);
    assert_eq!(status["result"]["files"]["total"], 2);

    let id = daemon.request(
        "search",
        json!({
            "query": "alpha",
            "limit": 20,
            "prefixLast": true,
            "excludePatterns": ["*.log"],
        }),
    );
    let (_, search) = daemon.wait(id);
    assert_eq!(search["result"]["count"], 1, "search: {search}");
    assert_eq!(search["result"]["results"][0]["name"], "invoice.txt");
    assert!(
        search["result"]["results"][0]
            .get("source_location")
            .is_some(),
        "source_location key must always be present: {search}"
    );
    assert!(
        search["result"]["results"][0]["source_location"].is_null(),
        "plain text has no finer-grained location: {search}"
    );

    // Incremental reindex: nothing changed and no force was requested.
    let id = daemon.request(
        "indexFolder",
        json!({"folder": folder, "allowNetwork": false, "skipProblems": true}),
    );
    let (_, reindex) = daemon.wait(id);
    assert_eq!(reindex["result"]["indexed"], 0);
    assert_eq!(reindex["result"]["unchanged"], 2);

    // Removing deletes index rows only; the source files stay put.
    let id = daemon.request("removeFolder", json!({"folder": folder}));
    let (_, removed) = daemon.wait(id);
    assert_eq!(removed["result"]["removed"], true);
    assert_eq!(removed["result"]["files"], 2);
    assert!(folder.join("invoice.txt").exists());
    assert!(folder.join("notes.txt").exists());

    let id = daemon.request("status", json!({}));
    let (_, status) = daemon.wait(id);
    assert!(status["result"]["folders"].as_array().unwrap().is_empty());
}

#[test]
fn cancel_is_per_folder_and_other_folders_keep_indexing() {
    let temp = TempDir::new("per-folder");
    let slow = temp.path().join("slow");
    let quick = temp.path().join("quick");
    fs::create_dir_all(&slow).unwrap();
    fs::create_dir_all(&quick).unwrap();

    // Enough files that cancellation lands while the walk is still running.
    for index in 0..600 {
        write_text(
            &slow,
            &format!("file-{index}.txt"),
            &format!("alpha slow {index} {}", "x".repeat(2_000)),
        );
    }
    write_text(&quick, "quick-a.txt", "beta quick a");
    write_text(&quick, "quick-b.txt", "beta quick b");

    let mut daemon = Daemon::start(&temp.path().join("index.sqlite"));

    let slow_id = daemon.request(
        "indexFolder",
        json!({"folder": slow, "allowNetwork": false, "skipProblems": false}),
    );
    let quick_id = daemon.request(
        "indexFolder",
        json!({"folder": quick, "allowNetwork": false, "skipProblems": false}),
    );

    let mut slow_lines = Vec::new();
    let mut quick_lines = Vec::new();
    let mut slow_done = false;
    let mut quick_done = false;
    let mut slow_result = Value::Null;
    let mut quick_result = Value::Null;
    let mut cancelled = false;
    let mut cancel_id: Option<i64> = None;
    let mut cancel_done = false;

    while !slow_done || !quick_done || (cancel_id.is_some() && !cancel_done) {
        let line = daemon.read();
        let id = line["id"].as_i64().unwrap_or_default();
        if id == slow_id {
            if !cancelled && line.get("event").and_then(Value::as_str) == Some("file") {
                cancelled = true;
                let next = daemon.next_id;
                daemon.next_id += 1;
                cancel_id = Some(next);
                daemon.send(next, "cancelIndex", json!({"id": slow_id, "folder": slow}));
            }
            if line.get("result").is_some() || line.get("error").is_some() {
                slow_done = true;
                slow_result = line;
            } else {
                slow_lines.push(line);
            }
        } else if id == quick_id {
            if line.get("result").is_some() || line.get("error").is_some() {
                quick_done = true;
                quick_result = line;
            } else {
                quick_lines.push(line);
            }
        } else if Some(id) == cancel_id
            && (line.get("result").is_some() || line.get("error").is_some())
        {
            cancel_done = true;
        }
    }

    assert!(
        cancelled,
        "never saw a file event for the slow folder: {slow_lines:?}; result={slow_result}"
    );
    assert_eq!(
        slow_result["result"]["cancelled"], true,
        "slow folder should stop: {slow_result}"
    );
    assert_eq!(
        quick_result["result"]["cancelled"], false,
        "the other folder must finish: {quick_result}"
    );
    assert_eq!(quick_result["result"]["indexed"], 2);

    // The quick folder's data is intact even though the slow folder was
    // cancelled and then removed.
    let id = daemon.request(
        "search",
        json!({"query": "beta", "limit": 20, "prefixLast": true}),
    );
    let (_, search) = daemon.wait(id);
    assert_eq!(search["result"]["count"], 2);

    let id = daemon.request("removeFolder", json!({"folder": slow}));
    let (_, removed) = daemon.wait(id);
    assert_eq!(removed["result"]["removed"], true);

    let id = daemon.request("status", json!({}));
    let (_, status) = daemon.wait(id);
    let folders = status["result"]["folders"].as_array().unwrap();
    assert_eq!(folders.len(), 1, "status: {status}");
    assert!(folders[0]["path"].as_str().unwrap().ends_with("quick"));
}

#[test]
fn exclusions_apply_to_index_and_status() {
    let temp = TempDir::new("exclusions");
    let folder = temp.path().join("documents");
    fs::create_dir_all(folder.join("node_modules/pkg")).unwrap();
    write_text(&folder, "keep.txt", "alpha keep");
    write_text(&folder, "skip.log", "alpha log");
    write_text(&folder, "node_modules/pkg/dep.txt", "alpha dependency");

    let mut daemon = Daemon::start(&temp.path().join("index.sqlite"));
    let id = daemon.request(
        "indexFolder",
        json!({
            "folder": folder,
            "allowNetwork": false,
            "skipProblems": false,
            "excludePatterns": ["*.log"],
        }),
    );
    let (_, result) = daemon.wait(id);
    assert_eq!(result["result"]["indexed"], 1, "result: {result}");
    assert!(
        result["result"]["excluded"].as_u64().unwrap() >= 2,
        "result: {result}"
    );

    let id = daemon.request(
        "search",
        json!({
            "query": "alpha",
            "limit": 20,
            "prefixLast": true,
            "excludePatterns": ["*.log"],
        }),
    );
    let (_, search) = daemon.wait(id);
    assert_eq!(search["result"]["count"], 1, "search: {search}");

    let id = daemon.request("status", json!({"excludePatterns": ["*.log"]}));
    let (_, status) = daemon.wait(id);
    let patterns = status["result"]["folder_exclusions"][0]["patterns"]
        .as_array()
        .unwrap();
    assert!(patterns.iter().any(|pattern| pattern == "*.log"));
    assert!(patterns.iter().any(|pattern| pattern == "node_modules/"));
    assert_eq!(status["result"]["exclude_patterns"][0], "*.log");
}

#[test]
fn add_folder_acknowledges_immediately_and_finishes_in_background() {
    let temp = TempDir::new("add");
    let folder = temp.path().join("documents");
    fs::create_dir_all(&folder).unwrap();
    write_text(&folder, "one.txt", "gamma one");
    write_text(&folder, "two.txt", "gamma two");

    let mut daemon = Daemon::start(&temp.path().join("index.sqlite"));
    let id = daemon.request(
        "addFolder",
        json!({"folder": folder, "allowNetwork": false, "skipProblems": false}),
    );

    // The acknowledgement arrives before the run completes; the progress and
    // done events still use the same id.
    let mut saw_started = false;
    let mut saw_done = false;
    let mut saw_final = false;
    loop {
        let line = daemon.read();
        assert_eq!(line["id"], id);
        if line["result"]["started"] == true {
            saw_started = true;
        }
        if line.get("event").and_then(Value::as_str) == Some("done") {
            saw_done = true;
        }
        if line
            .get("result")
            .and_then(|result| result.get("indexed"))
            .is_some()
        {
            saw_final = true;
        }
        if saw_started && saw_done && saw_final {
            break;
        }
    }

    let id = daemon.request("status", json!({}));
    let (_, status) = daemon.wait(id);
    assert_eq!(status["result"]["files"]["total"], 2);
}

#[test]
fn retry_problems_is_explicit_and_scoped() {
    let temp = TempDir::new("retry");
    let folder = temp.path().join("documents");
    fs::create_dir_all(&folder).unwrap();
    write_text(&folder, "ok.txt", "alpha keep");
    // Empty text is recorded as skipped, not silently dropped.
    write_text(&folder, "empty.txt", "");

    let mut daemon = Daemon::start(&temp.path().join("index.sqlite"));
    let id = daemon.request(
        "indexFolder",
        json!({"folder": folder, "allowNetwork": false, "skipProblems": false}),
    );
    let (_, result) = daemon.wait(id);
    assert_eq!(result["result"]["indexed"], 1, "result: {result}");
    assert_eq!(result["result"]["skipped"], 1, "result: {result}");

    let id = daemon.request("status", json!({"problems": true}));
    let (_, status) = daemon.wait(id);
    let problems = status["result"]["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 1, "status: {status}");
    assert_eq!(problems[0]["status"], "skipped");
    assert_eq!(
        problems[0]["folder"],
        json!(fs::canonicalize(&folder).unwrap().to_string_lossy()),
        "problems carry their folder"
    );

    // A file that appears after the first pass is not a problem; a retry must
    // not quietly index it.
    write_text(&folder, "later.txt", "delta later");
    // Give the skipped file real content so the retry can succeed.
    write_text(&folder, "empty.txt", "beta retried");

    let id = daemon.request(
        "indexFolder",
        json!({
            "folder": folder,
            "allowNetwork": false,
            "skipProblems": false,
            "retryProblems": "skipped",
        }),
    );
    let (_, retry) = daemon.wait(id);
    assert_eq!(retry["result"]["discovered"], 1, "retry: {retry}");
    assert_eq!(retry["result"]["indexed"], 1, "retry: {retry}");
    assert_eq!(retry["result"]["removed"], 0, "retry: {retry}");

    let id = daemon.request(
        "search",
        json!({"query": "delta", "limit": 20, "prefixLast": true}),
    );
    let (_, search) = daemon.wait(id);
    assert_eq!(
        search["result"]["count"], 1,
        "live text search finds later.txt without indexing it: {search}"
    );
    let id = daemon.request("status", json!({}));
    let (_, status) = daemon.wait(id);
    assert_eq!(
        status["result"]["files"]["total"], 2,
        "the retry did not add later.txt to the index: {status}"
    );

    // Retrying failures finds nothing; retrying skipped finds nothing now too.
    let id = daemon.request(
        "indexFolder",
        json!({
            "folder": folder,
            "allowNetwork": false,
            "skipProblems": false,
            "retryProblems": "failed",
        }),
    );
    let (_, failed) = daemon.wait(id);
    assert_eq!(failed["result"]["discovered"], 0, "failed: {failed}");

    let id = daemon.request("status", json!({"problems": true}));
    let (_, status) = daemon.wait(id);
    assert!(status["result"]["problems"].as_array().unwrap().is_empty());

    // A normal pass (no retry) picks up the new file.
    let id = daemon.request(
        "indexFolder",
        json!({"folder": folder, "allowNetwork": false, "skipProblems": true}),
    );
    let (_, normal) = daemon.wait(id);
    assert_eq!(normal["result"]["indexed"], 1, "normal: {normal}");
}

#[test]
fn pptx_matches_report_slide_location() {
    use std::io::Write;

    let temp = TempDir::new("slides");
    let folder = temp.path().join("documents");
    fs::create_dir_all(&folder).unwrap();

    {
        let file = fs::File::create(folder.join("deck.pptx")).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        for (name, text) in [
            ("slide1.xml", "Introduction"),
            ("slide2.xml", "Findside slides test needle"),
        ] {
            zip.start_file(format!("ppt/slides/{name}"), options)
                .unwrap();
            let xml = format!(r#"<p:sld><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:sld>"#);
            zip.write_all(xml.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    let mut daemon = Daemon::start(&temp.path().join("index.sqlite"));
    let id = daemon.request(
        "indexFolder",
        json!({"folder": folder, "allowNetwork": false, "skipProblems": false}),
    );
    let (_, result) = daemon.wait(id);
    assert_eq!(result["result"]["indexed"], 1, "index failed: {result}");

    let id = daemon.request(
        "search",
        json!({"query": "needle", "limit": 20, "prefixLast": true}),
    );
    let (_, search) = daemon.wait(id);
    assert_eq!(search["result"]["count"], 1, "search: {search}");
    assert_eq!(
        search["result"]["results"][0]["source_location"], "slide 2",
        "search: {search}"
    );
}

#[test]
fn word_documents_index_from_serve_workers() {
    let temp = TempDir::new("word");
    let folder = temp.path().join("documents");
    fs::create_dir_all(&folder).unwrap();
    write_text(
        &folder,
        "note.rtf",
        r"{\rtf1\ansi Findside off-main Word test needle}",
    );

    let mut daemon = Daemon::start(&temp.path().join("index.sqlite"));
    let id = daemon.request(
        "indexFolder",
        json!({"folder": folder, "allowNetwork": false, "skipProblems": false}),
    );
    let (_, result) = daemon.wait(id);
    assert_eq!(result["result"]["indexed"], 1, "index failed: {result}");
    assert_eq!(result["result"]["errors"], 0, "index failed: {result}");

    let id = daemon.request(
        "search",
        json!({"query": "needle", "limit": 20, "prefixLast": true}),
    );
    let (_, search) = daemon.wait(id);
    assert_eq!(search["result"]["count"], 1, "search: {search}");
}
