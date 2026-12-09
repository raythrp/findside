//! `findside serve`: persistent NDJSON JSON-RPC daemon over stdio.
//!
//! One process; one serialized SQLite writer; per-folder cancellation.
//! No FFI. Falls back to one-shot CLI in the GUI if unavailable.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use serde_json::{Value, json};

use crate::index::{self, Db, Progress, Status, watch};
use crate::search;

struct Task {
    id: Option<i64>,
    cancel: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

type Tasks = Arc<Mutex<HashMap<String, Task>>>;

/// All writers share one handle so a whole NDJSON line can't interleave with
/// progress from an indexing thread.
type Output = Arc<Mutex<std::io::Stdout>>;

pub fn run(db_path: &Path) -> Result<()> {
    let db_path = db_path.to_path_buf();
    let tasks: Tasks = Arc::new(Mutex::new(HashMap::new()));
    let out: Output = Arc::new(Mutex::new(std::io::stdout()));
    let db_gate: Arc<Mutex<()>> = Arc::new(Mutex::new(()));
    let search_cache = Arc::new(search::live::Cache::default());
    let search_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::new(Mutex::new(None));

    let (watch_tx, watch_rx) = mpsc::channel();
    let watchers = Arc::new(WatcherManager::new(watch_tx));
    start_refresh_worker(db_path.clone(), db_gate.clone(), watch_rx);
    if watch_enabled() {
        match Db::open_shared(&db_path, db_gate.clone()) {
            Ok(db) => {
                if let Ok(folders) = db.folders() {
                    for folder in folders {
                        watchers.ensure(
                            Path::new(&folder.path),
                            folder
                                .last_event_id
                                .filter(|id| *id > 0)
                                .map(|id| id as u64),
                        );
                    }
                }
            }
            Err(err) => eprintln!("findside: could not start folder watchers: {err:#}"),
        }
    }

    let stdin = std::io::stdin();

    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }

        let request: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(err) => {
                emit(
                    &out,
                    json!({"id": null, "error": format!("invalid JSON: {err}")}),
                );
                continue;
            }
        };

        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let numeric_id = request.get("id").and_then(Value::as_i64);
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let params = request.get("params").cloned().unwrap_or(json!({}));

        match method.as_str() {
            "ping" => emit(&out, json!({"id": id, "result": "pong"})),
            "shutdown" => {
                cancel_all(&tasks);
                if let Some(cancel) = search_cancel.lock().unwrap().take() {
                    cancel.store(true, Ordering::Relaxed);
                }
                emit(&out, json!({"id": id, "result": "ok"}));
                break;
            }
            "search" => {
                let cancel = Arc::new(AtomicBool::new(false));
                if let Some(previous) = search_cancel.lock().unwrap().replace(Arc::clone(&cancel)) {
                    previous.store(true, Ordering::Relaxed);
                }

                let out = out.clone();
                let db_path = db_path.clone();
                let db_gate = db_gate.clone();
                let cache = search_cache.clone();
                let request_id = id.clone();
                std::thread::spawn(move || {
                    let result = do_search(&db_path, &db_gate, &params, &cache, Some(&cancel));
                    if cancel.load(Ordering::Relaxed) {
                        emit(&out, json!({"id": request_id, "error": "search cancelled"}));
                    } else {
                        match result {
                            Ok(result) => emit(&out, json!({"id": request_id, "result": result})),
                            Err(err) => {
                                emit(&out, json!({"id": request_id, "error": format!("{err:#}")}))
                            }
                        }
                    }
                });
            }
            "status" => match do_status(&db_path, &db_gate, &params) {
                Ok(result) => emit(&out, json!({"id": id, "result": result})),
                Err(err) => emit(&out, json!({"id": id, "error": format!("{err:#}")})),
            },
            "removeFolder" => {
                let folder = folder_param(&params);
                if let Some(folder) = &folder {
                    cancel_folder(&tasks, folder);
                }
                let result = do_remove_folder(&db_path, &db_gate, folder.clone());
                if let Some(folder) = &folder
                    && result.as_ref().is_ok_and(|removed| removed.removed)
                {
                    watchers.remove(folder);
                }
                match result {
                    Ok(result) => emit(
                        &out,
                        json!({
                            "id": id,
                            "result": {
                                "removed": result.removed,
                                "files": result.files,
                                "segments": result.segments,
                                "folder": folder.as_ref().map(|p| p.display().to_string()),
                            },
                        }),
                    ),
                    Err(err) => emit(&out, json!({"id": id, "error": format!("{err:#}")})),
                }
            }
            "cancelIndex" => {
                // An id targets exactly one request. A folder targets whatever
                // request currently owns that folder. The id form avoids a
                // stale cancellation killing a resume that started after it.
                if let Some(request_id) = params
                    .get("id")
                    .and_then(Value::as_i64)
                    .or_else(|| params.get("requestId").and_then(Value::as_i64))
                {
                    cancel_request(&tasks, request_id);
                } else if let Some(folder) = folder_param(&params) {
                    cancel_folder(&tasks, &folder);
                }
                emit(&out, json!({"id": id, "result": "ok"}));
            }
            "indexFolder" | "reindexFolder" => match folder_param(&params) {
                Some(folder) => {
                    // Don't cancel other folders. Replace any existing task for
                    // this folder only.
                    cancel_folder(&tasks, &folder);
                    start_index_folder(
                        &db_path,
                        &tasks,
                        &out,
                        &db_gate,
                        numeric_id,
                        id.clone(),
                        folder,
                        &params,
                        &watchers,
                    );
                }
                None => emit(&out, json!({"id": id, "error": "missing folder"})),
            },
            "addFolder" => match folder_param(&params) {
                Some(folder) => {
                    cancel_folder(&tasks, &folder);
                    start_index_folder(
                        &db_path,
                        &tasks,
                        &out,
                        &db_gate,
                        numeric_id,
                        id.clone(),
                        folder,
                        &params,
                        &watchers,
                    );
                    // Adding is fire-and-forget: the caller gets an immediate
                    // acknowledgement while progress continues with this id.
                    emit(&out, json!({"id": id, "result": {"started": true}}));
                }
                None => emit(&out, json!({"id": id, "error": "missing folder"})),
            },
            other => emit(
                &out,
                json!({"id": id, "error": format!("unknown method: {other}")}),
            ),
        }
    }

    cancel_all(&tasks);
    watchers.stop_all();
    Ok(())
}

fn watch_enabled() -> bool {
    !matches!(
        std::env::var("FINDSIDE_NO_WATCH").as_deref(),
        Ok("1") | Ok("true") | Ok("yes")
    )
}

/// Owns one FSEvents stream per indexed folder. Streams are created lazily as
/// folders are added and recreated from the persisted event id after a restart.
struct WatcherManager {
    streams: Mutex<HashMap<String, watch::Watcher>>,
    sender: mpsc::Sender<watch::Batch>,
}

impl WatcherManager {
    fn new(sender: mpsc::Sender<watch::Batch>) -> Self {
        Self {
            streams: Mutex::new(HashMap::new()),
            sender,
        }
    }

    fn ensure(&self, folder: &Path, since: Option<u64>) {
        if !watch_enabled() {
            return;
        }
        let key = folder_key(folder);
        let mut streams = self.streams.lock().unwrap();
        if streams.contains_key(&key) {
            return;
        }
        match watch::Watcher::start(folder, since, self.sender.clone()) {
            Ok(watcher) => {
                streams.insert(key, watcher);
            }
            Err(err) => eprintln!("findside: could not watch {}: {err:#}", folder.display()),
        }
    }

    fn remove(&self, folder: &Path) {
        let key = folder_key(folder);
        let watcher = self.streams.lock().unwrap().remove(&key);
        drop(watcher);
    }

    fn stop_all(&self) {
        let streams = std::mem::take(&mut *self.streams.lock().unwrap());
        drop(streams);
    }
}

struct PendingRefresh {
    folder: PathBuf,
    paths: HashSet<PathBuf>,
    event_id: u64,
    full_scan: bool,
    last: Instant,
}

fn start_refresh_worker(db_path: PathBuf, gate: Arc<Mutex<()>>, receiver: Receiver<watch::Batch>) {
    std::thread::spawn(move || {
        let mut pending: HashMap<String, PendingRefresh> = HashMap::new();
        loop {
            let batch = if pending.is_empty() {
                match receiver.recv() {
                    Ok(batch) => Some(batch),
                    Err(_) => break,
                }
            } else {
                match receiver.recv_timeout(Duration::from_millis(150)) {
                    Ok(batch) => Some(batch),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            };

            if let Some(batch) = batch {
                let key = folder_key(&batch.folder);
                let entry = pending.entry(key).or_insert_with(|| PendingRefresh {
                    folder: batch.folder.clone(),
                    paths: HashSet::new(),
                    event_id: 0,
                    full_scan: false,
                    last: Instant::now(),
                });
                entry.paths.extend(batch.paths);
                entry.event_id = entry.event_id.max(batch.event_id);
                entry.full_scan |= batch.full_scan;
                entry.last = Instant::now();
            }

            let now = Instant::now();
            let ready = pending
                .iter()
                .filter(|(_, entry)| now.duration_since(entry.last) >= Duration::from_millis(400))
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>();
            for key in ready {
                if let Some(entry) = pending.remove(&key)
                    && let Err(err) = refresh_folder(&db_path, &gate, entry)
                {
                    eprintln!("findside: folder refresh failed: {err:#}");
                }
            }
        }
    });
}

fn refresh_folder(db_path: &Path, gate: &Arc<Mutex<()>>, entry: PendingRefresh) -> Result<()> {
    let folder = std::fs::canonicalize(&entry.folder).unwrap_or(entry.folder);
    let folder_path = folder
        .to_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("watched folder is not valid UTF-8"))?;
    let db = Db::open_shared(db_path, gate.clone())?;
    let Some(known) = db
        .folders()?
        .into_iter()
        .find(|known| known.path == folder_path)
    else {
        return Ok(());
    };
    let folder_id = known.id;
    let excludes = known.exclude_patterns;
    let options = index::Options {
        folder,
        allow_network: false,
        force: false,
        video_frames: true,
        video_frame_interval: index::DEFAULT_FRAME_INTERVAL,
        max_video_frames: index::DEFAULT_MAX_VIDEO_FRAMES,
        // Watcher passes are background work: never retry a row already listed
        // as a problem. A user-triggered retry is the only opt-in.
        skip_problems: true,
        exclude_patterns: excludes,
        only_problems: index::ProblemFilter::None,
    };
    let mut progress = |_event: Progress| {};
    if entry.full_scan {
        index::run_with_cancel(&db, &options, &mut progress, None)?;
    } else {
        let paths = entry.paths.into_iter().collect::<Vec<_>>();
        index::run_paths(&db, &options, &paths, &mut progress, None)?;
    }
    if entry.event_id > 0 {
        db.set_last_event_id(folder_id, entry.event_id.min(i64::MAX as u64) as i64)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn start_index_folder(
    db_path: &Path,
    tasks: &Tasks,
    out: &Output,
    db_gate: &Arc<Mutex<()>>,
    numeric_id: Option<i64>,
    id: Value,
    folder: PathBuf,
    params: &Value,
    watchers: &Arc<WatcherManager>,
) {
    watchers.ensure(&folder, None);
    let cancel = Arc::new(AtomicBool::new(false));
    let key = folder_key(&folder);

    let options = index::Options {
        folder: folder.clone(),
        allow_network: params
            .get("allowNetwork")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        force: params
            .get("force")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        video_frames: !params
            .get("noVideoOcr")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        video_frame_interval: params
            .get("videoFrameInterval")
            .and_then(Value::as_f64)
            .unwrap_or(2.0),
        max_video_frames: params
            .get("maxVideoFrames")
            .and_then(Value::as_u64)
            .unwrap_or(600) as usize,
        skip_problems: params
            .get("skipProblems")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        exclude_patterns: params
            .get("excludePatterns")
            .and_then(Value::as_array)
            .map(|patterns| {
                patterns
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        only_problems: match params
            .get("retryProblems")
            .and_then(Value::as_str)
            .unwrap_or("none")
        {
            "all" => index::ProblemFilter::All,
            "failed" | "error" | "errors" => index::ProblemFilter::Errors,
            "skipped" => index::ProblemFilter::Skipped,
            _ => index::ProblemFilter::None,
        },
    };

    let cancel_clone = cancel.clone();
    let out_clone = out.clone();
    let db_path = db_path.to_path_buf();
    let db_gate = db_gate.clone();
    let handle = std::thread::spawn(move || {
        let db = match Db::open_shared(&db_path, db_gate) {
            Ok(db) => db,
            Err(err) => {
                emit(&out_clone, json!({"id": id, "error": format!("{err:#}")}));
                return;
            }
        };

        emit(
            &out_clone,
            json!({
                "id": id,
                "event": "start",
                "data": {
                    "index": db_path.display().to_string(),
                    "folder": options.folder.display().to_string(),
                },
            }),
        );

        let mut progress = |event: Progress| {
            let (kind, payload) = progress_json(event);
            emit(
                &out_clone,
                json!({"id": id, "event": kind, "data": payload}),
            );
        };

        let result = index::run_with_cancel(&db, &options, &mut progress, Some(&cancel_clone));
        match result {
            Ok(summary) => {
                emit(
                    &out_clone,
                    json!({
                        "id": id,
                        "event": "done",
                        "data": summary_json(&summary),
                    }),
                );
                emit(
                    &out_clone,
                    json!({
                        "id": id,
                        "result": summary_json(&summary),
                        "cancelled": summary.cancelled,
                    }),
                );
            }
            Err(err) => emit(&out_clone, json!({"id": id, "error": format!("{err:#}")})),
        }
    });

    tasks.lock().unwrap().insert(
        key,
        Task {
            id: numeric_id,
            cancel,
            handle: Some(handle),
        },
    );
}

fn progress_json(event: Progress) -> (&'static str, Value) {
    match event {
        Progress::Discovered { total } => ("discovered", json!({"total": total})),
        Progress::File {
            done,
            total,
            path,
            kind,
        } => (
            "file",
            json!({"done": done, "total": total, "path": path, "kind": kind.key()}),
        ),
        Progress::Detail {
            done,
            total,
            path,
            unit,
        } => (
            "subProgress",
            json!({"done": done, "total": total, "path": path, "unit": unit}),
        ),
        Progress::Error { path, message } => ("warning", json!({"path": path, "message": message})),
        Progress::Removed { path } => ("removed", json!({"path": path})),
    }
}

fn summary_json(summary: &index::Summary) -> Value {
    json!({
        "indexed": summary.indexed,
        "unchanged": summary.unchanged,
        "skipped": summary.skipped,
        "placeholders": summary.placeholders,
        "errors": summary.errors,
        "removed": summary.removed,
        "discovered": summary.discovered,
        "segments": summary.segments,
        "chars": summary.chars,
        "excluded": summary.excluded,
        "duration_ms": summary.duration.as_millis().min(u64::MAX as u128) as u64,
        "cancelled": summary.cancelled,
    })
}

fn do_search(
    db_path: &Path,
    gate: &Arc<Mutex<()>>,
    params: &Value,
    cache: &search::live::Cache,
    cancel: Option<&AtomicBool>,
) -> Result<Value> {
    let started = Instant::now();
    let db = Db::open_shared(db_path, gate.clone())?;
    let query_text = params
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(250) as usize;
    let prefix_last = params
        .get("prefixLast")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let parsed = if prefix_last {
        search::query::parse_prefix_last(query_text)?
    } else {
        search::query::parse(query_text)?
    };
    let exclude_patterns = params
        .get("excludePatterns")
        .and_then(Value::as_array)
        .map(|patterns| {
            patterns
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut options = search::live::Options::new(exclude_patterns);
    if let Some(mode) = params.get("textMode").and_then(Value::as_str) {
        options.text_mode = search::live::TextMode::parse(mode)
            .ok_or_else(|| anyhow::anyhow!("unknown text mode: {mode}"))?;
    }
    let scan_budget_multiplier = params
        .get("scanBudgetMultiplier")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 4);
    options.byte_budget = options.byte_budget.saturating_mul(scan_budget_multiplier);
    options.time_budget *= scan_budget_multiplier as u32;
    let search_results = search::run(&db, &parsed, limit, &options, cache, cancel)?;
    let hits = &search_results.hits;

    let results: Vec<Value> = hits
        .iter()
        .map(|hit| {
            json!({
                "path": hit.path.display().to_string(),
                "name": hit.name,
                "kind": hit.kind.key(),
                "modified": hit.modified,
                "match": hit.matched.as_str(),
                "start": hit.start,
                "source": hit.source.map(|s| s.as_str()),
                "source_location": hit.source_location,
                "snippet": hit.snippet,
                "name_highlight": hit.name_highlight,
                "score": hit.score,
            })
        })
        .collect();

    Ok(json!({
        "query": query_text,
        "count": results.len(),
        "elapsed_ms": started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        "live_text_partial": search_results.live.partial,
        "live_text_note": search_results.live.note,
        "live_text_scanned_bytes": search_results.live.scanned_bytes,
        "live_text_candidates": search_results.live.candidates,
        "text_mode": options.text_mode.as_str(),
        "results": results,
    }))
}

fn do_status(db_path: &Path, gate: &Arc<Mutex<()>>, params: &Value) -> Result<Value> {
    let db = Db::open_shared(db_path, gate.clone())?;
    let stats = db.stats()?;
    let folders = db.folders()?;
    let problems = db.problems(500)?;
    let extra: Vec<String> = params
        .get("excludePatterns")
        .and_then(Value::as_array)
        .map(|patterns| {
            patterns
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let folder_exclusions: Vec<Value> = folders
        .iter()
        .map(|folder| {
            let loaded = index::Excludes::load(Path::new(&folder.path), &extra);
            let known = index::DEFAULT_PATTERNS.len() + extra.len();
            json!({
                "path": folder.path,
                "patterns": loaded.patterns,
                "custom_patterns": loaded.patterns.len().saturating_sub(known),
                "error": loaded.error.map(|(path, message)| json!({
                    "path": path.display().to_string(),
                    "message": message,
                })),
            })
        })
        .collect();
    Ok(json!({
        "index": db_path.display().to_string(),
        "exists": true,
        "size_bytes": std::fs::metadata(db_path).ok().map(|m| m.len()),
        "default_exclude_patterns": index::DEFAULT_PATTERNS,
        "exclude_patterns": extra,
        "folder_exclusions": folder_exclusions,
        "folders": folders.iter().map(|f| json!({
            "path": f.path, "files": f.files, "last_indexed_at": f.last_indexed_at,
            "last_event_id": f.last_event_id,
        })).collect::<Vec<_>>(),
        "files": {"total": stats.files, "indexed": stats.indexed, "skipped": stats.skipped, "errors": stats.errors},
        "segments": stats.segments,
        "problems": problems.iter().map(|p| json!({
            "folder": &p.folder,
            "path": p.path.display().to_string(),
            "status": match p.status { Status::Indexed => "indexed", Status::Skipped => "skipped", Status::Error => "error" },
            "reason": p.reason,
        })).collect::<Vec<_>>(),
    }))
}

fn do_remove_folder(
    db_path: &Path,
    gate: &Arc<Mutex<()>>,
    folder: Option<PathBuf>,
) -> Result<index::db::RemovedFolder> {
    let db = Db::open_shared(db_path, gate.clone())?;
    match folder {
        Some(folder) => db.remove_folder(&folder),
        None => Ok(Default::default()),
    }
}

fn folder_param(params: &Value) -> Option<PathBuf> {
    params
        .get("folder")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .or_else(|| {
            params
                .get("path")
                .and_then(Value::as_str)
                .map(PathBuf::from)
        })
}

/// Canonical key for task ownership. Indexing canonicalizes the folder, so
/// cancellation must use the same form even when the GUI passes a symlinked
/// or non-normalized path.
fn folder_key(folder: &Path) -> String {
    std::fs::canonicalize(folder)
        .unwrap_or_else(|_| folder.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn cancel_request(tasks: &Tasks, id: i64) {
    let mut tasks = tasks.lock().unwrap();
    let key = tasks
        .iter()
        .find(|(_, task)| task.id == Some(id))
        .map(|(key, _)| key.clone());
    if let Some(key) = key
        && let Some(mut task) = tasks.remove(&key)
    {
        stop_task(&mut task);
    }
}

fn cancel_folder(tasks: &Tasks, folder: &Path) {
    let key = folder_key(folder);
    let mut tasks = tasks.lock().unwrap();
    if let Some(mut task) = tasks.remove(&key) {
        stop_task(&mut task);
    }
}

fn stop_task(task: &mut Task) {
    task.cancel.store(true, Ordering::Relaxed);
    if let Some(handle) = task.handle.take() {
        let _ = handle.join();
    }
}

fn cancel_all(tasks: &Tasks) {
    let mut tasks = tasks.lock().unwrap();
    for (_, mut task) in tasks.drain() {
        stop_task(&mut task);
    }
}

fn emit(out: &Output, value: Value) {
    let Ok(mut line) = serde_json::to_vec(&value) else {
        return;
    };
    line.push(b'\n');
    if let Ok(mut stdout) = out.lock() {
        let _ = stdout.write_all(&line);
        let _ = stdout.flush();
    }
}
