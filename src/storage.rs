//! Local JSON vault persistence, prompt versioning, starter templates, full-text search,
//! and Markdown/JSON export — built strictly on the Rust standard library.

use std::collections::BTreeSet;
use std::env;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::json::{self, JsonValue};
use crate::template;
use crate::tokens;

pub const VAULT_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_MODEL: &str = "gpt-5";
pub const ENV_VAULT_PATH: &str = "PROMPTVAULT_PATH";
const STALE_LOCK_AGE: Duration = Duration::from_secs(30);
const LOCK_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(15);

/// RAII inter-process lock file guard (`<vault>.lock`) removed automatically on drop.
#[derive(Debug)]
pub struct VaultLock {
    path: PathBuf,
}

impl Drop for VaultLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Acquires an exclusive inter-process lock file next to `vault_path` using atomic
/// `create_new(true)` with exponential backoff and stale-lock (>30s) cleanup.
pub fn acquire_vault_lock(vault_path: &Path) -> Result<VaultLock, VaultError> {
    if let Some(parent) = vault_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| VaultError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
    }

    let file_name = vault_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "vault.json".to_string());
    let lock_path = vault_path.with_file_name(format!("{}.lock", file_name));

    let start = Instant::now();
    let mut backoff = Duration::from_millis(5);

    loop {
        match OpenOptions::new().write(true).create_new(true).open(&lock_path) {
            Ok(mut file) => {
                let _ = writeln!(file, "pid={}", std::process::id());
                return Ok(VaultLock { path: lock_path });
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                if let Ok(meta) = fs::metadata(&lock_path) {
                    if let Ok(modified) = meta.modified() {
                        if let Ok(age) = SystemTime::now().duration_since(modified) {
                            if age > STALE_LOCK_AGE {
                                let _ = fs::remove_file(&lock_path);
                                continue;
                            }
                        }
                    }
                }
                if start.elapsed() >= LOCK_ACQUIRE_TIMEOUT {
                    return Err(VaultError::Io {
                        path: lock_path,
                        source: io::Error::new(
                            io::ErrorKind::TimedOut,
                            "timed out waiting for vault lock",
                        ),
                    });
                }
                thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_millis(100));
            }
            Err(source) => {
                return Err(VaultError::Io {
                    path: lock_path,
                    source,
                });
            }
        }
    }
}

/// A single immutable versioned revision of a prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub version: u32,
    pub body: String,
    pub note: String,
    pub model: String,
    pub created_at: String,
}

/// A prompt entity containing metadata and its full ordered revision history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub slug: String,
    pub title: String,
    pub tags: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    pub revisions: Vec<Revision>,
}

/// Root vault structure persisted as JSON on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vault {
    pub schema_version: u32,
    pub updated_at: String,
    pub prompts: Vec<Prompt>,
}

/// Input payload for creating a new prompt or appending a revision to an existing one.
#[derive(Debug, Clone)]
pub struct PromptUpsert {
    pub slug: String,
    pub title: Option<String>,
    pub tags: Option<Vec<String>>,
    pub model: Option<String>,
    pub body: String,
    pub note: Option<String>,
}

/// Result of a full-text search hit across a prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub slug: String,
    pub title: String,
    pub latest_version: u32,
    pub model: String,
    pub tags: Vec<String>,
    pub matched_fields: Vec<String>,
    pub snippet: String,
    pub score: u32,
}

/// Errors produced by vault storage and operations.
#[derive(Debug)]
pub enum VaultError {
    Io { path: PathBuf, source: std::io::Error },
    Json(json::JsonError),
    InvalidFormat(String),
    InvalidSlug(String),
    VaultNotFound(PathBuf),
    VaultAlreadyExists(PathBuf),
    PromptNotFound(String),
    VersionNotFound { slug: String, version: u32 },
    HomeDirUnavailable,
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VaultError::Io { path, source } => {
                write!(f, "I/O error for '{}': {}", path.display(), source)
            }
            VaultError::Json(err) => write!(f, "failed to parse vault JSON: {}", err),
            VaultError::InvalidFormat(msg) => write!(f, "invalid vault schema: {}", msg),
            VaultError::InvalidSlug(slug) => write!(
                f,
                "invalid prompt slug '{}': use lowercase ASCII letters, digits, '-' or '_' starting with a letter/digit",
                slug
            ),
            VaultError::VaultNotFound(path) => write!(
                f,
                "vault not found at '{}'. Run `promptvault-cli init` first or specify `--vault <path>`.",
                path.display()
            ),
            VaultError::VaultAlreadyExists(path) => write!(
                f,
                "vault already exists at '{}'. Pass `--force` to reinitialize and overwrite it.",
                path.display()
            ),
            VaultError::PromptNotFound(slug) => {
                write!(f, "prompt '{}' not found in vault", slug)
            }
            VaultError::VersionNotFound { slug, version } => {
                write!(f, "revision v{} not found for prompt '{}'", version, slug)
            }
            VaultError::HomeDirUnavailable => {
                write!(
                    f,
                    "unable to determine home directory; set {} or pass `--vault <path>`",
                    ENV_VAULT_PATH
                )
            }
        }
    }
}

impl std::error::Error for VaultError {}

impl Prompt {
    /// Returns the newest revision of this prompt.
    pub fn latest(&self) -> Option<&Revision> {
        self.revisions.last()
    }

    /// Looks up a specific revision number (1-based).
    pub fn revision(&self, version: u32) -> Option<&Revision> {
        self.revisions.iter().find(|r| r.version == version)
    }

    /// Returns either the requested revision or the latest revision if `version` is `None`.
    pub fn resolve_revision(&self, version: Option<u32>) -> Result<&Revision, VaultError> {
        match version {
            Some(v) => self.revision(v).ok_or_else(|| VaultError::VersionNotFound {
                slug: self.slug.clone(),
                version: v,
            }),
            None => self
                .latest()
                .ok_or_else(|| VaultError::InvalidFormat(format!("prompt '{}' has no revisions", self.slug))),
        }
    }
}

impl Vault {
    /// Creates an empty vault with the current timestamp.
    pub fn empty() -> Self {
        Self {
            schema_version: VAULT_SCHEMA_VERSION,
            updated_at: current_utc_timestamp(),
            prompts: Vec::new(),
        }
    }

    /// Creates a starter vault seeded with 3 curated 2026 engineering prompts.
    pub fn with_starter_prompts() -> Self {
        let now = current_utc_timestamp();
        let mut prompts = vec![
            Prompt {
                slug: "code-review".to_string(),
                title: "Senior Staff Engineer Code Review".to_string(),
                tags: vec![
                    "code-review".to_string(),
                    "engineering".to_string(),
                    "quality".to_string(),
                ],
                created_at: now.clone(),
                updated_at: now.clone(),
                revisions: vec![Revision {
                    version: 1,
                    model: "claude-sonnet-4-5".to_string(),
                    note: "Initial curated 2026 starter prompt".to_string(),
                    created_at: now.clone(),
                    body: concat!(
                        "You are a Principal Software Engineer conducting a rigorous pull request review.\n\n",
                        "Language / Stack: {{language|Rust}}\n",
                        "Primary Review Focus: {{focus|correctness, security, performance, and maintainability}}\n\n",
                        "Review Guidelines:\n",
                        "1. Identify correctness bugs, edge cases, race conditions, and error-handling gaps.\n",
                        "2. Flag security hazards (injection, auth bypass, secret leakage, unsafe memory/IO).\n",
                        "3. Highlight unnecessary complexity or allocations and suggest idiomatic simplifications.\n",
                        "4. Classify each finding as [BLOCKER], [MAJOR], [MINOR], or [NIT] with a concrete fix.\n\n",
                        "Code Under Review:\n",
                        "```{{language|Rust}}\n",
                        "{{code}}\n",
                        "```"
                    )
                    .to_string(),
                }],
            },
            Prompt {
                slug: "system-architect".to_string(),
                title: "Distributed System Architecture Blueprint".to_string(),
                tags: vec![
                    "architecture".to_string(),
                    "backend".to_string(),
                    "design".to_string(),
                ],
                created_at: now.clone(),
                updated_at: now.clone(),
                revisions: vec![Revision {
                    version: 1,
                    model: "gpt-5".to_string(),
                    note: "Initial curated 2026 starter prompt".to_string(),
                    created_at: now.clone(),
                    body: concat!(
                        "Act as a Distinguished Systems Architect designing a production-grade platform in 2026.\n\n",
                        "System Name: {{system_name}}\n",
                        "Target Scale: {{scale|100k RPS with p99 < 50ms}}\n",
                        "Preferred Stack: {{stack|Rust, PostgreSQL, NATS JetStream, OpenTelemetry}}\n",
                        "Key Constraints: {{constraints|high availability, zero-downtime deploys, predictable cost}}\n\n",
                        "Deliverables:\n",
                        "- High-level component topology and explicit trust boundaries.\n",
                        "- Storage schema, partitioning strategy, and consistency model.\n",
                        "- Failure modes, backpressure controls, and disaster recovery RPO/RTO.\n",
                        "- Observability signals (SLIs/SLOs, traces, structured logs) and phased rollout plan."
                    )
                    .to_string(),
                }],
            },
            Prompt {
                slug: "bug-triage".to_string(),
                title: "Root-Cause Bug Triage & Reproduction Plan".to_string(),
                tags: vec![
                    "debugging".to_string(),
                    "incident".to_string(),
                    "sre".to_string(),
                ],
                created_at: now.clone(),
                updated_at: now.clone(),
                revisions: vec![Revision {
                    version: 1,
                    model: "gemini-2.5-pro".to_string(),
                    note: "Initial curated 2026 starter prompt".to_string(),
                    created_at: now.clone(),
                    body: concat!(
                        "You are an on-call Site Reliability & Staff Debugging Engineer triaging an active defect.\n\n",
                        "Affected Service: {{service}}\n",
                        "Severity: {{severity|P1}}\n",
                        "Observed Symptoms:\n{{symptoms}}\n\n",
                        "Logs / Stack Traces:\n{{logs|No logs attached — specify exact diagnostics to collect first.}}\n\n",
                        "Respond with:\n",
                        "1. Top 3 ranked root-cause hypotheses with falsifiable checks.\n",
                        "2. Minimal deterministic reproduction steps.\n",
                        "3. Immediate mitigation / containment action to protect users.\n",
                        "4. Permanent fix strategy and regression test cases."
                    )
                    .to_string(),
                }],
            },
        ];

        prompts.sort_by(|a, b| a.slug.cmp(&b.slug));

        Self {
            schema_version: VAULT_SCHEMA_VERSION,
            updated_at: now,
            prompts,
        }
    }

    /// Loads a vault from disk.
    pub fn load(path: &Path) -> Result<Self, VaultError> {
        if !path.exists() {
            return Err(VaultError::VaultNotFound(path.to_path_buf()));
        }
        let raw = fs::read_to_string(path).map_err(|source| VaultError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let parsed = json::parse(&raw).map_err(VaultError::Json)?;
        Self::from_json(&parsed)
    }

    /// Persists the vault to disk cleanly, creating parent directories if needed.
    pub fn save(&mut self, path: &Path) -> Result<(), VaultError> {
        self.updated_at = current_utc_timestamp();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|source| VaultError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
        }

        let serialized = self.to_json().to_json_pretty();

        // Atomic write via temporary sibling file with safe fallback.
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "vault.json".to_string());
        let tmp_path = path.with_file_name(format!("{}.tmp.{}", file_name, std::process::id()));

        fs::write(&tmp_path, serialized.as_bytes()).map_err(|source| VaultError::Io {
            path: tmp_path.clone(),
            source,
        })?;

        if fs::rename(&tmp_path, path).is_err() {
            fs::write(path, serialized.as_bytes()).map_err(|source| VaultError::Io {
                path: path.to_path_buf(),
                source,
            })?;
            let _ = fs::remove_file(&tmp_path);
        }

        Ok(())
    }

    /// Finds a prompt by slug.
    pub fn get_prompt(&self, slug: &str) -> Result<&Prompt, VaultError> {
        let normalized = slug.trim().to_ascii_lowercase();
        self.prompts
            .iter()
            .find(|p| p.slug == normalized)
            .ok_or_else(|| VaultError::PromptNotFound(slug.to_string()))
    }

    /// Creates a new prompt or appends a new versioned revision to an existing prompt.
    /// Returns `(new_version_number, was_created)`.
    pub fn upsert_prompt(&mut self, input: PromptUpsert) -> Result<(u32, bool), VaultError> {
        let slug = normalize_and_validate_slug(&input.slug)?;
        let now = current_utc_timestamp();

        if let Some(existing) = self.prompts.iter_mut().find(|p| p.slug == slug) {
            let prev = existing
                .revisions
                .last()
                .ok_or_else(|| VaultError::InvalidFormat(format!("prompt '{}' has no revisions", slug)))?;
            let next_version = prev.version + 1;
            let model = input
                .model
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| prev.model.clone());
            let note = input
                .note
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| format!("Revision v{}", next_version));

            if let Some(title) = input.title.filter(|t| !t.trim().is_empty()) {
                existing.title = title.trim().to_string();
            }
            if let Some(tags) = input.tags {
                existing.tags = normalize_tags(tags);
            }
            existing.updated_at = now.clone();
            existing.revisions.push(Revision {
                version: next_version,
                body: input.body,
                note,
                model,
                created_at: now,
            });
            return Ok((next_version, false));
        }

        let title = input
            .title
            .filter(|t| !t.trim().is_empty())
            .map(|t| t.trim().to_string())
            .unwrap_or_else(|| humanize_slug(&slug));
        let tags = normalize_tags(input.tags.unwrap_or_default());
        let model = input
            .model
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_MODEL.to_string());
        let note = input
            .note
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "Initial revision".to_string());

        self.prompts.push(Prompt {
            slug,
            title,
            tags,
            created_at: now.clone(),
            updated_at: now.clone(),
            revisions: vec![Revision {
                version: 1,
                body: input.body,
                note,
                model,
                created_at: now,
            }],
        });

        self.prompts.sort_by(|a, b| a.slug.cmp(&b.slug));
        Ok((1, true))
    }

    /// Removes a prompt by slug, returning the removed entity.
    pub fn delete_prompt(&mut self, slug: &str) -> Result<Prompt, VaultError> {
        let normalized = slug.trim().to_ascii_lowercase();
        let pos = self
            .prompts
            .iter()
            .position(|p| p.slug == normalized)
            .ok_or_else(|| VaultError::PromptNotFound(slug.to_string()))?;
        Ok(self.prompts.remove(pos))
    }

    /// Lists prompts, optionally filtered by tag (case-insensitive).
    pub fn list_prompts(&self, tag_filter: Option<&str>) -> Vec<&Prompt> {
        let filter = tag_filter.map(|t| t.trim().to_ascii_lowercase());
        self.prompts
            .iter()
            .filter(|p| match &filter {
                Some(tag) if !tag.is_empty() => p.tags.iter().any(|t| t == tag),
                _ => true,
            })
            .collect()
    }

    /// Performs a case-insensitive full-text search across slugs, titles, tags, and bodies.
    pub fn search(&self, query: &str) -> Vec<SearchHit> {
        let needle = query.trim();
        if needle.is_empty() {
            return Vec::new();
        }
        let needle_lower = needle.to_lowercase();
        let mut hits = Vec::new();

        for prompt in &self.prompts {
            let Some(latest) = prompt.latest() else {
                continue;
            };
            let mut matched_fields = Vec::new();
            let mut score = 0u32;
            let mut best_snippet = String::new();

            if prompt.slug.to_lowercase().contains(&needle_lower) {
                matched_fields.push("slug".to_string());
                score += 100;
            }
            if prompt.title.to_lowercase().contains(&needle_lower) {
                matched_fields.push("title".to_string());
                score += 60;
                best_snippet = prompt.title.clone();
            }
            let matched_tags: Vec<&str> = prompt
                .tags
                .iter()
                .filter(|t| t.to_lowercase().contains(&needle_lower))
                .map(String::as_str)
                .collect();
            if !matched_tags.is_empty() {
                matched_fields.push("tags".to_string());
                score += 40;
                if best_snippet.is_empty() {
                    best_snippet = format!("tags: {}", matched_tags.join(", "));
                }
            }
            if let Some(body_snippet) = extract_snippet(&latest.body, needle, 45) {
                matched_fields.push("body".to_string());
                score += 25;
                best_snippet = body_snippet;
            }

            if !matched_fields.is_empty() {
                if best_snippet.is_empty() {
                    best_snippet = compact_preview(&latest.body, 90);
                }
                hits.push(SearchHit {
                    slug: prompt.slug.clone(),
                    title: prompt.title.clone(),
                    latest_version: latest.version,
                    model: latest.model.clone(),
                    tags: prompt.tags.clone(),
                    matched_fields,
                    snippet: best_snippet,
                    score,
                });
            }
        }

        hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.slug.cmp(&b.slug)));
        hits
    }

    /// Exports the entire vault as a formatted Markdown handbook.
    pub fn export_markdown(&self) -> String {
        let mut out = String::new();
        out.push_str("# PromptVault Handbook\n\n");
        out.push_str(&format!(
            "- **Schema Version:** {}\n- **Last Updated:** {}\n- **Total Prompts:** {}\n\n",
            self.schema_version,
            self.updated_at,
            self.prompts.len()
        ));

        if !self.prompts.is_empty() {
            out.push_str("## Table of Contents\n\n");
            for prompt in &self.prompts {
                let latest_ver = prompt.latest().map(|r| r.version).unwrap_or(0);
                out.push_str(&format!(
                    "- [`{}`](#{}) — {} (v{})\n",
                    prompt.slug, prompt.slug, prompt.title, latest_ver
                ));
            }
            out.push('\n');
        }

        for prompt in &self.prompts {
            let Some(latest) = prompt.latest() else {
                continue;
            };
            let est = tokens::estimate(&latest.body);
            let tags_display = if prompt.tags.is_empty() {
                "_none_".to_string()
            } else {
                prompt
                    .tags
                    .iter()
                    .map(|t| format!("`{}`", t))
                    .collect::<Vec<_>>()
                    .join(", ")
            };

            out.push_str("---\n\n");
            out.push_str(&format!("## {}\n\n", prompt.slug));
            out.push_str(&format!("**Title:** {}  \n", prompt.title));
            out.push_str(&format!(
                "**Latest Version:** v{} ({} total)  \n",
                latest.version,
                prompt.revisions.len()
            ));
            out.push_str(&format!("**Target Model:** `{}`  \n", latest.model));
            out.push_str(&format!("**Tags:** {}  \n", tags_display));
            out.push_str(&format!(
                "**Token Estimates:** GPT ~{} | Claude ~{} | Gemini ~{} ({} words, {} chars)  \n",
                est.gpt_tokens, est.claude_tokens, est.gemini_tokens, est.words, est.chars
            ));
            out.push_str(&format!("**Updated:** {}\n\n", prompt.updated_at));

            if let Ok(vars) = template::extract_variables(&latest.body) {
                if !vars.is_empty() {
                    out.push_str("### Template Variables\n\n");
                    for var in vars {
                        match var.default {
                            Some(def) => out.push_str(&format!(
                                "- `{{{{{}}}}}` (optional, default: `{}`)\n",
                                var.name, def
                            )),
                            None => out.push_str(&format!("- `{{{{{}}}}}` (required)\n", var.name)),
                        }
                    }
                    out.push('\n');
                }
            }

            // Pick a fence longer than any backtick run inside the body to guarantee valid Markdown.
            let fence = safe_markdown_fence(&latest.body);
            out.push_str("### Prompt Body\n\n");
            out.push_str(&format!("{}text\n", fence));
            out.push_str(&latest.body);
            if !latest.body.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&format!("{}\n\n", fence));

            out.push_str("### Revision History\n\n");
            out.push_str("| Version | Model | Timestamp | Note |\n");
            out.push_str("| --- | --- | --- | --- |\n");
            for rev in &prompt.revisions {
                out.push_str(&format!(
                    "| v{} | `{}` | {} | {} |\n",
                    rev.version,
                    rev.model,
                    rev.created_at,
                    rev.note.replace('|', "\\|")
                ));
            }
            out.push('\n');
        }

        out
    }

    /// Exports the entire vault as pretty-printed JSON.
    pub fn export_json(&self) -> String {
        self.to_json().to_json_pretty()
    }

    /// Serializes the vault to a [`JsonValue`].
    pub fn to_json(&self) -> JsonValue {
        let prompts_json = self
            .prompts
            .iter()
            .map(|p| {
                let revisions_json = p
                    .revisions
                    .iter()
                    .map(|r| {
                        JsonValue::Object(vec![
                            ("version".to_string(), JsonValue::Int(r.version as i64)),
                            ("model".to_string(), JsonValue::Str(r.model.clone())),
                            ("note".to_string(), JsonValue::Str(r.note.clone())),
                            ("created_at".to_string(), JsonValue::Str(r.created_at.clone())),
                            ("body".to_string(), JsonValue::Str(r.body.clone())),
                        ])
                    })
                    .collect();

                JsonValue::Object(vec![
                    ("slug".to_string(), JsonValue::Str(p.slug.clone())),
                    ("title".to_string(), JsonValue::Str(p.title.clone())),
                    (
                        "tags".to_string(),
                        JsonValue::Array(p.tags.iter().cloned().map(JsonValue::Str).collect()),
                    ),
                    ("created_at".to_string(), JsonValue::Str(p.created_at.clone())),
                    ("updated_at".to_string(), JsonValue::Str(p.updated_at.clone())),
                    ("revisions".to_string(), JsonValue::Array(revisions_json)),
                ])
            })
            .collect();

        JsonValue::Object(vec![
            (
                "schema_version".to_string(),
                JsonValue::Int(self.schema_version as i64),
            ),
            ("updated_at".to_string(), JsonValue::Str(self.updated_at.clone())),
            ("prompts".to_string(), JsonValue::Array(prompts_json)),
        ])
    }

    /// Deserializes a vault from a [`JsonValue`].
    pub fn from_json(value: &JsonValue) -> Result<Self, VaultError> {
        let schema_version = value
            .get("schema_version")
            .and_then(JsonValue::as_u64)
            .unwrap_or(VAULT_SCHEMA_VERSION as u64) as u32;
        let updated_at = value
            .get("updated_at")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string();

        let prompts_arr = value
            .get("prompts")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| VaultError::InvalidFormat("missing 'prompts' array".to_string()))?;

        let mut prompts = Vec::with_capacity(prompts_arr.len());
        for item in prompts_arr {
            let slug = required_str(item, "slug")?;
            let title = required_str(item, "title")?;
            let created_at = item
                .get("created_at")
                .and_then(JsonValue::as_str)
                .unwrap_or("")
                .to_string();
            let p_updated_at = item
                .get("updated_at")
                .and_then(JsonValue::as_str)
                .unwrap_or(&created_at)
                .to_string();

            let tags = item
                .get("tags")
                .and_then(JsonValue::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            let rev_arr = item
                .get("revisions")
                .and_then(JsonValue::as_array)
                .ok_or_else(|| {
                    VaultError::InvalidFormat(format!("prompt '{}' missing 'revisions' array", slug))
                })?;

            let mut revisions = Vec::with_capacity(rev_arr.len());
            for rev in rev_arr {
                let version = rev
                    .get("version")
                    .and_then(JsonValue::as_u64)
                    .ok_or_else(|| {
                        VaultError::InvalidFormat(format!("prompt '{}' revision missing integer 'version'", slug))
                    })? as u32;
                let body = required_str(rev, "body")?;
                let note = rev
                    .get("note")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_string();
                let model = rev
                    .get("model")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(DEFAULT_MODEL)
                    .to_string();
                let r_created_at = rev
                    .get("created_at")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(&created_at)
                    .to_string();

                revisions.push(Revision {
                    version,
                    body,
                    note,
                    model,
                    created_at: r_created_at,
                });
            }

            if revisions.is_empty() {
                return Err(VaultError::InvalidFormat(format!(
                    "prompt '{}' must contain at least one revision",
                    slug
                )));
            }
            revisions.sort_by_key(|r| r.version);

            prompts.push(Prompt {
                slug,
                title,
                tags: normalize_tags(tags),
                created_at,
                updated_at: p_updated_at,
                revisions,
            });
        }

        prompts.sort_by(|a, b| a.slug.cmp(&b.slug));
        Ok(Self {
            schema_version,
            updated_at,
            prompts,
        })
    }
}

fn required_str(obj: &JsonValue, field: &str) -> Result<String, VaultError> {
    obj.get(field)
        .and_then(JsonValue::as_str)
        .map(|s| s.to_string())
        .ok_or_else(|| VaultError::InvalidFormat(format!("missing string field '{}'", field)))
}

/// Resolves the vault file path from CLI `--vault`, `PROMPTVAULT_PATH`, or `~/.promptvault/vault.json`.
pub fn resolve_vault_path(cli_override: Option<&str>) -> Result<PathBuf, VaultError> {
    if let Some(custom) = cli_override {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }

    if let Ok(env_path) = env::var(ENV_VAULT_PATH) {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }

    let home = resolve_home_dir().ok_or(VaultError::HomeDirUnavailable)?;
    Ok(home.join(".promptvault").join("vault.json"))
}

fn resolve_home_dir() -> Option<PathBuf> {
    if let Ok(home) = env::var("HOME") {
        if !home.trim().is_empty() {
            return Some(PathBuf::from(home));
        }
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        if !profile.trim().is_empty() {
            return Some(PathBuf::from(profile));
        }
    }
    if let (Ok(drive), Ok(path)) = (env::var("HOMEDRIVE"), env::var("HOMEPATH")) {
        let combined = format!("{}{}", drive, path);
        if !combined.trim().is_empty() {
            return Some(PathBuf::from(combined));
        }
    }
    None
}

/// Validates and normalizes a prompt slug to lowercase `[a-z0-9][a-z0-9_-]*`.
pub fn normalize_and_validate_slug(raw: &str) -> Result<String, VaultError> {
    let slug = raw.trim().to_ascii_lowercase();
    let mut bytes = slug.bytes();
    let Some(first) = bytes.next() else {
        return Err(VaultError::InvalidSlug(raw.to_string()));
    };
    if !first.is_ascii_alphanumeric() {
        return Err(VaultError::InvalidSlug(raw.to_string()));
    }
    if !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(VaultError::InvalidSlug(raw.to_string()));
    }
    Ok(slug)
}

/// Normalizes tags (trimmed, lowercase, non-empty, sorted & deduplicated).
pub fn normalize_tags(tags: Vec<String>) -> Vec<String> {
    let mut set = BTreeSet::new();
    for tag in tags {
        let cleaned = tag.trim().to_ascii_lowercase();
        if !cleaned.is_empty() {
            set.insert(cleaned);
        }
    }
    set.into_iter().collect()
}

fn humanize_slug(slug: &str) -> String {
    slug.split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn safe_markdown_fence(body: &str) -> String {
    let mut max_run = 0usize;
    let mut current = 0usize;
    for ch in body.chars() {
        if ch == '`' {
            current += 1;
            if current > max_run {
                max_run = current;
            }
        } else {
            current = 0;
        }
    }
    let fence_len = (max_run + 1).max(3);
    "`".repeat(fence_len)
}

/// Extracts a single-line snippet centered around the first case-insensitive match of `query`.
fn extract_snippet(text: &str, query: &str, radius_chars: usize) -> Option<String> {
    let normalized_text: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c })
        .collect();
    let orig_chars: Vec<char> = normalized_text.chars().collect();
    let query_chars: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
    if query_chars.is_empty() || orig_chars.is_empty() {
        return None;
    }

    // Build flattened lowercase char stream alongside original char indices for safe Unicode slicing.
    let mut lower_chars: Vec<char> = Vec::with_capacity(orig_chars.len());
    let mut orig_index_map: Vec<usize> = Vec::with_capacity(orig_chars.len());
    for (idx, &ch) in orig_chars.iter().enumerate() {
        for lc in ch.to_lowercase() {
            lower_chars.push(lc);
            orig_index_map.push(idx);
        }
    }

    if query_chars.len() > lower_chars.len() {
        return None;
    }

    let match_pos = lower_chars
        .windows(query_chars.len())
        .position(|win| win == query_chars.as_slice())?;

    let match_start_char = orig_index_map[match_pos];
    let match_end_char = orig_index_map[match_pos + query_chars.len() - 1] + 1;

    let slice_start = match_start_char.saturating_sub(radius_chars);
    let slice_end = (match_end_char + radius_chars).min(orig_chars.len());

    let mut snippet = String::new();
    if slice_start > 0 {
        snippet.push_str("...");
    }
    for &ch in &orig_chars[slice_start..slice_end] {
        snippet.push(ch);
    }
    if slice_end < orig_chars.len() {
        snippet.push_str("...");
    }
    Some(snippet.trim().to_string())
}

fn compact_preview(text: &str, max_chars: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c })
        .collect();
    let chars: Vec<char> = flat.trim().chars().collect();
    if chars.len() <= max_chars {
        chars.into_iter().collect()
    } else {
        let mut s: String = chars[..max_chars].iter().collect();
        s.push_str("...");
        s
    }
}

/// Formats the current system clock as an ISO-8601 UTC string (`YYYY-MM-DDTHH:MM:SSZ`)
/// using Howard Hinnant's civil calendar algorithm (zero dependencies).
pub fn current_utc_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    format_unix_utc(secs)
}

/// Converts Unix epoch seconds into an ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn format_unix_utc(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let sec_of_day = unix_secs.rem_euclid(86_400);

    let hour = sec_of_day / 3_600;
    let minute = (sec_of_day % 3_600) / 60;
    let second = sec_of_day % 60;

    // Howard Hinnant's civil_from_days algorithm (exact for proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let mut year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let day = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let month = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    if month <= 2 {
        year += 1;
    }

    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        year, month, day, hour, minute, second
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_unix_timestamps_accurately() {
        assert_eq!(format_unix_utc(0), "1970-01-01T00:00:00Z");
        // 2024 leap day
        assert_eq!(format_unix_utc(1_709_251_199), "2024-02-29T23:59:59Z");
        // 2026-01-01T00:00:00Z
        assert_eq!(format_unix_utc(1_767_225_600), "2026-01-01T00:00:00Z");
    }

    #[test]
    fn starter_vault_roundtrips_through_json() {
        let vault = Vault::with_starter_prompts();
        assert_eq!(vault.prompts.len(), 3);
        let serialized = vault.export_json();
        let parsed_json = json::parse(&serialized).expect("exported JSON must parse");
        let restored = Vault::from_json(&parsed_json).expect("vault schema must restore");
        assert_eq!(restored, vault);
    }

    #[test]
    fn validates_slugs_and_normalizes_tags() {
        assert_eq!(normalize_and_validate_slug("Code-Review_26").unwrap(), "code-review_26");
        assert!(normalize_and_validate_slug("").is_err());
        assert!(normalize_and_validate_slug("-leading-dash").is_err());
        assert!(normalize_and_validate_slug("has space").is_err());

        let tags = normalize_tags(vec![
            " Rust ".to_string(),
            "ai".to_string(),
            "RUST".to_string(),
            "".to_string(),
        ]);
        assert_eq!(tags, vec!["ai".to_string(), "rust".to_string()]);
    }

    #[test]
    fn search_ranks_and_extracts_unicode_snippets() {
        let mut vault = Vault::with_starter_prompts();
        vault
            .upsert_prompt(PromptUpsert {
                slug: "i18n-check".to_string(),
                title: Some("Unicode Audit".to_string()),
                tags: Some(vec!["localization".to_string()]),
                model: Some("gpt-5".to_string()),
                body: "Check translation quality for Привет мир and 東京 telemetry.".to_string(),
                note: None,
            })
            .unwrap();

        let hits = vault.search("привет");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].slug, "i18n-check");
        assert!(hits[0].snippet.contains("Привет"));
        assert!(hits[0].matched_fields.contains(&"body".to_string()));
    }

    #[test]
    fn markdown_export_uses_safe_code_fence() {
        let vault = Vault::with_starter_prompts();
        let md = vault.export_markdown();
        assert!(md.contains("# PromptVault Handbook"));
        assert!(md.contains("````text")); // code-review body already contains ```
        assert!(md.contains("## code-review"));
        assert!(md.contains("## system-architect"));
        assert!(md.contains("## bug-triage"));
    }
}
