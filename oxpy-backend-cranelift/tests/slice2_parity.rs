use std::path::{Path, PathBuf};
use std::process::Command;

use oxpy_backend_cranelift::compile_i64_slice;

fn assert_three_way_parity(src: &str, fn_name: &str, cases: &[i64]) {
    let jit = compile_i64_slice(Path::new("slice2.py"), src)
        .expect("Cranelift slice-2 compile should succeed");
    let jit_results: Vec<i64> = cases
        .iter()
        .map(|&n| jit.call_i64(fn_name, &[n]).expect("JIT call"))
        .collect();

    let py_driver = format!("{src}\nfor n in {cases:?}:\n    print({fn_name}(n))\n");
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
        .map(|l| l.trim().parse().expect("int"))
        .collect();
    assert_eq!(jit_results, py_results, "JIT vs python3 mismatch");

    let oxpy_bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("oxpyc/target/release/oxpy");
    assert!(oxpy_bin.is_file(), "expected release oxpy binary");
    let dir = std::env::temp_dir().join(format!("oxpy_s2_par_{}_{}", fn_name, std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let py_file = dir.join("parity.py");
    let mut main_src = String::from(src);
    main_src.push_str("\ndef main():\n");
    for &n in cases {
        main_src.push_str(&format!("    print({fn_name}({n}))\n"));
    }
    std::fs::write(&py_file, main_src).unwrap();
    let ox_out = Command::new(&oxpy_bin)
        .args(["run", py_file.to_str().unwrap()])
        .output()
        .expect("run oxpy");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        ox_out.status.success(),
        "oxpy failed:\n{}",
        String::from_utf8_lossy(&ox_out.stderr)
    );
    let ox_results: Vec<i64> = String::from_utf8_lossy(&ox_out.stdout)
        .lines()
        .map(|l| l.trim().parse().expect("int"))
        .collect();
    assert_eq!(jit_results, ox_results, "JIT vs oxpyc mismatch");
}

#[test]
fn cranelift_nested_while_loops_match_oxpyc_and_python3() {
    let src = "\
def grid_sum(n: int) -> int:
    i: int = 0
    acc: int = 0
    while i < n:
        j: int = 0
        while j < n:
            j += 1
            if j == 2:
                continue
            if i + j > n + 1:
                break
            acc += (i * 10) + j
        i += 1
    return acc
";
    assert_three_way_parity(src, "grid_sum", &[0, 1, 3, 5]);
}

#[test]
fn cranelift_str_dict_matches_oxpyc_and_python3() {
    let src = "\
def str_map_score(delta: int) -> int:
    scores: dict[str, int] = {\"alpha\": 10, \"beta\": 20}
    scores[\"gamma\"] = delta
    scores[\"alpha\"] += 5
    return scores[\"alpha\"] + scores[\"beta\"] + scores[\"gamma\"] + len(scores)
";
    assert_three_way_parity(src, "str_map_score", &[0, 4, -3, 12]);
}

#[test]
fn cranelift_return_str_dict_transfers_ownership_without_double_free() {
    let src = "\
def make_scores(delta: int) -> dict[str, int]:
    other: list[int] = [1, 2, 3]
    scores: dict[str, int] = {\"base\": 10}
    scores[\"adjusted\"] = delta + len(other)
    return scores
";
    let jit = compile_i64_slice(Path::new("ret_str_dict.py"), src)
        .expect("Cranelift return str dict compile should succeed");
    let map = jit.call_str_dict("make_scores", &[7]).expect("call_str_dict");
    assert_eq!(map.get("base").copied(), Some(10));
    assert_eq!(map.get("adjusted").copied(), Some(10));
    assert_eq!(map.len(), 2);
}

#[test]
fn cranelift_return_list_transfers_ownership_without_double_free() {
    let src = "\
def make_seq(n: int) -> list[int]:
    nums: list[int] = []
    other: dict[int, int] = {0: 10}
    i: int = 0
    while i < n:
        nums.append((i * 2) + other[0])
        i += 1
    return nums
";
    let jit = compile_i64_slice(Path::new("ret_list.py"), src)
        .expect("Cranelift return list compile should succeed");
    let got = jit.call_i64_list("make_seq", &[4]).expect("call_i64_list");
    assert_eq!(got, vec![10, 12, 14, 16]);
    let empty = jit.call_i64_list("make_seq", &[0]).expect("call_i64_list");
    assert_eq!(empty, Vec::<i64>::new());
}

#[test]
fn cranelift_rejects_container_aliasing_before_double_free() {
    let err = compile_i64_slice(
        Path::new("alias.py"),
        "\
def bad(n: int) -> int:
    a: list[int] = [1, 2]
    b: list[int] = a
    return len(b) + n
",
    )
    .err()
    .expect("container aliasing should be rejected");
    assert!(err.contains("aliasing") && err.contains("double-free"), "got:\n{err}");
}
