//! Minimal C-ABI runtime boundary for Stage-2 Pyro backends (such as Cranelift).
//! Provides exact Python-compatible integer operations without pulling dependencies
//! into the zero-dependency `pyroc` compiler crate.

use std::collections::HashMap;

/// Version of the `pyro-rt` C-ABI contract consumed by Stage-2 backends.
/// v2 adds opaque `list[i64]` and `dict[i64, i64]` heap-container helpers.
/// v3 adds opaque `dict[str, i64]` (`PyroStrDictI64`) and `list_into_vec`.
pub const RUNTIME_ABI_VERSION: u32 = 3;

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
pub extern "C" fn pyro_rt_floor_div_i64(a: i64, b: i64) -> i64 {
    floor_div_i64(a, b)
}

/// C-ABI wrapper for Python modulo (`a % b`).
#[unsafe(no_mangle)]
pub extern "C" fn pyro_rt_mod_i64(a: i64, b: i64) -> i64 {
    mod_i64(a, b)
}

/// Opaque heap-allocated `list[int]` (`Vec<i64>`) for Stage-2 backends.
pub struct PyroListI64(Vec<i64>);

/// Opaque heap-allocated `dict[int, int]` (`HashMap<i64, i64>`) for Stage-2 backends.
pub struct PyroDictI64(HashMap<i64, i64>);

fn check_list_index(len: usize, index: i64) -> usize {
    if index < 0 || (index as usize) >= len {
        panic!("IndexError: list index {index} out of range for length {len}");
    }
    index as usize
}

pub fn list_new() -> *mut PyroListI64 {
    Box::into_raw(Box::new(PyroListI64(Vec::new())))
}

/// # Safety
/// `list` must be a valid non-null pointer returned by `pyro_rt_list_new` and not yet freed.
pub unsafe fn list_push(list: *mut PyroListI64, value: i64) {
    assert!(!list.is_null(), "null list pointer in pyro_rt_list_push");
    unsafe { (*list).0.push(value) };
}

/// # Safety
/// `list` must be a valid non-null pointer returned by `pyro_rt_list_new` and not yet freed.
pub unsafe fn list_get(list: *const PyroListI64, index: i64) -> i64 {
    assert!(!list.is_null(), "null list pointer in pyro_rt_list_get");
    let vec = unsafe { &(*list).0 };
    let idx = check_list_index(vec.len(), index);
    vec[idx]
}

/// # Safety
/// `list` must be a valid non-null pointer returned by `pyro_rt_list_new` and not yet freed.
pub unsafe fn list_set(list: *mut PyroListI64, index: i64, value: i64) {
    assert!(!list.is_null(), "null list pointer in pyro_rt_list_set");
    let vec = unsafe { &mut (*list).0 };
    let idx = check_list_index(vec.len(), index);
    vec[idx] = value;
}

/// # Safety
/// `list` must be a valid non-null pointer returned by `pyro_rt_list_new` and not yet freed.
pub unsafe fn list_len(list: *const PyroListI64) -> i64 {
    assert!(!list.is_null(), "null list pointer in pyro_rt_list_len");
    unsafe { (*list).0.len() as i64 }
}

/// # Safety
/// `list` must be either null or a valid pointer returned by `pyro_rt_list_new`, freed at most once.
pub unsafe fn list_free(list: *mut PyroListI64) {
    if !list.is_null() {
        drop(unsafe { Box::from_raw(list) });
    }
}

/// Consumes an owned `PyroListI64` returned from JIT code into a Rust `Vec<i64>`.
///
/// # Safety
/// `list` must be a valid non-null pointer returned by `pyro_rt_list_new` and not yet freed.
pub unsafe fn list_into_vec(list: *mut PyroListI64) -> Vec<i64> {
    assert!(!list.is_null(), "null list pointer in list_into_vec");
    unsafe { Box::from_raw(list) }.0
}

/// Opaque heap-allocated `dict[str, int]` (`HashMap<String, i64>`) for Stage-2 backends.
pub struct PyroStrDictI64(HashMap<String, i64>);

unsafe fn read_utf8_key<'a>(key_ptr: *const u8, key_len: usize) -> &'a str {
    if key_len == 0 {
        return "";
    }
    assert!(!key_ptr.is_null(), "null string key pointer in pyro-rt");
    let bytes = unsafe { std::slice::from_raw_parts(key_ptr, key_len) };
    std::str::from_utf8(bytes).expect("invalid UTF-8 string key in pyro-rt")
}

pub fn str_dict_new() -> *mut PyroStrDictI64 {
    Box::into_raw(Box::new(PyroStrDictI64(HashMap::new())))
}

/// # Safety
/// `dict` must be valid and non-null; `key_ptr` must be valid for `key_len` bytes of UTF-8.
pub unsafe fn str_dict_set(dict: *mut PyroStrDictI64, key_ptr: *const u8, key_len: usize, value: i64) {
    assert!(!dict.is_null(), "null str dict pointer in pyro_rt_str_dict_set");
    let key = unsafe { read_utf8_key(key_ptr, key_len) };
    unsafe { (*dict).0.insert(key.to_string(), value) };
}

/// # Safety
/// `dict` must be valid and non-null; `key_ptr` must be valid for `key_len` bytes of UTF-8.
pub unsafe fn str_dict_get(dict: *const PyroStrDictI64, key_ptr: *const u8, key_len: usize) -> i64 {
    assert!(!dict.is_null(), "null str dict pointer in pyro_rt_str_dict_get");
    let key = unsafe { read_utf8_key(key_ptr, key_len) };
    let map = unsafe { &(*dict).0 };
    match map.get(key) {
        Some(&v) => v,
        None => panic!("KeyError: key '{key}' not found in dict"),
    }
}

/// # Safety
/// `dict` must be valid and non-null.
pub unsafe fn str_dict_len(dict: *const PyroStrDictI64) -> i64 {
    assert!(!dict.is_null(), "null str dict pointer in pyro_rt_str_dict_len");
    unsafe { (*dict).0.len() as i64 }
}

/// # Safety
/// `dict` must be either null or a valid pointer returned by `pyro_rt_str_dict_new`, freed at most once.
pub unsafe fn str_dict_free(dict: *mut PyroStrDictI64) {
    if !dict.is_null() {
        drop(unsafe { Box::from_raw(dict) });
    }
}

/// Consumes an owned `PyroStrDictI64` returned from JIT code into a Rust `HashMap<String, i64>`.
///
/// # Safety
/// `dict` must be a valid non-null pointer returned by `pyro_rt_str_dict_new` and not yet freed.
pub unsafe fn str_dict_into_map(dict: *mut PyroStrDictI64) -> HashMap<String, i64> {
    assert!(!dict.is_null(), "null str dict pointer in str_dict_into_map");
    unsafe { Box::from_raw(dict) }.0
}

pub fn dict_new() -> *mut PyroDictI64 {
    Box::into_raw(Box::new(PyroDictI64(HashMap::new())))
}

/// # Safety
/// `dict` must be a valid non-null pointer returned by `pyro_rt_dict_new` and not yet freed.
pub unsafe fn dict_set(dict: *mut PyroDictI64, key: i64, value: i64) {
    assert!(!dict.is_null(), "null dict pointer in pyro_rt_dict_set");
    unsafe { (*dict).0.insert(key, value) };
}

/// # Safety
/// `dict` must be a valid non-null pointer returned by `pyro_rt_dict_new` and not yet freed.
pub unsafe fn dict_get(dict: *const PyroDictI64, key: i64) -> i64 {
    assert!(!dict.is_null(), "null dict pointer in pyro_rt_dict_get");
    let map = unsafe { &(*dict).0 };
    match map.get(&key) {
        Some(&v) => v,
        None => panic!("KeyError: key {key} not found in dict"),
    }
}

/// # Safety
/// `dict` must be a valid non-null pointer returned by `pyro_rt_dict_new` and not yet freed.
pub unsafe fn dict_len(dict: *const PyroDictI64) -> i64 {
    assert!(!dict.is_null(), "null dict pointer in pyro_rt_dict_len");
    unsafe { (*dict).0.len() as i64 }
}

/// # Safety
/// `dict` must be either null or a valid pointer returned by `pyro_rt_dict_new`, freed at most once.
pub unsafe fn dict_free(dict: *mut PyroDictI64) {
    if !dict.is_null() {
        drop(unsafe { Box::from_raw(dict) });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn pyro_rt_list_new() -> *mut PyroListI64 {
    list_new()
}

/// # Safety
/// See [`list_push`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyro_rt_list_push(list: *mut PyroListI64, value: i64) {
    unsafe { list_push(list, value) };
}

/// # Safety
/// See [`list_get`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyro_rt_list_get(list: *const PyroListI64, index: i64) -> i64 {
    unsafe { list_get(list, index) }
}

/// # Safety
/// See [`list_set`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyro_rt_list_set(list: *mut PyroListI64, index: i64, value: i64) {
    unsafe { list_set(list, index, value) };
}

/// # Safety
/// See [`list_len`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyro_rt_list_len(list: *const PyroListI64) -> i64 {
    unsafe { list_len(list) }
}

/// # Safety
/// See [`list_free`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyro_rt_list_free(list: *mut PyroListI64) {
    unsafe { list_free(list) };
}

#[unsafe(no_mangle)]
pub extern "C" fn pyro_rt_dict_new() -> *mut PyroDictI64 {
    dict_new()
}

/// # Safety
/// See [`dict_set`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyro_rt_dict_set(dict: *mut PyroDictI64, key: i64, value: i64) {
    unsafe { dict_set(dict, key, value) };
}

/// # Safety
/// See [`dict_get`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyro_rt_dict_get(dict: *const PyroDictI64, key: i64) -> i64 {
    unsafe { dict_get(dict, key) }
}

/// # Safety
/// See [`dict_len`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyro_rt_dict_len(dict: *const PyroDictI64) -> i64 {
    unsafe { dict_len(dict) }
}

/// # Safety
/// See [`dict_free`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyro_rt_dict_free(dict: *mut PyroDictI64) {
    unsafe { dict_free(dict) };
}

#[unsafe(no_mangle)]
pub extern "C" fn pyro_rt_str_dict_new() -> *mut PyroStrDictI64 {
    str_dict_new()
}

/// # Safety
/// See [`str_dict_set`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyro_rt_str_dict_set(
    dict: *mut PyroStrDictI64,
    key_ptr: *const u8,
    key_len: usize,
    value: i64,
) {
    unsafe { str_dict_set(dict, key_ptr, key_len, value) };
}

/// # Safety
/// See [`str_dict_get`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyro_rt_str_dict_get(
    dict: *const PyroStrDictI64,
    key_ptr: *const u8,
    key_len: usize,
) -> i64 {
    unsafe { str_dict_get(dict, key_ptr, key_len) }
}

/// # Safety
/// See [`str_dict_len`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyro_rt_str_dict_len(dict: *const PyroStrDictI64) -> i64 {
    unsafe { str_dict_len(dict) }
}

/// # Safety
/// See [`str_dict_free`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyro_rt_str_dict_free(dict: *mut PyroStrDictI64) {
    unsafe { str_dict_free(dict) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_div_and_mod_match_python_sign_rules() {
        // Non-exact pairs across all four sign quadrants.
        assert_eq!(pyro_rt_floor_div_i64(7, 3), 2);
        assert_eq!(pyro_rt_floor_div_i64(-7, 3), -3);
        assert_eq!(pyro_rt_floor_div_i64(7, -3), -3);
        assert_eq!(pyro_rt_floor_div_i64(-7, -3), 2);

        assert_eq!(pyro_rt_mod_i64(7, 3), 1);
        assert_eq!(pyro_rt_mod_i64(-7, 3), 2);
        assert_eq!(pyro_rt_mod_i64(7, -3), -2);
        assert_eq!(pyro_rt_mod_i64(-7, -3), -1);

        // Exact multiples and zero dividend across sign quadrants.
        for &(a, b, q) in &[
            (6, 3, 2),
            (-6, 3, -2),
            (6, -3, -2),
            (-6, -3, 2),
            (0, 3, 0),
            (0, -3, 0),
        ] {
            assert_eq!(pyro_rt_floor_div_i64(a, b), q);
            assert_eq!(pyro_rt_mod_i64(a, b), 0);
        }

        // Verify identity: a == (a // b) * b + (a % b) for representative inputs.
        for &(a, b) in &[(7, 3), (-7, 3), (7, -3), (-7, -3), (-19, 3), (19, -5)] {
            let q = pyro_rt_floor_div_i64(a, b);
            let r = pyro_rt_mod_i64(a, b);
            assert_eq!(a, q * b + r);
        }

        assert_eq!(pyro_rt_mod_i64(i64::MIN, -1), 0);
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

    #[test]
    fn list_and_dict_abi_roundtrip() {
        unsafe {
            let l = pyro_rt_list_new();
            assert_eq!(pyro_rt_list_len(l), 0);
            pyro_rt_list_push(l, 10);
            pyro_rt_list_push(l, 20);
            pyro_rt_list_set(l, 0, 15);
            assert_eq!(pyro_rt_list_len(l), 2);
            assert_eq!(pyro_rt_list_get(l, 0), 15);
            assert_eq!(pyro_rt_list_get(l, 1), 20);
            pyro_rt_list_free(l);
            pyro_rt_list_free(std::ptr::null_mut());

            let d = pyro_rt_dict_new();
            assert_eq!(pyro_rt_dict_len(d), 0);
            pyro_rt_dict_set(d, 1, 100);
            pyro_rt_dict_set(d, 2, 200);
            pyro_rt_dict_set(d, 1, 111);
            assert_eq!(pyro_rt_dict_len(d), 2);
            assert_eq!(pyro_rt_dict_get(d, 1), 111);
            assert_eq!(pyro_rt_dict_get(d, 2), 200);
            pyro_rt_dict_free(d);
            pyro_rt_dict_free(std::ptr::null_mut());
        }
    }

    #[test]
    #[should_panic(expected = "IndexError")]
    fn list_get_oob_panics() {
        let l = list_new();
        let _ = unsafe { list_get(l, 0) };
    }

    #[test]
    #[should_panic(expected = "KeyError")]
    fn dict_get_missing_panics() {
        let d = dict_new();
        let _ = unsafe { dict_get(d, 99) };
    }

    #[test]
    fn str_dict_and_list_into_vec_roundtrip() {
        unsafe {
            let l = pyro_rt_list_new();
            pyro_rt_list_push(l, 4);
            pyro_rt_list_push(l, 8);
            assert_eq!(list_into_vec(l), vec![4, 8]);

            let sd = pyro_rt_str_dict_new();
            assert_eq!(pyro_rt_str_dict_len(sd), 0);
            let k1 = "alpha";
            let k2 = "beta";
            pyro_rt_str_dict_set(sd, k1.as_ptr(), k1.len(), 10);
            pyro_rt_str_dict_set(sd, k2.as_ptr(), k2.len(), 20);
            pyro_rt_str_dict_set(sd, k1.as_ptr(), k1.len(), 15);
            assert_eq!(pyro_rt_str_dict_len(sd), 2);
            assert_eq!(pyro_rt_str_dict_get(sd, k1.as_ptr(), k1.len()), 15);
            assert_eq!(pyro_rt_str_dict_get(sd, k2.as_ptr(), k2.len()), 20);
            pyro_rt_str_dict_free(sd);
            pyro_rt_str_dict_free(std::ptr::null_mut());

            let sd2 = pyro_rt_str_dict_new();
            let k = "owned";
            pyro_rt_str_dict_set(sd2, k.as_ptr(), k.len(), 77);
            let map = str_dict_into_map(sd2);
            assert_eq!(map.get("owned").copied(), Some(77));
            assert_eq!(map.len(), 1);
        }
    }

    #[test]
    #[should_panic(expected = "KeyError")]
    fn str_dict_get_missing_panics() {
        let sd = str_dict_new();
        let k = "missing";
        let _ = unsafe { str_dict_get(sd, k.as_ptr(), k.len()) };
    }
}
