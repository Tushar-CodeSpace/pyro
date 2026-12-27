use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::cache;
use crate::codegen_rust::{GeneratedRust, generate_rust};
use crate::ir_verify::verify_program;
use crate::json::parse_json;
use crate::resolver::resolve_project;
use crate::span::{CodegenLineMap, Diagnostic, Severity, SourceMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandMode {
    Build,
    Run,
    Check,
}

#[derive(Debug, Clone)]
pub struct CompileOptions {
    pub mode: CommandMode,
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub emit_rs: bool,
    pub keep_rs: bool,
    pub debug: bool,
    pub use_cache: bool,
    pub compat: bool,
    pub run_args: Vec<String>,
}

/// Resolves a `.py` file or project directory into `(entry_path, project_root, default_bin_stem)`.
fn resolve_entrypoint(input: &Path) -> Result<(PathBuf, Option<PathBuf>, String), String> {
    if input.is_dir() {
        let candidates = ["main.py", "__main__.py", "app.py", "src/main.py"];
        for rel in candidates {
            let p = input.join(rel);
            if p.is_file() {
                let dir_stem = fs::canonicalize(input)
                    .ok()
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .or_else(|| input.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| "pyro_app".to_string());
                return Ok((p, Some(input.to_path_buf()), dir_stem));
            }
        }
        return Err(format!(
            "no Python entrypoint found in directory '{}' (checked: {})",
            input.display(),
            candidates.join(", ")
        ));
    }
    if !input.is_file() {
        return Err(format!("input file or directory not found: '{}'", input.display()));
    }
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("pyro_out")
        .to_string();
    Ok((input.to_path_buf(), None, stem))
}

fn format_compat_report(entry: &Path, diags: &[Diagnostic], source_map: &SourceMap) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "compatibility report for '{}' ({} blocking diagnostic(s)):\n",
        entry.display(),
        diags.len()
    ));
    for d in diags {
        out.push_str(&d.render(source_map));
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    out.push_str(
        "note: no native binary was written (--compat never falls back silently to CPython)\n",
    );
    out.push_str(
        "help: refactor the reported lines to the static `.py` subset, or run this project with `pyro-interp` or `python3`\n",
    );
    out
}

/// Remapped diagnostic summary returned to CLI and tests.
pub struct CompileResult {
    pub diagnostics: String,
    pub output_bin: Option<PathBuf>,
    #[allow(dead_code)]
    pub emitted_rs_path: Option<PathBuf>,
}

pub fn execute(opts: &CompileOptions) -> Result<CompileResult, String> {
    let (entry_path, project_root, default_stem) = resolve_entrypoint(&opts.input)?;
    let source_kind = cache::SourceKind::from_path(&entry_path)?;
    let src = fs::read_to_string(&entry_path)
        .map_err(|e| format!("failed to read '{}': {e}", entry_path.display()))?;

    let cache_dir = project_root
        .as_deref()
        .or_else(|| entry_path.parent())
        .unwrap_or_else(|| Path::new("."))
        .join(".pyro-cache");
    let tc_hash = if opts.use_cache {
        cache::toolchain_fingerprint_for_source(source_kind)
    } else {
        0
    };

    // Fast path for cached build/run when `--cache` is enabled and no emitted Rust is requested.
    if opts.use_cache && !opts.compat && !opts.emit_rs && !opts.keep_rs && opts.mode != CommandMode::Check {
        if let Some(cached_bin) =
            cache::load_cached_bin(&cache_dir, &entry_path, &src, tc_hash, opts.debug)
        {
            if opts.mode == CommandMode::Build {
                let target = opts
                    .output
                    .clone()
                    .unwrap_or_else(|| PathBuf::from(&default_stem));
                fs::copy(&cached_bin, &target)
                    .map_err(|e| format!("failed to restore cached binary: {e}"))?;
                return Ok(CompileResult {
                    diagnostics: String::new(),
                    output_bin: Some(target),
                    emitted_rs_path: None,
                });
            }
            if opts.mode == CommandMode::Run {
                let status = Command::new(&cached_bin)
                    .args(&opts.run_args)
                    .status()
                    .map_err(|e| format!("failed to run cached binary: {e}"))?;
                if !status.success() {
                    let code = status.code().unwrap_or(1);
                    return Err(format!("program exited with status {code}"));
                }
                return Ok(CompileResult {
                    diagnostics: String::new(),
                    output_bin: opts.output.clone(),
                    emitted_rs_path: None,
                });
            }
        }
    }

    let mut source_map = SourceMap::new();
    let stdlib_dir = locate_stdlib(&entry_path);
    let ir = match resolve_project(
        &entry_path,
        src.clone(),
        project_root.as_deref(),
        &mut source_map,
        stdlib_dir.as_deref(),
    ) {
        Ok(program) => program,
        Err(diags) => {
            if opts.compat {
                return Err(format_compat_report(&entry_path, &diags, &source_map));
            }
            let rendered: Vec<String> = diags.iter().map(|d| d.render(&source_map)).collect();
            return Err(rendered.join("\n"));
        }
    };

    if let Err(diags) = verify_program(&ir) {
        if opts.compat {
            return Err(format_compat_report(&entry_path, &diags, &source_map));
        }
        let rendered: Vec<String> = diags.iter().map(|d| d.render(&source_map)).collect();
        return Err(rendered.join("\n"));
    }

    let mut deps: Vec<(PathBuf, u64)> = Vec::with_capacity(ir.imported_modules.len());
    for m in &ir.imported_modules {
        let canon = fs::canonicalize(&m.path).unwrap_or_else(|_| m.path.clone());
        if let Ok(mod_src) = fs::read_to_string(&canon) {
            let h = cache::source_hash(&mod_src);
            if !deps.iter().any(|(p, _)| p == &canon) {
                deps.push((canon, h));
            }
        }
    }

    let GeneratedRust {
        source: rust_code,
        line_map,
    } = generate_rust(&ir);

    if opts.emit_rs {
        print!("{rust_code}");
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let stem = default_stem.as_str();

    let temp_dir = std::env::temp_dir();
    let rs_path = if opts.keep_rs {
        entry_path.with_extension("oxp.rs")
    } else {
        temp_dir.join(format!("pyro_gen_{pid}_{stamp}.rs"))
    };

    fs::write(&rs_path, &rust_code)
        .map_err(|e| format!("failed to write temporary codegen file: {e}"))?;

    let bin_path = match (&opts.output, opts.mode) {
        (Some(p), _) => p.clone(),
        (None, CommandMode::Build) => PathBuf::from(&default_stem),
        (None, CommandMode::Run) => temp_dir.join(format!("pyro_bin_{stem}_{pid}_{stamp}")),
        (None, CommandMode::Check) => temp_dir.join(format!("pyro_chk_{stem}_{pid}_{stamp}.rmeta")),
    };
    if opts.mode == CommandMode::Build && bin_path.is_dir() {
        if !opts.keep_rs {
            let _ = fs::remove_file(&rs_path);
        }
        return Err(format!(
            "output path '{}' is an existing directory; pass '-o <out_bin>' to choose a binary path",
            bin_path.display()
        ));
    }

    let crate_name = sanitize_crate_name(stem);
    // Ambient RUSTFLAGS / CARGO_ENCODED_RUSTFLAGS are intentionally NOT forwarded
    // to `rustc` here so callers cannot accidentally override `--edition=2024`,
    // `--error-format=json`, `--crate-type=bin`, or `--debug`/`-O` contracts.
    // They remain folded into `cache::toolchain_fingerprint()` so `.pyro-cache/`
    // still invalidates whenever the surrounding toolchain environment drifts.
    let mut cmd = Command::new("rustc");
    cmd.arg("--edition=2024")
        .arg("--error-format=json")
        .arg(format!("--crate-name={crate_name}"))
        .arg(&rs_path);

    if opts.debug {
        cmd.arg("-C").arg("debuginfo=2");
    } else {
        cmd.arg("-O");
    }

    match opts.mode {
        CommandMode::Check => {
            cmd.arg("--crate-type=bin")
                .arg("--emit=metadata")
                .arg("-o")
                .arg(&bin_path);
        }
        CommandMode::Build | CommandMode::Run => {
            cmd.arg("--crate-type=bin").arg("-o").arg(&bin_path);
        }
    }

    let output = cmd
        .output()
        .map_err(|e| format!("failed to invoke rustc: {e}"))?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    let rs_path_str = rs_path.to_string_lossy().to_string();
    let rs_file_name = rs_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    let (rendered_diags, has_error) =
        remap_rustc_json(&stderr, &source_map, &line_map, &rs_path_str, &rs_file_name);

    if !opts.keep_rs {
        let _ = fs::remove_file(&rs_path);
    }

    if !output.status.success() || has_error {
        let _ = fs::remove_file(&bin_path);
        if !rendered_diags.is_empty() {
            return Err(rendered_diags);
        }
        let sanitized = scrub_generated_paths(&stderr, &rs_path_str, &rs_file_name);
        return Err(sanitized);
    }

    if opts.mode == CommandMode::Check {
        let _ = fs::remove_file(&bin_path);
        return Ok(CompileResult {
            diagnostics: rendered_diags,
            output_bin: None,
            emitted_rs_path: opts.keep_rs.then_some(rs_path),
        });
    }

    if opts.use_cache && opts.mode != CommandMode::Check {
        let _ = cache::store_cached_bin(
            &cache_dir,
            &entry_path,
            &src,
            tc_hash,
            opts.debug,
            &deps,
            &bin_path,
        );
    }

    if opts.mode == CommandMode::Run {
        if !rendered_diags.is_empty() {
            eprint!("{rendered_diags}");
        }
        let status = Command::new(&bin_path)
            .args(&opts.run_args)
            .status()
            .map_err(|e| format!("failed to run compiled binary: {e}"))?;
        if opts.output.is_none() {
            let _ = fs::remove_file(&bin_path);
        }
        if !status.success() {
            let code = status.code().unwrap_or(1);
            return Err(format!("program exited with status {code}"));
        }
        return Ok(CompileResult {
            diagnostics: rendered_diags,
            output_bin: opts.output.clone(),
            emitted_rs_path: opts.keep_rs.then_some(rs_path),
        });
    }

    Ok(CompileResult {
        diagnostics: rendered_diags,
        output_bin: Some(bin_path),
        emitted_rs_path: opts.keep_rs.then_some(rs_path),
    })
}

/// Parse newline-delimited JSON diagnostics from `rustc --error-format=json`
/// and remap spans back to `.oxp` source coordinates without leaking `.rs` paths.
pub fn remap_rustc_json(
    stderr: &str,
    source_map: &SourceMap,
    line_map: &CodegenLineMap,
    rs_path: &str,
    rs_file_name: &str,
) -> (String, bool) {
    let mut rendered = String::new();
    let mut has_error = false;

    for line in stderr.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(json) = parse_json(trimmed) else {
            continue;
        };

        let level = json.get("level").and_then(|v| v.as_str()).unwrap_or("");
        if level != "error" && level != "warning" {
            continue;
        }

        let code = json
            .get("code")
            .and_then(|c| c.get("code"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let raw_msg = json
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("compiler diagnostic");

        // Skip generic rustc summary lines such as "aborting due to N previous errors".
        if raw_msg.starts_with("aborting due to")
            || raw_msg.starts_with("For more information about this error")
            || raw_msg.starts_with("Some errors have detailed explanations")
            || raw_msg.ends_with("warning emitted")
            || raw_msg.ends_with("warnings emitted")
        {
            continue;
        }

        let severity = if level == "error" {
            has_error = true;
            Severity::Error
        } else {
            Severity::Warning
        };

        let clean_msg = scrub_generated_paths(raw_msg, rs_path, rs_file_name);

        // Find primary span inside generated Rust file.
        let mut mapped_span = None;
        let mut span_label = None;
        if let Some(spans) = json.get("spans").and_then(|v| v.as_array()) {
            let primary = spans
                .iter()
                .find(|s| s.get("is_primary").and_then(|v| v.as_bool()) == Some(true))
                .or_else(|| spans.first());

            if let Some(sp) = primary {
                if let Some(line_start) = sp.get("line_start").and_then(|v| v.as_usize()) {
                    mapped_span = line_map.lookup(line_start);
                }
                span_label = sp
                    .get("label")
                    .and_then(|v| v.as_str())
                    .map(|l| scrub_generated_paths(l, rs_path, rs_file_name));
            }
        }

        let mut diag = Diagnostic {
            severity,
            code: code.clone(),
            message: clean_msg,
            span: mapped_span,
            label: span_label,
            notes: Vec::new(),
            help: None,
        };

        if let Some(code_str) = code.as_deref()
            && let Some((note, help)) = pyro_hint_for_rustc_code(code_str)
        {
            diag.notes.push(note.to_string());
            diag.help = Some(help.to_string());
        }

        // Preserve non-path-leaking child help messages from rustc.
        if let Some(children) = json.get("children").and_then(|v| v.as_array()) {
            for child in children {
                let clevel = child.get("level").and_then(|v| v.as_str()).unwrap_or("");
                if clevel == "help" || clevel == "note" {
                    if let Some(cmsg) = child.get("message").and_then(|v| v.as_str()) {
                        let cleaned = scrub_generated_paths(cmsg, rs_path, rs_file_name);
                        if !cleaned.contains("pyro_gen_") && !cleaned.contains(".oxp.rs") {
                            if clevel == "help" && diag.help.is_none() {
                                diag.help = Some(cleaned);
                            } else if clevel == "note" && !diag.notes.contains(&cleaned) {
                                diag.notes.push(cleaned);
                            }
                        }
                    }
                }
            }
        }

        let out = diag.render(source_map);
        rendered.push_str(&scrub_generated_paths(&out, rs_path, rs_file_name));
        rendered.push('\n');
    }

    (rendered, has_error)
}

fn pyro_hint_for_rustc_code(code: &str) -> Option<(&'static str, &'static str)> {
    match code {
        "E0308" => Some((
            "Pyro checks types statically with zero implicit coercion",
            "ensure the expression type matches the annotation or convert explicitly with `as`",
        )),
        "E0382" => Some((
            "Pyro enforces ownership move semantics and does not silently clone buffers",
            "borrow the value with `&value` or pass a reference parameter instead of moving it",
        )),
        "E0384" => Some((
            "explicit `let` bindings are immutable by default in Pyro",
            "use `let mut` if intentional mutation is required, or use an implicit binding",
        )),
        "E0499" => Some((
            "Pyro allows only one active mutable borrow of a value at a time",
            "finish using the first `&mut` borrow before creating another",
        )),
        "E0502" => Some((
            "Pyro forbids mutably borrowing a value while an immutable borrow is still active",
            "reorder statements so immutable reads complete before mutation",
        )),
        "E0004" => Some((
            "`match` expressions in Pyro must be exhaustive over all possible variants",
            "add the missing `case` arm(s) or a fallback `case _:` branch",
        )),
        "E0596" => Some((
            "cannot take a mutable borrow or call a mutating method on an immutable binding",
            "declare the binding with `let mut` or remove the mutating call",
        )),
        "dead_code" => Some((
            "item is never referenced in the compiled program",
            "remove the unused item or mark it `pub` if it is part of a module interface",
        )),
        _ => None,
    }
}

fn scrub_generated_paths(text: &str, rs_path: &str, rs_file_name: &str) -> String {
    let mut out = text.to_string();
    if !rs_path.is_empty() {
        out = out.replace(rs_path, "<source>");
    }
    if !rs_file_name.is_empty() {
        out = out.replace(rs_file_name, "<source>");
    }
    out
}

fn sanitize_crate_name(stem: &str) -> String {
    let mut out: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        out.insert_str(0, "pyro_");
    }
    out
}

fn locate_stdlib(input: &Path) -> Option<PathBuf> {
    let mut dir = input.parent().and_then(|p| fs::canonicalize(p).ok());
    while let Some(current) = dir {
        let candidate = current.join("stdlib-oxp");
        if candidate.is_dir() {
            return Some(candidate);
        }
        dir = current.parent().map(|p| p.to_path_buf());
    }
    let fallback = PathBuf::from("stdlib-oxp");
    fallback.is_dir().then_some(fallback)
}
