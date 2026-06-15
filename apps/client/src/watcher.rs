use anyhow::{Context, Result};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::warn;

#[derive(Debug, Clone, PartialEq)]
pub enum FileEvent {
    Create(String),
    Modify(String),
    Remove(String),
    Rename { from: String, to: String },
}

pub struct FileWatcher {
    vault_path: PathBuf,
    sync_obsidian_config: bool,
    ignore_patterns: Vec<String>,
    obsidian_exclude: Vec<String>,
    max_file_size: u64,
    tx: mpsc::Sender<FileEvent>,
    pending: Arc<Mutex<HashMap<String, PendingEvent>>>,
    hash_cache: Arc<Mutex<HashMap<String, String>>>,
}

struct PendingEvent {
    event_type: FileEventType,
    hash: Option<String>,
    last_seen: Instant,
    is_obsidian_config: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum FileEventType {
    Create,
    Modify,
    Remove,
}

const DEBOUNCE_FAST: Duration = Duration::from_millis(300);
const DEBOUNCE_OBSIDIAN: Duration = Duration::from_secs(30);
const CHECK_INTERVAL: Duration = Duration::from_millis(100);

impl FileWatcher {
    pub fn new(
        vault_path: PathBuf,
        sync_obsidian_config: bool,
        ignore_patterns: Vec<String>,
        obsidian_exclude: Vec<String>,
        max_file_size: u64,
    ) -> (Self, mpsc::Receiver<FileEvent>) {
        let (tx, rx) = mpsc::channel(1000);
        let watcher = Self {
            vault_path,
            sync_obsidian_config,
            ignore_patterns,
            obsidian_exclude,
            max_file_size,
            tx,
            pending: Arc::new(Mutex::new(HashMap::new())),
            hash_cache: Arc::new(Mutex::new(HashMap::new())),
        };
        (watcher, rx)
    }

    pub fn start(&self) -> Result<RecommendedWatcher> {
        let vault_path = self.vault_path.clone();
        let pending = self.pending.clone();
        let hash_cache = self.hash_cache.clone();
        let ignore_patterns = self.ignore_patterns.clone();
        let obsidian_exclude = self.obsidian_exclude.clone();
        let sync_obsidian_config = self.sync_obsidian_config;
        let max_file_size = self.max_file_size;

        let mut watcher = RecommendedWatcher::new(
            move |res: Result<Event, notify::Error>| {
                let event = match res {
                    Ok(e) => e,
                    Err(e) => {
                        warn!("watch error: {}", e);
                        return;
                    }
                };

                // Detect if this is a rename event (macOS kqueue reports mv as ModifyKind::Name)
                let _is_rename_event = matches!(event.kind, EventKind::Modify(notify::event::ModifyKind::Name(_)));

                for path in &event.paths {
                    if path.is_dir() {
                        continue;
                    }

                    let rel = match path.strip_prefix(&vault_path) {
                        Ok(r) => r.to_string_lossy().to_string(),
                        Err(_) => continue,
                    };

                    if should_ignore(&rel, &ignore_patterns, &obsidian_exclude, sync_obsidian_config) {
                        continue;
                    }

                    if path.is_symlink() {
                        continue;
                    }

                    if let Ok(meta) = std::fs::metadata(path) {
                        if meta.len() > max_file_size {
                            continue;
                        }
                    }

                    // Treat ModifyKind::Name as Remove so hash-based rename detection works
                    let ft = match event.kind {
                        EventKind::Create(_) => FileEventType::Create,
                        EventKind::Modify(notify::event::ModifyKind::Name(_)) => FileEventType::Remove,
                        EventKind::Modify(_) => FileEventType::Modify,
                        EventKind::Remove(_) => FileEventType::Remove,
                        EventKind::Any | EventKind::Other => continue,
                        _ => continue,
                    };

                    let hash = if ft != FileEventType::Remove {
                        let h = compute_file_hash(path).ok();
                        if let Some(ref h_val) = h {
                            hash_cache.lock().unwrap().insert(rel.clone(), h_val.clone());
                        }
                        h
                    } else {
                        hash_cache.lock().unwrap().remove(&rel)
                    };

                    let mut map = pending.lock().unwrap();
                    map.insert(
                        rel.clone(),
                        PendingEvent {
                            event_type: ft,
                            hash,
                            last_seen: Instant::now(),
                            is_obsidian_config: rel.starts_with(".obsidian/"),
                        },
                    );
                }
            },
            Config::default(),
        )?;

        watcher.watch(&self.vault_path, RecursiveMode::Recursive)?;
        Ok(watcher)
    }

    pub async fn debounce_loop(&self) {
        let pending = self.pending.clone();
        let tx = self.tx.clone();

        loop {
            tokio::time::sleep(CHECK_INTERVAL).await;

            let now = Instant::now();
            let mut to_emit: Vec<FileEvent> = Vec::new();
            let mut to_remove: Vec<String> = Vec::new();

            {
                let mut map = pending.lock().unwrap();
                for (path, pending_ev) in map.iter() {
                    let debounce = if pending_ev.is_obsidian_config {
                        DEBOUNCE_OBSIDIAN
                    } else if pending_ev.event_type == FileEventType::Remove {
                        // Longer debounce for Remove to allow rename pairing
                        Duration::from_secs(2)
                    } else {
                        DEBOUNCE_FAST
                    };
                    if now.duration_since(pending_ev.last_seen) > debounce {
                        to_remove.push(path.clone());
                    }
                }

                // Hash-based rename detection: Remove + Create with same hash
                let removes: Vec<(String, String)> = map
                    .iter()
                    .filter(|(_, v)| v.event_type == FileEventType::Remove)
                    .filter_map(|(k, v)| v.hash.clone().map(|h| (k.clone(), h)))
                    .collect();

                let creates: Vec<(String, String)> = map
                    .iter()
                    .filter(|(_, v)| v.event_type == FileEventType::Create)
                    .filter_map(|(k, v)| v.hash.clone().map(|h| (k.clone(), h)))
                    .collect();

                for (rem_path, rem_hash) in &removes {
                    for (cre_path, cre_hash) in &creates {
                        if rem_hash == cre_hash {
                            to_emit.push(FileEvent::Rename {
                                from: rem_path.clone(),
                                to: cre_path.clone(),
                            });
                            map.remove(rem_path);
                            map.remove(cre_path);
                            to_remove.retain(|p| p != rem_path && p != cre_path);
                        }
                    }
                }

                for path in &to_remove {
                    if let Some(ev) = map.remove(path) {
                        match ev.event_type {
                            FileEventType::Create => {
                                to_emit.push(FileEvent::Create(path.clone()));
                            }
                            FileEventType::Modify => {
                                to_emit.push(FileEvent::Modify(path.clone()));
                            }
                            FileEventType::Remove => {
                                to_emit.push(FileEvent::Remove(path.clone()));
                            }
                        }
                    }
                }
            }

            for ev in to_emit {
                if tx.send(ev).await.is_err() {
                    warn!("event dropped: sync engine channel closed");
                }
            }
        }
    }
}

fn should_ignore(rel_path: &str, patterns: &[String], obsidian_exclude: &[String], sync_obsidian_config: bool) -> bool {
    if rel_path.starts_with(".obsidian/") {
        if !sync_obsidian_config {
            return true;
        }
        let obsidian_file = rel_path.strip_prefix(".obsidian/").unwrap_or(rel_path);
        for excl in obsidian_exclude {
            if obsidian_file == excl || glob_match::glob_match(excl, obsidian_file) {
                return true;
            }
        }
    }

    let name = Path::new(rel_path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    for pattern in patterns {
        if glob_match::glob_match(pattern, &name) {
            return true;
        }
        if glob_match::glob_match(pattern, rel_path) {
            return true;
        }
    }

    false
}

fn compute_file_hash(path: &Path) -> Result<String> {
    let data = std::fs::read(path).context("failed to read file for hashing")?;
    let mut hasher = Sha256::new();
    hasher.update(&data);
    Ok(hex::encode(hasher.finalize()))
}
