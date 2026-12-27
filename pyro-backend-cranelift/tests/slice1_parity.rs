use std::path::{Path, PathBuf};
use std::process::Command;

use pyro_backend_cranelift::compile_i64_slice;

fn assert_three_way_parity(src: &str, fn_name: &str, cases: &[i64]) {
    let jit = compile_i64_slice(Path::new("slice1.py"), src)
        .expect("Cranelift slice-1 compile should succeed");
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

    let pyro_bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("pyroc/target/release/pyro");
    assert!(pyro_bin.is_file(), "expected release pyro binary at {}", pyro_bin.display());
    let dir = std::env::temp_dir().join(format!("pyro_s1_par_{}_{}", fn_name, std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let py_file = dir.join("parity.py");
    let mut main_src = String::from(src);
    main_src.push_str("\ndef main():\n");
    for &n in cases {
        main_src.push_str(&format!("    print({fn_name}({n}))\n"));
    }
    std::fs::write(&py_file, main_src).unwrap();
    let ox_out = Command::new(&pyro_bin)
        .args(["run", py_file.to_str().unwrap()])
        .output()
        .expect("run pyro");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        ox_out.status.success(),
        "pyro failed:\n{}",
        String::from_utf8_lossy(&ox_out.stderr)
    );
    let ox_results: Vec<i64> = String::from_utf8_lossy(&ox_out.stdout)
        .lines()
        .map(|l| l.trim().parse().expect("int"))
        .collect();
    assert_eq!(jit_results, ox_results, "JIT vs pyroc mismatch");
}

#[test]
fn cranelift_while_break_continue_matches_pyroc_and_python3() {
    let src = "\
def loop_sum(limit: int) -> int:
    i: int = 0
    acc: int = 0
    while i < limit:
        i += 1
        if (i % 3) == 0:
            continue
        if i > 12:
            break
        acc += i
    return acc
";
    assert_three_way_parity(src, "loop_sum", &[0, 1, 5, 10, 20]);
}

#[test]
fn cranelift_list_and_dict_container_loop_matches_pyroc_and_python3() {
    let src = "\
def container_work(n: int) -> int:
    nums: list[int] = [1, 2]
    counts: dict[int, int] = {0: 5}
    i: int = 0
    while i < n:
        nums.append(i * 2 + 1)
        counts[i] = i + 3
        i += 1
    counts[0] += 7
    total: int = counts[0] + len(nums) + len(counts)
    j: int = 0
    while j < len(nums):
        total += nums[j]
        j += 1
    return total
";
    assert_three_way_parity(src, "container_work", &[0, 1, 3, 6]);
}

#[test]
fn cranelift_early_return_and_container_reassign_matches_pyroc_and_python3() {
    let src = "\
def early_exit(n: int) -> int:
    nums: list[int] = [10, 20]
    counts: dict[int, int] = {0: 1}
    if n < 0:
        return counts[0] + nums[0]
    nums = [3, 4, 5]
    counts = {0: 9}
    if n == 0:
        return len(nums) + counts[0]
    return nums[2] + counts[0] + n
";
    assert_three_way_parity(src, "early_exit", &[-2, 0, 7]);
}
