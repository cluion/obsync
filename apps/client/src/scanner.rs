use anyhow::Result;
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

#[derive(Debug, Clone)]
pub struct ScannedFile {
    pub path: String,
    pub hash: String,
    pub size: u64,
    pub mtime: i64,
}

const DEFAULT_MAX_FILE_SIZE: u64 = 100 * 1024 * 1024; // 100MB
const DEFAULT_IGNORE_PATTERNS: &[&str] = &[".DS_Store", "*.tmp"];

pub struct Scanner {
    pub vault_path: PathBuf,
    pub max_file_size: u64,
    pub ignore_patterns: Vec<String>,
    pub skip_obsidian: bool,
}

impl Scanner {
    pub fn new(vault_path: impl Into<PathBuf>) -> Self {
        Self {
            vault_path: vault_path.into(),
            max_file_size: DEFAULT_MAX_FILE_SIZE,
            ignore_patterns: DEFAULT_IGNORE_PATTERNS.iter().map(|s| s.to_string()).collect(),
            skip_obsidian: true,
        }
    }

    pub fn scan(&self) -> Result<Vec<ScannedFile>> {
        let entries: Vec<walkdir::DirEntry> = WalkDir::new(&self.vault_path)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| !self.should_skip_entry(e))
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .collect();

        let total_size: u64 = entries.iter().filter_map(|e| e.metadata().ok().map(|m| m.len())).sum();
        eprintln!("Scanning vault... found {} files ({:.1} MB)", entries.len(), total_size as f64 / 1_048_576.0);

        let files: Vec<ScannedFile> = entries
            .par_iter()
            .filter_map(|entry| self.process_file(entry))
            .collect();

        Ok(files)
    }

    fn should_skip_entry(&self, entry: &walkdir::DirEntry) -> bool {
        if entry.file_type().is_symlink() {
            return true;
        }

        if entry.file_type().is_dir() {
            if self.skip_obsidian && entry.file_name() == ".obsidian" {
                return true;
            }
            return false;
        }

        let file_name = entry.file_name().to_string_lossy();
        for pattern in &self.ignore_patterns {
            if pattern.starts_with('*') {
                let suffix = &pattern[1..];
                if file_name.ends_with(suffix) {
                    return true;
                }
            } else if file_name == *pattern {
                return true;
            }
        }

        false
    }

    fn process_file(&self, entry: &walkdir::DirEntry) -> Option<ScannedFile> {
        let metadata = entry.metadata().ok()?;

        if metadata.len() > self.max_file_size {
            eprintln!("WARNING: skipping {} ({} bytes exceeds limit)", entry.path().display(), metadata.len());
            return None;
        }

        let relative = entry.path().strip_prefix(&self.vault_path).ok()?;
        let path_str = relative.to_string_lossy().replace('\\', "/");

        let content = fs::read(entry.path()).ok()?;
        let hash = compute_hash(&content);

        let mtime = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        Some(ScannedFile {
            path: path_str,
            hash,
            size: metadata.len(),
            mtime,
        })
    }
}

pub fn compute_hash(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}
