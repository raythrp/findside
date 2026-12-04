//! `findside serve`: persistent NDJSON JSON-RPC daemon over stdio.
//!
//! One process; one serialized SQLite writer; per-folder cancellation.
//! No FFI. Falls back to one-shot CLI in the GUI if unavailable.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use serde_json::{Value, json};

use crate::index::{self, Db, Progress, Status};
use crate::search;

struct Task {
    cancel: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

type Tasks = Arc<Mutex<HashMap<String, Task>>>;

pub fn run(db_path: &Path) -> Result<()> {
    let db_path = db_path.to_path_buf(); 
    let tasks: Tasks = Arc::new(Mutex::new(HashMap::new()));

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();

    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }

        let request: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(err) => {
                emit(
                    &mut stdout,
                    json!({"id": null, "error": format!("invalid JSON: {err}")}),
                );
                continue;
            }
        };

        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let params = request.get("params").cloned().unwrap_or(json!({}));

        match method.as_str() {
            "ping" => emit(&mut stdout, json!({"id": id, "result": "pong"})),
            "shutdown" => {
                cancel_all(&tasks);
                emit(&mut stdout, json!({"id": id, "result": "ok"}));
                break;
            }
            "search" => match do_search(&db_path, &params) {
                Ok(result) => emit(&mut stdout, json!({"id": id, "result": result})),
                Err(err) => emit(&mut stdout, json!({"id": id, "error": format!("{err:#}")})),
            },
            "status" => match do_status(&db_path) {
                Ok(result) => emit(&mut stdout, json!({"id": id, "result": result})),
                Err(err) => emit(&mut stdout, json!({"id": id, "error": format!("{err:#}")})),
            },
            "removeFolder" => {
                let folder = folder_param(&params);
                if let Some(folder) = &folder {
                    cancel_folder(&tasks, folder);
                }
                match do_remove_folder(&db_path, folder) {
                    Ok(result) => emit(&mut stdout, json!({"id": id, "result": result})),
                    Err(err) => emit(&mut stdout, json!({"id": id, "error": format!("{err:#}")})),
                }
            }
            "cancelIndex" => {
                if let Some(folder) = folder_param(&params) {
                    cancel_folder(&tasks, &folder);
                }
                emit(&mut stdout, json!({"id": id, "result": "ok"}));
            }
            "indexFolder" | "addFolder" | "reindexFolder" => {
                match folder_param(&params) {
                    Some(folder) => {
                        // Don't cancel other folders. Replace any existing task for this folder.
                        cancel_folder(&tasks, &folder);
                        start_index_folder(
                            db_path.clone(),
                            tasks.clone(),
                            id.clone(),
                            folder,
                            &params,
                        );
                    }
                    None => emit(&mut stdout, json!({"id": id, "error": "missing folder"})),
                }
            }
            other => emit(
                &mut stdout,
                json!({"id": id, "error": format!("unknown method: {other}")}),
            ),
        }
    }

    cancel_all(&tasks);
    Ok(())
}

fn start_index_folder(db_path: PathBuf, tasks: Tasks, id: Value, folder: PathBuf, params: &Value) {
    let cancel = Arc::new(AtomicBool::new(false));
    let key = folder.to_string_lossy().to_string();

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
    };

    let cancel_clone = cancel.clone();
    let handle = std::thread::spawn(move || {
        let db = match Db::open(&db_path) {
            Ok(db) => db,
            Err(err) => {
                println!("{}", json!({"id": id, "error": format!("{err:#}")}));
                return;
            }
        };

        let emit = |value: Value| {
            println!("{value}");
            let _ = std::io::stdout().flush();
        };

        let mut progress = |event: Progress| {
            let (kind, payload) = progress_json(event);
            emit(json!({"id": id, "event": kind, "data": payload}));
        };

        let result = index::run_with_cancel(&db, &options, &mut progress, Some(&cancel_clone));
        match result {
            Ok(summary) => emit(json!({
                "id": id,
                "result": summary_json(&summary),
                "cancelled": summary.cancelled,
            })),
            Err(err) => emit(json!({"id": id, "error": format!("{err:#}")})),
        }
    });

    tasks.lock().unwrap().insert(
        key,
        Task {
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
        "duration_ms": summary.duration.as_millis().min(u64::MAX as u128) as u64,
        "cancelled": summary.cancelled,
    })
}

fn do_search(db_path: &Path, params: &Value) -> Result<Value> {
    let db = Db::open(db_path)?;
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
    let hits = search::run(&db, &parsed, limit)?;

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
                "snippet": hit.snippet,
                "name_highlight": hit.name_highlight,
                "score": hit.score,
            })
        })
        .collect();

    Ok(json!({"query": query_text, "count": results.len(), "elapsed_ms": 0, "results": results}))
}

fn do_status(db_path: &Path) -> Result<Value> {
    let db = Db::open(db_path)?;
    let stats = db.stats()?;
    let folders = db.folders()?;
    let problems = db.problems(500)?;
    Ok(json!({
        "index": db_path.display().to_string(),
        "exists": true,
        "size_bytes": std::fs::metadata(db_path).ok().map(|m| m.len()),
        "folders": folders.iter().map(|f| json!({
            "path": f.path, "files": f.files, "last_indexed_at": f.last_indexed_at,
        })).collect::<Vec<_>>(),
        "files": {"total": stats.files, "indexed": stats.indexed, "skipped": stats.skipped, "errors": stats.errors},
        "segments": stats.segments,
        "problems": problems.iter().map(|p| json!({
            "path": p.path.display().to_string(),
            "status": match p.status { Status::Indexed => "indexed", Status::Skipped => "skipped", Status::Error => "error" },
            "reason": p.reason,
        })).collect::<Vec<_>>(),
    }))
}

fn do_remove_folder(db_path: &Path, folder: Option<PathBuf>) -> Result<Value> {
    let db = Db::open(db_path)?;
    let removed = match folder {
        Some(folder) => db.remove_folder(&folder)?,
        None => Default::default(),
    };
    Ok(json!({
        "removed": removed.removed, "files": removed.files, "segments": removed.segments,
    }))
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

fn cancel_folder(tasks: &Tasks, folder: &Path) {
    let key = folder.to_string_lossy().to_string();
    let mut tasks = tasks.lock().unwrap();
    if let Some(mut task) = tasks.remove(&key) {
        task.cancel.store(true, Ordering::Relaxed);
        if let Some(handle) = task.handle.take() {
            let _ = handle.join();
        }
    }
}

fn cancel_all(tasks: &Tasks) {
    let mut tasks = tasks.lock().unwrap();
    for (_, mut task) in tasks.drain() {
        task.cancel.store(true, Ordering::Relaxed);
        if let Some(handle) = task.handle.take() {
            let _ = handle.join();
        }
    }
}

fn emit(out: &mut impl Write, value: Value) {
    let _ = serde_json::to_writer(&mut *out, &value);
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}
