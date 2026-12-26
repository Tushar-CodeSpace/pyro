//! Minimal C-ABI runtime boundary for Stage-2 Oxpy backends (such as Cranelift).
//! Provides exact Python-compatible integer operations without pulling dependencies
//! into the zero-dependency `oxpyc` compiler crate.

/// Version of the `oxpy-rt` C-ABI contract consumed by Stage-2 backends.
pub const RUNTIME_ABI_VERSION: u32 = 1;

/// Python floor division (`a // b`) rounding toward negative infinity.
pub fn floor_div_i64(a: i64, b: i64) -> i64 {
    if b == 0 {
        panic!("ZeroDivisionError: integer division or modulo by zero");
    }
    if a == i64::MIN && b == -1 {
        panic!("OverflowError: i64::MIN // -1 overflows i64");
    }
    let q = a / b;
    let r = a % b;
    if r != 0 && (r < 0) != (b < 0) {
        q - 1
    } else {
        q
    }
}

/// Python modulo (`a % b`) taking the sign of the divisor `b`.
pub fn mod_i64(a: i64, b: i64) -> i64 {
    if b == 0 {
        panic!("ZeroDivisionError: integer modulo by zero");
    }
    if a == i64::MIN && b == -1 {
        return 0;
    }
    let r = a % b;
    if r != 0 && (r < 0) != (b < 0) {
        r + b
    } else {
        r
    }
}

/// C-ABI wrapper for Python floor division (`a // b`).
#[unsafe(no_mangle)]
pub extern "C" fn oxpy_rt_floor_div_i64(a: i64, b: i64) -> i64 {
    floor_div_i64(a, b)
}

/// C-ABI wrapper for Python modulo (`a % b`).
#[unsafe(no_mangle)]
pub extern "C" fn oxpy_rt_mod_i64(a: i64, b: i64) -> i64 {
    mod_i64(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_div_and_mod_match_python_sign_rules() {
        // Non-exact pairs across all four sign quadrants.
        assert_eq!(oxpy_rt_floor_div_i64(7, 3), 2);
        assert_eq!(oxpy_rt_floor_div_i64(-7, 3), -3);
        assert_eq!(oxpy_rt_floor_div_i64(7, -3), -3);
        assert_eq!(oxpy_rt_floor_div_i64(-7, -3), 2);

        assert_eq!(oxpy_rt_mod_i64(7, 3), 1);
        assert_eq!(oxpy_rt_mod_i64(-7, 3), 2);
        assert_eq!(oxpy_rt_mod_i64(7, -3), -2);
        assert_eq!(oxpy_rt_mod_i64(-7, -3), -1);

        // Exact multiples and zero dividend across sign quadrants.
        for &(a, b, q) in &[
            (6, 3, 2),
            (-6, 3, -2),
            (6, -3, -2),
            (-6, -3, 2),
            (0, 3, 0),
            (0, -3, 0),
        ] {
            assert_eq!(oxpy_rt_floor_div_i64(a, b), q);
            assert_eq!(oxpy_rt_mod_i64(a, b), 0);
        }

        // Verify identity: a == (a // b) * b + (a % b) for representative inputs.
        for &(a, b) in &[(7, 3), (-7, 3), (7, -3), (-7, -3), (-19, 3), (19, -5)] {
            let q = oxpy_rt_floor_div_i64(a, b);
            let r = oxpy_rt_mod_i64(a, b);
            assert_eq!(a, q * b + r);
        }

        assert_eq!(oxpy_rt_mod_i64(i64::MIN, -1), 0);
    }

    #[test]
    #[should_panic(expected = "ZeroDivisionError")]
    fn floor_div_by_zero_panics() {
        let _ = floor_div_i64(1, 0);
    }

    #[test]
    #[should_panic(expected = "ZeroDivisionError")]
    fn mod_by_zero_panics() {
        let _ = mod_i64(1, 0);
    }

    #[test]
    #[should_panic(expected = "OverflowError")]
    fn floor_div_min_by_neg_one_panics() {
        let _ = floor_div_i64(i64::MIN, -1);
    }
}
