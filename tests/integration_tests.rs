//! Integration tests covering vault persistence, versioning, rendering, diffing,
//! searching, exporting, and end-to-end CLI execution in isolated temporary directories.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use promptvault_cli::json;
use promptvault_cli::storage::{PromptUpsert, Vault, ENV_VAULT_PATH};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "promptvault-cli-test-{}-{}-{}",
            label,
            std::process::id(),
            id
        ));
        fs::create_dir_all(&dir).expect("failed to create temp test directory");
        Self { path: dir }
    }

    fn vault_path(&self) -> PathBuf {
        self.path.join("vault.json")
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_promptvault-cli")
}

fn run_cli(vault: &Path, args: &[&str]) -> Output {
    Command::new(bin_path())
        .arg("--vault")
        .arg(vault)
        .arg("--no-color")
        .args(args)
        .output()
        .expect("failed to execute promptvault-cli binary")
}

#[test]
fn vault_disk_crud_versioning_and_delete() {
    let tmp = TempDir::new("crud");
    let vault_file = tmp.vault_path();

    let mut vault = Vault::with_starter_prompts();
    vault.save(&vault_file).expect("save starter vault");

    let mut loaded = Vault::load(&vault_file).expect("reload vault");
    assert_eq!(loaded.prompts.len(), 3);

    // Create v1 of a custom prompt
    let (v1, created) = loaded
        .upsert_prompt(PromptUpsert {
            slug: "sql-tuning".to_string(),
            title: Some("PostgreSQL Query Optimizer".to_string()),
            tags: Some(vec!["postgres".to_string(), "performance".to_string()]),
            model: Some("gpt-5".to_string()),
            body: "Optimize this SQL query for {{engine|PostgreSQL 17}}:\n{{query}}".to_string(),
            note: Some("Initial SQL tuning prompt".to_string()),
        })
        .expect("create v1");
    assert_eq!(v1, 1);
    assert!(created);

    // Append v2 inheriting model and tags
    let (v2, created2) = loaded
        .upsert_prompt(PromptUpsert {
            slug: "sql-tuning".to_string(),
            title: None,
            tags: None,
            model: None,
            body: "Optimize this SQL query for {{engine|PostgreSQL 17}} with EXPLAIN ANALYZE:\n{{query}}".to_string(),
            note: Some("Require EXPLAIN ANALYZE breakdown".to_string()),
        })
        .expect("append v2");
    assert_eq!(v2, 2);
    assert!(!created2);

    loaded.save(&vault_file).expect("save updated vault");

    let reloaded = Vault::load(&vault_file).expect("reload updated vault");
    let prompt = reloaded.get_prompt("sql-tuning").expect("prompt exists");
    assert_eq!(prompt.revisions.len(), 2);
    assert_eq!(prompt.latest().unwrap().version, 2);
    assert_eq!(prompt.latest().unwrap().model, "gpt-5");
    assert_eq!(prompt.tags, vec!["performance".to_string(), "postgres".to_string()]);

    let mut mutable = reloaded;
    mutable.delete_prompt("sql-tuning").expect("delete prompt");
    mutable.save(&vault_file).expect("save after delete");

    let final_vault = Vault::load(&vault_file).expect("reload final vault");
    assert!(final_vault.get_prompt("sql-tuning").is_err());
    assert_eq!(final_vault.prompts.len(), 3);
}

#[test]
fn cli_init_refuses_overwrite_without_force_and_allows_force() {
    let tmp = TempDir::new("cli-init");
    let vault = tmp.vault_path();

    let out1 = run_cli(&vault, &["init"]);
    assert!(out1.status.success(), "stderr: {}", String::from_utf8_lossy(&out1.stderr));
    let stdout1 = String::from_utf8_lossy(&out1.stdout);
    assert!(stdout1.contains("code-review"));
    assert!(stdout1.contains("system-architect"));
    assert!(stdout1.contains("bug-triage"));

    // Second init without --force must fail cleanly
    let out2 = run_cli(&vault, &["init"]);
    assert!(!out2.status.success());
    assert!(String::from_utf8_lossy(&out2.stderr).contains("--force"));

    // With --force it must succeed
    let out3 = run_cli(&vault, &["init", "--force"]);
    assert!(out3.status.success());
}

#[test]
fn cli_add_from_body_and_file_history_and_diff() {
    let tmp = TempDir::new("cli-add-diff");
    let vault = tmp.vault_path();
    assert!(run_cli(&vault, &["init"]).status.success());

    // Add v1 inline
    let add1 = run_cli(
        &vault,
        &[
            "add",
            "release-notes",
            "--title",
            "Changelog Generator",
            "--tags",
            "docs,release",
            "--model",
            "claude-sonnet-4-5",
            "--note",
            "v1 draft",
            "--body",
            "Draft release notes for {{project}} {{version|v1.0.0}}.\nKeep it concise.",
        ],
    );
    assert!(add1.status.success(), "stderr: {}", String::from_utf8_lossy(&add1.stderr));
    assert!(String::from_utf8_lossy(&add1.stdout).contains("Created prompt release-notes (v1)"));

    // Add v2 from file
    let v2_file = tmp.path().join("release_v2.txt");
    fs::write(
        &v2_file,
        "Draft release notes for {{project}} {{version|v1.0.0}}.\nGroup into Added, Changed, Fixed.\nInclude upgrade notes.",
    )
    .expect("write v2 file");

    let add2 = run_cli(
        &vault,
        &[
            "add",
            "release-notes",
            "--file",
            v2_file.to_str().unwrap(),
            "--note",
            "structured sections",
        ],
    );
    assert!(add2.status.success(), "stderr: {}", String::from_utf8_lossy(&add2.stderr));
    assert!(String::from_utf8_lossy(&add2.stdout).contains("Updated prompt release-notes (v2)"));

    // History lists both revisions
    let hist = run_cli(&vault, &["history", "release-notes"]);
    assert!(hist.status.success());
    let hist_out = String::from_utf8_lossy(&hist.stdout);
    assert!(hist_out.contains("v2"));
    assert!(hist_out.contains("v1"));
    assert!(hist_out.contains("structured sections"));
    assert!(hist_out.contains("v1 draft"));

    // Diff v1 vs v2 shows unified diff changes
    let diff_out = run_cli(&vault, &["diff", "release-notes", "1", "2"]);
    assert!(diff_out.status.success());
    let diff_text = String::from_utf8_lossy(&diff_out.stdout);
    assert!(diff_text.contains("-Keep it concise."));
    assert!(diff_text.contains("+Group into Added, Changed, Fixed."));
    assert!(diff_text.contains("+Include upgrade notes."));
    assert!(diff_text.contains("+2 -1"));
}

#[test]
fn cli_render_substitutes_vars_uses_defaults_and_fails_on_missing() {
    let tmp = TempDir::new("cli-render");
    let vault = tmp.vault_path();
    assert!(run_cli(&vault, &["init"]).status.success());

    // Missing required `code` variable fails clearly
    let missing = run_cli(&vault, &["render", "code-review"]);
    assert!(!missing.status.success());
    let err = String::from_utf8_lossy(&missing.stderr);
    assert!(err.contains("missing required template variable(s): code"));
    assert!(err.contains("--var code=<value>"));

    // Providing required `code` succeeds and applies defaults for `language` and `focus`
    let rendered = run_cli(
        &vault,
        &[
            "render",
            "code-review",
            "--var",
            "code=fn add(a: i32, b: i32) -> i32 { a + b }",
            "--var",
            "language=Rust 2026",
        ],
    );
    assert!(rendered.status.success(), "stderr: {}", String::from_utf8_lossy(&rendered.stderr));
    let body = String::from_utf8_lossy(&rendered.stdout);
    assert!(body.contains("Language / Stack: Rust 2026"));
    assert!(body.contains("correctness, security, performance, and maintainability"));
    assert!(body.contains("fn add(a: i32, b: i32) -> i32 { a + b }"));
}

#[test]
fn cli_get_specific_version_and_raw_mode() {
    let tmp = TempDir::new("cli-get");
    let vault = tmp.vault_path();
    assert!(run_cli(&vault, &["init"]).status.success());
    assert!(run_cli(
        &vault,
        &["add", "bug-triage", "--body", "Short v2 triage for {{service}}"]
    )
    .status
    .success());

    let meta = run_cli(&vault, &["get", "bug-triage"]);
    assert!(meta.status.success());
    let meta_out = String::from_utf8_lossy(&meta.stdout);
    assert!(meta_out.contains("v2/2"));
    assert!(meta_out.contains("GPT ~"));
    assert!(meta_out.contains("Claude ~"));
    assert!(meta_out.contains("Gemini ~"));

    let raw_v1 = run_cli(&vault, &["get", "bug-triage", "--version", "1", "--raw"]);
    assert!(raw_v1.status.success());
    let raw_out = String::from_utf8_lossy(&raw_v1.stdout);
    assert!(raw_out.contains("Site Reliability"));
    assert!(!raw_out.contains("Title:"));
}

#[test]
fn cli_list_table_json_and_tag_filtering() {
    let tmp = TempDir::new("cli-list");
    let vault = tmp.vault_path();
    assert!(run_cli(&vault, &["init"]).status.success());

    let table = run_cli(&vault, &["list", "--tag", "sre"]);
    assert!(table.status.success());
    let table_out = String::from_utf8_lossy(&table.stdout);
    assert!(table_out.contains("bug-triage"));
    assert!(!table_out.contains("system-architect"));

    let json_out = run_cli(&vault, &["list", "--format", "json"]);
    assert!(json_out.status.success());
    let parsed = json::parse(&String::from_utf8_lossy(&json_out.stdout))
        .expect("list --format json must emit valid JSON");
    let arr = parsed.as_array().expect("root should be array");
    assert_eq!(arr.len(), 3);
    assert_eq!(arr[0].get("slug").and_then(json::JsonValue::as_str), Some("bug-triage"));
}

#[test]
fn cli_search_export_and_delete() {
    let tmp = TempDir::new("cli-search-export");
    let vault = tmp.vault_path();
    assert!(run_cli(&vault, &["init"]).status.success());

    // Search across body text
    let search = run_cli(&vault, &["search", "OpenTelemetry"]);
    assert!(search.status.success());
    let search_out = String::from_utf8_lossy(&search.stdout);
    assert!(search_out.contains("system-architect"));
    assert!(search_out.contains("OpenTelemetry"));

    // Export Markdown handbook to file
    let md_path = tmp.path().join("exports").join("handbook.md");
    let exp_md = run_cli(
        &vault,
        &["export", "--format", "md", "--output", md_path.to_str().unwrap()],
    );
    assert!(exp_md.status.success());
    let md_content = fs::read_to_string(&md_path).expect("markdown export file exists");
    assert!(md_content.contains("# PromptVault Handbook"));
    assert!(md_content.contains("## code-review"));

    // Export JSON backup to stdout and parse it
    let exp_json = run_cli(&vault, &["export", "--format", "json"]);
    assert!(exp_json.status.success());
    let parsed = json::parse(&String::from_utf8_lossy(&exp_json.stdout))
        .expect("exported JSON must be valid");
    assert_eq!(
        parsed
            .get("prompts")
            .and_then(json::JsonValue::as_array)
            .map(|a| a.len()),
        Some(3)
    );

    // Delete a prompt and confirm it is gone
    let del = run_cli(&vault, &["delete", "bug-triage"]);
    assert!(del.status.success());
    let after_del = run_cli(&vault, &["get", "bug-triage"]);
    assert!(!after_del.status.success());
}

#[test]
fn cli_respects_promptvault_path_env_variable() {
    let tmp = TempDir::new("cli-env");
    let vault = tmp.vault_path();

    let init = Command::new(bin_path())
        .env(ENV_VAULT_PATH, &vault)
        .args(["init", "--no-color"])
        .output()
        .expect("run init with PROMPTVAULT_PATH");
    assert!(init.status.success(), "stderr: {}", String::from_utf8_lossy(&init.stderr));
    assert!(vault.exists(), "vault should be created at PROMPTVAULT_PATH");

    let list = Command::new(bin_path())
        .env(ENV_VAULT_PATH, &vault)
        .args(["list", "--format", "json"])
        .output()
        .expect("run list with PROMPTVAULT_PATH");
    assert!(list.status.success());
    let parsed = json::parse(&String::from_utf8_lossy(&list.stdout)).expect("valid JSON");
    assert_eq!(parsed.as_array().unwrap().len(), 3);
}
