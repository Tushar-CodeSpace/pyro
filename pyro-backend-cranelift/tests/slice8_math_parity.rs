use std::path::Path;
use std::process::Command;

use pyro_backend_cranelift::compile_i64_slice;

#[test]
fn cranelift_f64_math_and_minmax_match_python3() {
    let src = "\
import math as m
from math import floor as fl, ceil as cl, trunc as tr, sqrt as sq, fabs as fa

def round_sum(x: float) -> int:
    a: int = m.floor(x) + m.ceil(x) + m.trunc(x)
    b: int = fl(x) + cl(x) + tr(x)
    return a + b

def norm_metric(x: float, y: float) -> float:
    ax: float = m.fabs(x)
    ay: float = fa(y)
    hi: float = max(ax, ay)
    lo: float = min(ax, ay)
    return m.sqrt(hi * hi + lo * lo) + sq(4.0)

def int_minmax(a: int, b: int) -> int:
    return min(a, b) * 10 + max(a, b)

def int_to_sqrt(n: int) -> float:
    return m.sqrt(n)

def check_floor(x: float) -> int:
    return m.floor(x)

def check_ceil(x: float) -> int:
    return m.ceil(x)

def check_trunc(x: float) -> int:
    return m.trunc(x)

def check_sqrt(x: float) -> float:
    return m.sqrt(x)

def check_fabs(x: float) -> float:
    return m.fabs(x)

def check_min_f(a: float, b: float) -> float:
    return min(a, b)

def check_max_f(a: float, b: float) -> float:
    return max(a, b)

def check_int_cast(x: float) -> int:
    return int(x)
";

    let jit = compile_i64_slice(Path::new("slice8_math.py"), src)
        .expect("Cranelift slice-8 f64/math compile should succeed");

    // Verify call_* signature guards prevent unsound transmutes.
    assert!(jit.call_i64("check_sqrt", &[4]).is_err());
    assert!(jit.call_f64("round_sum", &[1.5]).is_err());
    assert!(jit.call_f64("check_floor", &[1.5]).is_err());

    // Exact parity against python3 for rounding, norm, and int min/max.
    let f_cases = [-3.9, -0.0, 0.0, 1.2, 2.9, 100.5];
    let jit_round: Vec<i64> = f_cases
        .iter()
        .map(|&x| jit.call_f64_to_i64("round_sum", &[x]).expect("round_sum"))
        .collect();
    let py_round_src = format!(
        "{src}\nfor x in {f_cases:?}:\n    print(round_sum(x))\n"
    );
    let py_out = Command::new("python3")
        .args(["-c", &py_round_src])
        .output()
        .expect("run python3 round_sum");
    assert!(py_out.status.success());
    let py_round: Vec<i64> = String::from_utf8_lossy(&py_out.stdout)
        .lines()
        .map(|l| l.trim().parse().expect("int"))
        .collect();
    assert_eq!(jit_round, py_round);

    // Float metric and int->f64 parity.
    assert!((jit.call_f64("norm_metric", &[-3.0, 4.0]).unwrap() - 7.0).abs() < 1e-12);
    assert!((jit.call_i64_to_f64("int_to_sqrt", &[9]).unwrap() - 3.0).abs() < 1e-12);
    assert_eq!(jit.call_i64("int_minmax", &[7, -2]).unwrap(), -13);
    assert_eq!(jit.call_f64_to_i64("check_int_cast", &[-3.9]).unwrap(), -3);

    // Exact i64 boundary values representable in f64.
    assert_eq!(
        jit.call_f64_to_i64("check_floor", &[-9223372036854775808.0])
            .unwrap(),
        i64::MIN
    );
    assert_eq!(
        jit.call_f64_to_i64("check_ceil", &[9223372036854774784.0])
            .unwrap(),
        9223372036854774784_i64
    );
    assert_eq!(
        jit.call_f64_to_i64("check_trunc", &[-9223372036854775808.0])
            .unwrap(),
        i64::MIN
    );

    // IEEE 754 edge cases: -0.0 sign preservation, NaN, +inf, -inf.
    assert!(jit.call_f64("check_sqrt", &[f64::NAN]).unwrap().is_nan());
    assert_eq!(jit.call_f64("check_sqrt", &[f64::INFINITY]).unwrap(), f64::INFINITY);
    let sqrt_neg_zero = jit.call_f64("check_sqrt", &[-0.0]).unwrap();
    assert_eq!(sqrt_neg_zero, 0.0);
    assert!(sqrt_neg_zero.is_sign_negative());

    assert!(jit.call_f64("check_fabs", &[f64::NAN]).unwrap().is_nan());
    assert_eq!(jit.call_f64("check_fabs", &[f64::INFINITY]).unwrap(), f64::INFINITY);
    assert_eq!(jit.call_f64("check_fabs", &[f64::NEG_INFINITY]).unwrap(), f64::INFINITY);
    let fabs_neg_zero = jit.call_f64("check_fabs", &[-0.0]).unwrap();
    assert_eq!(fabs_neg_zero, 0.0);
    assert!(fabs_neg_zero.is_sign_positive());

    // Python min/max NaN ordering: returns first operand unless comparison is strictly true.
    assert!(jit.call_f64("check_min_f", &[f64::NAN, 1.0]).unwrap().is_nan());
    assert_eq!(jit.call_f64("check_min_f", &[1.0, f64::NAN]).unwrap(), 1.0);
    assert!(jit.call_f64("check_max_f", &[f64::NAN, 1.0]).unwrap().is_nan());
    assert_eq!(jit.call_f64("check_max_f", &[1.0, f64::NAN]).unwrap(), 1.0);
}

#[test]
fn cranelift_math_guard_child_runner() {
    let Ok(case) = std::env::var("PYRO_CL_MATH_GUARD_CASE") else {
        return;
    };
    let src = "\
import math
def c_floor(x: float) -> int:
    return math.floor(x)
def c_ceil(x: float) -> int:
    return math.ceil(x)
def c_trunc(x: float) -> int:
    return math.trunc(x)
def c_sqrt(x: float) -> float:
    return math.sqrt(x)
def c_int(x: float) -> int:
    return int(x)
";
    let jit = compile_i64_slice(Path::new("guards.py"), src).expect("compile guards");
    match case.as_str() {
        "floor_nan" => {
            let _ = jit.call_f64_to_i64("c_floor", &[f64::NAN]);
        }
        "ceil_nan" => {
            let _ = jit.call_f64_to_i64("c_ceil", &[f64::NAN]);
        }
        "trunc_nan" => {
            let _ = jit.call_f64_to_i64("c_trunc", &[f64::NAN]);
        }
        "floor_pos_inf" => {
            let _ = jit.call_f64_to_i64("c_floor", &[f64::INFINITY]);
        }
        "ceil_neg_inf" => {
            let _ = jit.call_f64_to_i64("c_ceil", &[f64::NEG_INFINITY]);
        }
        "trunc_pos_inf" => {
            let _ = jit.call_f64_to_i64("c_trunc", &[f64::INFINITY]);
        }
        "floor_large" => {
            let _ = jit.call_f64_to_i64("c_floor", &[1e30]);
        }
        "ceil_2p63" => {
            let _ = jit.call_f64_to_i64("c_ceil", &[9223372036854775808.0]);
        }
        "trunc_neg_large" => {
            let _ = jit.call_f64_to_i64("c_trunc", &[-1e30]);
        }
        "sqrt_neg" => {
            let _ = jit.call_f64("c_sqrt", &[-1.0]);
        }
        "sqrt_neg_inf" => {
            let _ = jit.call_f64("c_sqrt", &[f64::NEG_INFINITY]);
        }
        "int_nan" => {
            let _ = jit.call_f64_to_i64("c_int", &[f64::NAN]);
        }
        other => panic!("unknown guard case: {other}"),
    }
}

#[test]
fn cranelift_math_guards_trap_loudly_on_invalid_inputs() {
    let exe = std::env::current_exe().expect("current test binary");
    let cases = [
        ("floor_nan", "ValueError: cannot convert float NaN to integer"),
        ("ceil_nan", "ValueError: cannot convert float NaN to integer"),
        ("trunc_nan", "ValueError: cannot convert float NaN to integer"),
        ("floor_pos_inf", "OverflowError: cannot convert float infinity to integer"),
        ("ceil_neg_inf", "OverflowError: cannot convert float infinity to integer"),
        ("trunc_pos_inf", "OverflowError: cannot convert float infinity to integer"),
        ("floor_large", "OverflowError: math.floor result out of i64 range"),
        ("ceil_2p63", "OverflowError: math.ceil result out of i64 range"),
        ("trunc_neg_large", "OverflowError: math.trunc result out of i64 range"),
        ("sqrt_neg", "ValueError: expected a nonnegative input"),
        ("sqrt_neg_inf", "ValueError: expected a nonnegative input"),
        ("int_nan", "ValueError: cannot convert float NaN to integer"),
    ];

    for (case, expected_msg) in cases {
        let out = Command::new(&exe)
            .env("PYRO_CL_MATH_GUARD_CASE", case)
            .args(["--exact", "cranelift_math_guard_child_runner", "--nocapture"])
            .output()
            .expect("spawn guard subprocess");
        assert!(
            !out.status.success(),
            "{case}: expected non-zero exit/abort, got success"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(expected_msg),
            "{case}: expected '{expected_msg}' in stderr, got:\n{stderr}"
        );
    }
}
