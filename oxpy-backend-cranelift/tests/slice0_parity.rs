use std::path::{Path, PathBuf};
use std::process::Command;

use oxpy_backend_cranelift::{compile_i64_slice, contract_versions, stage2_cache_fingerprint};
use oxpyc::{BackendKind, CACHE_FORMAT_VERSION, SourceKind, VERIFIER_CONTRACT_VERSION, toolchain_fingerprint_with_backend};

#[test]
fn stage2_fingerprint_and_contract_isolation() {
    assert_eq!(contract_versions(), (CACHE_FORMAT_VERSION, VERIFIER_CONTRACT_VERSION));
    assert_eq!(oxpy_rt::RUNTIME_ABI_VERSION, 2);

    let s1 = toolchain_fingerprint_with_backend(
        BackendKind::RustcStage1,
        None,
        None,
        Some("x86_64-unknown-linux-gnu"),
        Some("baseline"),
    );
    let s2 = toolchain_fingerprint_with_backend(
        BackendKind::CraneliftStage2,
        None,
        None,
        Some("x86_64-unknown-linux-gnu"),
        Some("baseline"),
    );
    assert_ne!(s1, s2);

    let oxp_fp = stage2_cache_fingerprint(SourceKind::Oxp, Some("baseline"));
    let py_fp = stage2_cache_fingerprint(SourceKind::Py, Some("baseline"));
    let py_avx = stage2_cache_fingerprint(SourceKind::Py, Some("x86-64-v3"));
    assert_ne!(oxp_fp, py_fp);
    assert_ne!(py_fp, py_avx);
}

#[test]
fn cranelift_jit_matches_oxpyc_and_python3_on_i64_branching() {
    let helper_src = "\
def compute(a: int, b: int) -> int:
    acc: int = a * 3 - b
    if acc < 0:
        acc = (acc // 2) + (acc % 3)
    elif acc == 0:
        acc = 42
    else:
        acc += (a // 2) + (b % 3)
    return acc
";

    let jit = compile_i64_slice(Path::new("slice0.py"), helper_src)
        .expect("Cranelift slice-0 compile should succeed");

    let cases: &[(i64, i64)] = &[(-5, 4), (0, 0), (1, 3), (7, 5), (-7, -3), (10, 4)];
    let mut jit_results = Vec::new();
    for &(a, b) in cases {
        jit_results.push(jit.call_i64("compute", &[a, b]).expect("JIT call"));
    }

    // Verify exact parity against python3.
    let py_driver = format!(
        "{helper_src}\ncases = {:?}\nfor a, b in cases:\n    print(compute(a, b))\n",
        cases
    );
    let py_out = Command::new("python3")
        .args(["-c", &py_driver])
        .output()
        .expect("run python3");
    assert!(
        py_out.status.success(),
        "python3 failed: {}",
        String::from_utf8_lossy(&py_out.stderr)
    );
    let py_results: Vec<i64> = String::from_utf8_lossy(&py_out.stdout)
        .lines()
        .map(|l| l.trim().parse().expect("int line"))
        .collect();
    assert_eq!(jit_results, py_results);

    // Verify exact parity against Stage-1 oxpyc native execution.
    let oxpy_bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("oxpyc/target/release/oxpy");
    if oxpy_bin.is_file() {
        let dir = std::env::temp_dir().join(format!("oxpy_s2_par_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let py_file = dir.join("parity.py");
        let mut main_src = String::from(helper_src);
        main_src.push_str("\ndef main():\n");
        for &(a, b) in cases {
            main_src.push_str(&format!("    print(compute({a}, {b}))\n"));
        }
        std::fs::write(&py_file, main_src).unwrap();
        let ox_out = Command::new(&oxpy_bin)
            .args(["run", py_file.to_str().unwrap()])
            .output()
            .expect("run oxpy");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            ox_out.status.success(),
            "oxpy failed: {}",
            String::from_utf8_lossy(&ox_out.stderr)
        );
        let ox_results: Vec<i64> = String::from_utf8_lossy(&ox_out.stdout)
            .lines()
            .map(|l| l.trim().parse().expect("int line"))
            .collect();
        assert_eq!(jit_results, ox_results);
    }
}

#[test]
fn rejects_dynamic_py_and_untyped_params_before_lowering() {
    let err_eval = compile_i64_slice(
        Path::new("bad_eval.py"),
        "def f(x: int) -> int:\n    return eval(\"1\")\n",
    )
    .err()
    .expect("eval should fail");
    assert!(err_eval.contains("RES001"), "got:\n{err_eval}");

    let err_untyped = compile_i64_slice(
        Path::new("bad_untyped.py"),
        "def f(x) -> int:\n    return x\n",
    )
    .err()
    .expect("untyped param should fail");
    assert!(err_untyped.contains("RES012"), "got:\n{err_untyped}");
}
