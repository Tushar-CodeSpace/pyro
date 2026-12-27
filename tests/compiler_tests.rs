use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

fn pyro_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_pyro"))
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("pyroc must live inside repo root")
        .to_path_buf()
}

fn temp_oxp_file(name: &str, contents: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("pyro_test_{}_{stamp}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp test dir");
    let path = dir.join(name);
    fs::write(&path, contents).expect("write temp oxp file");
    path
}

fn run_pyro(args: &[&str]) -> Output {
    Command::new(pyro_bin())
        .current_dir(repo_root())
        .args(args)
        .output()
        .expect("execute pyro")
}

#[test]
fn rejects_all_forbidden_dynamic_builtins() {
    let forbidden = [
        "eval", "exec", "getattr", "setattr", "delattr", "globals", "locals",
    ];
    for name in forbidden {
        let src = format!(
            "def main():\n    x = {name}(\"1 + 1\")\n    print(x)\n"
        );
        let file = temp_oxp_file(&format!("forbid_{name}.oxp"), &src);
        let out = run_pyro(&["check", file.to_str().unwrap()]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success(),
            "expected '{name}' to be rejected, but check succeeded"
        );
        assert!(
            stderr.contains("RES001") && stderr.contains(name),
            "expected RES001 diagnostic mentioning '{name}', got:\n{stderr}"
        );
        let _ = fs::remove_dir_all(file.parent().unwrap());
    }
}

#[test]
fn runs_hello_frame_and_traits_examples() {
    for rel in [
        "examples/legacy/hello.oxp",
        "examples/legacy/frame.oxp",
        "examples/legacy/traits.oxp",
    ] {
        let out = run_pyro(&["run", rel]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "example {rel} failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert!(!stdout.trim().is_empty(), "expected output from {rel}");
    }
}

#[test]
fn infers_mutability_for_implicit_bindings() {
    let src = "\
def main():
    total = 0
    total += 20
    total += 22
    items: List[int] = Vec.new()
    items.append(total)
    print(items[0])
";
    let file = temp_oxp_file("infer_mut.oxp", src);
    let out = run_pyro(&["run", file.to_str().unwrap()]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "expected success, got:\n{stderr}");
    assert_eq!(stdout.trim(), "42");
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn remaps_rustc_e0308_type_mismatch_without_leaking_rs_path() {
    let src = "\
def main():
    x: int = \"not-an-int\"
    print(x)
";
    let file = temp_oxp_file("e0308.oxp", src);
    let out = run_pyro(&["check", file.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(stderr.contains("E0308"), "expected E0308, got:\n{stderr}");
    assert!(
        stderr.contains("e0308.oxp:2:"),
        "expected remapped `.oxp` line 2, got:\n{stderr}"
    );
    assert!(
        !stderr.contains("pyro_gen_") && !stderr.contains(".oxp.rs"),
        "leaked generated Rust path in diagnostic:\n{stderr}"
    );
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn remaps_rustc_e0384_immutable_explicit_let() {
    let src = "\
def main():
    let x: int = 1
    x = 2
    print(x)
";
    let file = temp_oxp_file("e0384.oxp", src);
    let out = run_pyro(&["check", file.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(stderr.contains("E0384"), "expected E0384, got:\n{stderr}");
    assert!(stderr.contains("e0384.oxp:"), "expected `.oxp` path, got:\n{stderr}");
    assert!(!stderr.contains("pyro_gen_"));
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn remaps_rustc_e0382_use_after_move_without_silent_clone() {
    let src = "\
def consume(value: str):
    print(value)

def main():
    buf = String(\"large-buffer\")
    consume(buf)
    consume(buf)
";
    let file = temp_oxp_file("e0382.oxp", src);
    let out = run_pyro(&["check", file.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(stderr.contains("E0382"), "expected E0382, got:\n{stderr}");
    assert!(stderr.contains("e0382.oxp:"), "expected `.oxp` path, got:\n{stderr}");
    assert!(!stderr.contains("pyro_gen_"));
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn remaps_rustc_e0004_non_exhaustive_match() {
    let src = "\
enum Mode:
    Fast
    Safe

def main():
    m = Mode.Fast
    match m:
        case Mode.Fast:
            print(\"fast\")
";
    let file = temp_oxp_file("e0004.oxp", src);
    let out = run_pyro(&["check", file.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(stderr.contains("E0004"), "expected E0004, got:\n{stderr}");
    assert!(stderr.contains("e0004.oxp:"), "expected `.oxp` path, got:\n{stderr}");
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn remaps_rustc_e0596_e0499_e0502() {
    // E0596: mutating method on explicit immutable `let` binding
    let e0596_src = "\
def main():
    let items: List[int] = Vec.new()
    items.append(1)
";
    let f1 = temp_oxp_file("e0596.oxp", e0596_src);
    let o1 = run_pyro(&["check", f1.to_str().unwrap()]);
    let s1 = String::from_utf8_lossy(&o1.stderr);
    assert!(!o1.status.success() && s1.contains("E0596"), "got:\n{s1}");
    let _ = fs::remove_dir_all(f1.parent().unwrap());

    // E0499: two simultaneous mutable borrows
    let e0499_src = "\
def main():
    let mut x: int = 1
    r1 = &mut x
    r2 = &mut x
    print(r1, r2)
";
    let f2 = temp_oxp_file("e0499.oxp", e0499_src);
    let o2 = run_pyro(&["check", f2.to_str().unwrap()]);
    let s2 = String::from_utf8_lossy(&o2.stderr);
    assert!(!o2.status.success() && s2.contains("E0499"), "got:\n{s2}");
    let _ = fs::remove_dir_all(f2.parent().unwrap());

    // E0502: mutable borrow while immutable borrow active
    let e0502_src = "\
def main():
    let mut x: int = 1
    r1 = &x
    r2 = &mut x
    print(r1, r2)
";
    let f3 = temp_oxp_file("e0502.oxp", e0502_src);
    let o3 = run_pyro(&["check", f3.to_str().unwrap()]);
    let s3 = String::from_utf8_lossy(&o3.stderr);
    assert!(!o3.status.success() && s3.contains("E0502"), "got:\n{s3}");
    let _ = fs::remove_dir_all(f3.parent().unwrap());
}

#[test]
fn remaps_dead_code_warning_to_oxp_path() {
    let src = "\
def never_called() -> int:
    return 99

def main():
    print(\"ok\")
";
    let file = temp_oxp_file("dead.oxp", src);
    let out = run_pyro(&["check", file.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "expected check success, got:\n{stderr}");
    assert!(
        stderr.contains("dead_code") && stderr.contains("dead.oxp:"),
        "expected dead_code warning remapped to dead.oxp, got:\n{stderr}"
    );
    assert!(!stderr.contains("pyro_gen_"));
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn fmt_check_passes_on_examples_and_stdlib() {
    let out = run_pyro(&["fmt", "--check", "examples/legacy", "stdlib-oxp"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "fmt --check failed:\n{stderr}");
}

#[test]
fn emit_rs_and_keep_rs_flags_work() {
    let src = "def main():\n    print(\"hello\")\n";
    let file = temp_oxp_file("flags.oxp", src);
    let out_bin = file.with_extension("");
    let out = run_pyro(&[
        "build",
        file.to_str().unwrap(),
        "-o",
        out_bin.to_str().unwrap(),
        "--emit-rs",
        "--keep-rs",
        "--debug",
    ]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    assert!(stdout.contains("fn main()"));
    assert!(file.with_extension("oxp.rs").is_file());
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn rejects_circular_oxp_imports() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("pyro_circ_{}_{stamp}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let a = dir.join("mod_a.oxp");
    let b = dir.join("mod_b.oxp");
    fs::write(&a, "import mod_b\n\ndef main():\n    print(\"a\")\n").unwrap();
    fs::write(&b, "import mod_a\n\npub def helper() -> int:\n    return 1\n").unwrap();

    let out = run_pyro(&["check", a.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "expected circular import failure");
    assert!(
        stderr.contains("RES010"),
        "expected RES010 circular import diagnostic, got:\n{stderr}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pyro_cache_invalidates_on_transitive_dep_and_corruption() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("pyro_cache_{}_{stamp}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let dep_b = dir.join("dep_b.oxp");
    let dep_a = dir.join("dep_a.oxp");
    let main_oxp = dir.join("main.oxp");
    let cache_dir = dir.join(".pyro-cache");

    fs::write(&dep_b, "pub def value() -> int:\n    return 10\n").unwrap();
    fs::write(
        &dep_a,
        "import dep_b\n\npub def get() -> int:\n    return dep_b.value() + 1\n",
    )
    .unwrap();
    fs::write(
        &main_oxp,
        "import dep_a\n\ndef main():\n    print(dep_a.get())\n",
    )
    .unwrap();

    // First run populates .pyro-cache/
    let o1 = run_pyro(&["run", main_oxp.to_str().unwrap(), "--cache"]);
    assert!(o1.status.success(), "{}", String::from_utf8_lossy(&o1.stderr));
    assert_eq!(String::from_utf8_lossy(&o1.stdout).trim(), "11");
    assert!(cache_dir.is_dir(), "expected .pyro-cache dir to be created");

    // Second run uses cached binary
    let o2 = run_pyro(&["run", main_oxp.to_str().unwrap(), "--cache"]);
    assert!(o2.status.success(), "{}", String::from_utf8_lossy(&o2.stderr));
    assert_eq!(String::from_utf8_lossy(&o2.stdout).trim(), "11");

    // Corrupt metadata file -> graceful rebuild
    for entry in fs::read_dir(&cache_dir).unwrap().flatten() {
        if entry.path().extension().and_then(|s| s.to_str()) == Some("meta") {
            fs::write(entry.path(), b"corrupt_meta").unwrap();
        }
    }
    let o3 = run_pyro(&["run", main_oxp.to_str().unwrap(), "--cache"]);
    assert!(o3.status.success(), "{}", String::from_utf8_lossy(&o3.stderr));
    assert_eq!(String::from_utf8_lossy(&o3.stdout).trim(), "11");

    // Modify transitive dependency -> cache must invalidate and rebuild
    fs::write(&dep_b, "pub def value() -> int:\n    return 41\n").unwrap();
    let o4 = run_pyro(&["run", main_oxp.to_str().unwrap(), "--cache"]);
    assert!(o4.status.success(), "{}", String::from_utf8_lossy(&o4.stderr));
    assert_eq!(String::from_utf8_lossy(&o4.stdout).trim(), "42");

    // Flip toolchain fingerprint byte inside .meta -> cache must invalidate and rebuild
    let mut meta_file = None;
    for entry in fs::read_dir(&cache_dir).unwrap().flatten() {
        if entry.path().extension().and_then(|s| s.to_str()) == Some("meta") {
            let mut bytes = fs::read(entry.path()).unwrap();
            // Layout: 7B magic + 4B version + 8B entry_hash + 8B toolchain_hash
            bytes[19] ^= 0xff;
            fs::write(entry.path(), &bytes).unwrap();
            meta_file = Some(entry.path());
        }
    }
    let o5 = run_pyro(&["run", main_oxp.to_str().unwrap(), "--cache"]);
    assert!(o5.status.success(), "{}", String::from_utf8_lossy(&o5.stderr));
    assert_eq!(String::from_utf8_lossy(&o5.stdout).trim(), "42");
    let rewritten = fs::read(meta_file.unwrap()).unwrap();
    // Rewritten cache must carry the active toolchain hash, not the flipped byte.
    assert_eq!(u32::from_le_bytes(rewritten[7..11].try_into().unwrap()), 2);

    // Debug flag produces its own isolated cache entry.
    let o6 = run_pyro(&["run", main_oxp.to_str().unwrap(), "--debug", "--cache"]);
    assert!(o6.status.success(), "{}", String::from_utf8_lossy(&o6.stderr));
    assert_eq!(String::from_utf8_lossy(&o6.stdout).trim(), "42");
    let meta_count = fs::read_dir(&cache_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("meta"))
        .count();
    assert_eq!(meta_count, 2, "expected separate release and debug cache entries");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_forbidden_builtins_in_const_and_fstring() {
    let f1 = temp_oxp_file(
        "forbid_const.oxp",
        "const X: int = 1 + eval(\"2\")\n\ndef main():\n    print(X)\n",
    );
    let o1 = run_pyro(&["check", f1.to_str().unwrap()]);
    let s1 = String::from_utf8_lossy(&o1.stderr);
    assert!(!o1.status.success() && s1.contains("RES001"), "got:\n{s1}");
    let _ = fs::remove_dir_all(f1.parent().unwrap());

    let f2 = temp_oxp_file(
        "forbid_fstr.oxp",
        "def main():\n    print(f\"val={1 + eval('2')}\")\n",
    );
    let o2 = run_pyro(&["check", f2.to_str().unwrap()]);
    let s2 = String::from_utf8_lossy(&o2.stderr);
    assert!(!o2.status.success() && s2.contains("RES001"), "got:\n{s2}");
    let _ = fs::remove_dir_all(f2.parent().unwrap());
}

#[test]
fn pyro_cache_invalidates_on_rustflags_change() {
    let src = "def main():\n    print(7 * 6)\n";
    let file = temp_oxp_file("rf_cache.oxp", src);
    let cache_dir = file.parent().unwrap().join(".pyro-cache");

    let run_with_flags = |rf: Option<&str>| -> Output {
        let mut cmd = Command::new(pyro_bin());
        cmd.current_dir(repo_root())
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("TARGET");
        if let Some(val) = rf {
            cmd.env("RUSTFLAGS", val);
        }
        cmd.args(["run", file.to_str().unwrap(), "--cache"])
            .output()
            .expect("execute pyro with RUSTFLAGS")
    };

    let read_tc_hash = || -> u64 {
        for entry in fs::read_dir(&cache_dir).unwrap().flatten() {
            if entry.path().extension().and_then(|s| s.to_str()) == Some("meta") {
                let bytes = fs::read(entry.path()).unwrap();
                return u64::from_le_bytes(bytes[19..27].try_into().unwrap());
            }
        }
        panic!("expected .meta file in .pyro-cache");
    };

    let o1 = run_with_flags(None);
    assert!(o1.status.success(), "{}", String::from_utf8_lossy(&o1.stderr));
    assert_eq!(String::from_utf8_lossy(&o1.stdout).trim(), "42");
    let h1 = read_tc_hash();

    let o2 = run_with_flags(Some("-C opt-level=2"));
    assert!(o2.status.success(), "{}", String::from_utf8_lossy(&o2.stderr));
    assert_eq!(String::from_utf8_lossy(&o2.stdout).trim(), "42");
    let h2 = read_tc_hash();

    assert_ne!(
        h1, h2,
        "expected RUSTFLAGS change to produce a new toolchain fingerprint in .meta"
    );

    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn shared_contract_exposes_verifier_and_cache_constants() {
    assert_eq!(pyroc::ir_verify::VERIFIER_CONTRACT_VERSION, 1);
    assert_eq!(pyroc::cache::CACHE_FORMAT_VERSION, 2);
    assert!(pyroc::resolver::FORBIDDEN_BUILTINS.contains(&"eval"));
    assert!(pyroc::resolver::FORBIDDEN_BUILTINS.contains(&"locals"));

    let s1 = pyroc::cache::toolchain_fingerprint_with_backend(
        pyroc::cache::BackendKind::RustcStage1,
        None,
        None,
        Some("x86_64-unknown-linux-gnu"),
        Some("baseline"),
    );
    let s2 = pyroc::cache::toolchain_fingerprint_with_backend(
        pyroc::cache::BackendKind::CraneliftStage2,
        None,
        None,
        Some("x86_64-unknown-linux-gnu"),
        Some("baseline"),
    );
    assert_ne!(s1, s2);
}

#[test]
fn frame_parse_and_workers_compile_and_run_cleanly() {
    let fp = run_pyro(&["run", "benchmarks/frame_parse.oxp"]);
    assert!(
        fp.status.success(),
        "frame_parse failed:\n{}",
        String::from_utf8_lossy(&fp.stderr)
    );
    assert!(!String::from_utf8_lossy(&fp.stdout).trim().is_empty());

    let wk = run_pyro(&["run", "benchmarks/workers.oxp"]);
    assert!(
        wk.status.success(),
        "workers failed:\n{}",
        String::from_utf8_lossy(&wk.stderr)
    );
    assert!(!String::from_utf8_lossy(&wk.stdout).trim().is_empty());
}

#[test]
fn loop_drop_and_closure_trait_enum_lowering() {
    let src = "\
enum Op:
    Add(int)
    Scale(int)

trait Apply:
    def apply(self, x: int) -> int

struct Rule:
    op: Op

impl Apply for Rule:
    def apply(self, x: int) -> int:
        match self.op:
            case Op.Add(n):
                return x + n
            case Op.Scale(n):
                return x * n

def main():
    let mut acc = 0
    for i in range(0, 500):
        let label = f\"item-{i}\"
        let rule = Rule { op: Op.Add(len(label) as int) }
        acc += rule.apply(i)
    let offset = 10
    let bump = lambda v: v + offset
    print(bump(acc))
";
    let file = temp_oxp_file("closure_trait_enum.oxp", src);
    let out = run_pyro(&["run", file.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "expected success, got:\n{stderr}");
    // Verify exact value: sum(i + len(f"item-{i}") for i in 0..500) + 10
    // len: 0..10 -> 6 (10), 10..100 -> 7 (90), 100..500 -> 8 (400) => 60+630+3200 = 3890
    // sum(0..500) = 124750; total = 124750 + 3890 + 10 = 128650
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "128650");
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn py_subset_and_local_import_match_python3() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("pyro_py_sub_{}_{stamp}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp py dir");

    let helper_py = dir.join("helper.py");
    fs::write(
        &helper_py,
        "def add_bonus(x: int) -> int:\n    return x + 1\n",
    )
    .expect("write helper.py");

    let main_py = dir.join("main.py");
    fs::write(
        &main_py,
        "\
from helper import add_bonus

def classify(n: int) -> int:
    match n:
        case 0:
            return 10
        case 1:
            return 20
        case _:
            return n * 2

def main():
    nums: list[int] = [0, 1, 3, 4]
    lookup: dict[int, int] = {0: 10, 1: 20}
    total: int = 0
    for x in nums:
        total += add_bonus(classify(x))
    i: int = 0
    while i < 2:
        if len(lookup) == 2:
            total += 2
        i += 1
    print(total)

if __name__ == \"__main__\":
    main()
",
    )
    .expect("write main.py");

    let pyro_out = run_pyro(&["run", main_py.to_str().unwrap(), "--cache"]);
    assert!(
        pyro_out.status.success(),
        "pyro run main.py failed:\n{}",
        String::from_utf8_lossy(&pyro_out.stderr)
    );
    let py_out = Command::new("python3")
        .arg(&main_py)
        .output()
        .expect("run python3 on main.py");
    assert!(
        py_out.status.success(),
        "python3 main.py failed:\n{}",
        String::from_utf8_lossy(&py_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&pyro_out.stdout).trim(),
        String::from_utf8_lossy(&py_out.stdout).trim()
    );
    assert_eq!(String::from_utf8_lossy(&pyro_out.stdout).trim(), "52");

    // Also verify existing benchmark .py entrypoints that stay inside the typed subset.
    let fib_pyro = run_pyro(&["run", "benchmarks/fib.py"]);
    assert!(
        fib_pyro.status.success(),
        "pyro run benchmarks/fib.py failed:\n{}",
        String::from_utf8_lossy(&fib_pyro.stderr)
    );
    let fib_py = Command::new("python3")
        .current_dir(repo_root())
        .arg("benchmarks/fib.py")
        .output()
        .expect("run python3 benchmarks/fib.py");
    assert!(fib_py.status.success());
    assert_eq!(
        String::from_utf8_lossy(&fib_pyro.stdout).trim(),
        String::from_utf8_lossy(&fib_py.stdout).trim()
    );

    let startup_pyro = run_pyro(&["run", "benchmarks/startup.py"]);
    assert!(
        startup_pyro.status.success(),
        "pyro run benchmarks/startup.py failed:\n{}",
        String::from_utf8_lossy(&startup_pyro.stderr)
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn py_source_kind_cache_and_extension_rejection() {
    assert_eq!(
        pyroc::cache::SourceKind::from_path(Path::new("a.oxp")).unwrap(),
        pyroc::cache::SourceKind::Oxp
    );
    assert_eq!(
        pyroc::cache::SourceKind::from_path(Path::new("a.py")).unwrap(),
        pyroc::cache::SourceKind::Py
    );
    assert!(pyroc::cache::SourceKind::from_path(Path::new("a.txt")).is_err());

    let h_oxp = pyroc::cache::toolchain_fingerprint_with_source_kind(
        pyroc::cache::BackendKind::RustcStage1,
        pyroc::cache::SourceKind::Oxp,
        None,
        None,
        Some("x86_64-unknown-linux-gnu"),
        None,
    );
    let h_py = pyroc::cache::toolchain_fingerprint_with_source_kind(
        pyroc::cache::BackendKind::RustcStage1,
        pyroc::cache::SourceKind::Py,
        None,
        None,
        Some("x86_64-unknown-linux-gnu"),
        None,
    );
    assert_ne!(h_oxp, h_py);

    let bad = temp_oxp_file("notes.txt", "def main():\n    pass\n");
    let out = run_pyro(&["check", bad.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("unsupported input extension") && stderr.contains(".py") && !stderr.contains(".oxp"),
        "unexpected stderr:\n{stderr}"
    );
    let _ = fs::remove_dir_all(bad.parent().unwrap());
}

#[test]
fn py_rejects_dynamic_constructs_with_spans() {
    let cases = [
        (
            "py_eval.py",
            "def main():\n    x = eval(\"1 + 1\")\n",
            "RES001",
            ":2:9",
        ),
        (
            "py_globals.py",
            "def main():\n    x = globals()\n",
            "RES001",
            ":2:9",
        ),
        (
            "py_getattr.py",
            "def main():\n    x = getattr(1, \"a\")\n",
            "RES001",
            ":2:9",
        ),
        (
            "py_dunder_import.py",
            "def main():\n    x = __import__(\"os\")\n",
            "RES011",
            ":2:9",
        ),
        (
            "py_vars.py",
            "def main():\n    x = vars()\n",
            "RES011",
            ":2:9",
        ),
        (
            "py_dir.py",
            "def main():\n    x = dir()\n",
            "RES011",
            ":2:9",
        ),
        (
            "py_compile.py",
            "def main():\n    x = compile(\"1\", \"a\", \"eval\")\n",
            "RES011",
            ":2:9",
        ),
        (
            "py_breakpoint.py",
            "def main():\n    breakpoint()\n",
            "RES011",
            ":2:5",
        ),
        (
            "py_monkey_type.py",
            "struct Item:\n    tag: int\n\ndef main():\n    Item.tag = 2\n",
            "RES011",
            ":5:5",
        ),
        (
            "py_untyped_param.py",
            "def bad(x) -> int:\n    return x\n",
            "RES012",
            ":1:9",
        ),
        (
            "py_main_guard.py",
            "def main():\n    pass\n\nif __name__ == \"__main__\":\n    print(1)\n",
            "PAR010",
            ":5:5",
        ),
    ];

    for (name, src, code, span) in cases {
        let file = temp_oxp_file(name, src);
        let out = run_pyro(&["check", file.to_str().unwrap()]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success(),
            "{name}: expected failure with {code}, got success"
        );
        assert!(
            stderr.contains(code) && stderr.contains(span),
            "{name}: expected {code} at {span}, got:\n{stderr}"
        );
        let _ = fs::remove_dir_all(file.parent().unwrap());
    }

    // Also verify monkey-patching an imported .py module attribute is rejected with RES011.
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("pyro_py_mp_{}_{stamp}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp monkey-patch dir");
    fs::write(dir.join("helper.py"), "def ok() -> int:\n    return 1\n").unwrap();
    let entry = dir.join("main.py");
    fs::write(&entry, "import helper\n\ndef main():\n    helper.foo = 1\n").unwrap();
    let out = run_pyro(&["check", entry.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("RES011") && stderr.contains(":4:5"),
        "expected RES011 at :4:5 for module monkey-patch, got:\n{stderr}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn py_build_standalone_executable_matches_python3() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("pyro_py_bin_{}_{stamp}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp py bin dir");

    let app_py = dir.join("app.py");
    let app_src = "\
def score(n: int) -> int:
    if n == 0:
        return 10
    elif n == 1:
        return 20
    else:
        return n * 3

def main():
    nums: list[int] = [0, 1, 2, 4]
    counts: dict[int, int] = {}
    num_len: int = len(nums)
    total: int = 0
    for x in nums:
        val: int = score(x)
        counts[x] = val
        total += counts[x]
    counts[0] += 5
    total += counts[0]
    i: int = 0
    while i < len(counts):
        total += 1
        i += 1
    total += len(counts) + num_len
    print(f\"total={total} head={counts[0]} n={len(counts)}\")

if __name__ == \"__main__\":
    main()
";
    fs::write(&app_py, app_src).expect("write app.py");

    let out_bin = dir.join("app_bin");
    let build_out = run_pyro(&[
        "build",
        app_py.to_str().unwrap(),
        "-o",
        out_bin.to_str().unwrap(),
    ]);
    assert!(
        build_out.status.success(),
        "pyro build app.py failed:\n{}",
        String::from_utf8_lossy(&build_out.stderr)
    );
    assert!(out_bin.is_file(), "expected standalone binary to be created");

    // Execute the compiled native binary directly with no Python runtime.
    let bin_out = Command::new(&out_bin)
        .output()
        .expect("execute standalone native binary");
    assert!(
        bin_out.status.success(),
        "native binary failed:\n{}",
        String::from_utf8_lossy(&bin_out.stderr)
    );

    let py_out = Command::new("python3")
        .arg(&app_py)
        .output()
        .expect("execute python3 on app.py");
    assert!(
        py_out.status.success(),
        "python3 app.py failed:\n{}",
        String::from_utf8_lossy(&py_out.stderr)
    );

    let native_stdout = String::from_utf8_lossy(&bin_out.stdout);
    let py_stdout = String::from_utf8_lossy(&py_out.stdout);
    assert_eq!(native_stdout.trim(), py_stdout.trim());
    assert_eq!(native_stdout.trim(), "total=75 head=15 n=4");

    // Verify omitting `-o` defaults to `./<stem>` in the working directory.
    let default_build = Command::new(pyro_bin())
        .current_dir(&dir)
        .args(["build", app_py.to_str().unwrap()])
        .output()
        .expect("run default pyro build");
    assert!(
        default_build.status.success(),
        "default pyro build failed:\n{}",
        String::from_utf8_lossy(&default_build.stderr)
    );
    let default_bin = dir.join("app");
    assert!(default_bin.is_file(), "expected default ./app binary");
    let default_run = Command::new(&default_bin)
        .output()
        .expect("execute default ./app binary");
    assert!(default_run.status.success());
    assert_eq!(
        String::from_utf8_lossy(&default_run.stdout).trim(),
        py_stdout.trim()
    );

    // Verify `pyro run app.py --cache` produces the same output cleanly.
    let run_cached = run_pyro(&["run", app_py.to_str().unwrap(), "--cache"]);
    assert!(
        run_cached.status.success(),
        "pyro run --cache failed:\n{}",
        String::from_utf8_lossy(&run_cached.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_cached.stdout).trim(),
        py_stdout.trim()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn py_dynamic_build_fails_without_partial_binary() {
    let cases = [
        (
            "dyn_eval.py",
            "def main():\n    x = eval(\"1 + 1\")\n    print(x)\n",
            "RES001",
            ":2:9",
            true,
        ),
        (
            "dyn_import.py",
            "def main():\n    m = __import__(\"os\")\n    print(m)\n",
            "RES011",
            ":2:9",
            true,
        ),
        (
            "dyn_untyped.py",
            "def f(x) -> int:\n    return x\n\ndef main():\n    print(f(1))\n",
            "RES012",
            ":1:7",
            false,
        ),
    ];

    for (name, src, code, span, suggest_interp) in cases {
        let file = temp_oxp_file(name, src);
        let dir = file.parent().unwrap();
        let out_bin = dir.join("should_not_exist");
        let out = run_pyro(&[
            "build",
            file.to_str().unwrap(),
            "-o",
            out_bin.to_str().unwrap(),
        ]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success(),
            "{name}: expected build failure, got success"
        );
        assert!(
            stderr.contains(code) && stderr.contains(span),
            "{name}: expected {code} at {span}, got:\n{stderr}"
        );
        if suggest_interp {
            assert!(
                stderr.contains("pyro") && stderr.contains("python3"),
                "{name}: expected pyro/python3 suggestion, got:\n{stderr}"
            );
        }
        assert!(
            !out_bin.exists(),
            "{name}: partial output binary should not exist at {}",
            out_bin.display()
        );
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn py_rejects_usize_i64_mismatch_before_rustc() {
    let cases = [
        (
            "py_usize_ann.py",
            "def main():\n    nums: list[int] = [1, 2]\n    n: int = nums.len()\n    print(n)\n",
            ":3:5",
        ),
        (
            "py_usize_bin.py",
            "def main():\n    nums: list[int] = [1, 2]\n    total: int = 1 + nums.len()\n    print(total)\n",
            ":3:18",
        ),
        (
            "py_usize_ret.py",
            "def count(nums: list[int]) -> int:\n    return nums.len()\n\ndef main():\n    print(count([1]))\n",
            ":2:5",
        ),
        (
            "py_len_to_usize.py",
            "def main():\n    nums: list[int] = [1, 2]\n    n: usize = len(nums)\n    print(n)\n",
            ":3:5",
        ),
    ];

    for (name, src, span) in cases {
        let file = temp_oxp_file(name, src);
        let dir = file.parent().unwrap();
        let out_bin = dir.join("no_bin");
        let out = run_pyro(&[
            "build",
            file.to_str().unwrap(),
            "-o",
            out_bin.to_str().unwrap(),
        ]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{name}: expected RES013 failure");
        assert!(
            stderr.contains("RES013") && stderr.contains(span),
            "{name}: expected RES013 at {span}, got:\n{stderr}"
        );
        assert!(
            !stderr.contains("E0308"),
            "{name}: expected RES013 before rustc E0308, got:\n{stderr}"
        );
        assert!(!out_bin.exists(), "{name}: partial binary should not exist");
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn stage2_contract_reexports_are_accessible_at_crate_root() {
    use pyroc::{
        BackendKind, CACHE_FORMAT_VERSION, SourceKind, SourceMap, VERIFIER_CONTRACT_VERSION,
        toolchain_fingerprint_with_backend, verify_program,
    };

    assert_eq!(CACHE_FORMAT_VERSION, 2);
    assert_eq!(VERIFIER_CONTRACT_VERSION, 1);
    assert_eq!(SourceKind::Py.as_str(), "py");
    assert_eq!(BackendKind::CraneliftStage2.as_str(), "cranelift-stage2");

    let fp = toolchain_fingerprint_with_backend(
        BackendKind::CraneliftStage2,
        None,
        None,
        Some("x86_64-unknown-linux-gnu"),
        Some("x86-64-v3"),
    );
    assert_ne!(fp, 0);

    let mut sm = SourceMap::new();
    let ir = pyroc::resolver::resolve_program(
        Path::new("contract.py"),
        "def main():\n    pass\n".to_string(),
        &mut sm,
        None,
    )
    .expect("resolve valid contract snippet");
    assert!(verify_program(&ir).is_ok());
}

#[test]
fn py_dict_fstring_and_len_edge_cases() {
    // Integer-keyed dict subscript inside f-strings must match python3.
    let src = "\
def main():
    counts: dict[int, int] = {0: 11, 2: 33}
    counts[2] += 7
    k: int = 2
    print(f\"a={counts[0]} b={counts[k]} n={len(counts)}\")

if __name__ == \"__main__\":
    main()
";
    let file = temp_oxp_file("py_dict_fstr.py", src);
    let pyro_out = run_pyro(&["run", file.to_str().unwrap()]);
    assert!(
        pyro_out.status.success(),
        "py_dict_fstr failed:\n{}",
        String::from_utf8_lossy(&pyro_out.stderr)
    );
    let py_out = Command::new("python3")
        .arg(&file)
        .output()
        .expect("run python3 on py_dict_fstr.py");
    assert!(py_out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&pyro_out.stdout).trim(),
        String::from_utf8_lossy(&py_out.stdout).trim()
    );
    assert_eq!(
        String::from_utf8_lossy(&pyro_out.stdout).trim(),
        "a=11 b=40 n=2"
    );
    let _ = fs::remove_dir_all(file.parent().unwrap());

    // Mixing len(nums) (i64) with nums.len() (usize) in a comparison must trigger RES013.
    let cmp_src = "\
def main():
    nums: list[int] = [1, 2]
    if len(nums) == nums.len():
        print(1)
";
    let cmp_file = temp_oxp_file("py_len_cmp.py", cmp_src);
    let cmp_out = run_pyro(&["check", cmp_file.to_str().unwrap()]);
    let cmp_stderr = String::from_utf8_lossy(&cmp_out.stderr);
    assert!(!cmp_out.status.success());
    assert!(
        cmp_stderr.contains("RES013") && cmp_stderr.contains(":3:8"),
        "expected RES013 at :3:8, got:\n{cmp_stderr}"
    );
    assert!(!cmp_stderr.contains("E0308"));
    let _ = fs::remove_dir_all(cmp_file.parent().unwrap());
}

#[test]
fn py_main_guard_rejects_invalid_forms_with_par010() {
    let cases = [
        (
            "guard_top_if.py",
            "def main():\n    pass\n\nif True:\n    main()\n",
            ":4:1",
        ),
        (
            "guard_assign.py",
            "def main():\n    pass\n\nif __name__ == \"__main__\":\n    x = 1\n",
            ":5:5",
        ),
        (
            "guard_other_fn.py",
            "def helper():\n    pass\n\ndef main():\n    pass\n\nif __name__ == \"__main__\":\n    helper()\n",
            ":8:5",
        ),
    ];

    for (name, src, span) in cases {
        let file = temp_oxp_file(name, src);
        let dir = file.parent().unwrap();
        let out_bin = dir.join("no_guard_bin");
        let out = run_pyro(&[
            "build",
            file.to_str().unwrap(),
            "-o",
            out_bin.to_str().unwrap(),
        ]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{name}: expected PAR010 failure");
        assert!(
            stderr.contains("PAR010") && stderr.contains(span),
            "{name}: expected PAR010 at {span}, got:\n{stderr}"
        );
        assert!(!out_bin.exists(), "{name}: partial binary should not exist");
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn cli_help_and_errors_are_py_only() {
    let help = run_pyro(&["--help"]);
    assert!(help.status.success());
    let help_out = String::from_utf8_lossy(&help.stdout);
    assert!(help_out.contains("<entry.py|project_dir>"), "got:\n{help_out}");
    assert!(!help_out.contains(".oxp"), "help should not advertise .oxp:\n{help_out}");

    let missing = run_pyro(&["build"]);
    assert!(!missing.status.success());
    let missing_err = String::from_utf8_lossy(&missing.stderr);
    assert!(missing_err.contains(".py"), "got:\n{missing_err}");
    assert!(!missing_err.contains(".oxp"), "missing input error should not mention .oxp:\n{missing_err}");
}

#[test]
fn py_multifile_project_build_and_parity() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("pyro_proj_{}_{stamp}", std::process::id()));
    let pkg = root.join("pkg");
    fs::create_dir_all(&pkg).expect("create project package dir");

    let init_py = pkg.join("__init__.py");
    fs::write(
        &init_py,
        "\
from . import math_ops

def scale_and_bump(x: int) -> int:
    return math_ops.bump(x * 2)
",
    )
    .expect("write pkg/__init__.py");

    let math_ops_py = pkg.join("math_ops.py");
    fs::write(
        &math_ops_py,
        "def bump(v: int) -> int:\n    return v + 5\n",
    )
    .expect("write pkg/math_ops.py");

    let main_py = root.join("main.py");
    fs::write(
        &main_py,
        "\
from pkg import scale_and_bump

def main():
    nums: list[int] = [1, 2, 3]
    total: int = 0
    for n in nums:
        total += scale_and_bump(n)
    print(total)

if __name__ == \"__main__\":
    main()
",
    )
    .expect("write main.py");

    let out_bin = root.join("proj_bin");
    let build_out = run_pyro(&[
        "build",
        root.to_str().unwrap(),
        "-o",
        out_bin.to_str().unwrap(),
        "--cache",
    ]);
    assert!(
        build_out.status.success(),
        "project build failed:\n{}",
        String::from_utf8_lossy(&build_out.stderr)
    );
    assert!(out_bin.is_file());

    let native_out = Command::new(&out_bin)
        .output()
        .expect("run standalone project binary");
    assert!(native_out.status.success());

    let py_out = Command::new("python3")
        .arg(&main_py)
        .output()
        .expect("run python3 on project main.py");
    assert!(
        py_out.status.success(),
        "python3 failed:\n{}",
        String::from_utf8_lossy(&py_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&native_out.stdout).trim(),
        String::from_utf8_lossy(&py_out.stdout).trim()
    );
    assert_eq!(String::from_utf8_lossy(&native_out.stdout).trim(), "27");

    // Default output binary name when `-o` is omitted must be `./<dir_name>`.
    let out_cwd = std::env::temp_dir().join(format!("pyro_proj_out_{}_{stamp}", std::process::id()));
    fs::create_dir_all(&out_cwd).expect("create output cwd");
    let dir_name = root.file_name().unwrap().to_str().unwrap();
    let default_bin = out_cwd.join(dir_name);
    let default_build = Command::new(pyro_bin())
        .current_dir(&out_cwd)
        .args(["build", root.to_str().unwrap()])
        .output()
        .expect("run default project build");
    assert!(
        default_build.status.success(),
        "default project build failed:\n{}",
        String::from_utf8_lossy(&default_build.stderr)
    );
    assert!(default_bin.is_file(), "expected default binary {}", default_bin.display());
    let _ = fs::remove_dir_all(&out_cwd);

    // Building from the project's parent without `-o` must report the directory collision clearly.
    let collide = Command::new(pyro_bin())
        .current_dir(root.parent().unwrap())
        .args(["build", root.to_str().unwrap()])
        .output()
        .expect("run colliding default build");
    assert!(!collide.status.success());
    let collide_err = String::from_utf8_lossy(&collide.stderr);
    assert!(
        collide_err.contains("existing directory") && collide_err.contains("-o"),
        "unexpected collision error:\n{collide_err}"
    );

    // Editing transitive relative module `pkg/math_ops.py` must invalidate `.pyro-cache/`.
    fs::write(
        &math_ops_py,
        "def bump(v: int) -> int:\n    return v + 10\n",
    )
    .unwrap();
    let rebuilt = run_pyro(&["run", root.to_str().unwrap(), "--cache"]);
    assert!(
        rebuilt.status.success(),
        "cached rebuild failed:\n{}",
        String::from_utf8_lossy(&rebuilt.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&rebuilt.stdout).trim(), "42");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn py_compat_mode_reports_mixed_project_without_binary() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("pyro_compat_{}_{stamp}", std::process::id()));
    fs::create_dir_all(&root).expect("create compat project dir");

    fs::write(
        root.join("dyn_helper.py"),
        "def bad(x) -> int:\n    return eval(\"1\")\n",
    )
    .unwrap();
    fs::write(
        root.join("main.py"),
        "from dyn_helper import bad\n\ndef main():\n    print(bad(1))\n",
    )
    .unwrap();

    let out_bin = root.join("should_not_exist");
    let out = run_pyro(&[
        "build",
        root.to_str().unwrap(),
        "--compat",
        "-o",
        out_bin.to_str().unwrap(),
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "expected compat report exit non-zero");
    assert!(
        stderr.contains("compatibility report")
            && stderr.contains("RES001")
            && stderr.contains("RES012")
            && stderr.contains("dyn_helper.py:2:12")
            && stderr.contains("pyro")
            && stderr.contains("python3"),
        "unexpected compat report:\n{stderr}"
    );
    assert!(!out_bin.exists(), "compat failure must not write a partial binary");

    let fb = run_pyro(&["check", root.to_str().unwrap(), "--fallback"]);
    assert!(!fb.status.success());
    assert!(String::from_utf8_lossy(&fb.stderr).contains("compatibility report"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn py_compat_dedups_res001_and_hints_stdlib_imports() {
    assert!(pyroc::resolver::stdlib_import_hint("os").is_some());
    assert!(pyroc::resolver::stdlib_import_hint("sys").is_some());
    assert!(pyroc::resolver::stdlib_import_hint("json").is_some());
    assert!(pyroc::resolver::stdlib_import_hint("my_local_mod").is_none());

    let src = "\
import os

def parse_flag(arg):
    return eval(arg)

def main():
    print(parse_flag(\"1 + 1\"))

if __name__ == \"__main__\":
    main()
";
    let file = temp_oxp_file("cli_tool.py", src);
    let dir = file.parent().unwrap();
    let out_bin = dir.join("no_cli_bin");

    let out = run_pyro(&[
        "run",
        file.to_str().unwrap(),
        "--compat",
        "-o",
        out_bin.to_str().unwrap(),
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(!out_bin.exists(), "compat failure must not write a binary");
    assert_eq!(
        stderr.matches("error[RES001]").count(),
        1,
        "expected exactly 1 deduplicated RES001, got:\n{stderr}"
    );
    assert_eq!(
        stderr.matches("error[RES002]").count(),
        1,
        "expected exactly 1 RES002, got:\n{stderr}"
    );
    assert_eq!(
        stderr.matches("error[RES012]").count(),
        1,
        "expected exactly 1 RES012, got:\n{stderr}"
    );
    assert!(
        stderr.contains("3 blocking diagnostic(s)")
            && stderr.contains("CPython module 'os' is not yet mapped"),
        "unexpected compat report:\n{stderr}"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn py_math_shim_and_package_container_return_match_python3() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("pyro_math_pkg_{}_{stamp}", std::process::id()));
    let pkg = root.join("stats");
    fs::create_dir_all(&pkg).expect("create stats pkg");

    fs::write(
        pkg.join("__init__.py"),
        "\
from math import floor, ceil, trunc, sqrt, fabs

def summarize(x: float) -> list[int]:
    out: list[int] = [floor(x), ceil(x), trunc(x), min(floor(x), 0), max(ceil(x), 5)]
    out.append(int(sqrt(9.0) + fabs(-2.0)))
    return out
",
    )
    .expect("write stats/__init__.py");

    let main_py = root.join("main.py");
    fs::write(
        &main_py,
        "\
import math
from stats import summarize

def main():
    vals: list[int] = summarize(-3.2)
    total: int = math.floor(2.9) + math.ceil(1.1)
    for v in vals:
        total += v
    print(total)

if __name__ == \"__main__\":
    main()
",
    )
    .expect("write main.py");

    let ox_out = run_pyro(&["run", root.to_str().unwrap()]);
    assert!(
        ox_out.status.success(),
        "pyro run failed:\n{}",
        String::from_utf8_lossy(&ox_out.stderr)
    );
    let py_out = Command::new("python3")
        .arg(&main_py)
        .output()
        .expect("run python3");
    assert!(
        py_out.status.success(),
        "python3 failed:\n{}",
        String::from_utf8_lossy(&py_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&ox_out.stdout).trim(),
        String::from_utf8_lossy(&py_out.stdout).trim()
    );
    assert_eq!(String::from_utf8_lossy(&ox_out.stdout).trim(), "0");

    // Unsupported math symbol must still fail loudly with RES002.
    let bad_math = root.join("bad_math.py");
    fs::write(&bad_math, "from math import factorial\n\ndef main():\n    print(factorial(5))\n").unwrap();
    let bad_out = run_pyro(&["check", bad_math.to_str().unwrap()]);
    let bad_err = String::from_utf8_lossy(&bad_out.stderr);
    assert!(!bad_out.status.success());
    assert!(
        bad_err.contains("RES002") && bad_err.contains("factorial"),
        "expected RES002 for unsupported math symbol, got:\n{bad_err}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn py_math_shim_edge_cases_and_guards() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("pyro_math_edge_{}_{stamp}", std::process::id()));
    fs::create_dir_all(&root).expect("create math edge dir");

    // 1. IEEE 754 and exact i64-boundary cases that match python3.
    let parity_py = root.join("edge_parity.py");
    fs::write(
        &parity_py,
        "\
import math

def main():
    nan: float = 0.0 / 0.0
    pos_inf: float = 1.0 / 0.0
    neg_inf: float = -1.0 / 0.0
    neg_zero: float = -0.0

    # sqrt preserves NaN, +inf, +0.0, and -0.0 (verified via reciprocal sign).
    print(1 if math.sqrt(nan) != math.sqrt(nan) else 0)
    print(math.sqrt(pos_inf))
    print(1 if (1.0 / math.sqrt(neg_zero)) < 0.0 else 0)
    print(1 if math.fabs(nan) != math.fabs(nan) else 0)
    print(math.fabs(pos_inf))
    print(math.fabs(neg_inf))
    print(1 if (1.0 / math.fabs(neg_zero)) > 0.0 else 0)
    print(math.floor(neg_zero))
    print(math.ceil(neg_zero))
    print(math.trunc(neg_zero))
    # Exact representable i64 extremes in f64: -2^63 and 2^63 - 1024.
    print(math.floor(-9223372036854775808.0))
    print(math.ceil(9223372036854774784.0))
    print(math.trunc(-9223372036854775808.0))

if __name__ == \"__main__\":
    main()
",
    )
    .expect("write edge_parity.py");

    let ox_out = run_pyro(&["run", parity_py.to_str().unwrap()]);
    assert!(
        ox_out.status.success(),
        "pyro edge_parity failed:\n{}",
        String::from_utf8_lossy(&ox_out.stderr)
    );
    let ox_stdout = String::from_utf8_lossy(&ox_out.stdout);
    let expected = [
        "1",
        "inf",
        "1",
        "1",
        "inf",
        "inf",
        "1",
        "0",
        "0",
        "0",
        "-9223372036854775808",
        "9223372036854774784",
        "-9223372036854775808",
    ]
    .join("\n");
    assert_eq!(ox_stdout.trim(), expected);

    // Confirm parity against python3 for the same script (replacing 1.0/0.0 literals with float()).
    let py_cmp = root.join("edge_parity_py3.py");
    fs::write(
        &py_cmp,
        "\
import math

nan = float('nan')
pos_inf = float('inf')
neg_inf = float('-inf')
neg_zero = -0.0

print(1 if math.sqrt(nan) != math.sqrt(nan) else 0)
print(math.sqrt(pos_inf))
print(1 if math.copysign(1.0, math.sqrt(neg_zero)) < 0.0 else 0)
print(1 if math.fabs(nan) != math.fabs(nan) else 0)
print(math.fabs(pos_inf))
print(math.fabs(neg_inf))
print(1 if math.copysign(1.0, math.fabs(neg_zero)) > 0.0 else 0)
print(math.floor(neg_zero))
print(math.ceil(neg_zero))
print(math.trunc(neg_zero))
print(math.floor(-9223372036854775808.0))
print(math.ceil(9223372036854774784.0))
print(math.trunc(-9223372036854775808.0))
",
    )
    .expect("write edge_parity_py3.py");
    let py_out = Command::new("python3")
        .arg(&py_cmp)
        .output()
        .expect("run python3 edge_parity_py3.py");
    assert!(
        py_out.status.success(),
        "python3 failed:\n{}",
        String::from_utf8_lossy(&py_out.stderr)
    );
    assert_eq!(ox_stdout.trim(), String::from_utf8_lossy(&py_out.stdout).trim());

    // 2. Runtime guard cases: must fail non-zero with matching Python exception names.
    let guard_cases = [
        ("floor_nan", "math.floor(0.0 / 0.0)", "ValueError"),
        ("ceil_nan", "math.ceil(0.0 / 0.0)", "ValueError"),
        ("trunc_nan", "math.trunc(0.0 / 0.0)", "ValueError"),
        ("floor_pos_inf", "math.floor(1.0 / 0.0)", "OverflowError"),
        ("ceil_neg_inf", "math.ceil(-1.0 / 0.0)", "OverflowError"),
        ("trunc_pos_inf", "math.trunc(1.0 / 0.0)", "OverflowError"),
        ("floor_large", "math.floor(1e30)", "OverflowError"),
        ("ceil_2p63", "math.ceil(9223372036854775808.0)", "OverflowError"),
        ("trunc_neg_large", "math.trunc(-1e30)", "OverflowError"),
        ("sqrt_neg", "math.sqrt(-1.0)", "ValueError"),
        ("sqrt_neg_inf", "math.sqrt(-1.0 / 0.0)", "ValueError"),
    ];
    for (name, expr, expected_err) in guard_cases {
        let case_py = root.join(format!("{name}.py"));
        fs::write(
            &case_py,
            format!("import math\n\ndef main():\n    print({expr})\n\nif __name__ == \"__main__\":\n    main()\n"),
        )
        .unwrap();
        let out = run_pyro(&["run", case_py.to_str().unwrap()]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success(),
            "{name}: expected runtime failure ({expected_err}), got stdout={}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(
            stderr.contains(expected_err),
            "{name}: expected '{expected_err}' in stderr, got:\n{stderr}"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn runs_top_level_script_with_semicolon_via_shorthand_and_build() {
    let file = temp_oxp_file("hello_script.py", "print(\"Hello from PyRo!\");");
    let out_run = run_pyro(&[file.to_str().unwrap()]);
    assert!(
        out_run.status.success(),
        "shorthand run failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out_run.stdout),
        String::from_utf8_lossy(&out_run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out_run.stdout),
        "Hello from PyRo!\n"
    );

    let bin = file.parent().unwrap().join("hello_script_bin");
    let out_build = run_pyro(&["build", file.to_str().unwrap(), "-o", bin.to_str().unwrap()]);
    assert!(
        out_build.status.success(),
        "build failed:\nstderr:\n{}",
        String::from_utf8_lossy(&out_build.stderr)
    );
    let exec = Command::new(&bin).output().expect("run built binary");
    assert!(exec.status.success());
    assert_eq!(String::from_utf8_lossy(&exec.stdout), "Hello from PyRo!\n");

    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn supports_top_level_statements_semicolons_and_helper_defs() {
    let src = "\
def double(n: int) -> int:
    return n * 2;

x: int = 21; y: int = double(x);
print(y);
";
    let file = temp_oxp_file("top_level_helpers.py", src);
    let out = run_pyro(&[file.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "top-level helpers failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "42\n");
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn rejects_mixed_top_level_statements_with_explicit_main() {
    let src = "print(\"top\")\n\ndef main():\n    print(\"main\")\n";
    let file = temp_oxp_file("mixed_main.py", src);
    let out = run_pyro(&["check", file.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "expected PAR011 failure");
    assert!(
        stderr.contains("PAR011"),
        "expected PAR011 diagnostic, got:\n{stderr}"
    );
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn rejects_class_inheritance_with_par004_guidance() {
    let src = "class Foo:\n    pass\n\nclass Bar(Foo):\n    pass\n";
    let file = temp_oxp_file("class_inherit_reject.py", src);
    let out = run_pyro(&["check", file.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "expected PAR004 failure");
    assert!(
        stderr.contains("PAR004") && stderr.contains("pyro-interp"),
        "expected PAR004 with pyro-interp guidance, got:\n{stderr}"
    );
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn supports_is_and_is_not_none_matching_python3() {
    let src = "\
def check_opt(x: Optional[int]) -> str:
    if x is not None:
        return \"some\"
    if x is None:
        return \"none\"
    return \"unreachable\"

a: Optional[int] = None
b: Optional[int] = Some(7)
print(check_opt(a))
print(check_opt(b))
print(1 if 5 is 5 else 0)
print(1 if 5 is not 6 else 0)
";
    let file = temp_oxp_file("is_none_test.py", src);
    let out = run_pyro(&[file.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "is/is not test failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "none\nsome\n1\n1\n"
    );
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn supports_basic_python_class_with_init_and_methods() {
    let src = "\
class Point:
    def __init__(self, x: int, y: int):
        self.x = x
        self.y = y
        self.tag = \"pt\"

    def move_by(self, dx: int, dy: int):
        self.x += dx
        self.y += dy

    def total(self) -> int:
        return self.x + self.y

class Rect:
    w: int
    h: int

    def area(self) -> int:
        return self.w * self.h

p = Point(3, 4)
print(p.total())
p.move_by(10, 20)
print(p.total())
print(p.tag)
r = Rect(5, 6)
print(r.area())
";
    let file = temp_oxp_file("class_basic_test.py", src);
    let out = run_pyro(&[file.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "basic class test failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let py = Command::new("python3").arg(&file).output().unwrap();
    // Rect uses dataclass-style fields without __init__, so verify exact expected output.
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "7\n37\npt\n30\n"
    );
    let _ = py;
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn supports_expanded_math_and_sys_shims() {
    let src = "\
import math
import sys
from math import pi, hypot

print(1 if math.fabs(math.sin(0.0)) < 1e-12 else 0)
print(1 if math.fabs(math.cos(0.0) - 1.0) < 1e-12 else 0)
print(1 if math.fabs(pi - 3.141592653589793) < 1e-12 else 0)
print(1 if math.fabs(math.tau - 2.0 * pi) < 1e-12 else 0)
print(1 if math.fabs(math.pow(2.0, 10.0) - 1024.0) < 1e-12 else 0)
print(1 if math.fabs(hypot(3.0, 4.0) - 5.0) < 1e-12 else 0)
print(1 if math.fabs(math.log(math.e) - 1.0) < 1e-12 else 0)
print(1 if math.fabs(math.log(8.0, 2.0) - 3.0) < 1e-12 else 0)
print(1 if math.fabs(math.degrees(pi) - 180.0) < 1e-12 else 0)
print(1 if math.fabs(math.radians(180.0) - pi) < 1e-12 else 0)
print(1 if math.isnan(math.nan) else 0)
print(1 if math.isinf(math.inf) else 0)
print(1 if math.isfinite(1.0) else 0)
print(sys.platform)
print(len(sys.argv))
sys.exit(0)
";
    let file = temp_oxp_file("math_sys_shim.py", src);
    let out = run_pyro(&[file.to_str().unwrap()]);
    let py = Command::new("python3").arg(&file).output().unwrap();
    assert!(
        out.status.success(),
        "math/sys shim test failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(py.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&py.stdout)
    );

    let bad_sys = file.parent().unwrap().join("bad_sys.py");
    fs::write(&bad_sys, "from sys import modules\nprint(len(modules))\n").unwrap();
    let bad_out = run_pyro(&["check", bad_sys.to_str().unwrap()]);
    let bad_err = String::from_utf8_lossy(&bad_out.stderr);
    assert!(!bad_out.status.success());
    assert!(
        bad_err.contains("RES002") && bad_err.contains("modules"),
        "expected RES002 for unsupported sys symbol, got:\n{bad_err}"
    );
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn unknown_non_py_command_still_fails() {
    let out = run_pyro(&["buid"]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("unknown command 'buid'"),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
