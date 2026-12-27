use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[test]
fn differential_against_python3() {
    let rpy_bin = env!("CARGO_BIN_EXE_rpy");
    let fixtures_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");

    let mut fixtures: Vec<PathBuf> = fs::read_dir(&fixtures_dir)
        .expect("failed to read tests/fixtures")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("py"))
        .collect();
    fixtures.sort();
    assert!(!fixtures.is_empty(), "expected at least one fixture");

    for path in fixtures {
        let name = path.file_name().unwrap().to_string_lossy();
        let src = fs::read_to_string(&path).expect("failed to read fixture");
        if let Ok(chunk) = rpy::compile_source(&src) {
            chunk
                .verify()
                .unwrap_or_else(|e| panic!("bytecode verification failed for {}: {}", name, e));
        }

        let py_out = Command::new("python3")
            .arg(&path)
            .output()
            .expect("failed to invoke python3");
        let rpy_out = Command::new(rpy_bin)
            .arg(&path)
            .output()
            .expect("failed to invoke rpy");

        assert_eq!(
            rpy_out.status.success(),
            py_out.status.success(),
            "exit status mismatch for {}\n  python3: {:?} stderr={}\n  rpy:     {:?} stderr={}",
            name,
            py_out.status.code(),
            String::from_utf8_lossy(&py_out.stderr),
            rpy_out.status.code(),
            String::from_utf8_lossy(&rpy_out.stderr),
        );

        let py_stdout = String::from_utf8_lossy(&py_out.stdout);
        let rpy_stdout = String::from_utf8_lossy(&rpy_out.stdout);
        assert_eq!(
            rpy_stdout, py_stdout,
            "stdout mismatch for {}\n--- python3 ---\n{}\n--- rpy ---\n{}",
            name, py_stdout, rpy_stdout
        );
    }
}

#[test]
fn error_fixtures_report_matching_exception_types() {
    let rpy_bin = env!("CARGO_BIN_EXE_rpy");
    let fixtures_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");

    let cases = [
        ("11_error_zero_div.py", "ZeroDivisionError"),
        ("12_error_syntax.py", "SyntaxError"),
        ("18_error_indentation.py", "IndentationError"),
        ("19_error_key.py", "KeyError"),
        ("20_error_index.py", "IndexError"),
        ("21_error_attribute.py", "AttributeError"),
        ("22_error_type.py", "TypeError"),
        ("25_error_nonlocal_module.py", "SyntaxError"),
        ("26_error_nonlocal_missing.py", "SyntaxError"),
        ("32_error_dup_kwarg.py", "SyntaxError"),
    ];

    for (file, expected_exc) in cases {
        let path = fixtures_dir.join(file);
        let py_out = Command::new("python3")
            .arg(&path)
            .output()
            .expect("failed to invoke python3");
        let rpy_out = Command::new(rpy_bin)
            .arg(&path)
            .output()
            .expect("failed to invoke rpy");

        assert!(!py_out.status.success(), "python3 should fail on {}", file);
        assert!(!rpy_out.status.success(), "rpy should fail on {}", file);

        let py_stderr = String::from_utf8_lossy(&py_out.stderr);
        let rpy_stderr = String::from_utf8_lossy(&rpy_out.stderr);
        assert!(
            py_stderr.contains(expected_exc),
            "expected {} in python3 stderr for {}, got:\n{}",
            expected_exc,
            file,
            py_stderr
        );
        assert!(
            rpy_stderr.starts_with(&format!("{}:", expected_exc)),
            "expected '{}:' in rpy stderr for {}, got:\n{}",
            expected_exc,
            file,
            rpy_stderr
        );
    }
}

#[test]
fn cli_flag_c_and_dis() {
    let rpy_bin = env!("CARGO_BIN_EXE_rpy");

    let c_out = Command::new(rpy_bin)
        .args(["-c", "print(6 * 7)"])
        .output()
        .expect("failed to run rpy -c");
    assert!(c_out.status.success());
    assert_eq!(String::from_utf8_lossy(&c_out.stdout), "42\n");

    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/01_arithmetic.py");
    let dis_out = Command::new(rpy_bin)
        .args(["--dis", fixture.to_str().unwrap()])
        .output()
        .expect("failed to run rpy --dis");
    assert!(dis_out.status.success());
    let dis_text = String::from_utf8_lossy(&dis_out.stdout);
    assert!(dis_text.contains("== <module> =="));
    assert!(dis_text.contains("FloorDiv"));
}

#[test]
fn repl_multiline_block() {
    use std::io::Write;
    use std::process::Stdio;

    let rpy_bin = env!("CARGO_BIN_EXE_rpy");
    let mut child = Command::new(rpy_bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn rpy REPL");

    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, "def double(n):").unwrap();
        writeln!(stdin, "    return n * 2").unwrap();
        writeln!(stdin).unwrap();
        writeln!(stdin, "double(21)").unwrap();
        writeln!(stdin, "exit()").unwrap();
    }

    let out = child.wait_with_output().expect("failed to wait on REPL");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("42"),
        "expected REPL output to contain 42, got:\n{}",
        stdout
    );
}

#[test]
fn module_imports_and_circular_detection() {
    let rpy_bin = env!("CARGO_BIN_EXE_rpy");
    let mods_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/modules");

    let main_imports = mods_dir.join("main_imports.py");
    let py_out = Command::new("python3")
        .arg(&main_imports)
        .output()
        .expect("failed to invoke python3 on main_imports.py");
    let rpy_out = Command::new(rpy_bin)
        .arg(&main_imports)
        .output()
        .expect("failed to invoke rpy on main_imports.py");

    assert!(py_out.status.success());
    assert!(
        rpy_out.status.success(),
        "rpy failed on main_imports.py: {}",
        String::from_utf8_lossy(&rpy_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&rpy_out.stdout),
        String::from_utf8_lossy(&py_out.stdout),
        "stdout mismatch for main_imports.py"
    );

    // Verify RPY_PATH resolution works from -c outside the modules directory.
    let rpy_path_out = Command::new(rpy_bin)
        .env("RPY_PATH", &mods_dir)
        .args(["-c", "import math_ops\nprint(math_ops.add(100, 23))\n"])
        .output()
        .expect("failed to invoke rpy with RPY_PATH");
    assert!(
        rpy_path_out.status.success(),
        "RPY_PATH import failed: {}",
        String::from_utf8_lossy(&rpy_path_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&rpy_path_out.stdout), "123\n");

    // Verify circular import fails cleanly with ImportError.
    let main_circ = mods_dir.join("main_circular.py");
    let py_circ = Command::new("python3")
        .arg(&main_circ)
        .output()
        .expect("failed to invoke python3 on main_circular.py");
    let rpy_circ = Command::new(rpy_bin)
        .arg(&main_circ)
        .output()
        .expect("failed to invoke rpy on main_circular.py");

    assert!(!py_circ.status.success());
    assert!(!rpy_circ.status.success());
    let rpy_circ_err = String::from_utf8_lossy(&rpy_circ.stderr);
    assert!(
        rpy_circ_err.starts_with("ImportError:"),
        "expected ImportError on circular import, got:\n{}",
        rpy_circ_err
    );
}

#[test]
fn bytecode_cache_roundtrip_and_invalidation() {
    let rpy_bin = env!("CARGO_BIN_EXE_rpy");
    let tmp_dir = std::env::temp_dir().join(format!("rpy_cache_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).unwrap();
    let script = tmp_dir.join("cached_prog.py");
    let sidecar = tmp_dir.join("cached_prog.py.rpybc");

    let src1 = "s = {x * 2 for x in range(4)}\nprint(sorted(s))\n";
    fs::write(&script, src1).unwrap();

    // First run populates .rpybc
    let out1 = Command::new(rpy_bin)
        .args(["--cache", script.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out1.status.success(), "{}", String::from_utf8_lossy(&out1.stderr));
    assert_eq!(String::from_utf8_lossy(&out1.stdout), "[0, 2, 4, 6]\n");
    assert!(sidecar.is_file(), "expected .rpybc sidecar to be created");

    // Second run uses cached bytecode
    let out2 = Command::new(rpy_bin)
        .args(["--cache", script.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out2.status.success());
    assert_eq!(String::from_utf8_lossy(&out2.stdout), "[0, 2, 4, 6]\n");

    // Corrupt sidecar -> graceful fallback & rewrite
    fs::write(&sidecar, b"corrupt_data").unwrap();
    let out3 = Command::new(rpy_bin)
        .args(["--cache", script.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out3.status.success());
    assert_eq!(String::from_utf8_lossy(&out3.stdout), "[0, 2, 4, 6]\n");
    assert!(fs::read(&sidecar).unwrap().starts_with(b"RPYBC\0"));

    // Modify source -> hash mismatch invalidates cache
    let src2 = "print('updated')\n";
    fs::write(&script, src2).unwrap();
    let out4 = Command::new(rpy_bin)
        .args(["--cache", script.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out4.status.success());
    assert_eq!(String::from_utf8_lossy(&out4.stdout), "updated\n");

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn bytecode_cache_invalidates_on_dependency_change() {
    let rpy_bin = env!("CARGO_BIN_EXE_rpy");
    let tmp_dir = std::env::temp_dir().join(format!("rpy_cache_dep_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).unwrap();

    let dep_b = tmp_dir.join("dep_b.py");
    let dep_a = tmp_dir.join("dep_a.py");
    let main_py = tmp_dir.join("main.py");
    let sidecar = tmp_dir.join("main.py.rpybc");

    fs::write(&dep_b, "VAL = 10\n").unwrap();
    fs::write(&dep_a, "import dep_b\ndef get():\n    return dep_b.VAL + 1\n").unwrap();
    fs::write(&main_py, "import dep_a\nprint(dep_a.get())\n").unwrap();

    let out1 = Command::new(rpy_bin)
        .args(["--cache", main_py.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out1.status.success(), "{}", String::from_utf8_lossy(&out1.stderr));
    assert_eq!(String::from_utf8_lossy(&out1.stdout), "11\n");
    assert!(sidecar.is_file());

    // Confirm both transitive dependencies were recorded in the v2 cache header.
    let raw = fs::read(&sidecar).unwrap();
    let main_src = fs::read_to_string(&main_py).unwrap();
    let (_, deps) = rpy::cache::decode_with_deps(&raw, rpy::cache::source_hash(&main_src)).unwrap();
    assert_eq!(deps.len(), 2, "expected 2 recorded deps, got {:?}", deps);

    // Edit transitive dependency dep_b.py -> cache must invalidate and execute updated value.
    fs::write(&dep_b, "VAL = 99\n").unwrap();
    let out2 = Command::new(rpy_bin)
        .args(["--cache", main_py.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out2.status.success(), "{}", String::from_utf8_lossy(&out2.stderr));
    assert_eq!(String::from_utf8_lossy(&out2.stdout), "100\n");

    // Confirm cache is valid again with new hash (no spurious miss).
    assert!(rpy::cache::load_cached(&main_py, &main_src).is_some());

    // Remove transitive dependency -> cache must invalidate.
    fs::remove_file(&dep_b).unwrap();
    assert!(rpy::cache::load_cached(&main_py, &main_src).is_none());

    let out3 = Command::new(rpy_bin)
        .args(["--cache", main_py.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out3.status.success());
    assert!(String::from_utf8_lossy(&out3.stderr).starts_with("ImportError:"));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn decorator_error_span_points_to_decorator_line() {
    let rpy_bin = env!("CARGO_BIN_EXE_rpy");

    let src_fn = "def ok(f):\n    return f\n@ok\n@42\ndef target():\n    pass\n";
    let out_fn = Command::new(rpy_bin)
        .args(["-c", src_fn])
        .output()
        .unwrap();
    assert!(!out_fn.status.success());
    let err_fn = String::from_utf8_lossy(&out_fn.stderr);
    assert!(
        err_fn.starts_with("TypeError:") && err_fn.contains("(line 4,"),
        "expected TypeError at line 4 for @42 decorator, got:\n{}",
        err_fn
    );

    let src_cls = "def ok(c):\n    return c\n@ok\n@missing_cls_deco\nclass Box:\n    pass\n";
    let out_cls = Command::new(rpy_bin)
        .args(["-c", src_cls])
        .output()
        .unwrap();
    assert!(!out_cls.status.success());
    let err_cls = String::from_utf8_lossy(&out_cls.stderr);
    assert!(
        err_cls.starts_with("NameError:") && err_cls.contains("(line 4,"),
        "expected NameError at line 4 for @missing_cls_deco decorator, got:\n{}",
        err_cls
    );
}

#[test]
fn cli_hygiene_flags_and_exit_codes() {
    let rpy_bin = env!("CARGO_BIN_EXE_rpy");

    for flag in ["-h", "--help"] {
        let out = Command::new(rpy_bin).arg(flag).output().unwrap();
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("usage: rpy"));
        assert!(out.stderr.is_empty());
    }

    for flag in ["-V", "--version"] {
        let out = Command::new(rpy_bin).arg(flag).output().unwrap();
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("rpy {}\n", env!("CARGO_PKG_VERSION"))
        );
        assert!(out.stderr.is_empty());
    }

    for flag in ["-c", "--dis", "--cache"] {
        let out = Command::new(rpy_bin).arg(flag).output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("requires an argument"));
    }

    let unknown = Command::new(rpy_bin).arg("--no-such-flag").output().unwrap();
    assert_eq!(unknown.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown option"));

    let missing = Command::new(rpy_bin)
        .arg("/nonexistent_rpy_file_xyz.py")
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("can't open file"));
}

#[test]
fn determinism_soak_check() {
    let rpy_bin = env!("CARGO_BIN_EXE_rpy");
    let fixtures_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let soak_targets = [
        "33_decorators.py",
        "34_frozenset_and_set_mutators.py",
        "36_frozenset_aliasing_and_cycles.py",
    ];
    for file in soak_targets {
        let path = fixtures_dir.join(file);
        let first = Command::new(rpy_bin).arg(&path).output().unwrap();
        assert!(first.status.success(), "{}: {}", file, String::from_utf8_lossy(&first.stderr));
        for iter in 1..10 {
            let next = Command::new(rpy_bin).arg(&path).output().unwrap();
            assert!(next.status.success());
            assert_eq!(
                next.stdout, first.stdout,
                "non-deterministic stdout on {} iteration {}",
                file, iter
            );
        }
    }
}
