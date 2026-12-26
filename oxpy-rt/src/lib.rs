//! Minimal C-ABI runtime boundary for Stage-2 Oxpy backends (such as Cranelift).
//! Provides exact Python-compatible integer operations without pulling dependencies
//! into the zero-dependency `oxpyc` compiler crate.

/// Version of the `oxpy-rt` C-ABI contract consumed by Stage-2 backends.
pub const RUNTIME_ABI_VERSION: u32 = 1;

/// Python floor division (`a // b`) rounding toward negative infinity.
#[unsafe(no_mangle)]
pub extern "C" fn oxpy_rt_floor_div_i64(a: i64, b: i64) -> i64 {
    if b == 0 {
        panic!("ZeroDivisionError: integer division or modulo by zero");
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
#[unsafe(no_mangle)]
pub extern "C" fn oxpy_rt_mod_i64(a: i64, b: i64) -> i64 {
    if b == 0 {
        panic!("ZeroDivisionError: integer modulo by zero");
    }
    let r = a % b;
    if r != 0 && (r < 0) != (b < 0) {
        r + b
    } else {
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_div_and_mod_match_python_sign_rules() {
        assert_eq!(oxpy_rt_floor_div_i64(7, 3), 2);
        assert_eq!(oxpy_rt_floor_div_i64(-7, 3), -3);
        assert_eq!(oxpy_rt_floor_div_i64(7, -3), -3);
        assert_eq!(oxpy_rt_floor_div_i64(-7, -3), 2);

        assert_eq!(oxpy_rt_mod_i64(7, 3), 1);
        assert_eq!(oxpy_rt_mod_i64(-7, 3), 2);
        assert_eq!(oxpy_rt_mod_i64(7, -3), -2);
        assert_eq!(oxpy_rt_mod_i64(-7, -3), -1);
    }
}
