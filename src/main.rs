//! `promptvault-cli` — Cross-platform zero-dependency CLI for managing, versioning,
//! diffing, and rendering AI prompts.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use promptvault_cli::diff;
use promptvault_cli::json::JsonValue;
use promptvault_cli::storage::{self, PromptUpsert, Vault, VaultError};
use promptvault_cli::template;
use promptvault_cli::tokens;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy)]
struct Palette {
    enabled: bool,
}

impl Palette {
    fn new(no_color_flag: bool) -> Self {
        let env_no_color = env::var_os("NO_COLOR").is_some();
        Self {
            enabled: !no_color_flag && !env_no_color,
        }
    }

    fn wrap(&self, code: &str, text: &str) -> String {
        if self.enabled {
            format!("\x1b[{}m{}\x1b[0m", code, text)
        } else {
            text.to_string()
        }
    }

    fn bold(&self, text: &str) -> String {
        self.wrap("1", text)
    }

    fn dim(&self, text: &str) -> String {
        self.wrap("2", text)
    }

    fn green(&self, text: &str) -> String {
        self.wrap("32", text)
    }

    fn yellow(&self, text: &str) -> String {
        self.wrap("33", text)
    }

    fn cyan(&self, text: &str) -> String {
        self.wrap("36", text)
    }

    fn red(&self, text: &str) -> String {
        self.wrap("31", text)
    }
}

fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    match run(&raw_args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let palette = Palette::new(raw_args.iter().any(|a| a == "--no-color"));
            eprintln!("{} {}", palette.red("error:"), err);
            ExitCode::FAILURE
        }
    }
}

fn run(raw_args: &[String]) -> Result<(), String> {
    let (vault_override, no_color, args) = extract_global_flags(raw_args)?;
    let palette = Palette::new(no_color);

    if args.is_empty() {
        print_global_help(&palette);
        return Ok(());
    }

    match args[0].as_str() {
        "-h" | "--help" | "help" => {
            if let Some(sub) = args.get(1) {
                print_subcommand_help(sub, &palette)?;
            } else {
                print_global_help(&palette);
            }
            Ok(())
        }
        "-V" | "--version" | "version" => {
            println!("promptvault-cli {}", VERSION);
            Ok(())
        }
        cmd => {
            let sub_args = &args[1..];
            if sub_args.iter().any(|a| a == "-h" || a == "--help") {
                return print_subcommand_help(cmd, &palette);
            }
            let vault_path = storage::resolve_vault_path(vault_override.as_deref())
                .map_err(|e| e.to_string())?;

            match cmd {
                "init" => cmd_init(&vault_path, sub_args, &palette),
                "add" => cmd_add(&vault_path, sub_args, &palette),
                "get" => cmd_get(&vault_path, sub_args, &palette),
                "render" => cmd_render(&vault_path, sub_args, &palette),
                "list" => cmd_list(&vault_path, sub_args, &palette),
                "search" => cmd_search(&vault_path, sub_args, &palette),
                "history" => cmd_history(&vault_path, sub_args, &palette),
                "diff" => cmd_diff(&vault_path, sub_args, &palette),
                "export" => cmd_export(&vault_path, sub_args, &palette),
                "delete" => cmd_delete(&vault_path, sub_args, &palette),
                other => Err(format!(
                    "unknown subcommand '{}'. Run `promptvault-cli --help` to see available commands.",
                    other
                )),
            }
        }
    }
}

/// Extracts `--vault <path>` / `--vault=<path>` and `--no-color` anywhere in the argument list.
fn extract_global_flags(raw: &[String]) -> Result<(Option<String>, bool, Vec<String>), String> {
    let mut vault_override: Option<String> = None;
    let mut no_color = false;
    let mut remaining = Vec::with_capacity(raw.len());

    let mut i = 0;
    while i < raw.len() {
        let arg = &raw[i];
        if arg == "--no-color" {
            no_color = true;
            i += 1;
        } else if arg == "--vault" {
            let value = raw
                .get(i + 1)
                .ok_or_else(|| "missing path value after `--vault`".to_string())?;
            vault_override = Some(value.clone());
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--vault=") {
            if val.is_empty() {
                return Err("`--vault=` requires a non-empty file path".to_string());
            }
            vault_override = Some(val.to_string());
            i += 1;
        } else {
            remaining.push(arg.clone());
            i += 1;
        }
    }

    Ok((vault_override, no_color, remaining))
}

fn next_flag_value(args: &[String], i: &mut usize, flag_name: &str) -> Result<String, String> {
    let val = args
        .get(*i + 1)
        .ok_or_else(|| format!("missing value for `{}`", flag_name))?;
    *i += 2;
    Ok(val.clone())
}

fn parse_version_arg(raw: &str) -> Result<u32, String> {
    let cleaned = raw
        .trim()
        .strip_prefix('v')
        .or_else(|| raw.trim().strip_prefix('V'))
        .unwrap_or(raw.trim());
    let num = cleaned
        .parse::<u32>()
        .map_err(|_| format!("invalid version number '{}': expected positive integer (e.g. 1 or v1)", raw))?;
    if num == 0 {
        return Err("version numbers start at 1".to_string());
    }
    Ok(num)
}

fn cmd_init(vault_path: &PathBuf, args: &[String], palette: &Palette) -> Result<(), String> {
    let mut force = false;
    for arg in args {
        match arg.as_str() {
            "--force" | "-f" => force = true,
            other => return Err(format!("unexpected argument '{}' for `init`", other)),
        }
    }

    let _lock = storage::acquire_vault_lock(vault_path).map_err(|e| e.to_string())?;

    if vault_path.exists() && !force {
        return Err(VaultError::VaultAlreadyExists(vault_path.clone()).to_string());
    }

    let mut vault = Vault::with_starter_prompts();
    vault.save(vault_path).map_err(|e| e.to_string())?;

    println!(
        "{} Initialized PromptVault at {}",
        palette.green("✓"),
        palette.bold(&vault_path.display().to_string())
    );
    println!(
        "  Seeded {} curated 2026 starter prompts:",
        palette.cyan(&vault.prompts.len().to_string())
    );
    for prompt in &vault.prompts {
        let model = prompt.latest().map(|r| r.model.as_str()).unwrap_or("-");
        println!(
            "    - {} {} {}",
            palette.bold(&prompt.slug),
            palette.dim(&format!("[{}]", model)),
            prompt.title
        );
    }
    Ok(())
}

fn cmd_add(vault_path: &PathBuf, args: &[String], palette: &Palette) -> Result<(), String> {
    let mut slug: Option<String> = None;
    let mut title: Option<String> = None;
    let mut tags: Option<Vec<String>> = None;
    let mut model: Option<String> = None;
    let mut note: Option<String> = None;
    let mut body: Option<String> = None;
    let mut file_path: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--title" || arg == "-t" {
            title = Some(next_flag_value(args, &mut i, "--title")?);
        } else if let Some(val) = arg.strip_prefix("--title=") {
            title = Some(val.to_string());
            i += 1;
        } else if arg == "--tags" {
            let raw = next_flag_value(args, &mut i, "--tags")?;
            tags = Some(raw.split(',').map(|s| s.to_string()).collect());
        } else if let Some(val) = arg.strip_prefix("--tags=") {
            tags = Some(val.split(',').map(|s| s.to_string()).collect());
            i += 1;
        } else if arg == "--model" || arg == "-m" {
            model = Some(next_flag_value(args, &mut i, "--model")?);
        } else if let Some(val) = arg.strip_prefix("--model=") {
            model = Some(val.to_string());
            i += 1;
        } else if arg == "--note" || arg == "-n" {
            note = Some(next_flag_value(args, &mut i, "--note")?);
        } else if let Some(val) = arg.strip_prefix("--note=") {
            note = Some(val.to_string());
            i += 1;
        } else if arg == "--body" || arg == "-b" {
            body = Some(next_flag_value(args, &mut i, "--body")?);
        } else if let Some(val) = arg.strip_prefix("--body=") {
            body = Some(val.to_string());
            i += 1;
        } else if arg == "--file" || arg == "-f" {
            file_path = Some(next_flag_value(args, &mut i, "--file")?);
        } else if let Some(val) = arg.strip_prefix("--file=") {
            file_path = Some(val.to_string());
            i += 1;
        } else if arg.starts_with('-') {
            return Err(format!("unknown option '{}' for `add`", arg));
        } else if slug.is_none() {
            slug = Some(arg.to_string());
            i += 1;
        } else {
            return Err(format!("unexpected positional argument '{}' for `add`", arg));
        }
    }

    let slug = slug.ok_or_else(|| {
        "missing `<slug>` argument. Usage: promptvault-cli add <slug> --body \"...\"".to_string()
    })?;

    if body.is_some() && file_path.is_some() {
        return Err("cannot specify both `--body` and `--file` at the same time".to_string());
    }

    let resolved_body = match (body, file_path) {
        (Some(b), None) => b.replace("\r\n", "\n"),
        (None, Some(path)) => {
            let content = if path == "-" {
                let mut buf = String::new();
                io::stdin()
                    .read_to_string(&mut buf)
                    .map_err(|e| format!("failed to read prompt body from stdin: {}", e))?;
                buf
            } else {
                fs::read_to_string(&path)
                    .map_err(|e| format!("failed to read prompt file '{}': {}", path, e))?
            };
            content.replace("\r\n", "\n")
        }
        (None, None) => {
            return Err("provide prompt content with `--body \"...\"` or `--file <path>` (use `-` for stdin)".to_string());
        }
        (Some(_), Some(_)) => unreachable!(),
    };

    if resolved_body.trim().is_empty() {
        return Err("prompt body cannot be empty".to_string());
    }

    // Validate template syntax before persisting so broken placeholders are caught early.
    let discovered_vars = template::extract_variables(&resolved_body)
        .map_err(|e| format!("invalid template syntax in prompt body: {}", e))?;

    let _lock = storage::acquire_vault_lock(vault_path).map_err(|e| e.to_string())?;

    let mut vault = if vault_path.exists() {
        Vault::load(vault_path).map_err(|e| e.to_string())?
    } else {
        Vault::empty()
    };

    let est = tokens::estimate(&resolved_body);
    let normalized_slug = storage::normalize_and_validate_slug(&slug).map_err(|e| e.to_string())?;

    let (version, created) = vault
        .upsert_prompt(PromptUpsert {
            slug: normalized_slug.clone(),
            title,
            tags,
            model,
            body: resolved_body,
            note,
        })
        .map_err(|e| e.to_string())?;

    vault.save(vault_path).map_err(|e| e.to_string())?;

    let action = if created { "Created" } else { "Updated" };
    println!(
        "{} {} prompt {} ({})",
        palette.green("✓"),
        action,
        palette.bold(&normalized_slug),
        palette.cyan(&format!("v{}", version))
    );
    println!(
        "  Tokens: GPT ~{} | Claude ~{} | Gemini ~{}  ({} words, {} vars)",
        est.gpt_tokens,
        est.claude_tokens,
        est.gemini_tokens,
        est.words,
        discovered_vars.len()
    );
    Ok(())
}

fn cmd_get(vault_path: &PathBuf, args: &[String], palette: &Palette) -> Result<(), String> {
    let mut slug: Option<String> = None;
    let mut version: Option<u32> = None;
    let mut raw = false;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--version" || arg == "-v" {
            let val = next_flag_value(args, &mut i, "--version")?;
            version = Some(parse_version_arg(&val)?);
        } else if let Some(val) = arg.strip_prefix("--version=") {
            version = Some(parse_version_arg(val)?);
            i += 1;
        } else if arg == "--raw" {
            raw = true;
            i += 1;
        } else if arg.starts_with('-') {
            return Err(format!("unknown option '{}' for `get`", arg));
        } else if slug.is_none() {
            slug = Some(arg.to_string());
            i += 1;
        } else {
            return Err(format!("unexpected argument '{}' for `get`", arg));
        }
    }

    let slug = slug.ok_or_else(|| "missing `<slug>`. Usage: promptvault-cli get <slug> [--version N]".to_string())?;
    let vault = Vault::load(vault_path).map_err(|e| e.to_string())?;
    let prompt = vault.get_prompt(&slug).map_err(|e| e.to_string())?;
    let rev = prompt.resolve_revision(version).map_err(|e| e.to_string())?;

    if raw {
        print!("{}", rev.body);
        if !rev.body.ends_with('\n') {
            println!();
        }
        return Ok(());
    }

    let est = tokens::estimate(&rev.body);
    let vars = template::extract_variables(&rev.body).unwrap_or_default();
    let tags_str = if prompt.tags.is_empty() {
        "-".to_string()
    } else {
        prompt.tags.join(", ")
    };

    println!(
        "{}  {}",
        palette.bold(&prompt.slug),
        palette.cyan(&format!("v{}/{}", rev.version, prompt.revisions.len()))
    );
    println!("  {} {}", palette.dim("Title:    "), prompt.title);
    println!("  {} {}", palette.dim("Model:    "), rev.model);
    println!("  {} {}", palette.dim("Tags:     "), tags_str);
    println!("  {} {}", palette.dim("Updated:  "), rev.created_at);
    println!("  {} {}", palette.dim("Note:     "), rev.note);
    println!(
        "  {} GPT ~{} | Claude ~{} | Gemini ~{} ({} chars, {} words, {} lines)",
        palette.dim("Tokens:   "),
        est.gpt_tokens,
        est.claude_tokens,
        est.gemini_tokens,
        est.chars,
        est.words,
        est.lines
    );

    if vars.is_empty() {
        println!("  {} none", palette.dim("Variables:"));
    } else {
        let formatted: Vec<String> = vars
            .iter()
            .map(|v| match &v.default {
                Some(def) => format!("{}={}", v.name, def),
                None => format!("{}*", v.name),
            })
            .collect();
        println!("  {} {}", palette.dim("Variables:"), formatted.join(", "));
    }

    println!("{}", palette.dim("────────────────────────────────────────────────────────────────"));
    println!("{}", rev.body);
    Ok(())
}

fn cmd_render(vault_path: &PathBuf, args: &[String], palette: &Palette) -> Result<(), String> {
    let mut slug: Option<String> = None;
    let mut version: Option<u32> = None;
    let mut vars: BTreeMap<String, String> = BTreeMap::new();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--var" || arg == "-v" {
            let pair = next_flag_value(args, &mut i, "--var")?;
            insert_var_pair(&mut vars, &pair)?;
        } else if let Some(val) = arg.strip_prefix("--var=") {
            insert_var_pair(&mut vars, val)?;
            i += 1;
        } else if arg == "--version" {
            let val = next_flag_value(args, &mut i, "--version")?;
            version = Some(parse_version_arg(&val)?);
        } else if let Some(val) = arg.strip_prefix("--version=") {
            version = Some(parse_version_arg(val)?);
            i += 1;
        } else if arg.starts_with('-') {
            return Err(format!("unknown option '{}' for `render`", arg));
        } else if slug.is_none() {
            slug = Some(arg.to_string());
            i += 1;
        } else {
            return Err(format!("unexpected argument '{}' for `render`", arg));
        }
    }

    let slug = slug.ok_or_else(|| {
        "missing `<slug>`. Usage: promptvault-cli render <slug> [--var key=value ...]".to_string()
    })?;

    let vault = Vault::load(vault_path).map_err(|e| e.to_string())?;
    let prompt = vault.get_prompt(&slug).map_err(|e| e.to_string())?;
    let rev = prompt.resolve_revision(version).map_err(|e| e.to_string())?;

    let rendered = template::render(&rev.body, &vars).map_err(|e| e.to_string())?;
    if !rendered.unused_vars.is_empty() {
        eprintln!(
            "{} unused variable(s) passed for '{}': {}",
            palette.yellow("warning:"),
            prompt.slug,
            rendered.unused_vars.join(", ")
        );
    }

    print!("{}", rendered.output);
    if !rendered.output.ends_with('\n') {
        println!();
    }
    Ok(())
}

fn insert_var_pair(vars: &mut BTreeMap<String, String>, pair: &str) -> Result<(), String> {
    let Some((k, v)) = pair.split_once('=') else {
        return Err(format!(
            "invalid `--var` format '{}': expected `key=value`",
            pair
        ));
    };
    let key = k.trim();
    if key.is_empty() {
        return Err(format!("empty variable name in `--var {}`", pair));
    }
    vars.insert(key.to_string(), v.to_string());
    Ok(())
}

fn cmd_list(vault_path: &PathBuf, args: &[String], palette: &Palette) -> Result<(), String> {
    let mut tag_filter: Option<String> = None;
    let mut format = "table".to_string();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--tag" || arg == "-t" {
            tag_filter = Some(next_flag_value(args, &mut i, "--tag")?);
        } else if let Some(val) = arg.strip_prefix("--tag=") {
            tag_filter = Some(val.to_string());
            i += 1;
        } else if arg == "--format" || arg == "-f" {
            format = next_flag_value(args, &mut i, "--format")?.to_ascii_lowercase();
        } else if let Some(val) = arg.strip_prefix("--format=") {
            format = val.to_ascii_lowercase();
            i += 1;
        } else {
            return Err(format!("unexpected argument '{}' for `list`", arg));
        }
    }

    let vault = Vault::load(vault_path).map_err(|e| e.to_string())?;
    let prompts = vault.list_prompts(tag_filter.as_deref());

    match format.as_str() {
        "json" => {
            let items: Vec<JsonValue> = prompts
                .iter()
                .filter_map(|p| {
                    let latest = p.latest()?;
                    let est = tokens::estimate(&latest.body);
                    Some(JsonValue::Object(vec![
                        ("slug".to_string(), JsonValue::Str(p.slug.clone())),
                        ("title".to_string(), JsonValue::Str(p.title.clone())),
                        (
                            "latest_version".to_string(),
                            JsonValue::Int(latest.version as i64),
                        ),
                        (
                            "revisions".to_string(),
                            JsonValue::Int(p.revisions.len() as i64),
                        ),
                        ("model".to_string(), JsonValue::Str(latest.model.clone())),
                        (
                            "tags".to_string(),
                            JsonValue::Array(p.tags.iter().cloned().map(JsonValue::Str).collect()),
                        ),
                        (
                            "tokens".to_string(),
                            JsonValue::Object(vec![
                                ("gpt".to_string(), JsonValue::Int(est.gpt_tokens as i64)),
                                (
                                    "claude".to_string(),
                                    JsonValue::Int(est.claude_tokens as i64),
                                ),
                                (
                                    "gemini".to_string(),
                                    JsonValue::Int(est.gemini_tokens as i64),
                                ),
                                ("words".to_string(), JsonValue::Int(est.words as i64)),
                                ("chars".to_string(), JsonValue::Int(est.chars as i64)),
                            ]),
                        ),
                        ("updated_at".to_string(), JsonValue::Str(p.updated_at.clone())),
                    ]))
                })
                .collect();
            print!("{}", JsonValue::Array(items).to_json_pretty());
            Ok(())
        }
        "table" => {
            if prompts.is_empty() {
                if let Some(tag) = tag_filter {
                    println!("No prompts found with tag '{}'.", tag);
                } else {
                    println!("Vault is empty. Add a prompt with `promptvault-cli add <slug> --body \"...\"`.");
                }
                return Ok(());
            }

            let mut rows: Vec<[String; 6]> = Vec::with_capacity(prompts.len());
            for p in &prompts {
                let Some(latest) = p.latest() else { continue };
                let est = tokens::estimate(&latest.body);
                let tok = format!("~{}", est.for_model(&latest.model));
                let tags = if p.tags.is_empty() {
                    "-".to_string()
                } else {
                    p.tags.join(",")
                };
                rows.push([
                    p.slug.clone(),
                    format!("v{}", latest.version),
                    latest.model.clone(),
                    tok,
                    truncate_chars(&tags, 26),
                    truncate_chars(&p.title, 42),
                ]);
            }

            let headers = ["SLUG", "VER", "MODEL", "TOKENS", "TAGS", "TITLE"];
            let mut widths = [0usize; 6];
            for col in 0..6 {
                widths[col] = headers[col].len();
                for row in &rows {
                    widths[col] = widths[col].max(row[col].chars().count());
                }
            }

            let header_line = format!(
                "{:<w0$}  {:<w1$}  {:<w2$}  {:>w3$}  {:<w4$}  {:<w5$}",
                headers[0],
                headers[1],
                headers[2],
                headers[3],
                headers[4],
                headers[5],
                w0 = widths[0],
                w1 = widths[1],
                w2 = widths[2],
                w3 = widths[3],
                w4 = widths[4],
                w5 = widths[5],
            );
            println!("{}", palette.bold(&header_line));
            let total_width: usize = widths.iter().sum::<usize>() + 10;
            println!("{}", palette.dim(&"─".repeat(total_width)));

            for row in &rows {
                println!(
                    "{}  {}  {:<w2$}  {:>w3$}  {:<w4$}  {}",
                    palette.bold(&pad_right(&row[0], widths[0])),
                    palette.cyan(&pad_right(&row[1], widths[1])),
                    row[2],
                    row[3],
                    row[4],
                    row[5],
                    w2 = widths[2],
                    w3 = widths[3],
                    w4 = widths[4],
                );
            }
            println!(
                "\n{} {} prompt(s) in {}",
                palette.dim("Total:"),
                rows.len(),
                palette.dim(&vault_path.display().to_string())
            );
            Ok(())
        }
        other => Err(format!(
            "unsupported list format '{}': expected `table` or `json`",
            other
        )),
    }
}

fn cmd_search(vault_path: &PathBuf, args: &[String], palette: &Palette) -> Result<(), String> {
    if args.is_empty() {
        return Err("missing `<query>`. Usage: promptvault-cli search <query>".to_string());
    }
    let query = args.join(" ");
    let vault = Vault::load(vault_path).map_err(|e| e.to_string())?;
    let hits = vault.search(&query);

    if hits.is_empty() {
        println!("No prompts matched '{}'.", query);
        return Ok(());
    }

    println!(
        "Found {} match(es) for {}:\n",
        palette.cyan(&hits.len().to_string()),
        palette.bold(&format!("\"{}\"", query))
    );
    for hit in hits {
        let fields = hit.matched_fields.join(", ");
        println!(
            "{} {} {}  {}",
            palette.bold(&hit.slug),
            palette.cyan(&format!("v{}", hit.latest_version)),
            palette.dim(&format!("[{}]", hit.model)),
            palette.yellow(&format!("matched: {}", fields))
        );
        println!("  {}", hit.title);
        println!("  {}", palette.dim(&hit.snippet));
        println!();
    }
    Ok(())
}

fn cmd_history(vault_path: &PathBuf, args: &[String], palette: &Palette) -> Result<(), String> {
    if args.len() != 1 {
        return Err("Usage: promptvault-cli history <slug>".to_string());
    }
    let slug = &args[0];
    let vault = Vault::load(vault_path).map_err(|e| e.to_string())?;
    let prompt = vault.get_prompt(slug).map_err(|e| e.to_string())?;

    println!(
        "{} — {} ({} revision(s))",
        palette.bold(&prompt.slug),
        prompt.title,
        prompt.revisions.len()
    );
    println!("{}", palette.dim("────────────────────────────────────────────────────────────────────────"));

    for rev in prompt.revisions.iter().rev() {
        let est = tokens::estimate(&rev.body);
        let latest_badge = if Some(rev.version) == prompt.latest().map(|r| r.version) {
            format!(" {}", palette.green("(latest)"))
        } else {
            String::new()
        };
        println!(
            "{}{}  {}  {}  ~{} tok  {}",
            palette.cyan(&format!("v{:<3}", rev.version)),
            latest_badge,
            palette.dim(&rev.created_at),
            rev.model,
            est.for_model(&rev.model),
            rev.note
        );
    }
    Ok(())
}

fn cmd_diff(vault_path: &PathBuf, args: &[String], palette: &Palette) -> Result<(), String> {
    if args.len() != 3 {
        return Err("Usage: promptvault-cli diff <slug> <v1> <v2>".to_string());
    }
    let slug = &args[0];
    let v1 = parse_version_arg(&args[1])?;
    let v2 = parse_version_arg(&args[2])?;

    let vault = Vault::load(vault_path).map_err(|e| e.to_string())?;
    let prompt = vault.get_prompt(slug).map_err(|e| e.to_string())?;
    let rev1 = prompt.resolve_revision(Some(v1)).map_err(|e| e.to_string())?;
    let rev2 = prompt.resolve_revision(Some(v2)).map_err(|e| e.to_string())?;

    let from_label = format!("{}@v{} ({})", prompt.slug, rev1.version, rev1.created_at);
    let to_label = format!("{}@v{} ({})", prompt.slug, rev2.version, rev2.created_at);
    let udiff = diff::compute_unified_diff(&rev1.body, &rev2.body, &from_label, &to_label, 3);

    if udiff.is_empty() {
        println!(
            "No differences between {}@v{} and {}@v{}.",
            prompt.slug, rev1.version, prompt.slug, rev2.version
        );
        return Ok(());
    }

    print!("{}", udiff.format(palette.enabled));
    println!(
        "\nSummary: {} {}",
        palette.green(&format!("+{}", udiff.additions)),
        palette.red(&format!("-{}", udiff.deletions))
    );
    Ok(())
}

fn cmd_export(vault_path: &PathBuf, args: &[String], palette: &Palette) -> Result<(), String> {
    let mut format: Option<String> = None;
    let mut output: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--format" || arg == "-f" {
            format = Some(next_flag_value(args, &mut i, "--format")?.to_ascii_lowercase());
        } else if let Some(val) = arg.strip_prefix("--format=") {
            format = Some(val.to_ascii_lowercase());
            i += 1;
        } else if arg == "--output" || arg == "-o" {
            output = Some(PathBuf::from(next_flag_value(args, &mut i, "--output")?));
        } else if let Some(val) = arg.strip_prefix("--output=") {
            output = Some(PathBuf::from(val));
            i += 1;
        } else {
            return Err(format!("unexpected argument '{}' for `export`", arg));
        }
    }

    let format = format.ok_or_else(|| {
        "missing `--format <md|json>`. Usage: promptvault-cli export --format md [--output handbook.md]".to_string()
    })?;

    let vault = Vault::load(vault_path).map_err(|e| e.to_string())?;
    let payload = match format.as_str() {
        "md" | "markdown" => vault.export_markdown(),
        "json" => vault.export_json(),
        other => {
            return Err(format!(
                "unsupported export format '{}': expected `md` or `json`",
                other
            ));
        }
    };

    if let Some(path) = output {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| {
                    format!("failed to create directory '{}': {}", parent.display(), e)
                })?;
            }
        }
        fs::write(&path, payload.as_bytes())
            .map_err(|e| format!("failed to write '{}': {}", path.display(), e))?;
        println!(
            "{} Exported {} prompt(s) ({}) to {}",
            palette.green("✓"),
            vault.prompts.len(),
            format,
            palette.bold(&path.display().to_string())
        );
    } else {
        print!("{}", payload);
    }
    Ok(())
}

fn cmd_delete(vault_path: &PathBuf, args: &[String], palette: &Palette) -> Result<(), String> {
    if args.len() != 1 {
        return Err("Usage: promptvault-cli delete <slug>".to_string());
    }
    let slug = &args[0];
    let _lock = storage::acquire_vault_lock(vault_path).map_err(|e| e.to_string())?;
    let mut vault = Vault::load(vault_path).map_err(|e| e.to_string())?;
    let removed = vault.delete_prompt(slug).map_err(|e| e.to_string())?;
    vault.save(vault_path).map_err(|e| e.to_string())?;

    println!(
        "{} Deleted prompt {} ({} revision(s) removed)",
        palette.green("✓"),
        palette.bold(&removed.slug),
        removed.revisions.len()
    );
    Ok(())
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        text.to_string()
    } else if max_chars <= 1 {
        "…".to_string()
    } else {
        let mut s: String = chars[..max_chars - 1].iter().collect();
        s.push('…');
        s
    }
}

fn pad_right(text: &str, width: usize) -> String {
    let len = text.chars().count();
    if len >= width {
        text.to_string()
    } else {
        format!("{}{}", text, " ".repeat(width - len))
    }
}

fn print_global_help(palette: &Palette) {
    println!(
        "{} {} — Manage, version, diff, and render AI prompts locally.\n",
        palette.bold("promptvault-cli"),
        palette.cyan(&format!("v{}", VERSION))
    );
    println!("{}", palette.bold("USAGE:"));
    println!("  promptvault-cli [GLOBAL OPTIONS] <COMMAND> [ARGS]\n");
    println!("{}", palette.bold("GLOBAL OPTIONS:"));
    println!("  --vault <path>    Override vault JSON path (or set PROMPTVAULT_PATH; default: ~/.promptvault/vault.json)");
    println!("  --no-color        Disable ANSI colors (also respects NO_COLOR env var)");
    println!("  -h, --help        Show help information");
    println!("  -V, --version     Show version information\n");
    println!("{}", palette.bold("COMMANDS:"));
    println!("  {:<10} Initialize a new vault with 3 curated 2026 starter prompts", palette.cyan("init"));
    println!("  {:<10} Create a prompt or append a new versioned revision", palette.cyan("add"));
    println!("  {:<10} Inspect prompt metadata, variables, token estimates, and body", palette.cyan("get"));
    println!("  {:<10} Render a prompt template substituting {{{{vars}}}} and defaults", palette.cyan("render"));
    println!("  {:<10} List all prompts as a formatted table or JSON", palette.cyan("list"));
    println!("  {:<10} Full-text search across slugs, titles, tags, and bodies", palette.cyan("search"));
    println!("  {:<10} View full revision history with timestamps and notes", palette.cyan("history"));
    println!("  {:<10} Show colored unified diff between two prompt versions", palette.cyan("diff"));
    println!("  {:<10} Export the entire vault to a Markdown handbook or JSON backup", palette.cyan("export"));
    println!("  {:<10} Delete a prompt and all of its revisions", palette.cyan("delete"));
    println!("\nRun `promptvault-cli <command> --help` for detailed command usage.");
}

fn print_subcommand_help(cmd: &str, palette: &Palette) -> Result<(), String> {
    let text = match cmd {
        "init" => concat!(
            "USAGE:\n  promptvault-cli init [--force]\n\n",
            "Initialize a new local vault seeded with 3 starter prompts:\n",
            "  - code-review (claude-sonnet-4-5)\n",
            "  - system-architect (gpt-5)\n",
            "  - bug-triage (gemini-2.5-pro)\n\n",
            "OPTIONS:\n  -f, --force   Overwrite an existing vault file"
        ),
        "add" => concat!(
            "USAGE:\n  promptvault-cli add <slug> (--body \"...\" | --file <path>) [OPTIONS]\n\n",
            "Create a new prompt or append a new versioned revision to an existing prompt.\n\n",
            "OPTIONS:\n",
            "  -t, --title <text>    Human-readable prompt title\n",
            "      --tags <a,b,c>    Comma-separated tags\n",
            "  -m, --model <name>    Target model hint (default: gpt-5 or previous revision)\n",
            "  -n, --note <text>     Revision commit note\n",
            "  -b, --body <text>     Prompt body string (supports {{var}} and {{var|default}})\n",
            "  -f, --file <path>     Read prompt body from file (use '-' to read from stdin)"
        ),
        "get" => concat!(
            "USAGE:\n  promptvault-cli get <slug> [--version N] [--raw]\n\n",
            "Inspect prompt metadata, variables, multi-model token estimates, and body.\n\n",
            "OPTIONS:\n",
            "  -v, --version <N>     Inspect a specific revision number (e.g. 1 or v1)\n",
            "      --raw             Print only the raw prompt body without metadata"
        ),
        "render" => concat!(
            "USAGE:\n  promptvault-cli render <slug> [--var key=value ...] [--version N]\n\n",
            "Render a prompt template to stdout by substituting {{var}} and {{var|default}}.\n",
            "Exits non-zero if any required variables are missing.\n\n",
            "OPTIONS:\n",
            "  -v, --var <k=v>       Template variable assignment (repeatable)\n",
            "      --version <N>     Render a specific revision number"
        ),
        "list" => concat!(
            "USAGE:\n  promptvault-cli list [--tag <tag>] [--format table|json]\n\n",
            "List prompts with latest version, model, token estimate, and tags.\n\n",
            "OPTIONS:\n",
            "  -t, --tag <tag>       Filter prompts by tag\n",
            "  -f, --format <fmt>    Output format: table (default) or json"
        ),
        "search" => concat!(
            "USAGE:\n  promptvault-cli search <query>\n\n",
            "Full-text case-insensitive search across slugs, titles, tags, and bodies."
        ),
        "history" => concat!(
            "USAGE:\n  promptvault-cli history <slug>\n\n",
            "Display all revisions of a prompt with timestamps, models, tokens, and notes."
        ),
        "diff" => concat!(
            "USAGE:\n  promptvault-cli diff <slug> <v1> <v2>\n\n",
            "Show a colored unified diff between two versions of a prompt (e.g. `1 2` or `v1 v2`)."
        ),
        "export" => concat!(
            "USAGE:\n  promptvault-cli export --format <md|json> [--output <path>]\n\n",
            "Export the entire vault to a Markdown handbook or JSON backup.\n\n",
            "OPTIONS:\n",
            "  -f, --format <fmt>    Export format: md or json (required)\n",
            "  -o, --output <path>   Write output to a file instead of stdout"
        ),
        "delete" => concat!(
            "USAGE:\n  promptvault-cli delete <slug>\n\n",
            "Permanently delete a prompt and all of its revisions from the vault."
        ),
        other => return Err(format!("unknown command '{}'", other)),
    };

    println!("{} {}\n", palette.bold("promptvault-cli"), palette.cyan(cmd));
    println!("{}", text);
    Ok(())
}
