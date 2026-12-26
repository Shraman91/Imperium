//! Atomic local JSON persistence for Local Guest Mode projects and hashed guest registry.

use crate::config::ApiConfig;
use crate::error::ApiError;
use imperium_core::Topology;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

/// Saved topology project stored atomically on local disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedProject {
    /// Safe project identifier (`[a-zA-Z0-9_-]{1,64}`).
    pub id: String,
    /// Owning principal ID (never derived from client headers).
    pub owner_id: String,
    /// Human-readable project name.
    pub name: String,
    /// Optional deterministic seed.
    pub seed: u64,
    /// Validated topology definition.
    pub topology: Topology,
    /// Unix epoch seconds when saved.
    pub updated_at_epoch_s: u64,
}

/// Summary entry returned by `GET /api/v1/projects`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedProjectSummary {
    /// Project ID.
    pub id: String,
    /// Project display name.
    pub name: String,
    /// Seed.
    pub seed: u64,
    /// Device count.
    pub device_count: usize,
    /// Link count.
    pub link_count: usize,
    /// Unix epoch seconds when saved.
    pub updated_at_epoch_s: u64,
}

/// Filesystem-backed local JSON store enforcing strict path validation, size caps, and quotas.
#[derive(Clone)]
pub struct LocalProjectStore {
    root_dir: PathBuf,
    max_projects_per_owner: usize,
    max_project_bytes: usize,
}

impl LocalProjectStore {
    /// Construct a store rooted at `config.data_dir`.
    pub fn new(config: &ApiConfig) -> Self {
        Self {
            root_dir: config.data_dir.clone(),
            max_projects_per_owner: config.max_saved_projects_per_owner,
            max_project_bytes: config.max_body_bytes,
        }
    }

    /// Root directory used for local persistence.
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    /// List all saved projects belonging strictly to `owner_id`.
    pub async fn list(&self, owner_id: &str) -> Result<Vec<SavedProjectSummary>, ApiError> {
        let dir = self.owner_dir(owner_id)?;
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut entries = tokio::fs::read_dir(&dir)
            .await
            .map_err(|e| ApiError::Internal(format!("read_dir failed: {e}")))?;
        let mut out = Vec::new();
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| ApiError::Internal(format!("next_entry failed: {e}")))?
        {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let bytes = tokio::fs::read(&path)
                .await
                .map_err(|e| ApiError::Internal(format!("read project failed: {e}")))?;
            if bytes.len() > self.max_project_bytes {
                continue;
            }
            if let Ok(proj) = serde_json::from_slice::<SavedProject>(&bytes)
                && proj.owner_id == owner_id
            {
                out.push(SavedProjectSummary {
                    id: proj.id,
                    name: proj.name,
                    seed: proj.seed,
                    device_count: proj.topology.devices().count(),
                    link_count: proj.topology.links().count(),
                    updated_at_epoch_s: proj.updated_at_epoch_s,
                });
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }

    /// Save (create or overwrite) a validated project atomically under `owner_id`.
    pub async fn put(&self, project: &SavedProject) -> Result<(), ApiError> {
        validate_safe_id(&project.owner_id, "owner_id")?;
        validate_safe_id(&project.id, "project_id")?;
        if project.name.trim().is_empty() || project.name.len() > 128 {
            return Err(ApiError::BadRequest(
                "project name must be 1..=128 bytes".to_string(),
            ));
        }
        project.topology.validate()?;

        let bytes = serde_json::to_vec_pretty(project)
            .map_err(|e| ApiError::Internal(format!("serialize project: {e}")))?;
        if bytes.len() > self.max_project_bytes {
            return Err(ApiError::PayloadTooLarge(format!(
                "project exceeds {} byte limit",
                self.max_project_bytes
            )));
        }

        let dir = self.owner_dir(&project.owner_id)?;
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| ApiError::Internal(format!("create owner dir: {e}")))?;

        let target = dir.join(format!("{}.json", project.id));
        if !target.exists() {
            let count = self.count_json_files(&dir).await?;
            if count >= self.max_projects_per_owner {
                return Err(ApiError::TooManyRequests(format!(
                    "owner project limit ({}) reached",
                    self.max_projects_per_owner
                )));
            }
        }

        atomic_write_file(&target, &bytes).await
    }

    /// Load a saved project strictly scoped to `owner_id`.
    pub async fn get(&self, owner_id: &str, project_id: &str) -> Result<SavedProject, ApiError> {
        validate_safe_id(project_id, "project_id")?;
        let target = self.owner_dir(owner_id)?.join(format!("{project_id}.json"));
        if !target.exists() {
            return Err(ApiError::NotFound("project not found".to_string()));
        }
        let meta = tokio::fs::metadata(&target)
            .await
            .map_err(|e| ApiError::Internal(format!("metadata failed: {e}")))?;
        if meta.len() > self.max_project_bytes as u64 {
            return Err(ApiError::Internal(
                "stored project exceeds limit".to_string(),
            ));
        }
        let bytes = tokio::fs::read(&target)
            .await
            .map_err(|e| ApiError::Internal(format!("read project failed: {e}")))?;
        let proj: SavedProject = serde_json::from_slice(&bytes)
            .map_err(|e| ApiError::Internal(format!("corrupt project file: {e}")))?;
        if proj.owner_id != owner_id {
            return Err(ApiError::NotFound("project not found".to_string()));
        }
        Ok(proj)
    }

    /// Delete a saved project strictly scoped to `owner_id`.
    pub async fn delete(&self, owner_id: &str, project_id: &str) -> Result<(), ApiError> {
        validate_safe_id(project_id, "project_id")?;
        let target = self.owner_dir(owner_id)?.join(format!("{project_id}.json"));
        if !target.exists() {
            return Err(ApiError::NotFound("project not found".to_string()));
        }
        tokio::fs::remove_file(&target)
            .await
            .map_err(|e| ApiError::Internal(format!("remove project failed: {e}")))?;
        Ok(())
    }

    /// Load hashed guest token map from disk (never contains plaintext cookies).
    pub async fn load_guest_hashes(&self) -> Result<BTreeMap<String, String>, ApiError> {
        let path = self.root_dir.join("_guests.json");
        if !path.exists() {
            return Ok(BTreeMap::new());
        }
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|e| ApiError::Internal(format!("read guest store failed: {e}")))?;
        serde_json::from_slice(&bytes)
            .map_err(|e| ApiError::Internal(format!("corrupt guest store: {e}")))
    }

    /// Atomically persist hashed guest token map to disk.
    pub async fn save_guest_hashes(&self, map: &BTreeMap<String, String>) -> Result<(), ApiError> {
        tokio::fs::create_dir_all(&self.root_dir)
            .await
            .map_err(|e| ApiError::Internal(format!("create data dir failed: {e}")))?;
        let bytes = serde_json::to_vec(map)
            .map_err(|e| ApiError::Internal(format!("serialize guest store failed: {e}")))?;
        atomic_write_file(&self.root_dir.join("_guests.json"), &bytes).await
    }

    fn owner_dir(&self, owner_id: &str) -> Result<PathBuf, ApiError> {
        validate_safe_id(owner_id, "owner_id")?;
        Ok(self.root_dir.join("projects").join(owner_id))
    }

    async fn count_json_files(&self, dir: &Path) -> Result<usize, ApiError> {
        let mut entries = tokio::fs::read_dir(dir)
            .await
            .map_err(|e| ApiError::Internal(format!("read_dir failed: {e}")))?;
        let mut count = 0usize;
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| ApiError::Internal(format!("next_entry failed: {e}")))?
        {
            if entry.path().extension().and_then(|s| s.to_str()) == Some("json") {
                count += 1;
            }
        }
        Ok(count)
    }
}

/// Restrict path segments strictly to `[a-zA-Z0-9_-]{1,64}`.
pub fn validate_safe_id(raw: &str, field: &str) -> Result<(), ApiError> {
    if raw.is_empty() || raw.len() > 64 {
        return Err(ApiError::BadRequest(format!(
            "{field} must be 1..=64 ASCII characters"
        )));
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(ApiError::BadRequest(format!(
            "{field} contains disallowed characters"
        )));
    }
    Ok(())
}

/// Write `bytes` to a sibling temp file, fsync, and atomically rename onto `target`.
pub async fn atomic_write_file(target: &Path, bytes: &[u8]) -> Result<(), ApiError> {
    let parent = target
        .parent()
        .ok_or_else(|| ApiError::Internal("target missing parent dir".to_string()))?;
    let tmp_name = format!(
        ".{}.tmp.{}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file"),
        Uuid::new_v4()
    );
    let tmp_path = parent.join(tmp_name);
    let mut file = tokio::fs::File::create(&tmp_path)
        .await
        .map_err(|e| ApiError::Internal(format!("create temp file failed: {e}")))?;
    file.write_all(bytes)
        .await
        .map_err(|e| ApiError::Internal(format!("write temp file failed: {e}")))?;
    file.flush()
        .await
        .map_err(|e| ApiError::Internal(format!("flush temp file failed: {e}")))?;
    file.sync_all()
        .await
        .map_err(|e| ApiError::Internal(format!("sync temp file failed: {e}")))?;
    drop(file);
    tokio::fs::rename(&tmp_path, target)
        .await
        .map_err(|e| ApiError::Internal(format!("atomic rename failed: {e}")))
}
