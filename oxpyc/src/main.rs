use std::path::PathBuf;
use std::process::ExitCode;

use oxpyc::driver::{CommandMode, CompileOptions, execute};
use oxpyc::fmt::format_targets;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        return ExitCode::SUCCESS;
    }

    let sub = args[0].as_str();
    match sub {
        "fmt" => match run_fmt(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("{err}");
                ExitCode::FAILURE
            }
        },
        "build" => run_compile(CommandMode::Build, &args[1..]),
        "run" => run_compile(CommandMode::Run, &args[1..]),
        "check" => run_compile(CommandMode::Check, &args[1..]),
        "version" | "--version" | "-V" => {
            println!("oxpy 0.1.0 (stage-1, rustc edition 2024)");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("error: unknown command '{sub}'");
            print_usage();
            ExitCode::FAILURE
        }
    }
}

fn run_fmt(args: &[String]) -> Result<(), String> {
    let mut check_only = false;
    let mut targets = Vec::new();
    for arg in args {
        if arg == "--check" {
            check_only = true;
        } else if arg.starts_with('-') {
            return Err(format!("unknown flag for fmt: '{arg}'"));
        } else {
            targets.push(PathBuf::from(arg));
        }
    }
    if targets.is_empty() {
        targets.push(PathBuf::from("."));
    }
    format_targets(&targets, check_only)
}

fn run_compile(mode: CommandMode, args: &[String]) -> ExitCode {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut emit_rs = false;
    let mut keep_rs = false;
    let mut debug = false;
    let mut use_cache = false;
    let mut compat = false;
    let mut run_args = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            run_args.extend_from_slice(&args[i + 1..]);
            break;
        } else if arg == "--emit-rs" {
            emit_rs = true;
        } else if arg == "--keep-rs" {
            keep_rs = true;
        } else if arg == "--debug" {
            debug = true;
        } else if arg == "--cache" {
            use_cache = true;
        } else if arg == "--compat" || arg == "--fallback" {
            compat = true;
        } else if arg == "-o" || arg == "--output" {
            i += 1;
            if let Some(val) = args.get(i) {
                output = Some(PathBuf::from(val));
            } else {
                eprintln!("error: '-o' requires an output path");
                return ExitCode::FAILURE;
            }
        } else if let Some(val) = arg.strip_prefix("-o") {
            output = Some(PathBuf::from(val));
        } else if arg.starts_with('-') {
            eprintln!("error: unknown flag '{arg}'");
            return ExitCode::FAILURE;
        } else if input.is_none() {
            input = Some(PathBuf::from(arg));
        } else {
            run_args.push(arg.clone());
        }
        i += 1;
    }

    let Some(input_path) = input else {
        eprintln!("error: missing input '.py' file or project directory");
        print_usage();
        return ExitCode::FAILURE;
    };

    let opts = CompileOptions {
        mode,
        input: input_path,
        output,
        emit_rs,
        keep_rs,
        debug,
        use_cache,
        compat,
        run_args,
    };

    match execute(&opts) {
        Ok(res) => {
            if mode != CommandMode::Run && !res.diagnostics.is_empty() {
                eprint!("{}", res.diagnostics);
            }
            if mode == CommandMode::Check {
                println!("check passed");
            } else if mode == CommandMode::Build
                && let Some(bin) = res.output_bin
            {
                println!("built {}", bin.display());
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprint!("{err}");
            if !err.ends_with('\n') {
                eprintln!();
            }
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    println!("oxpy 0.1.0 - Oxpy (.py) Static Native Compiler");
    println!();
    println!("USAGE:");
    println!("  oxpy build <entry.py|project_dir> [-o <out>] [--emit-rs] [--keep-rs] [--debug] [--cache] [--compat]");
    println!("  oxpy run   <entry.py|project_dir> [-o <out>] [--emit-rs] [--keep-rs] [--debug] [--cache] [--compat] [-- <args>...]");
    println!("  oxpy check <entry.py|project_dir> [--emit-rs] [--keep-rs] [--compat]");
    println!("  oxpy fmt   <file-or-dir>... [--check]");
}
