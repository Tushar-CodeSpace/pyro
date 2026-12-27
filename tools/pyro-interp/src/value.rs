use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use crate::bytecode::FunctionCode;
use crate::error::{PyroError, PyroResult, Span};

/// Maximum recursion depth for structural equality and ordering comparisons.
const MAX_CMP_DEPTH: usize = 64;

/// Shared mutable cell for Python closures (upvalues).
pub type Cell = Rc<RefCell<PyValue>>;

/// Shared module global namespace backing both `Vm` frames and `PyModule`.
pub type Globals = Rc<RefCell<HashMap<String, PyValue>>>;

/// Runtime module object whose `attrs` share the module's live global table.
#[derive(Debug)]
pub struct PyModule {
    pub name: String,
    pub attrs: Globals,
}

/// Built-in function signature.
pub type BuiltinFn = fn(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue>;

const EMPTY_SLOT: u32 = u32::MAX;
const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

#[inline]
fn fnv_mix(mut h: u64, val: u64) -> u64 {
    h ^= val;
    h = h.wrapping_mul(FNV_PRIME);
    // Finalizer mix helps linear probing avoid clustering on sequential integers.
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58476d1ce4e5b9);
    h ^= h >> 27;
    h
}

#[inline]
fn fnv_bytes(tag: u64, bytes: &[u8]) -> u64 {
    let mut h = FNV_OFFSET ^ tag;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(FNV_PRIME);
    }
    fnv_mix(h, bytes.len() as u64)
}

#[inline]
fn hash_num_i64(n: i64) -> u64 {
    fnv_mix(1, n as u64)
}

/// Computes a deterministic hash consistent with `PyValue::py_eq`.
/// Returns `None` for unhashable mutable containers.
pub fn py_hash(val: &PyValue) -> Option<u64> {
    match val {
        PyValue::None => Some(fnv_mix(0, 0)),
        PyValue::Bool(b) => Some(hash_num_i64(if *b { 1 } else { 0 })),
        PyValue::Int(n) => Some(hash_num_i64(*n)),
        PyValue::Float(f) => {
            if f.is_nan() {
                return Some(fnv_mix(2, f.to_bits()));
            }
            if *f == 0.0 {
                return Some(hash_num_i64(0));
            }
            const TWO_POW_63: f64 = 9223372036854775808.0;
            if f.fract() == 0.0 && *f >= (i64::MIN as f64) && *f < TWO_POW_63 {
                return Some(hash_num_i64(*f as i64));
            }
            Some(fnv_mix(3, f.to_bits()))
        }
        PyValue::Str(s) => Some(fnv_bytes(4, s.as_bytes())),
        PyValue::Tuple(items) => {
            let mut h = FNV_OFFSET ^ 5;
            for item in items.iter() {
                let ih = py_hash(item)?;
                h = fnv_mix(h, ih);
            }
            Some(fnv_mix(h, items.len() as u64))
        }
        PyValue::Range(r) => {
            let len = r.len();
            if len == 0 {
                Some(fnv_mix(6, 0))
            } else if len == 1 {
                Some(fnv_mix(6, fnv_mix(len as u64, r.start as u64)))
            } else {
                Some(fnv_mix(
                    6,
                    fnv_mix(fnv_mix(len as u64, r.start as u64), r.step as u64),
                ))
            }
        }
        PyValue::Class(c) => Some(fnv_mix(7, Rc::as_ptr(c) as u64)),
        PyValue::Instance(i) => Some(fnv_mix(8, Rc::as_ptr(i) as u64)),
        PyValue::Function(f) => Some(fnv_mix(9, Rc::as_ptr(f) as u64)),
        PyValue::Module(m) => Some(fnv_mix(10, Rc::as_ptr(m) as u64)),
        PyValue::Builtin { name, .. } => Some(fnv_bytes(11, name.as_bytes())),
        PyValue::BoundMethod { self_obj, func } => {
            let a = py_hash(self_obj).unwrap_or(0);
            let b = py_hash(func).unwrap_or(0);
            Some(fnv_mix(12, fnv_mix(a, b)))
        }
        PyValue::Super { self_obj, .. } => Some(fnv_mix(13, py_hash(self_obj).unwrap_or(0))),
        PyValue::Exception { kind, message } => Some(fnv_mix(
            14,
            fnv_mix(fnv_bytes(0, kind.as_bytes()), fnv_bytes(0, message.as_bytes())),
        )),
        PyValue::List(_)
        | PyValue::Dict(_)
        | PyValue::Set(_)
        | PyValue::Iterator(_)
        | PyValue::Uninitialized => None,
        PyValue::FrozenSet(s) => {
            // Order-independent hash matching Python 3 frozenset equality.
            let mut h = 0u64;
            for (k, _) in &s.inner.entries {
                h ^= py_hash(k)?;
            }
            Some(fnv_mix(15, fnv_mix(h, s.len() as u64)))
        }
    }
}

/// Insertion-ordered Python dict with a flat open-addressing hash index.
/// Preserves exact Python 3 insertion order and `True`/`1`/`1.0` aliasing.
#[derive(Debug, Clone)]
pub struct PyDict {
    pub entries: Vec<(PyValue, PyValue)>,
    hashes: Vec<u64>,
    table: Vec<u32>,
}

impl PyDict {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            hashes: Vec::new(),
            table: Vec::new(),
        }
    }

    pub fn from_entries(entries: Vec<(PyValue, PyValue)>) -> Self {
        let mut d = Self::new();
        for (k, v) in entries {
            d.insert(k, v);
        }
        d
    }

    fn maybe_grow(&mut self) {
        let cap = self.table.len();
        if cap == 0 {
            self.rebuild(16);
        } else if (self.entries.len() + 1) * 10 >= cap * 7 {
            self.rebuild(cap * 2);
        }
    }

    fn rebuild(&mut self, new_cap: usize) {
        debug_assert!(new_cap.is_power_of_two());
        let mask = new_cap - 1;
        let mut table = vec![EMPTY_SLOT; new_cap];
        for (entry_idx, &h) in self.hashes.iter().enumerate() {
            let mut slot = (h as usize) & mask;
            while table[slot] != EMPTY_SLOT {
                slot = (slot + 1) & mask;
            }
            table[slot] = entry_idx as u32;
        }
        self.table = table;
    }

    fn find_slot_with_hash(&self, key: &PyValue, hash: u64) -> Option<usize> {
        if self.table.is_empty() {
            return None;
        }
        let mask = self.table.len() - 1;
        let mut slot = (hash as usize) & mask;
        loop {
            let raw = self.table[slot];
            if raw == EMPTY_SLOT {
                return None;
            }
            let idx = raw as usize;
            if self.hashes[idx] == hash {
                let k = &self.entries[idx].0;
                if k.py_is(key) || k.py_eq(key) {
                    return Some(idx);
                }
            }
            slot = (slot + 1) & mask;
        }
    }

    fn find_slot_with_hash_checked(
        &self,
        key: &PyValue,
        hash: u64,
        span: Span,
    ) -> PyroResult<Option<usize>> {
        if self.table.is_empty() {
            return Ok(None);
        }
        let mask = self.table.len() - 1;
        let mut slot = (hash as usize) & mask;
        loop {
            let raw = self.table[slot];
            if raw == EMPTY_SLOT {
                return Ok(None);
            }
            let idx = raw as usize;
            if self.hashes[idx] == hash {
                let k = &self.entries[idx].0;
                if k.py_is(key) || k.py_eq_checked(key, span)? {
                    return Ok(Some(idx));
                }
            }
            slot = (slot + 1) & mask;
        }
    }

    pub fn find_index(&self, key: &PyValue) -> Option<usize> {
        let hash = py_hash(key)?;
        self.find_slot_with_hash(key, hash)
    }

    pub fn find_index_checked(&self, key: &PyValue, span: Span) -> PyroResult<Option<usize>> {
        key.py_check_hashable(span)?;
        let Some(hash) = py_hash(key) else {
            return Err(PyroError::type_err(
                format!("unhashable type: '{}'", key.type_name()),
                span,
            ));
        };
        self.find_slot_with_hash_checked(key, hash, span)
    }

    pub fn get(&self, key: &PyValue) -> Option<PyValue> {
        self.find_index(key).map(|i| self.entries[i].1.clone())
    }

    pub fn get_checked(&self, key: &PyValue, span: Span) -> PyroResult<Option<PyValue>> {
        Ok(self.find_index_checked(key, span)?.map(|i| self.entries[i].1.clone()))
    }

    pub fn insert(&mut self, key: PyValue, value: PyValue) {
        let Some(hash) = py_hash(&key) else {
            return;
        };
        if let Some(i) = self.find_slot_with_hash(&key, hash) {
            self.entries[i].1 = value;
            return;
        }
        self.maybe_grow();
        let entry_idx = self.entries.len();
        self.entries.push((key, value));
        self.hashes.push(hash);
        let mask = self.table.len() - 1;
        let mut slot = (hash as usize) & mask;
        while self.table[slot] != EMPTY_SLOT {
            slot = (slot + 1) & mask;
        }
        self.table[slot] = entry_idx as u32;
    }

    pub fn insert_checked(&mut self, key: PyValue, value: PyValue, span: Span) -> PyroResult<()> {
        key.py_check_hashable(span)?;
        let Some(hash) = py_hash(&key) else {
            return Err(PyroError::type_err(
                format!("unhashable type: '{}'", key.type_name()),
                span,
            ));
        };
        if let Some(i) = self.find_slot_with_hash_checked(&key, hash, span)? {
            // Preserve the first-inserted key object, matching Python 3 semantics.
            self.entries[i].1 = value;
            return Ok(());
        }
        self.maybe_grow();
        let entry_idx = self.entries.len();
        self.entries.push((key, value));
        self.hashes.push(hash);
        let mask = self.table.len() - 1;
        let mut slot = (hash as usize) & mask;
        while self.table[slot] != EMPTY_SLOT {
            slot = (slot + 1) & mask;
        }
        self.table[slot] = entry_idx as u32;
        Ok(())
    }

    fn rebuild_fitted(&mut self) {
        if self.entries.is_empty() {
            self.table.clear();
            return;
        }
        let mut cap = self.table.len().max(16);
        while cap > 16 && self.entries.len() * 4 < cap {
            cap /= 2;
        }
        self.rebuild(cap);
    }

    pub fn remove_checked(&mut self, key: &PyValue, span: Span) -> PyroResult<Option<PyValue>> {
        let Some(idx) = self.find_index_checked(key, span)? else {
            return Ok(None);
        };
        let (_, val) = self.entries.remove(idx);
        self.hashes.remove(idx);
        self.rebuild_fitted();
        Ok(Some(val))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Default for PyDict {
    fn default() -> Self {
        Self::new()
    }
}

/// Python range object with O(1) memory footprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PyRange {
    pub start: i64,
    pub stop: i64,
    pub step: i64,
}

impl PyRange {
    pub fn len(&self) -> usize {
        if self.step > 0 && self.start < self.stop {
            let diff = (self.stop as i128) - (self.start as i128);
            ((diff - 1) / (self.step as i128) + 1) as usize
        } else if self.step < 0 && self.start > self.stop {
            let diff = (self.start as i128) - (self.stop as i128);
            ((diff - 1) / (-(self.step as i128)) + 1) as usize
        } else {
            0
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, idx: usize) -> Option<i64> {
        if idx < self.len() {
            Some(self.start + (idx as i64) * self.step)
        } else {
            None
        }
    }

    pub fn contains(&self, val: i64) -> bool {
        if self.step > 0 {
            val >= self.start && val < self.stop && (val - self.start) % self.step == 0
        } else {
            val <= self.start && val > self.stop && (self.start - val) % (-self.step) == 0
        }
    }

    pub fn format(&self) -> String {
        if self.step == 1 {
            format!("range({}, {})", self.start, self.stop)
        } else {
            format!("range({}, {}, {})", self.start, self.stop, self.step)
        }
    }
}

/// Runtime function object with captured closure cells and default arguments.
#[derive(Debug)]
pub struct PyFunction {
    pub code: Rc<FunctionCode>,
    pub defaults: Vec<PyValue>,
    pub kwonly_defaults: Vec<PyValue>,
    pub free_vars: Vec<Cell>,
    /// Global namespace of the module where this function was defined.
    pub globals: Globals,
    /// Weak reference to the class on which this function was defined, for zero-arg `super()`.
    pub defining_class: RefCell<Weak<PyClass>>,
}

/// Runtime class object supporting single inheritance.
#[derive(Debug)]
pub struct PyClass {
    pub name: String,
    pub base: Option<Rc<PyClass>>,
    pub attrs: RefCell<HashMap<String, PyValue>>,
}

impl PyClass {
    pub fn lookup(&self, name: &str) -> Option<PyValue> {
        if let Some(v) = self.attrs.borrow().get(name) {
            return Some(v.clone());
        }
        let mut cur = self.base.clone();
        while let Some(b) = cur {
            if let Some(v) = b.attrs.borrow().get(name) {
                return Some(v.clone());
            }
            cur = b.base.clone();
        }
        None
    }
}

/// Runtime class instance.
#[derive(Debug)]
pub struct PyInstance {
    pub class: Rc<PyClass>,
    pub fields: RefCell<HashMap<String, PyValue>>,
}

/// Hash-indexed Python set backed by `PyDict` (mapping each element to `None`).
#[derive(Debug, Clone, Default)]
pub struct PySet {
    pub inner: PyDict,
}

impl PySet {
    pub fn new() -> Self {
        Self {
            inner: PyDict::new(),
        }
    }

    pub fn insert_checked(&mut self, elem: PyValue, span: Span) -> PyroResult<()> {
        self.inner.insert_checked(elem, PyValue::None, span)
    }

    pub fn remove_checked(&mut self, elem: &PyValue, span: Span) -> PyroResult<bool> {
        Ok(self.inner.remove_checked(elem, span)?.is_some())
    }

    /// Removes and returns the first inserted element (deterministic FIFO order).
    pub fn pop(&mut self) -> Option<PyValue> {
        if self.inner.entries.is_empty() {
            return None;
        }
        let (k, _) = self.inner.entries.remove(0);
        self.inner.hashes.remove(0);
        self.inner.rebuild_fitted();
        Some(k)
    }

    pub fn clear(&mut self) {
        self.inner.entries.clear();
        self.inner.hashes.clear();
        self.inner.table.clear();
    }

    pub fn contains_checked(&self, elem: &PyValue, span: Span) -> PyroResult<bool> {
        Ok(self.inner.find_index_checked(elem, span)?.is_some())
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn union(&self, other: &PySet, span: Span) -> PyroResult<PySet> {
        let mut out = self.clone();
        for (k, _) in &other.inner.entries {
            out.insert_checked(k.clone(), span)?;
        }
        Ok(out)
    }

    pub fn intersection(&self, other: &PySet, span: Span) -> PyroResult<PySet> {
        let mut out = PySet::new();
        for (k, _) in &self.inner.entries {
            if other.contains_checked(k, span)? {
                out.insert_checked(k.clone(), span)?;
            }
        }
        Ok(out)
    }

    pub fn difference(&self, other: &PySet, span: Span) -> PyroResult<PySet> {
        let mut out = PySet::new();
        for (k, _) in &self.inner.entries {
            if !other.contains_checked(k, span)? {
                out.insert_checked(k.clone(), span)?;
            }
        }
        Ok(out)
    }

    pub fn symmetric_difference(&self, other: &PySet, span: Span) -> PyroResult<PySet> {
        let mut out = PySet::new();
        for (k, _) in &self.inner.entries {
            if !other.contains_checked(k, span)? {
                out.insert_checked(k.clone(), span)?;
            }
        }
        for (k, _) in &other.inner.entries {
            if !self.contains_checked(k, span)? {
                out.insert_checked(k.clone(), span)?;
            }
        }
        Ok(out)
    }
}

/// Runtime Python value representation.
#[derive(Clone)]
pub enum PyValue {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Rc<String>),
    List(Rc<RefCell<Vec<PyValue>>>),
    Tuple(Rc<Vec<PyValue>>),
    Dict(Rc<RefCell<PyDict>>),
    Set(Rc<RefCell<PySet>>),
    FrozenSet(Rc<PySet>),
    Range(PyRange),
    Function(Rc<PyFunction>),
    Builtin {
        name: &'static str,
        func: BuiltinFn,
    },
    BoundMethod {
        self_obj: Box<PyValue>,
        func: Box<PyValue>,
    },
    Super {
        start_class: Option<Rc<PyClass>>,
        self_obj: Box<PyValue>,
    },
    Class(Rc<PyClass>),
    Instance(Rc<PyInstance>),
    Module(Rc<PyModule>),
    Exception {
        kind: String,
        message: String,
    },
    Iterator(Rc<RefCell<PyIterator>>),
    /// Internal sentinel for uninitialized local/cell variables.
    Uninitialized,
}

impl std::fmt::Debug for PyValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.py_repr())
    }
}

/// Python iterator state used by `FOR_ITER`.
#[derive(Debug, Clone)]
pub enum PyIterator {
    List {
        items: Rc<RefCell<Vec<PyValue>>>,
        index: usize,
    },
    Tuple {
        items: Rc<Vec<PyValue>>,
        index: usize,
    },
    Str {
        chars: Vec<char>,
        index: usize,
    },
    DictKeys {
        keys: Vec<PyValue>,
        index: usize,
    },
    Range {
        range: PyRange,
        index: usize,
    },
}

impl PyIterator {
    pub fn next_item(&mut self) -> Option<PyValue> {
        match self {
            PyIterator::List { items, index } => {
                let borrow = items.borrow();
                if *index < borrow.len() {
                    let v = borrow[*index].clone();
                    *index += 1;
                    Some(v)
                } else {
                    None
                }
            }
            PyIterator::Tuple { items, index } => {
                if *index < items.len() {
                    let v = items[*index].clone();
                    *index += 1;
                    Some(v)
                } else {
                    None
                }
            }
            PyIterator::Str { chars, index } => {
                if *index < chars.len() {
                    let s = chars[*index].to_string();
                    *index += 1;
                    Some(PyValue::Str(Rc::new(s)))
                } else {
                    None
                }
            }
            PyIterator::DictKeys { keys, index } => {
                if *index < keys.len() {
                    let v = keys[*index].clone();
                    *index += 1;
                    Some(v)
                } else {
                    None
                }
            }
            PyIterator::Range { range, index } => {
                let v = range.get(*index)?;
                *index += 1;
                Some(PyValue::Int(v))
            }
        }
    }
}

impl PyValue {
    pub fn str_from(s: impl Into<String>) -> Self {
        PyValue::Str(Rc::new(s.into()))
    }

    pub fn type_name(&self) -> &str {
        match self {
            PyValue::None => "NoneType",
            PyValue::Bool(_) => "bool",
            PyValue::Int(_) => "int",
            PyValue::Float(_) => "float",
            PyValue::Str(_) => "str",
            PyValue::List(_) => "list",
            PyValue::Tuple(_) => "tuple",
            PyValue::Dict(_) => "dict",
            PyValue::Set(_) => "set",
            PyValue::FrozenSet(_) => "frozenset",
            PyValue::Range(_) => "range",
            PyValue::Function(_) => "function",
            PyValue::Builtin { .. } => "builtin_function_or_method",
            PyValue::BoundMethod { .. } => "method",
            PyValue::Super { .. } => "super",
            PyValue::Class(_) => "type",
            PyValue::Instance(inst) => inst.class.name.as_str(),
            PyValue::Module(_) => "module",
            PyValue::Exception { kind, .. } => kind.as_str(),
            PyValue::Iterator(_) => "iterator",
            PyValue::Uninitialized => "<uninitialized>",
        }
    }

    pub fn is_truthy(&self) -> bool {
        match self {
            PyValue::None | PyValue::Uninitialized => false,
            PyValue::Bool(b) => *b,
            PyValue::Int(n) => *n != 0,
            PyValue::Float(f) => *f != 0.0,
            PyValue::Str(s) => !s.is_empty(),
            PyValue::List(l) => !l.borrow().is_empty(),
            PyValue::Tuple(t) => !t.is_empty(),
            PyValue::Dict(d) => !d.borrow().is_empty(),
            PyValue::Set(s) => !s.borrow().is_empty(),
            PyValue::FrozenSet(s) => !s.is_empty(),
            PyValue::Range(r) => !r.is_empty(),
            PyValue::Function(_)
            | PyValue::Builtin { .. }
            | PyValue::BoundMethod { .. }
            | PyValue::Super { .. }
            | PyValue::Class(_)
            | PyValue::Instance(_)
            | PyValue::Module(_)
            | PyValue::Exception { .. }
            | PyValue::Iterator(_) => true,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            PyValue::Int(n) => Some(*n),
            PyValue::Bool(b) => Some(if *b { 1 } else { 0 }),
            _ => None,
        }
    }

    pub fn as_float(&self) -> Option<f64> {
        match self {
            PyValue::Float(f) => Some(*f),
            PyValue::Int(n) => Some(*n as f64),
            PyValue::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            _ => None,
        }
    }

    pub fn py_str(&self) -> String {
        match self {
            PyValue::None => "None".into(),
            PyValue::Bool(true) => "True".into(),
            PyValue::Bool(false) => "False".into(),
            PyValue::Int(n) => n.to_string(),
            PyValue::Float(f) => format_py_float(*f),
            PyValue::Str(s) => s.as_ref().clone(),
            PyValue::Range(r) => r.format(),
            PyValue::Exception { message, .. } => message.clone(),
            other => other.py_repr(),
        }
    }

    pub fn py_repr(&self) -> String {
        let mut seen = Vec::new();
        self.py_repr_inner(&mut seen)
    }

    fn py_repr_inner(&self, seen: &mut Vec<usize>) -> String {
        match self {
            PyValue::None => "None".into(),
            PyValue::Bool(true) => "True".into(),
            PyValue::Bool(false) => "False".into(),
            PyValue::Int(n) => n.to_string(),
            PyValue::Float(f) => format_py_float(*f),
            PyValue::Str(s) => format_py_str_repr(s),
            PyValue::List(l) => {
                let id = Rc::as_ptr(l) as usize;
                if seen.contains(&id) {
                    return "[...]".into();
                }
                seen.push(id);
                let parts: Vec<String> = l
                    .borrow()
                    .iter()
                    .map(|v| v.py_repr_inner(seen))
                    .collect();
                seen.pop();
                format!("[{}]", parts.join(", "))
            }
            PyValue::Tuple(t) => {
                let id = Rc::as_ptr(t) as usize;
                if seen.contains(&id) {
                    return "(...)".into();
                }
                seen.push(id);
                let out = if t.len() == 1 {
                    format!("({},)", t[0].py_repr_inner(seen))
                } else {
                    let parts: Vec<String> = t.iter().map(|v| v.py_repr_inner(seen)).collect();
                    format!("({})", parts.join(", "))
                };
                seen.pop();
                out
            }
            PyValue::Dict(d) => {
                let id = Rc::as_ptr(d) as usize;
                if seen.contains(&id) {
                    return "{...}".into();
                }
                seen.push(id);
                let parts: Vec<String> = d
                    .borrow()
                    .entries
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k.py_repr_inner(seen), v.py_repr_inner(seen)))
                    .collect();
                seen.pop();
                format!("{{{}}}", parts.join(", "))
            }
            PyValue::Set(s) => {
                let borrow = s.borrow();
                if borrow.is_empty() {
                    return "set()".into();
                }
                let parts: Vec<String> = borrow
                    .inner
                    .entries
                    .iter()
                    .map(|(k, _)| k.py_repr_inner(seen))
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
            PyValue::FrozenSet(s) => {
                if s.is_empty() {
                    return "frozenset()".into();
                }
                let parts: Vec<String> = s
                    .inner
                    .entries
                    .iter()
                    .map(|(k, _)| k.py_repr_inner(seen))
                    .collect();
                format!("frozenset({{{}}})", parts.join(", "))
            }
            PyValue::Range(r) => r.format(),
            PyValue::Function(f) => format!("<function {}>", f.code.name),
            PyValue::Builtin { name, .. } => format!("<built-in function {}>", name),
            PyValue::BoundMethod { self_obj, .. } => {
                format!("<bound method of <{} object>>", self_obj.type_name())
            }
            PyValue::Super { self_obj, .. } => {
                format!("<super: <class '{}'>, <{} object>>", self_obj.type_name(), self_obj.type_name())
            }
            PyValue::Class(c) => format!("<class '{}'>", c.name),
            PyValue::Instance(inst) => format!("<{} object>", inst.class.name),
            PyValue::Module(m) => format!("<module '{}'>", m.name),
            PyValue::Exception { kind, message } => format!("{}({:?})", kind, message),
            PyValue::Iterator(_) => "<iterator>".into(),
            PyValue::Uninitialized => "<uninitialized>".into(),
        }
    }

    /// Rejects mutable/unhashable containers when used as dictionary keys,
    /// recursively checking tuples just like Python 3.
    pub fn py_check_hashable(&self, span: Span) -> PyroResult<()> {
        match self {
            PyValue::List(_) | PyValue::Dict(_) | PyValue::Set(_) | PyValue::Iterator(_) => {
                Err(PyroError::type_err(
                    format!("unhashable type: '{}'", self.type_name()),
                    span,
                ))
            }
            PyValue::Tuple(items) => {
                for item in items.iter() {
                    item.py_check_hashable(span)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub fn py_is(&self, other: &PyValue) -> bool {
        match (self, other) {
            (PyValue::None, PyValue::None) => true,
            (PyValue::Bool(a), PyValue::Bool(b)) => a == b,
            (PyValue::Int(a), PyValue::Int(b)) => a == b,
            (PyValue::Float(a), PyValue::Float(b)) => a.to_bits() == b.to_bits(),
            (PyValue::Str(a), PyValue::Str(b)) => a == b,
            (PyValue::List(a), PyValue::List(b)) => Rc::ptr_eq(a, b),
            (PyValue::Tuple(a), PyValue::Tuple(b)) => Rc::ptr_eq(a, b),
            (PyValue::Dict(a), PyValue::Dict(b)) => Rc::ptr_eq(a, b),
            (PyValue::Set(a), PyValue::Set(b)) => Rc::ptr_eq(a, b),
            (PyValue::FrozenSet(a), PyValue::FrozenSet(b)) => Rc::ptr_eq(a, b),
            (PyValue::Function(a), PyValue::Function(b)) => Rc::ptr_eq(a, b),
            (PyValue::Class(a), PyValue::Class(b)) => Rc::ptr_eq(a, b),
            (PyValue::Instance(a), PyValue::Instance(b)) => Rc::ptr_eq(a, b),
            (PyValue::Module(a), PyValue::Module(b)) => Rc::ptr_eq(a, b),
            (PyValue::Range(a), PyValue::Range(b)) => a == b,
            _ => false,
        }
    }

    pub fn py_eq(&self, other: &PyValue) -> bool {
        let mut visited = Vec::new();
        self.py_eq_inner(other, &mut visited, 0, Span::default())
            .unwrap_or(false)
    }

    pub fn py_eq_checked(&self, other: &PyValue, span: Span) -> PyroResult<bool> {
        let mut visited = Vec::new();
        self.py_eq_inner(other, &mut visited, 0, span)
    }

    fn py_eq_inner(
        &self,
        other: &PyValue,
        visited: &mut Vec<(usize, usize)>,
        depth: usize,
        span: Span,
    ) -> PyroResult<bool> {
        if depth > MAX_CMP_DEPTH {
            return Err(PyroError::runtime(
                "maximum recursion depth exceeded in comparison",
                span,
            ));
        }
        match (self, other) {
            (PyValue::None, PyValue::None) => Ok(true),
            (PyValue::Str(a), PyValue::Str(b)) => Ok(a == b),
            (PyValue::Float(a), PyValue::Float(b)) => Ok(a == b),
            (PyValue::List(a), PyValue::List(b)) => {
                if Rc::ptr_eq(a, b) {
                    return Ok(true);
                }
                let pair = (Rc::as_ptr(a) as usize, Rc::as_ptr(b) as usize);
                if visited.contains(&pair) {
                    return Err(PyroError::runtime(
                        "maximum recursion depth exceeded in comparison",
                        span,
                    ));
                }
                let ab = a.borrow();
                let bb = b.borrow();
                if ab.len() != bb.len() {
                    return Ok(false);
                }
                visited.push(pair);
                let mut eq = true;
                for (x, y) in ab.iter().zip(bb.iter()) {
                    if !x.py_eq_inner(y, visited, depth + 1, span)? {
                        eq = false;
                        break;
                    }
                }
                visited.pop();
                Ok(eq)
            }
            (PyValue::Tuple(a), PyValue::Tuple(b)) => {
                if Rc::ptr_eq(a, b) {
                    return Ok(true);
                }
                if a.len() != b.len() {
                    return Ok(false);
                }
                for (x, y) in a.iter().zip(b.iter()) {
                    if !x.py_eq_inner(y, visited, depth + 1, span)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (PyValue::Dict(a), PyValue::Dict(b)) => {
                if Rc::ptr_eq(a, b) {
                    return Ok(true);
                }
                let pair = (Rc::as_ptr(a) as usize, Rc::as_ptr(b) as usize);
                if visited.contains(&pair) {
                    return Err(PyroError::runtime(
                        "maximum recursion depth exceeded in comparison",
                        span,
                    ));
                }
                let ab = a.borrow();
                let bb = b.borrow();
                if ab.len() != bb.len() {
                    return Ok(false);
                }
                visited.push(pair);
                let mut eq = true;
                for (k, v) in &ab.entries {
                    let Some(ov) = bb.get(k) else {
                        eq = false;
                        break;
                    };
                    if !v.py_eq_inner(&ov, visited, depth + 1, span)? {
                        eq = false;
                        break;
                    }
                }
                visited.pop();
                Ok(eq)
            }
            (PyValue::Set(a), PyValue::Set(b)) => {
                if Rc::ptr_eq(a, b) {
                    return Ok(true);
                }
                let ab = a.borrow();
                let bb = b.borrow();
                if ab.len() != bb.len() {
                    return Ok(false);
                }
                for (k, _) in &ab.inner.entries {
                    if !bb.contains_checked(k, span)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (PyValue::FrozenSet(a), PyValue::FrozenSet(b)) => {
                if Rc::ptr_eq(a, b) {
                    return Ok(true);
                }
                if a.len() != b.len() {
                    return Ok(false);
                }
                for (k, _) in &a.inner.entries {
                    if !b.contains_checked(k, span)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (PyValue::Set(a), PyValue::FrozenSet(b))
            | (PyValue::FrozenSet(b), PyValue::Set(a)) => {
                let ab = a.borrow();
                if ab.len() != b.len() {
                    return Ok(false);
                }
                for (k, _) in &ab.inner.entries {
                    if !b.contains_checked(k, span)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (PyValue::Range(a), PyValue::Range(b)) => {
                let la = a.len();
                if la != b.len() {
                    return Ok(false);
                }
                if la == 0 {
                    return Ok(true);
                }
                if a.start != b.start {
                    return Ok(false);
                }
                Ok(la == 1 || a.step == b.step)
            }
            (PyValue::Class(a), PyValue::Class(b)) => Ok(Rc::ptr_eq(a, b)),
            (PyValue::Instance(a), PyValue::Instance(b)) => Ok(Rc::ptr_eq(a, b)),
            (PyValue::Module(a), PyValue::Module(b)) => Ok(Rc::ptr_eq(a, b)),
            (PyValue::Function(a), PyValue::Function(b)) => Ok(Rc::ptr_eq(a, b)),
            _ => {
                if let (Some(a), Some(b)) = (self.as_int(), other.as_int()) {
                    Ok(a == b)
                } else if let (Some(a), Some(b)) = (self.as_int(), other.as_float()) {
                    Ok(cmp_int_float(a, b) == Some(std::cmp::Ordering::Equal))
                } else if let (Some(a), Some(b)) = (self.as_float(), other.as_int()) {
                    Ok(cmp_int_float(b, a).map(|o| o.reverse()) == Some(std::cmp::Ordering::Equal))
                } else {
                    Ok(false)
                }
            }
        }
    }

    pub fn py_cmp(&self, other: &PyValue, span: Span) -> PyroResult<Option<std::cmp::Ordering>> {
        let mut visited = Vec::new();
        self.py_cmp_inner(other, &mut visited, 0, span)
    }

    fn py_cmp_inner(
        &self,
        other: &PyValue,
        visited: &mut Vec<(usize, usize)>,
        depth: usize,
        span: Span,
    ) -> PyroResult<Option<std::cmp::Ordering>> {
        if depth > MAX_CMP_DEPTH {
            return Err(PyroError::runtime(
                "maximum recursion depth exceeded in comparison",
                span,
            ));
        }
        match (self, other) {
            (PyValue::Str(a), PyValue::Str(b)) => Ok(Some(a.cmp(b))),
            (PyValue::Float(a), PyValue::Float(b)) => Ok(a.partial_cmp(b)),
            (PyValue::List(a), PyValue::List(b)) => {
                if Rc::ptr_eq(a, b) {
                    return Ok(Some(std::cmp::Ordering::Equal));
                }
                let pair = (Rc::as_ptr(a) as usize, Rc::as_ptr(b) as usize);
                if visited.contains(&pair) {
                    return Err(PyroError::runtime(
                        "maximum recursion depth exceeded in comparison",
                        span,
                    ));
                }
                let ab = a.borrow();
                let bb = b.borrow();
                visited.push(pair);
                let mut result = None;
                for (x, y) in ab.iter().zip(bb.iter()) {
                    if !x.py_eq_inner(y, visited, depth + 1, span)? {
                        result = Some(x.py_cmp_inner(y, visited, depth + 1, span)?);
                        break;
                    }
                }
                visited.pop();
                Ok(result.unwrap_or_else(|| Some(ab.len().cmp(&bb.len()))))
            }
            (PyValue::Tuple(a), PyValue::Tuple(b)) => {
                if Rc::ptr_eq(a, b) {
                    return Ok(Some(std::cmp::Ordering::Equal));
                }
                for (x, y) in a.iter().zip(b.iter()) {
                    if !x.py_eq_inner(y, visited, depth + 1, span)? {
                        return x.py_cmp_inner(y, visited, depth + 1, span);
                    }
                }
                Ok(Some(a.len().cmp(&b.len())))
            }
            _ => {
                if let (Some(a), Some(b)) = (self.as_int(), other.as_int()) {
                    Ok(Some(a.cmp(&b)))
                } else if let (Some(a), Some(b)) = (self.as_int(), other.as_float()) {
                    Ok(cmp_int_float(a, b))
                } else if let (Some(a), Some(b)) = (self.as_float(), other.as_int()) {
                    Ok(cmp_int_float(b, a).map(|o| o.reverse()))
                } else {
                    Err(PyroError::type_err(
                        format!(
                            "comparison not supported between instances of '{}' and '{}'",
                            self.type_name(),
                            other.type_name()
                        ),
                        span,
                    ))
                }
            }
        }
    }

    pub fn py_contains(&self, item: &PyValue, span: Span) -> PyroResult<bool> {
        match self {
            PyValue::Str(s) => match item {
                PyValue::Str(sub) => Ok(s.contains(sub.as_str())),
                _ => Err(PyroError::type_err(
                    format!("'in <string>' requires string as left operand, not {}", item.type_name()),
                    span,
                )),
            },
            PyValue::List(l) => {
                let borrow = l.borrow();
                for x in borrow.iter() {
                    if x.py_is(item) || x.py_eq_checked(item, span)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            PyValue::Tuple(t) => {
                for x in t.iter() {
                    if x.py_is(item) || x.py_eq_checked(item, span)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            PyValue::Dict(d) => Ok(d.borrow().find_index_checked(item, span)?.is_some()),
            PyValue::Set(s) => s.borrow().contains_checked(item, span),
            PyValue::FrozenSet(s) => s.contains_checked(item, span),
            PyValue::Range(r) => {
                if let Some(n) = item.as_int() {
                    Ok(r.contains(n))
                } else if let Some(f) = item.as_float() {
                    if f.fract() == 0.0 && f >= i64::MIN as f64 && f < 9223372036854775808.0 {
                        Ok(r.contains(f as i64))
                    } else {
                        Ok(false)
                    }
                } else {
                    Ok(false)
                }
            }
            _ => Err(PyroError::type_err(
                format!("argument of type '{}' is not iterable", self.type_name()),
                span,
            )),
        }
    }

    pub fn py_len(&self, span: Span) -> PyroResult<usize> {
        match self {
            PyValue::Str(s) => Ok(s.chars().count()),
            PyValue::List(l) => Ok(l.borrow().len()),
            PyValue::Tuple(t) => Ok(t.len()),
            PyValue::Dict(d) => Ok(d.borrow().len()),
            PyValue::Set(s) => Ok(s.borrow().len()),
            PyValue::FrozenSet(s) => Ok(s.len()),
            PyValue::Range(r) => Ok(r.len()),
            _ => Err(PyroError::type_err(
                format!("object of type '{}' has no len()", self.type_name()),
                span,
            )),
        }
    }

    pub fn to_iter(&self, span: Span) -> PyroResult<PyIterator> {
        match self {
            PyValue::List(l) => Ok(PyIterator::List {
                items: l.clone(),
                index: 0,
            }),
            PyValue::Tuple(t) => Ok(PyIterator::Tuple {
                items: t.clone(),
                index: 0,
            }),
            PyValue::Str(s) => Ok(PyIterator::Str {
                chars: s.chars().collect(),
                index: 0,
            }),
            PyValue::Dict(d) => {
                let keys = d.borrow().entries.iter().map(|(k, _)| k.clone()).collect();
                Ok(PyIterator::DictKeys { keys, index: 0 })
            }
            PyValue::Set(s) => {
                let keys = s
                    .borrow()
                    .inner
                    .entries
                    .iter()
                    .map(|(k, _)| k.clone())
                    .collect();
                Ok(PyIterator::DictKeys { keys, index: 0 })
            }
            PyValue::FrozenSet(s) => {
                let keys = s.inner.entries.iter().map(|(k, _)| k.clone()).collect();
                Ok(PyIterator::DictKeys { keys, index: 0 })
            }
            PyValue::Range(r) => Ok(PyIterator::Range {
                range: *r,
                index: 0,
            }),
            _ => Err(PyroError::type_err(
                format!("'{}' object is not iterable", self.type_name()),
                span,
            )),
        }
    }

    pub fn collect_iter(&self, span: Span) -> PyroResult<Vec<PyValue>> {
        let mut it = self.to_iter(span)?;
        let mut out = Vec::new();
        while let Some(v) = it.next_item() {
            out.push(v);
        }
        Ok(out)
    }
}

/// Exact comparison between an `i64` and an `f64` (matching Python 3 numeric equality).
fn cmp_int_float(i: i64, f: f64) -> Option<std::cmp::Ordering> {
    if f.is_nan() {
        return None;
    }
    if f.is_infinite() {
        return Some(if f.is_sign_positive() {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        });
    }
    let truncated = f.trunc();
    if truncated < (i64::MIN as f64) {
        return Some(std::cmp::Ordering::Greater);
    }
    // 2^63 is exactly representable as f64.
    const TWO_POW_63: f64 = 9223372036854775808.0;
    if truncated >= TWO_POW_63 {
        return Some(std::cmp::Ordering::Less);
    }
    let ti = truncated as i64;
    if i != ti {
        return Some(i.cmp(&ti));
    }
    let frac = f - truncated;
    if frac == 0.0 {
        Some(std::cmp::Ordering::Equal)
    } else if frac > 0.0 {
        Some(std::cmp::Ordering::Less)
    } else {
        Some(std::cmp::Ordering::Greater)
    }
}

/// Formats an `f64` following Python 3 `str(float)` rules for common values.
pub fn format_py_float(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f.is_sign_positive() {
            "inf".into()
        } else {
            "-inf".into()
        };
    }
    if f == 0.0 {
        return if f.is_sign_negative() {
            "-0.0".into()
        } else {
            "0.0".into()
        };
    }
    let abs = f.abs();
    if !(1e-4..1e16).contains(&abs) {
        let s = format!("{:e}", f);
        // Normalize exponent format to match Python (e.g. e-05, e+16).
        if let Some(pos) = s.find('e') {
            let (mant, exp_part) = s.split_at(pos);
            let exp_val: i32 = exp_part[1..].parse().unwrap_or(0);
            let sign = if exp_val < 0 { '-' } else { '+' };
            return format!("{}e{}{:02}", mant, sign, exp_val.abs());
        }
        return s;
    }
    let s = format!("{}", f);
    if s.contains('.') || s.contains('e') {
        s
    } else {
        format!("{}.0", s)
    }
}

/// Formats a Python string `repr()` using single quotes by default,
/// switching to double quotes when the string contains `'` and no `"`.
pub fn format_py_str_repr(s: &str) -> String {
    let has_single = s.contains('\'');
    let has_double = s.contains('"');
    let quote = if has_single && !has_double { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || (c as u32) == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Python integer floor division (rounds toward negative infinity).
pub fn py_floordiv_int(a: i64, b: i64, span: Span) -> PyroResult<i64> {
    if b == 0 {
        return Err(PyroError::zero_div("integer division or modulo by zero", span));
    }
    let q = a
        .checked_div(b)
        .ok_or_else(|| PyroError::runtime("integer overflow in floor division", span))?;
    let r = a.wrapping_rem(b);
    if r != 0 && (a < 0) != (b < 0) {
        Ok(q - 1)
    } else {
        Ok(q)
    }
}

/// Python integer modulo (result has the same sign as divisor `b`, or is zero).
pub fn py_mod_int(a: i64, b: i64, span: Span) -> PyroResult<i64> {
    if b == 0 {
        return Err(PyroError::zero_div("integer modulo by zero", span));
    }
    let r = a.wrapping_rem(b);
    if r != 0 && (r < 0) != (b < 0) {
        Ok(r + b)
    } else {
        Ok(r)
    }
}

/// Python float floor division.
pub fn py_floordiv_float(a: f64, b: f64, span: Span) -> PyroResult<f64> {
    if b == 0.0 {
        return Err(PyroError::zero_div("float floor division by zero", span));
    }
    let res = (a / b).floor();
    Ok(if res == 0.0 { 0.0 } else { res })
}

/// Python float modulo (result has the same sign as divisor `b`, or is zero).
pub fn py_mod_float(a: f64, b: f64, span: Span) -> PyroResult<f64> {
    if b == 0.0 {
        return Err(PyroError::zero_div("float modulo", span));
    }
    let mut r = a % b;
    if r != 0.0 && (r < 0.0) != (b < 0.0) {
        r += b;
    }
    if r == 0.0 {
        r = if b.is_sign_negative() { -0.0 } else { 0.0 };
    }
    Ok(r)
}

/// Python slicing index computation matching CPython `PySlice_AdjustIndices`.
pub fn adjust_slice_indices(
    len: usize,
    start: Option<i64>,
    stop: Option<i64>,
    step: i64,
    span: Span,
) -> PyroResult<(i64, i64)> {
    if step == 0 {
        return Err(PyroError::value_err("slice step cannot be zero", span));
    }
    let ilen = len as i64;
    let (lower, upper) = if step < 0 {
        (-1, ilen - 1)
    } else {
        (0, ilen)
    };
    let mut s = match start {
        None => {
            if step < 0 {
                upper
            } else {
                lower
            }
        }
        Some(mut v) => {
            if v < 0 {
                v += ilen;
            }
            v.clamp(lower, upper)
        }
    };
    let mut e = match stop {
        None => {
            if step < 0 {
                lower
            } else {
                upper
            }
        }
        Some(mut v) => {
            if v < 0 {
                v += ilen;
            }
            v.clamp(lower, upper)
        }
    };
    // Ensure types are used directly.
    let _ = (&mut s, &mut e);
    Ok((s, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_hash_aliasing_matches_python() {
        assert_eq!(py_hash(&PyValue::Bool(true)), py_hash(&PyValue::Int(1)));
        assert_eq!(py_hash(&PyValue::Int(1)), py_hash(&PyValue::Float(1.0)));
        assert_eq!(py_hash(&PyValue::Bool(false)), py_hash(&PyValue::Int(0)));
        assert_eq!(py_hash(&PyValue::Int(0)), py_hash(&PyValue::Float(0.0)));
        assert_eq!(py_hash(&PyValue::Float(0.0)), py_hash(&PyValue::Float(-0.0)));
        let t1 = PyValue::Tuple(Rc::new(vec![PyValue::Bool(true), PyValue::Float(0.0)]));
        let t2 = PyValue::Tuple(Rc::new(vec![PyValue::Int(1), PyValue::Int(0)]));
        assert_eq!(py_hash(&t1), py_hash(&t2));
    }

    #[test]
    fn dict_hash_index_resize_and_order() {
        let mut d = PyDict::new();
        for i in 0..200i64 {
            d.insert_checked(PyValue::Int(i), PyValue::Int(i * 10), Span::default())
                .unwrap();
        }
        assert_eq!(d.len(), 200);
        for i in 0..200i64 {
            assert_eq!(
                d.get_checked(&PyValue::Int(i), Span::default())
                    .unwrap()
                    .and_then(|v| v.as_int()),
                Some(i * 10)
            );
            assert_eq!(d.entries[i as usize].0.as_int(), Some(i));
        }
        d.insert_checked(PyValue::Bool(true), PyValue::str_from("one"), Span::default())
            .unwrap();
        assert_eq!(d.len(), 200);
        assert!(matches!(d.entries[1].0, PyValue::Int(1)));
        assert_eq!(
            d.get_checked(&PyValue::Float(1.0), Span::default())
                .unwrap()
                .map(|v| v.py_str()),
            Some("one".into())
        );
    }

    #[test]
    fn dict_rejects_unhashable_keys() {
        let mut d = PyDict::new();
        let err = d
            .insert_checked(
                PyValue::List(Rc::new(RefCell::new(vec![]))),
                PyValue::Int(1),
                Span::default(),
            )
            .unwrap_err();
        assert_eq!(err.kind, crate::error::ErrorKind::TypeError);
    }

    fn assert_dict_table_consistent(d: &PyDict) {
        assert_eq!(d.entries.len(), d.hashes.len());
        if d.entries.is_empty() {
            assert!(d.table.is_empty());
            return;
        }
        assert!(d.table.len().is_power_of_two());
        let mut seen = vec![false; d.entries.len()];
        for &raw in &d.table {
            if raw == EMPTY_SLOT {
                continue;
            }
            let idx = raw as usize;
            assert!(idx < d.entries.len(), "stale table index {}", idx);
            assert!(!seen[idx], "duplicate table index {}", idx);
            seen[idx] = true;
            assert_eq!(py_hash(&d.entries[idx].0), Some(d.hashes[idx]));
        }
        assert!(seen.into_iter().all(|s| s), "missing entry in table");
    }

    #[test]
    fn frozenset_hash_and_equality_invariants() {
        let mk_fs = |vals: Vec<PyValue>| -> PyValue {
            let mut s = PySet::new();
            for v in vals {
                s.insert_checked(v, Span::default()).unwrap();
            }
            PyValue::FrozenSet(Rc::new(s))
        };
        let a = mk_fs(vec![PyValue::Bool(true), PyValue::Float(0.0)]);
        let b = mk_fs(vec![PyValue::Int(0), PyValue::Float(1.0)]);
        assert!(a.py_eq_checked(&b, Span::default()).unwrap());
        assert_eq!(py_hash(&a), py_hash(&b));

        // Nested tuples containing frozensets preserve hash equality across numeric aliases.
        let t1 = PyValue::Tuple(Rc::new(vec![a.clone(), PyValue::Int(1)]));
        let t2 = PyValue::Tuple(Rc::new(vec![b, PyValue::Bool(true)]));
        assert!(t1.py_eq_checked(&t2, Span::default()).unwrap());
        assert_eq!(py_hash(&t1), py_hash(&t2));

        // Cross-type equality between set and frozenset.
        let mut raw_set = PySet::new();
        raw_set
            .insert_checked(PyValue::Float(-0.0), Span::default())
            .unwrap();
        raw_set
            .insert_checked(PyValue::Int(1), Span::default())
            .unwrap();
        let set_val = PyValue::Set(Rc::new(RefCell::new(raw_set)));
        assert!(set_val.py_eq_checked(&a, Span::default()).unwrap());
        assert!(a.py_eq_checked(&set_val, Span::default()).unwrap());
    }

    #[test]
    fn set_and_dict_table_invariants_across_cycles() {
        let mut s = PySet::new();
        for round in 0..5i64 {
            for i in 0..300i64 {
                s.insert_checked(PyValue::Int(round * 100 + i), Span::default())
                    .unwrap();
            }
            assert_dict_table_consistent(&s.inner);
            for _ in 0..250 {
                assert!(s.pop().is_some());
            }
            assert_dict_table_consistent(&s.inner);
            assert!(s.inner.table.len() <= 256, "expected table to shrink");
            s.clear();
            assert_dict_table_consistent(&s.inner);
        }
    }
}
