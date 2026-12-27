use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::process;

use pyro_interp::cache;
use pyro_interp::compile_source;
use pyro_interp::compiler::Compiler;
use pyro_interp::error::ErrorKind;
use pyro_interp::parser::Parser;
use pyro_interp::vm::Vm;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let code = run_cli(&args);
    process::exit(code);
}

const USAGE: &str =
    "usage: pyro [--version | --help | --dis <file.py> | --cache <file.py> | -c <code> | <file.py>]";

fn run_cli(args: &[String]) -> i32 {
    match args {
        [] => run_repl(),
        [flag] if flag == "-h" || flag == "--help" => {
            println!("{}", USAGE);
            0
        }
        [flag] if flag == "-V" || flag == "--version" => {
            println!("pyro {}", env!("CARGO_PKG_VERSION"));
            0
        }
        [flag, src] if flag == "-c" => execute_and_report(src),
        [flag, path] if flag == "--dis" => match fs::read_to_string(path) {
            Ok(src) => match compile_source(&src) {
                Ok(chunk) => {
                    print!("{}", chunk.disassemble("<module>"));
                    0
                }
                Err(e) => {
                    eprintln!("{}", e);
                    1
                }
            },
            Err(e) => {
                eprintln!("pyro: can't open file '{}': {}", path, e);
                2
            }
        },
        [flag, path] if flag == "--cache" => match fs::read_to_string(path) {
            Ok(src) => execute_file_cached(path, &src),
            Err(e) => {
                eprintln!("pyro: can't open file '{}': {}", path, e);
                2
            }
        },
        [flag] if flag == "-c" || flag == "--dis" || flag == "--cache" => {
            eprintln!("pyro: option '{}' requires an argument", flag);
            eprintln!("{}", USAGE);
            2
        }
        [flag] if flag.starts_with('-') && flag != "-" => {
            eprintln!("pyro: unknown option '{}'", flag);
            eprintln!("{}", USAGE);
            2
        }
        [path] => match fs::read_to_string(path) {
            Ok(src) => execute_file_and_report(path, &src),
            Err(e) => {
                eprintln!("pyro: can't open file '{}': {}", path, e);
                2
            }
        },
        _ => {
            eprintln!("{}", USAGE);
            2
        }
    }
}

fn execute_file_cached(path: &str, src: &str) -> i32 {
    let script_path = std::path::Path::new(path);
    let (chunk, from_cache) = if let Some(cached) = cache::load_cached(script_path, src) {
        (cached, true)
    } else {
        match compile_source(src) {
            Ok(c) => (c, false),
            Err(e) => {
                eprintln!("{}", e);
                return 1;
            }
        }
    };
    let chunk_to_save = if !from_cache {
        Some(chunk.clone())
    } else {
        None
    };
    let mut vm = Vm::new();
    if let Some(parent) = script_path.parent() {
        if !parent.as_os_str().is_empty() {
            vm.add_search_path(parent);
        }
    }
    match vm.execute(chunk) {
        Ok(_) => {
            if let Some(c) = chunk_to_save {
                let _ = cache::store_cached_with_deps(script_path, src, &c, vm.module_deps());
            }
            0
        }
        Err(e) => {
            eprintln!("{}", e);
            1
        }
    }
}

fn execute_file_and_report(path: &str, src: &str) -> i32 {
    match compile_source(src) {
        Ok(chunk) => {
            let mut vm = Vm::new();
            if let Some(parent) = std::path::Path::new(path).parent() {
                if !parent.as_os_str().is_empty() {
                    vm.add_search_path(parent);
                }
            }
            match vm.execute(chunk) {
                Ok(_) => 0,
                Err(e) => {
                    eprintln!("{}", e);
                    1
                }
            }
        }
        Err(e) => {
            eprintln!("{}", e);
            1
        }
    }
}

fn execute_and_report(src: &str) -> i32 {
    match compile_source(src) {
        Ok(chunk) => {
            let mut vm = Vm::new();
            match vm.execute(chunk) {
                Ok(_) => 0,
                Err(e) => {
                    eprintln!("{}", e);
                    1
                }
            }
        }
        Err(e) => {
            eprintln!("{}", e);
            1
        }
    }
}

fn run_repl() -> i32 {
    println!("pyro 0.1.0 (Python 3 subset interpreter)");
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut vm = Vm::new();
    let mut buffer = String::new();
    let mut in_block = false;

    loop {
        let prompt = if in_block { "... " } else { ">>> " };
        let _ = write!(stdout, "{}", prompt);
        let _ = stdout.flush();

        let mut line = String::new();
        match stdin.lock().read_line(&mut line) {
            Ok(0) => {
                println!();
                break;
            }
            Ok(_) => {}
            Err(e) => {
                eprintln!("I/O error: {}", e);
                return 1;
            }
        }

        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if !in_block && trimmed.trim().is_empty() {
            continue;
        }
        if !in_block && (trimmed.trim() == "exit()" || trimmed.trim() == "quit()") {
            break;
        }

        if in_block {
            if trimmed.trim().is_empty() {
                // Execute completed multi-line block.
                in_block = false;
                let src = std::mem::take(&mut buffer);
                eval_repl_stmt(&mut vm, &src);
            } else {
                buffer.push_str(&line);
            }
            continue;
        }

        if trimmed.trim_end().ends_with(':') {
            in_block = true;
            buffer.push_str(&line);
            continue;
        }

        eval_repl_line(&mut vm, trimmed);
    }
    0
}

fn eval_repl_line(vm: &mut Vm, line: &str) {
    // Try evaluating as a standalone expression first so values echo like CPython.
    if let Ok(expr) = Parser::parse_expr_source(line, pyro_interp::error::Span::new(1, 1)) {
        if let Ok(chunk) = Compiler::new().compile_expr_module(&expr) {
            match vm.execute(chunk) {
                Ok(val) => {
                    if !matches!(val, pyro_interp::value::PyValue::None) {
                        println!("{}", val.py_repr());
                    }
                }
                Err(e) => eprintln!("{}", e),
            }
            return;
        }
    }
    eval_repl_stmt(vm, &format!("{}\n", line));
}

fn eval_repl_stmt(vm: &mut Vm, src: &str) {
    match compile_source(src) {
        Ok(chunk) => {
            if let Err(e) = vm.execute(chunk) {
                eprintln!("{}", e);
            }
        }
        Err(e) => {
            if e.kind == ErrorKind::IndentationError || e.kind == ErrorKind::SyntaxError {
                eprintln!("{}", e);
            } else {
                eprintln!("{}", e);
            }
        }
    }
}
