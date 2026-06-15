use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use tracing::warn;

pub fn conflict_file_name(original_path: &str, device_id: &str) -> String {
    let now = chrono::Utc::now();
    let timestamp = now.format("%Y%m%d-%H%M");

    let path = Path::new(original_path);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()));

    match ext {
        Some(e) => format!("{}.sync-conflict-{}-{}{}", stem, timestamp, device_id, e),
        None => format!("{}.sync-conflict-{}-{}", stem, timestamp, device_id),
    }
}

pub fn write_conflict_backup(
    vault_path: &Path,
    original_rel_path: &str,
    device_id: &str,
    content: &[u8],
) -> Result<PathBuf> {
    let conflict_name = conflict_file_name(original_rel_path, device_id);
    let conflict_path = vault_path.join(&conflict_name);

    if let Some(parent) = conflict_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| "failed to create dir for conflict file".to_string())?;
    }

    let tmp_path = conflict_path.with_extension("tmp");
    std::fs::write(&tmp_path, content)
        .with_context(|| "failed to write conflict temp file")?;
    std::fs::rename(&tmp_path, &conflict_path)
        .with_context(|| "failed to rename conflict temp file")?;

    warn!(
        "CONFLICT: local version of {} saved as {}",
        original_rel_path, conflict_name
    );

    Ok(conflict_path)
}

pub fn count_conflict_files(vault_path: &Path) -> Result<usize> {
    let mut count = 0;
    for entry in walkdir::WalkDir::new(vault_path)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let name = entry.file_name().to_string_lossy();
        if name.contains(".sync-conflict-") {
            count += 1;
        }
    }
    Ok(count)
}

pub fn is_conflict_file(path: &str) -> bool {
    path.contains(".sync-conflict-")
}
