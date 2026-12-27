use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use crate::builtins::{lookup_builtin_method, register_builtins};
use crate::bytecode::{CallArgOp, Chunk, Constant, FunctionCode, OpCode};
use crate::compile_source;
use crate::error::{ErrorKind, PyroError, PyroResult, Span};
use crate::value::{
    Cell, Globals, PyClass, PyDict, PyFunction, PyInstance, PyModule, PySet, PyValue,
    adjust_slice_indices, py_floordiv_float, py_floordiv_int, py_mod_float, py_mod_int,
};

/// Maximum call stack depth before raising RuntimeError (prevents Rust stack overflow).
const MAX_CALL_DEPTH: usize = 500;

#[derive(Debug)]
struct CallFrame {
    code: Rc<FunctionCode>,
    ip: usize,
    locals: Vec<PyValue>,
    cells: Vec<(u16, Cell)>,
    free_vars: Vec<Cell>,
    globals: Globals,
    base_stack: usize,
    /// Weak reference to the defining class of the executing method (for zero-arg `super()`).
    defining_class: Weak<PyClass>,
    /// When true, returning from this frame returns directly to a synchronous Rust caller
    /// (used for dunder invocations like `__str__`, `__repr__`, `__len__`, `__add__`).
    stop_on_return: bool,
}

impl CallFrame {
    fn get_cell(&self, slot: u16) -> Option<&Cell> {
        self.cells.iter().find(|(s, _)| *s == slot).map(|(_, c)| c)
    }
}

#[derive(Debug, Clone)]
struct TryHandler {
    frame_idx: usize,
    try_depth: usize,
    stack_len: usize,
    pending_len: usize,
    catch_ip: Option<usize>,
    finally_ip: Option<usize>,
}

#[derive(Debug, Clone)]
enum UnwindAction {
    None,
    Return(PyValue),
    Raise(PyroError),
    Jump {
        target_ip: usize,
        target_try_depth: usize,
    },
}

/// Stack-based bytecode VM executing compiled Python 3 subset chunks.
pub struct Vm {
    pub globals: Globals,
    search_paths: Vec<PathBuf>,
    modules: HashMap<PathBuf, Rc<PyModule>>,
    module_deps: Vec<(PathBuf, u64)>,
    loading_modules: HashSet<PathBuf>,
    stack: Vec<PyValue>,
    frames: Vec<CallFrame>,
    locals_pool: Vec<Vec<PyValue>>,
    try_stack: Vec<TryHandler>,
    pending_stack: Vec<(usize, UnwindAction)>, // (frame_idx, action)
    active_exception: Option<PyroError>,
}

impl Default for Vm {
    fn default() -> Self {
        Self::new()
    }
}

impl Vm {
    pub fn new() -> Self {
        let mut globals_map = HashMap::new();
        register_builtins(&mut globals_map);
        let mut search_paths = Vec::new();
        if let Ok(pyro_path) = env::var("PYRO_PATH") {
            for entry in env::split_paths(&pyro_path) {
                if !entry.as_os_str().is_empty() {
                    search_paths.push(entry);
                }
            }
        }
        Self {
            globals: Rc::new(RefCell::new(globals_map)),
            search_paths,
            modules: HashMap::new(),
            module_deps: Vec::new(),
            loading_modules: HashSet::new(),
            stack: Vec::with_capacity(256),
            frames: Vec::new(),
            locals_pool: Vec::with_capacity(64),
            try_stack: Vec::new(),
            pending_stack: Vec::new(),
            active_exception: None,
        }
    }

    /// Returns the canonical paths and source hashes of all local modules loaded by this VM.
    pub fn module_deps(&self) -> &[(PathBuf, u64)] {
        &self.module_deps
    }

    /// Adds a directory to the front of the local module import search path.
    pub fn add_search_path(&mut self, dir: impl AsRef<Path>) {
        let path = dir.as_ref().to_path_buf();
        if !self.search_paths.contains(&path) {
            self.search_paths.insert(0, path);
        }
    }

    /// Executes a compiled module chunk in this VM's root global environment.
    pub fn execute(&mut self, chunk: Chunk) -> PyroResult<PyValue> {
        let globals = self.globals.clone();
        self.execute_in_globals(chunk, globals, "<module>")
    }

    fn execute_in_globals(
        &mut self,
        chunk: Chunk,
        globals: Globals,
        name: &str,
    ) -> PyroResult<PyValue> {
        let code = Rc::new(FunctionCode {
            name: name.into(),
            params: Vec::new(),
            kwonly_params: Vec::new(),
            has_vararg: false,
            has_kwarg: false,
            default_count: 0,
            local_count: 0,
            cell_vars: Vec::new(),
            free_vars: Vec::new(),
            chunk,
        });
        let base_stack = self.stack.len();
        self.frames.push(CallFrame {
            code,
            ip: 0,
            locals: Vec::new(),
            cells: Vec::new(),
            free_vars: Vec::new(),
            globals,
            base_stack,
            defining_class: Weak::new(),
            stop_on_return: false,
        });
        let target_depth = self.frames.len() - 1;
        self.run_until_depth(target_depth)
    }

    fn resolve_module_path(&self, mod_name: &str) -> Option<PathBuf> {
        let rel = mod_name.replace('.', std::path::MAIN_SEPARATOR_STR);
        let file_rel = format!("{}.py", rel);
        let mut candidates = self.search_paths.clone();
        if let Ok(cwd) = env::current_dir() {
            if !candidates.contains(&cwd) {
                candidates.push(cwd);
            }
        }
        for dir in candidates {
            let candidate = dir.join(&file_rel);
            if candidate.is_file() {
                return fs::canonicalize(&candidate).ok();
            }
        }
        None
    }

    fn load_module(&mut self, mod_name: &str, span: Span) -> PyroResult<Rc<PyModule>> {
        let Some(canonical) = self.resolve_module_path(mod_name) else {
            return Err(PyroError::import_err(
                format!("No module named '{}'", mod_name),
                span,
            ));
        };
        if let Some(cached) = self.modules.get(&canonical) {
            return Ok(cached.clone());
        }
        if self.loading_modules.contains(&canonical) {
            return Err(PyroError::import_err(
                format!(
                    "cannot import name '{}' (most likely due to a circular import)",
                    mod_name
                ),
                span,
            ));
        }

        let src = fs::read_to_string(&canonical).map_err(|e| {
            PyroError::import_err(
                format!("failed to read module '{}': {}", mod_name, e),
                span,
            )
        })?;
        let dep_hash = crate::cache::source_hash(&src);
        let chunk = compile_source(&src)?;

        let mut mod_globals_map = HashMap::new();
        register_builtins(&mut mod_globals_map);
        mod_globals_map.insert("__name__".to_string(), PyValue::str_from(mod_name));
        let mod_globals = Rc::new(RefCell::new(mod_globals_map));

        // Add module directory to search path for sibling imports inside the module.
        let added_dir = canonical
            .parent()
            .map(Path::to_path_buf)
            .filter(|d| !self.search_paths.contains(d));
        if let Some(ref d) = added_dir {
            self.search_paths.push(d.clone());
        }

        self.loading_modules.insert(canonical.clone());
        let saved_exc = self.active_exception.take();
        let exec_res = self.execute_in_globals(chunk, mod_globals.clone(), mod_name);
        self.loading_modules.remove(&canonical);
        self.active_exception = saved_exc;

        if let Err(err) = exec_res {
            return Err(err);
        }

        let module = Rc::new(PyModule {
            name: mod_name.to_string(),
            attrs: mod_globals,
        });
        if !self.module_deps.iter().any(|(p, _)| p == &canonical) {
            self.module_deps.push((canonical.clone(), dep_hash));
        }
        self.modules.insert(canonical, module.clone());
        Ok(module)
    }

    fn current_span(&self) -> Span {
        if let Some(frame) = self.frames.last() {
            let ip = frame.ip.saturating_sub(1);
            if let Some(&(line, col)) = frame.code.chunk.lines.get(ip) {
                return Span::new(line, col);
            }
        }
        Span::default()
    }

    fn pop(&mut self) -> PyroResult<PyValue> {
        self.stack
            .pop()
            .ok_or_else(|| PyroError::runtime("VM stack underflow", self.current_span()))
    }

    fn take_locals(&mut self, count: usize) -> Vec<PyValue> {
        if let Some(mut v) = self.locals_pool.pop() {
            v.clear();
            v.resize(count, PyValue::Uninitialized);
            v
        } else {
            vec![PyValue::Uninitialized; count]
        }
    }

    #[inline]
    fn recycle_locals(&mut self, mut locals: Vec<PyValue>) {
        if self.locals_pool.len() < 128 && locals.capacity() <= 64 {
            locals.clear();
            self.locals_pool.push(locals);
        }
    }

    fn run_until_depth(&mut self, target_depth: usize) -> PyroResult<PyValue> {
        let mut cached_depth = 0usize;
        let mut cur_code: Option<Rc<FunctionCode>> = None;

        loop {
            let depth = self.frames.len();
            if depth <= target_depth {
                return Ok(self.stack.pop().unwrap_or(PyValue::None));
            }
            if depth != cached_depth {
                cur_code = Some(self.frames[depth - 1].code.clone());
                cached_depth = depth;
            }
            let code_rc = cur_code.as_ref().unwrap();
            let frame_idx = depth - 1;
            let ip = self.frames[frame_idx].ip;
            let op_ref = if ip >= code_rc.chunk.code.len() {
                &OpCode::Return
            } else {
                self.frames[frame_idx].ip = ip + 1;
                &code_rc.chunk.code[ip]
            };

            let step = self.exec_op_ref(op_ref, ip);
            if let Err(err) = step {
                if !self.handle_exception(err, target_depth)? {
                    return Err(self
                        .active_exception
                        .take()
                        .unwrap_or_else(|| PyroError::runtime("unhandled exception", Span::default())));
                }
                cached_depth = 0;
            }
        }
    }

    fn handle_exception(&mut self, err: PyroError, target_depth: usize) -> PyroResult<bool> {
        self.active_exception = Some(err.clone());
        while let Some(handler) = self.try_stack.pop() {
            if handler.frame_idx < target_depth {
                self.try_stack.push(handler);
                return Ok(false);
            }
            // Unwind call frames above the handler's frame.
            while self.frames.len() - 1 > handler.frame_idx {
                let popped = self.frames.pop().unwrap();
                if popped.stop_on_return {
                    return Ok(false);
                }
            }
            self.stack.truncate(handler.stack_len);
            if let Some(catch_ip) = handler.catch_ip {
                // Discard any superseded pending unwind actions from inner finally blocks.
                self.pending_stack.truncate(handler.pending_len);
                self.frames[handler.frame_idx].ip = catch_ip;
                return Ok(true);
            }
            if let Some(finally_ip) = handler.finally_ip {
                self.pending_stack.truncate(handler.pending_len);
                self.pending_stack
                    .push((handler.frame_idx, UnwindAction::Raise(err)));
                self.frames[handler.frame_idx].ip = finally_ip;
                return Ok(true);
            }
        }
        // Unwind any remaining frames down to target_depth.
        while self.frames.len() > target_depth {
            self.frames.pop();
        }
        Ok(false)
    }

    fn exec_return(&mut self, retval: PyValue) -> PyroResult<()> {
        let frame_idx = self.frames.len() - 1;
        // Run any active finally handler in this frame before returning.
        if let Some(pos) = self
            .try_stack
            .iter()
            .rposition(|h| h.frame_idx == frame_idx && h.finally_ip.is_some())
        {
            // Discard any inner catch-only handlers inside the same frame above this finally.
            let mut finally_handler = None;
            while self.try_stack.len() > pos {
                let h = self.try_stack.pop().unwrap();
                if self.try_stack.len() == pos {
                    finally_handler = Some(h);
                }
            }
            if let Some(h) = finally_handler {
                self.stack.truncate(h.stack_len);
                self.pending_stack
                    .push((frame_idx, UnwindAction::Return(retval)));
                self.frames[frame_idx].ip = h.finally_ip.unwrap();
                return Ok(());
            }
        }
        // Pop remaining catch handlers belonging to this frame.
        while self
            .try_stack
            .last()
            .is_some_and(|h| h.frame_idx == frame_idx)
        {
            self.try_stack.pop();
        }
        // Drop any pending unwind actions belonging to this frame.
        while self
            .pending_stack
            .last()
            .is_some_and(|(fi, _)| *fi == frame_idx)
        {
            self.pending_stack.pop();
        }
        let frame = self.frames.pop().unwrap();
        self.stack.truncate(frame.base_stack);
        self.stack.push(retval);
        self.recycle_locals(frame.locals);
        Ok(())
    }

    fn unwind_jump(&mut self, target_ip: usize, target_try_depth: usize) {
        let frame_idx = self.frames.len() - 1;
        while let Some(pos) = self
            .try_stack
            .iter()
            .rposition(|h| h.frame_idx == frame_idx && h.try_depth > target_try_depth)
        {
            let h = self.try_stack.remove(pos);
            if let Some(finally_ip) = h.finally_ip {
                self.stack.truncate(h.stack_len);
                self.pending_stack.push((
                    frame_idx,
                    UnwindAction::Jump {
                        target_ip,
                        target_try_depth,
                    },
                ));
                self.frames[frame_idx].ip = finally_ip;
                return;
            }
        }
        self.frames[frame_idx].ip = target_ip;
    }

    #[inline]
    fn span_at(&self, ip: usize) -> Span {
        if let Some(frame) = self.frames.last() {
            if let Some(&(line, col)) = frame.code.chunk.lines.get(ip) {
                return Span::new(line, col);
            }
        }
        Span::default()
    }

    fn exec_op_ref(&mut self, op: &OpCode, ip: usize) -> PyroResult<()> {
        match op {
            OpCode::LoadConst(idx) => {
                let val = {
                    let frame = self.frames.last().unwrap();
                    match &frame.code.chunk.constants[*idx as usize] {
                        Constant::None => PyValue::None,
                        Constant::Bool(b) => PyValue::Bool(*b),
                        Constant::Int(n) => PyValue::Int(*n),
                        Constant::Float(f) => PyValue::Float(*f),
                        Constant::Str(s) => PyValue::Str(s.clone()),
                        Constant::Code(_) => {
                            return Err(PyroError::runtime(
                                "cannot load code object directly",
                                self.span_at(ip),
                            ));
                        }
                    }
                };
                self.stack.push(val);
            }
            OpCode::LoadNone => self.stack.push(PyValue::None),
            OpCode::LoadTrue => self.stack.push(PyValue::Bool(true)),
            OpCode::LoadFalse => self.stack.push(PyValue::Bool(false)),
            OpCode::Pop => {
                if self.stack.pop().is_none() {
                    return Err(PyroError::runtime("VM stack underflow", self.span_at(ip)));
                }
            }
            OpCode::Dup => {
                let top = match self.stack.last() {
                    Some(v) => v.clone(),
                    None => {
                        return Err(PyroError::runtime("stack underflow in Dup", self.span_at(ip)));
                    }
                };
                self.stack.push(top);
            }
            OpCode::Dup2 => {
                let len = self.stack.len();
                if len < 2 {
                    return Err(PyroError::runtime("stack underflow in Dup2", self.span_at(ip)));
                }
                let a = self.stack[len - 2].clone();
                let b = self.stack[len - 1].clone();
                self.stack.push(a);
                self.stack.push(b);
            }
            OpCode::Rot2 => {
                let len = self.stack.len();
                if len < 2 {
                    return Err(PyroError::runtime("stack underflow in Rot2", self.span_at(ip)));
                }
                self.stack.swap(len - 1, len - 2);
            }
            OpCode::Rot3 => {
                let len = self.stack.len();
                if len < 3 {
                    return Err(PyroError::runtime("stack underflow in Rot3", self.span_at(ip)));
                }
                let c = self.stack.pop().unwrap();
                let b = self.stack.pop().unwrap();
                let a = self.stack.pop().unwrap();
                self.stack.push(c);
                self.stack.push(a);
                self.stack.push(b);
            }
            OpCode::LoadGlobal(idx) => {
                let frame = self.frames.last().unwrap();
                let name = frame.code.chunk.names[*idx as usize].as_str();
                let found = frame.globals.borrow().get(name).cloned();
                if let Some(val) = found {
                    self.stack.push(val);
                } else if ErrorKind::from_name(name).is_some() || name == "Exception" {
                    self.stack.push(PyValue::Exception {
                        kind: name.to_string(),
                        message: String::new(),
                    });
                } else {
                    let msg = format!("name '{}' is not defined", name);
                    return Err(PyroError::name(msg, self.span_at(ip)));
                }
            }
            OpCode::StoreGlobal(idx) => {
                let val = self.pop()?;
                let frame = self.frames.last().unwrap();
                let name = &frame.code.chunk.names[*idx as usize];
                let mut g = frame.globals.borrow_mut();
                if let Some(slot) = g.get_mut(name.as_str()) {
                    *slot = val;
                } else {
                    g.insert(name.clone(), val);
                }
            }
            OpCode::LoadLocal(slot) => {
                let val = self.frames.last().unwrap().locals[*slot as usize].clone();
                if matches!(val, PyValue::Uninitialized) {
                    return Err(PyroError::name(
                        "local variable referenced before assignment",
                        self.span_at(ip),
                    ));
                }
                self.stack.push(val);
            }
            OpCode::StoreLocal(slot) => {
                let val = self.pop()?;
                self.frames.last_mut().unwrap().locals[*slot as usize] = val;
            }
            OpCode::LoadCell(slot) => {
                let val = {
                    let f = self.frames.last().unwrap();
                    match f.get_cell(*slot) {
                        Some(c) => c.borrow().clone(),
                        None => {
                            return Err(PyroError::runtime("missing cell slot", self.span_at(ip)));
                        }
                    }
                };
                if matches!(val, PyValue::Uninitialized) {
                    return Err(PyroError::name(
                        "local variable referenced before assignment",
                        self.span_at(ip),
                    ));
                }
                self.stack.push(val);
            }
            OpCode::StoreCell(slot) => {
                let val = self.pop()?;
                let cell = {
                    let f = self.frames.last().unwrap();
                    match f.get_cell(*slot) {
                        Some(c) => c.clone(),
                        None => {
                            return Err(PyroError::runtime("missing cell slot", self.span_at(ip)));
                        }
                    }
                };
                *cell.borrow_mut() = val;
            }
            OpCode::LoadFree(idx) => {
                let val = self.frames.last().unwrap().free_vars[*idx as usize]
                    .borrow()
                    .clone();
                if matches!(val, PyValue::Uninitialized) {
                    return Err(PyroError::name(
                        "free variable referenced before assignment",
                        self.span_at(ip),
                    ));
                }
                self.stack.push(val);
            }
            OpCode::StoreFree(idx) => {
                let val = self.pop()?;
                let cell = self.frames.last().unwrap().free_vars[*idx as usize].clone();
                *cell.borrow_mut() = val;
            }
            OpCode::UnaryNeg => {
                let v = self.pop()?;
                let span = || self.span_at(ip);
                let res = match v {
                    PyValue::Int(n) => n
                        .checked_neg()
                        .map(PyValue::Int)
                        .ok_or_else(|| PyroError::runtime("integer overflow in unary '-'", span()))?,
                    PyValue::Bool(b) => PyValue::Int(if b { -1 } else { 0 }),
                    PyValue::Float(f) => PyValue::Float(-f),
                    other => {
                        return Err(PyroError::type_err(
                            format!("bad operand type for unary -: '{}'", other.type_name()),
                            span(),
                        ));
                    }
                };
                self.stack.push(res);
            }
            OpCode::UnaryPos => {
                let v = self.pop()?;
                let res = match v {
                    PyValue::Int(n) => PyValue::Int(n),
                    PyValue::Bool(b) => PyValue::Int(if b { 1 } else { 0 }),
                    PyValue::Float(f) => PyValue::Float(f),
                    other => {
                        return Err(PyroError::type_err(
                            format!("bad operand type for unary +: '{}'", other.type_name()),
                            self.span_at(ip),
                        ));
                    }
                };
                self.stack.push(res);
            }
            OpCode::UnaryNot => {
                let v = self.pop()?;
                self.stack.push(PyValue::Bool(!v.is_truthy()));
            }
            OpCode::Add => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                if let (PyValue::Int(a), PyValue::Int(b)) = (&lhs, &rhs) {
                    if let Some(s) = a.checked_add(*b) {
                        self.stack.push(PyValue::Int(s));
                        return Ok(());
                    }
                }
                let span = self.span_at(ip);
                if let PyValue::Instance(inst) = &lhs
                    && let Some(method) = inst.class.lookup("__add__")
                {
                    let res = self.call_sync(method, vec![lhs.clone(), rhs], Vec::new(), span)?;
                    self.stack.push(res);
                } else {
                    self.stack.push(eval_add(&lhs, &rhs, span)?);
                }
            }
            OpCode::InplaceAdd => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                if let (PyValue::Int(a), PyValue::Int(b)) = (&lhs, &rhs) {
                    if let Some(s) = a.checked_add(*b) {
                        self.stack.push(PyValue::Int(s));
                        return Ok(());
                    }
                }
                let span = self.span_at(ip);
                if let PyValue::List(l) = &lhs {
                    let extra = rhs.collect_iter(span)?;
                    l.borrow_mut().extend(extra);
                    self.stack.push(lhs);
                } else if let PyValue::Instance(inst) = &lhs
                    && let Some(method) = inst.class.lookup("__add__")
                {
                    let res = self.call_sync(method, vec![lhs.clone(), rhs], Vec::new(), span)?;
                    self.stack.push(res);
                } else {
                    self.stack.push(eval_add(&lhs, &rhs, span)?);
                }
            }
            OpCode::Sub => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                if let (PyValue::Int(a), PyValue::Int(b)) = (&lhs, &rhs) {
                    if let Some(d) = a.checked_sub(*b) {
                        self.stack.push(PyValue::Int(d));
                        return Ok(());
                    }
                }
                let span = self.span_at(ip);
                self.stack.push(eval_sub(&lhs, &rhs, span)?);
            }
            OpCode::Mul => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                if let (PyValue::Int(a), PyValue::Int(b)) = (&lhs, &rhs) {
                    if let Some(p) = a.checked_mul(*b) {
                        self.stack.push(PyValue::Int(p));
                        return Ok(());
                    }
                }
                let span = self.span_at(ip);
                self.stack.push(eval_mul(&lhs, &rhs, span)?);
            }
            OpCode::Div => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                let span = self.span_at(ip);
                self.stack.push(eval_div(&lhs, &rhs, span)?);
            }
            OpCode::FloorDiv => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                let span = self.span_at(ip);
                self.stack.push(eval_floordiv(&lhs, &rhs, span)?);
            }
            OpCode::Mod => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                let span = self.span_at(ip);
                self.stack.push(eval_mod(&lhs, &rhs, span)?);
            }
            OpCode::Pow => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                let span = self.span_at(ip);
                self.stack.push(eval_pow(&lhs, &rhs, span)?);
            }
            OpCode::BitOr => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                let span = self.span_at(ip);
                let res = match (&lhs, &rhs) {
                    (PyValue::Set(a), PyValue::Set(b)) => {
                        PyValue::Set(Rc::new(RefCell::new(a.borrow().union(&b.borrow(), span)?)))
                    }
                    (PyValue::Set(a), PyValue::FrozenSet(b)) => {
                        PyValue::Set(Rc::new(RefCell::new(a.borrow().union(b, span)?)))
                    }
                    (PyValue::FrozenSet(a), PyValue::Set(b)) => {
                        PyValue::FrozenSet(Rc::new(a.union(&b.borrow(), span)?))
                    }
                    (PyValue::FrozenSet(a), PyValue::FrozenSet(b)) => {
                        PyValue::FrozenSet(Rc::new(a.union(b, span)?))
                    }
                    _ => {
                        if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
                            PyValue::Int(a | b)
                        } else {
                            return Err(PyroError::type_err(
                                format!(
                                    "unsupported operand type(s) for |: '{}' and '{}'",
                                    lhs.type_name(),
                                    rhs.type_name()
                                ),
                                span,
                            ));
                        }
                    }
                };
                self.stack.push(res);
            }
            OpCode::BitXor => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                let span = self.span_at(ip);
                let res = match (&lhs, &rhs) {
                    (PyValue::Set(a), PyValue::Set(b)) => PyValue::Set(Rc::new(RefCell::new(
                        a.borrow().symmetric_difference(&b.borrow(), span)?,
                    ))),
                    (PyValue::Set(a), PyValue::FrozenSet(b)) => PyValue::Set(Rc::new(RefCell::new(
                        a.borrow().symmetric_difference(b, span)?,
                    ))),
                    (PyValue::FrozenSet(a), PyValue::Set(b)) => {
                        PyValue::FrozenSet(Rc::new(a.symmetric_difference(&b.borrow(), span)?))
                    }
                    (PyValue::FrozenSet(a), PyValue::FrozenSet(b)) => {
                        PyValue::FrozenSet(Rc::new(a.symmetric_difference(b, span)?))
                    }
                    _ => {
                        if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
                            PyValue::Int(a ^ b)
                        } else {
                            return Err(PyroError::type_err(
                                format!(
                                    "unsupported operand type(s) for ^: '{}' and '{}'",
                                    lhs.type_name(),
                                    rhs.type_name()
                                ),
                                span,
                            ));
                        }
                    }
                };
                self.stack.push(res);
            }
            OpCode::BitAnd => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                let span = self.span_at(ip);
                let res = match (&lhs, &rhs) {
                    (PyValue::Set(a), PyValue::Set(b)) => PyValue::Set(Rc::new(RefCell::new(
                        a.borrow().intersection(&b.borrow(), span)?,
                    ))),
                    (PyValue::Set(a), PyValue::FrozenSet(b)) => {
                        PyValue::Set(Rc::new(RefCell::new(a.borrow().intersection(b, span)?)))
                    }
                    (PyValue::FrozenSet(a), PyValue::Set(b)) => {
                        PyValue::FrozenSet(Rc::new(a.intersection(&b.borrow(), span)?))
                    }
                    (PyValue::FrozenSet(a), PyValue::FrozenSet(b)) => {
                        PyValue::FrozenSet(Rc::new(a.intersection(b, span)?))
                    }
                    _ => {
                        if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
                            PyValue::Int(a & b)
                        } else {
                            return Err(PyroError::type_err(
                                format!(
                                    "unsupported operand type(s) for &: '{}' and '{}'",
                                    lhs.type_name(),
                                    rhs.type_name()
                                ),
                                span,
                            ));
                        }
                    }
                };
                self.stack.push(res);
            }
            OpCode::CmpEq => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                if let (PyValue::Int(a), PyValue::Int(b)) = (&lhs, &rhs) {
                    self.stack.push(PyValue::Bool(a == b));
                    return Ok(());
                }
                let span = self.span_at(ip);
                self.stack.push(PyValue::Bool(lhs.py_eq_checked(&rhs, span)?));
            }
            OpCode::CmpNotEq => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                if let (PyValue::Int(a), PyValue::Int(b)) = (&lhs, &rhs) {
                    self.stack.push(PyValue::Bool(a != b));
                    return Ok(());
                }
                let span = self.span_at(ip);
                self.stack.push(PyValue::Bool(!lhs.py_eq_checked(&rhs, span)?));
            }
            OpCode::CmpLt => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                if let (PyValue::Int(a), PyValue::Int(b)) = (&lhs, &rhs) {
                    self.stack.push(PyValue::Bool(a < b));
                    return Ok(());
                }
                let span = self.span_at(ip);
                let ord = lhs.py_cmp(&rhs, span)?;
                self.stack
                    .push(PyValue::Bool(ord == Some(std::cmp::Ordering::Less)));
            }
            OpCode::CmpLtEq => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                if let (PyValue::Int(a), PyValue::Int(b)) = (&lhs, &rhs) {
                    self.stack.push(PyValue::Bool(a <= b));
                    return Ok(());
                }
                let span = self.span_at(ip);
                let ord = lhs.py_cmp(&rhs, span)?;
                self.stack.push(PyValue::Bool(matches!(
                    ord,
                    Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
                )));
            }
            OpCode::CmpGt => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                if let (PyValue::Int(a), PyValue::Int(b)) = (&lhs, &rhs) {
                    self.stack.push(PyValue::Bool(a > b));
                    return Ok(());
                }
                let span = self.span_at(ip);
                let ord = lhs.py_cmp(&rhs, span)?;
                self.stack
                    .push(PyValue::Bool(ord == Some(std::cmp::Ordering::Greater)));
            }
            OpCode::CmpGtEq => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                if let (PyValue::Int(a), PyValue::Int(b)) = (&lhs, &rhs) {
                    self.stack.push(PyValue::Bool(a >= b));
                    return Ok(());
                }
                let span = self.span_at(ip);
                let ord = lhs.py_cmp(&rhs, span)?;
                self.stack.push(PyValue::Bool(matches!(
                    ord,
                    Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
                )));
            }
            OpCode::CmpIn => {
                let container = self.pop()?;
                let item = self.pop()?;
                let span = self.span_at(ip);
                self.stack
                    .push(PyValue::Bool(container.py_contains(&item, span)?));
            }
            OpCode::CmpNotIn => {
                let container = self.pop()?;
                let item = self.pop()?;
                let span = self.span_at(ip);
                self.stack
                    .push(PyValue::Bool(!container.py_contains(&item, span)?));
            }
            OpCode::CmpIs => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                self.stack.push(PyValue::Bool(lhs.py_is(&rhs)));
            }
            OpCode::CmpIsNot => {
                let rhs = self.pop()?;
                let lhs = self.pop()?;
                self.stack.push(PyValue::Bool(!lhs.py_is(&rhs)));
            }
            OpCode::Jump(target) => {
                self.frames.last_mut().unwrap().ip = *target;
            }
            OpCode::JumpIfFalse(target) => {
                let v = self.pop()?;
                if !v.is_truthy() {
                    self.frames.last_mut().unwrap().ip = *target;
                }
            }
            OpCode::JumpIfTrue(target) => {
                let v = self.pop()?;
                if v.is_truthy() {
                    self.frames.last_mut().unwrap().ip = *target;
                }
            }
            OpCode::JumpIfFalseOrPop(target) => {
                let truthy = match self.stack.last() {
                    Some(v) => v.is_truthy(),
                    None => {
                        return Err(PyroError::runtime("stack underflow", self.span_at(ip)));
                    }
                };
                if !truthy {
                    self.frames.last_mut().unwrap().ip = *target;
                } else {
                    self.stack.pop();
                }
            }
            OpCode::JumpIfTrueOrPop(target) => {
                let truthy = match self.stack.last() {
                    Some(v) => v.is_truthy(),
                    None => {
                        return Err(PyroError::runtime("stack underflow", self.span_at(ip)));
                    }
                };
                if truthy {
                    self.frames.last_mut().unwrap().ip = *target;
                } else {
                    self.stack.pop();
                }
            }
            OpCode::UnwindJump {
                target_ip,
                target_try_depth,
            } => {
                self.unwind_jump(*target_ip, *target_try_depth);
            }
            OpCode::GetIter => {
                let obj = self.pop()?;
                let iter = obj.to_iter(self.span_at(ip))?;
                self.stack.push(PyValue::Iterator(Rc::new(RefCell::new(iter))));
            }
            OpCode::ForIter(end_ip) => {
                let next = match self.stack.last() {
                    Some(PyValue::Iterator(it)) => it.borrow_mut().next_item(),
                    _ => {
                        return Err(PyroError::runtime(
                            "expected iterator on stack",
                            self.span_at(ip),
                        ));
                    }
                };
                if let Some(val) = next {
                    self.stack.push(val);
                } else {
                    self.frames.last_mut().unwrap().ip = *end_ip;
                }
            }
            OpCode::BuildList(count) => {
                let n = *count as usize;
                let start = self.stack.len().saturating_sub(n);
                let items: Vec<PyValue> = self.stack.drain(start..).collect();
                self.stack.push(PyValue::List(Rc::new(RefCell::new(items))));
            }
            OpCode::ListAppend => {
                let item = self.pop()?;
                let list = self.pop()?;
                if let PyValue::List(l) = list {
                    l.borrow_mut().push(item);
                } else {
                    return Err(PyroError::runtime(
                        "ListAppend target is not a list",
                        self.span_at(ip),
                    ));
                }
            }
            OpCode::BuildTuple(count) => {
                let n = *count as usize;
                let start = self.stack.len().saturating_sub(n);
                let items: Vec<PyValue> = self.stack.drain(start..).collect();
                self.stack.push(PyValue::Tuple(Rc::new(items)));
            }
            OpCode::BuildDict(count) => {
                let n = *count as usize;
                let start = self.stack.len().saturating_sub(n * 2);
                let flat: Vec<PyValue> = self.stack.drain(start..).collect();
                let mut dict = PyDict::new();
                let span = self.span_at(ip);
                for pair in flat.chunks_exact(2) {
                    dict.insert_checked(pair[0].clone(), pair[1].clone(), span)?;
                }
                self.stack.push(PyValue::Dict(Rc::new(RefCell::new(dict))));
            }
            OpCode::DictSet => {
                let val = self.pop()?;
                let key = self.pop()?;
                let dict = self.pop()?;
                let span = self.span_at(ip);
                if let PyValue::Dict(d) = dict {
                    d.borrow_mut().insert_checked(key, val, span)?;
                } else {
                    return Err(PyroError::runtime("DictSet target is not a dict", span));
                }
            }
            OpCode::BuildSet(count) => {
                let n = *count as usize;
                let start = self.stack.len().saturating_sub(n);
                let items: Vec<PyValue> = self.stack.drain(start..).collect();
                let mut set = PySet::new();
                let span = self.span_at(ip);
                for item in items {
                    set.insert_checked(item, span)?;
                }
                self.stack.push(PyValue::Set(Rc::new(RefCell::new(set))));
            }
            OpCode::SetAdd => {
                let item = self.pop()?;
                let set = self.pop()?;
                let span = self.span_at(ip);
                if let PyValue::Set(s) = set {
                    s.borrow_mut().insert_checked(item, span)?;
                } else {
                    return Err(PyroError::runtime("SetAdd target is not a set", span));
                }
            }
            OpCode::BuildString(count) => {
                let n = *count as usize;
                let start = self.stack.len().saturating_sub(n);
                let parts: Vec<PyValue> = self.stack.drain(start..).collect();
                let mut out = String::new();
                let span = self.span_at(ip);
                for part in parts {
                    out.push_str(&self.format_str_with_dunder(&part, span)?);
                }
                self.stack.push(PyValue::str_from(out));
            }
            OpCode::UnpackSequence(expected) => {
                let val = self.pop()?;
                let span = self.span_at(ip);
                let items = val.collect_iter(span)?;
                if items.len() != *expected as usize {
                    return Err(PyroError::value_err(
                        format!(
                            "not enough/too many values to unpack (expected {}, got {})",
                            expected,
                            items.len()
                        ),
                        span,
                    ));
                }
                for item in items.into_iter().rev() {
                    self.stack.push(item);
                }
            }
            OpCode::LoadSubscript => {
                let idx = self.pop()?;
                let obj = self.pop()?;
                let span = self.span_at(ip);
                self.stack.push(eval_subscript(&obj, &idx, span)?);
            }
            OpCode::StoreSubscript => {
                let idx = self.pop()?;
                let obj = self.pop()?;
                let val = self.pop()?;
                let span = self.span_at(ip);
                eval_store_subscript(&obj, &idx, val, span)?;
            }
            OpCode::Slice => {
                let step = self.pop()?;
                let stop = self.pop()?;
                let start = self.pop()?;
                let obj = self.pop()?;
                let span = self.span_at(ip);
                self.stack.push(eval_slice(&obj, &start, &stop, &step, span)?);
            }
            OpCode::MakeFunction {
                code_idx,
                default_count,
                kwonly_default_count,
            } => {
                let kw_def_n = *kwonly_default_count as usize;
                let kw_start = self.stack.len().saturating_sub(kw_def_n);
                let kwonly_defaults: Vec<PyValue> = self.stack.drain(kw_start..).collect();
                let def_n = *default_count as usize;
                let start = self.stack.len().saturating_sub(def_n);
                let defaults: Vec<PyValue> = self.stack.drain(start..).collect();
                let span = self.span_at(ip);
                let fc = {
                    let frame = self.frames.last().unwrap();
                    match &frame.code.chunk.constants[*code_idx as usize] {
                        Constant::Code(c) => Rc::new((**c).clone()),
                        _ => {
                            return Err(PyroError::runtime("expected code constant", span));
                        }
                    }
                };
                let mut free_vars = Vec::with_capacity(fc.free_vars.len());
                let globals = {
                    let frame = self.frames.last().unwrap();
                    for desc in &fc.free_vars {
                        let cell = if desc.is_local {
                            frame
                                .get_cell(desc.index)
                                .ok_or_else(|| {
                                    PyroError::runtime("missing cell for closure capture", span)
                                })?
                                .clone()
                        } else {
                            frame.free_vars[desc.index as usize].clone()
                        };
                        free_vars.push(cell);
                    }
                    frame.globals.clone()
                };
                self.stack.push(PyValue::Function(Rc::new(PyFunction {
                    code: fc,
                    defaults,
                    kwonly_defaults,
                    free_vars,
                    globals,
                    defining_class: RefCell::new(Weak::new()),
                })));
            }
            OpCode::CallPos(pos_count) => {
                let n = *pos_count as usize;
                let func_idx = self.stack.len().saturating_sub(n + 1);
                // Ultra-fast path for plain positional Python function calls (zero intermediate Vec).
                if let Some(PyValue::Function(pyfn)) = self.stack.get(func_idx)
                    && !pyfn.code.has_vararg
                    && !pyfn.code.has_kwarg
                    && pyfn.code.kwonly_params.is_empty()
                    && pyfn.code.params.len() == n
                {
                    if self.frames.len() >= MAX_CALL_DEPTH {
                        return Err(PyroError::runtime(
                            "maximum recursion depth exceeded",
                            self.span_at(ip),
                        ));
                    }
                    let pyfn = pyfn.clone();
                    let mut locals = self.take_locals(pyfn.code.local_count);
                    for (i, v) in self.stack.drain(func_idx + 1..).enumerate() {
                        locals[i] = v;
                    }
                    self.stack.pop(); // pop func
                    let cells = if pyfn.code.cell_vars.is_empty() {
                        Vec::new()
                    } else {
                        let mut c = Vec::with_capacity(pyfn.code.cell_vars.len());
                        for &slot in &pyfn.code.cell_vars {
                            c.push((slot, Rc::new(RefCell::new(locals[slot as usize].clone()))));
                        }
                        c
                    };
                    let defining_class = pyfn.defining_class.borrow().clone();
                    let base_stack = self.stack.len();
                    self.frames.push(CallFrame {
                        code: pyfn.code.clone(),
                        ip: 0,
                        locals,
                        cells,
                        free_vars: pyfn.free_vars.clone(),
                        globals: pyfn.globals.clone(),
                        base_stack,
                        defining_class,
                        stop_on_return: false,
                    });
                    return Ok(());
                }
                let start = self.stack.len().saturating_sub(n);
                let args: Vec<PyValue> = self.stack.drain(start..).collect();
                let func = self.pop()?;
                let span = self.span_at(ip);
                self.invoke(func, args, Vec::new(), span, false)?;
            }
            OpCode::Call {
                pos_count,
                kw_names,
            } => {
                let total = *pos_count as usize + kw_names.len();
                let start = self.stack.len().saturating_sub(total);
                let mut all_args: Vec<PyValue> = self.stack.drain(start..).collect();
                let func = self.pop()?;
                let kw_vals = all_args.split_off(*pos_count as usize);
                let kwargs: Vec<(String, PyValue)> =
                    kw_names.iter().cloned().zip(kw_vals).collect();
                let span = self.span_at(ip);
                self.invoke(func, all_args, kwargs, span, false)?;
            }
            OpCode::CallEx { args: arg_ops } => {
                let total = arg_ops.len();
                let start = self.stack.len().saturating_sub(total);
                let raw_vals: Vec<PyValue> = self.stack.drain(start..).collect();
                let func = self.pop()?;
                let span = self.span_at(ip);
                let mut pos_args = Vec::new();
                let mut kwargs = Vec::new();
                for (op_kind, val) in arg_ops.iter().zip(raw_vals) {
                    match op_kind {
                        CallArgOp::Positional => pos_args.push(val),
                        CallArgOp::Keyword(name) => {
                            if kwargs.iter().any(|(existing, _)| existing == name) {
                                return Err(PyroError::type_err(
                                    format!("got multiple values for keyword argument '{}'", name),
                                    span,
                                ));
                            }
                            kwargs.push((name.clone(), val));
                        }
                        CallArgOp::Starred => {
                            pos_args.extend(val.collect_iter(span)?);
                        }
                        CallArgOp::DoubleStarred => {
                            let PyValue::Dict(d) = val else {
                                return Err(PyroError::type_err(
                                    format!(
                                        "argument after ** must be a mapping, not '{}'",
                                        val.type_name()
                                    ),
                                    span,
                                ));
                            };
                            for (k, v) in d.borrow().entries.iter() {
                                let PyValue::Str(ks) = k else {
                                    return Err(PyroError::type_err(
                                        "keywords must be strings",
                                        span,
                                    ));
                                };
                                if kwargs.iter().any(|(existing, _)| existing == ks.as_str()) {
                                    return Err(PyroError::type_err(
                                        format!(
                                            "got multiple values for keyword argument '{}'",
                                            ks
                                        ),
                                        span,
                                    ));
                                }
                                kwargs.push((ks.as_ref().clone(), v.clone()));
                            }
                        }
                    }
                }
                self.invoke(func, pos_args, kwargs, span, false)?;
            }
            OpCode::Return => {
                let retval = self.stack.pop().unwrap_or(PyValue::None);
                self.exec_return(retval)?;
            }
            OpCode::LoadAttr(idx) => {
                let attr = self.frames.last().unwrap().code.chunk.names[*idx as usize].clone();
                let obj = self.pop()?;
                let val = self.get_attr(&obj, &attr, self.span_at(ip))?;
                self.stack.push(val);
            }
            OpCode::StoreAttr(idx) => {
                let attr = self.frames.last().unwrap().code.chunk.names[*idx as usize].clone();
                let obj = self.pop()?;
                let val = self.pop()?;
                match obj {
                    PyValue::Instance(inst) => {
                        inst.fields.borrow_mut().insert(attr, val);
                    }
                    PyValue::Class(cls) => {
                        cls.attrs.borrow_mut().insert(attr, val);
                    }
                    other => {
                        return Err(PyroError::attr_err(
                            format!("'{}' object has no attribute '{}'", other.type_name(), attr),
                            self.span_at(ip),
                        ));
                    }
                }
            }
            OpCode::BuildClass { has_base, name_idx } => {
                let name = self.frames.last().unwrap().code.chunk.names[*name_idx as usize].clone();
                let base = if *has_base {
                    match self.pop()? {
                        PyValue::Class(c) => Some(c),
                        other => {
                            return Err(PyroError::type_err(
                                format!("base class must be a class, not '{}'", other.type_name()),
                                self.span_at(ip),
                            ));
                        }
                    }
                } else {
                    None
                };
                self.stack.push(PyValue::Class(Rc::new(PyClass {
                    name,
                    base,
                    attrs: RefCell::new(HashMap::new()),
                })));
            }
            OpCode::StoreMethod(idx) => {
                let mname = self.frames.last().unwrap().code.chunk.names[*idx as usize].clone();
                let val = self.pop()?;
                let cls = match self.stack.last() {
                    Some(v) => v.clone(),
                    None => {
                        return Err(PyroError::runtime(
                            "missing class on stack",
                            self.span_at(ip),
                        ));
                    }
                };
                if let PyValue::Class(c) = cls {
                    if let PyValue::Function(ref pyfn) = val {
                        *pyfn.defining_class.borrow_mut() = Rc::downgrade(&c);
                    }
                    c.attrs.borrow_mut().insert(mname, val);
                } else {
                    return Err(PyroError::runtime(
                        "StoreMethod target is not a class",
                        self.span_at(ip),
                    ));
                }
            }
            OpCode::SetupTry {
                catch_ip,
                finally_ip,
            } => {
                let frame_idx = self.frames.len() - 1;
                let try_depth = self
                    .try_stack
                    .iter()
                    .filter(|h| h.frame_idx == frame_idx)
                    .count()
                    + 1;
                let pending_len = self.pending_stack.len();
                self.try_stack.push(TryHandler {
                    frame_idx,
                    try_depth,
                    stack_len: self.stack.len(),
                    pending_len,
                    catch_ip: *catch_ip,
                    finally_ip: *finally_ip,
                });
            }
            OpCode::PopTry => {
                if let Some(h) = self.try_stack.pop() {
                    if h.finally_ip.is_some() {
                        let frame_idx = self.frames.len() - 1;
                        self.pending_stack.push((frame_idx, UnwindAction::None));
                    }
                }
            }
            OpCode::Raise => {
                let exc = self.pop()?;
                let span = self.span_at(ip);
                let err = match exc {
                    PyValue::Exception { kind, message } => {
                        let ek = ErrorKind::from_name(&kind).unwrap_or(ErrorKind::RuntimeError);
                        PyroError::new(ek, message, span)
                    }
                    PyValue::Str(s) => PyroError::runtime(s.as_ref().clone(), span),
                    other => PyroError::type_err(
                        format!(
                            "exceptions must derive from BaseException, not '{}'",
                            other.type_name()
                        ),
                        span,
                    ),
                };
                return Err(err);
            }
            OpCode::Reraise => {
                let err = self.active_exception.clone().unwrap_or_else(|| {
                    PyroError::runtime("No active exception to re-raise", self.span_at(ip))
                });
                return Err(err);
            }
            OpCode::LoadException => {
                let exc = if let Some(err) = &self.active_exception {
                    PyValue::Exception {
                        kind: err.kind.as_str().to_string(),
                        message: err.message.clone(),
                    }
                } else {
                    PyValue::None
                };
                self.stack.push(exc);
            }
            OpCode::MatchException(idx) => {
                let expected = self.frames.last().unwrap().code.chunk.names[*idx as usize].as_str();
                let matches = if let Some(err) = &self.active_exception {
                    expected == "Exception"
                        || expected == "BaseException"
                        || err.kind.as_str() == expected
                } else {
                    false
                };
                self.stack.push(PyValue::Bool(matches));
            }
            OpCode::EndFinally => {
                let frame_idx = self.frames.len() - 1;
                if let Some((fi, action)) = self.pending_stack.last().cloned()
                    && fi == frame_idx
                {
                    self.pending_stack.pop();
                    match action {
                        UnwindAction::None => {}
                        UnwindAction::Return(val) => {
                            self.exec_return(val)?;
                        }
                        UnwindAction::Raise(err) => {
                            return Err(err);
                        }
                        UnwindAction::Jump {
                            target_ip,
                            target_try_depth,
                        } => {
                            self.unwind_jump(target_ip, target_try_depth);
                        }
                    }
                }
            }
            OpCode::WithEnter => {
                let mgr = self.pop()?;
                let span = self.span_at(ip);
                let exit_fn = self.get_attr(&mgr, "__exit__", span)?;
                let enter_fn = self.get_attr(&mgr, "__enter__", span)?;
                self.stack.push(exit_fn);
                let enter_val = self.call_sync(enter_fn, Vec::new(), Vec::new(), span)?;
                self.stack.push(enter_val);
            }
            OpCode::WithExit => {
                let span = self.span_at(ip);
                let exit_fn = self.pop()?;
                let frame_idx = self.frames.len() - 1;
                let action = if self
                    .pending_stack
                    .last()
                    .is_some_and(|(fi, _)| *fi == frame_idx)
                {
                    self.pending_stack.pop().map(|(_, a)| a)
                } else {
                    None
                };
                match action {
                    Some(UnwindAction::Raise(err)) => {
                        let exc_type = PyValue::Exception {
                            kind: err.kind.as_str().to_string(),
                            message: String::new(),
                        };
                        let exc_val = PyValue::Exception {
                            kind: err.kind.as_str().to_string(),
                            message: err.message.clone(),
                        };
                        let tb = PyValue::str_from(format!(
                            "<traceback object at line {}>",
                            err.span.line
                        ));
                        let suppress = self.call_sync(
                            exit_fn,
                            vec![exc_type, exc_val, tb],
                            Vec::new(),
                            span,
                        )?;
                        if suppress.is_truthy() {
                            self.active_exception = None;
                        } else {
                            return Err(err);
                        }
                    }
                    Some(UnwindAction::Return(val)) => {
                        let _ = self.call_sync(
                            exit_fn,
                            vec![PyValue::None, PyValue::None, PyValue::None],
                            Vec::new(),
                            span,
                        )?;
                        self.exec_return(val)?;
                    }
                    Some(UnwindAction::Jump {
                        target_ip,
                        target_try_depth,
                    }) => {
                        let _ = self.call_sync(
                            exit_fn,
                            vec![PyValue::None, PyValue::None, PyValue::None],
                            Vec::new(),
                            span,
                        )?;
                        self.unwind_jump(target_ip, target_try_depth);
                    }
                    Some(UnwindAction::None) | None => {
                        let _ = self.call_sync(
                            exit_fn,
                            vec![PyValue::None, PyValue::None, PyValue::None],
                            Vec::new(),
                            span,
                        )?;
                    }
                }
            }
            OpCode::ImportModule(idx) => {
                let name = self.frames.last().unwrap().code.chunk.names[*idx as usize].clone();
                let module = self.load_module(&name, self.span_at(ip))?;
                self.stack.push(PyValue::Module(module));
            }
            OpCode::ImportFrom {
                module_idx,
                name_idx,
            } => {
                let (mod_name, attr_name) = {
                    let names = &self.frames.last().unwrap().code.chunk.names;
                    (
                        names[*module_idx as usize].clone(),
                        names[*name_idx as usize].clone(),
                    )
                };
                let span = self.span_at(ip);
                let module = self.load_module(&mod_name, span)?;
                let val = module
                    .attrs
                    .borrow()
                    .get(&attr_name)
                    .cloned()
                    .ok_or_else(|| {
                        PyroError::import_err(
                            format!("cannot import name '{}' from '{}'", attr_name, mod_name),
                            span,
                        )
                    })?;
                self.stack.push(val);
            }
        }
        Ok(())
    }

    fn invoke(
        &mut self,
        func: PyValue,
        mut args: Vec<PyValue>,
        kwargs: Vec<(String, PyValue)>,
        span: Span,
        stop_on_return: bool,
    ) -> PyroResult<()> {
        match func {
            PyValue::BoundMethod { self_obj, func } => {
                args.insert(0, *self_obj);
                self.invoke(*func, args, kwargs, span, stop_on_return)
            }
            PyValue::Builtin { name, func: bfn } => {
                // Intercept str/repr/len/print for custom class dunder support.
                let res = match name {
                    "super" if kwargs.is_empty() => {
                        match args.as_slice() {
                            [] => {
                                let frame = self.frames.last().ok_or_else(|| {
                                    PyroError::runtime("super(): no active frame", span)
                                })?;
                                let def_cls = frame.defining_class.upgrade().ok_or_else(|| {
                                    PyroError::runtime(
                                        "super(): must be called inside a class method",
                                        span,
                                    )
                                })?;
                                let self_obj = if let Some(cell) = frame.get_cell(0) {
                                    cell.borrow().clone()
                                } else if let Some(local) = frame.locals.first() {
                                    local.clone()
                                } else {
                                    return Err(PyroError::runtime(
                                        "super(): no self argument",
                                        span,
                                    ));
                                };
                                PyValue::Super {
                                    start_class: def_cls.base.clone(),
                                    self_obj: Box::new(self_obj),
                                }
                            }
                            [PyValue::Class(cls), obj] => PyValue::Super {
                                start_class: cls.base.clone(),
                                self_obj: Box::new(obj.clone()),
                            },
                            _ => {
                                return Err(PyroError::type_err(
                                    "super() takes 0 or 2 arguments (class, instance)",
                                    span,
                                ));
                            }
                        }
                    }
                    "str" if args.len() == 1 && kwargs.is_empty() => {
                        PyValue::str_from(self.format_str_with_dunder(&args[0], span)?)
                    }
                    "repr" if args.len() == 1 && kwargs.is_empty() => {
                        PyValue::str_from(self.format_repr_with_dunder(&args[0], span)?)
                    }
                    "len" if args.len() == 1 && kwargs.is_empty() => {
                        if let PyValue::Instance(inst) = &args[0]
                            && let Some(m) = inst.class.lookup("__len__")
                        {
                            self.call_sync(m, vec![args[0].clone()], Vec::new(), span)?
                        } else {
                            bfn(args, kwargs, span)?
                        }
                    }
                    "print" => {
                        let mut sep = " ".to_string();
                        let mut end = "\n".to_string();
                        for (k, v) in kwargs {
                            match k.as_str() {
                                "sep" => {
                                    if let PyValue::Str(s) = v {
                                        sep = s.as_ref().clone();
                                    } else if !matches!(v, PyValue::None) {
                                        return Err(PyroError::type_err(
                                            "sep must be None or a string",
                                            span,
                                        ));
                                    }
                                }
                                "end" => {
                                    if let PyValue::Str(s) = v {
                                        end = s.as_ref().clone();
                                    } else if !matches!(v, PyValue::None) {
                                        return Err(PyroError::type_err(
                                            "end must be None or a string",
                                            span,
                                        ));
                                    }
                                }
                                other => {
                                    return Err(PyroError::type_err(
                                        format!(
                                            "print() got an unexpected keyword argument '{}'",
                                            other
                                        ),
                                        span,
                                    ));
                                }
                            }
                        }
                        let mut parts = Vec::with_capacity(args.len());
                        for a in &args {
                            parts.push(self.format_str_with_dunder(a, span)?);
                        }
                        use std::io::Write;
                        let mut stdout = std::io::stdout().lock();
                        let _ = write!(stdout, "{}{}", parts.join(&sep), end);
                        let _ = stdout.flush();
                        PyValue::None
                    }
                    _ => bfn(args, kwargs, span)?,
                };
                self.stack.push(res);
                Ok(())
            }
            PyValue::Exception { kind, .. } => {
                let message = match args.first() {
                    Some(a) if kind == "KeyError" => a.py_repr(),
                    Some(a) => a.py_str(),
                    None => String::new(),
                };
                self.stack.push(PyValue::Exception { kind, message });
                Ok(())
            }
            PyValue::Class(cls) => {
                let inst = PyValue::Instance(Rc::new(PyInstance {
                    class: cls.clone(),
                    fields: RefCell::new(HashMap::new()),
                }));
                if let Some(init) = cls.lookup("__init__") {
                    args.insert(0, inst.clone());
                    let _ = self.call_sync(init, args, kwargs, span)?;
                } else if !args.is_empty() || !kwargs.is_empty() {
                    return Err(PyroError::type_err(
                        format!("{}() takes no arguments", cls.name),
                        span,
                    ));
                }
                self.stack.push(inst);
                Ok(())
            }
            PyValue::Function(pyfn) => {
                if self.frames.len() >= MAX_CALL_DEPTH {
                    return Err(PyroError::runtime(
                        "maximum recursion depth exceeded",
                        span,
                    ));
                }
                let param_count = pyfn.code.params.len();
                let kwonly_count = pyfn.code.kwonly_params.len();
                let mut locals = self.take_locals(pyfn.code.local_count);

                let mut vararg_items = Vec::new();
                if args.len() > param_count {
                    if pyfn.code.has_vararg {
                        vararg_items = args.split_off(param_count);
                    } else {
                        return Err(PyroError::type_err(
                            format!(
                                "{}() takes at most {} positional arguments ({} given)",
                                pyfn.code.name,
                                param_count,
                                args.len()
                            ),
                            span,
                        ));
                    }
                }

                let mut assigned = vec![false; param_count];
                let mut kwonly_assigned = vec![false; kwonly_count];
                for (i, arg) in args.into_iter().enumerate() {
                    locals[i] = arg;
                    assigned[i] = true;
                }

                let mut extra_kwargs = if pyfn.code.has_kwarg {
                    Some(PyDict::new())
                } else {
                    None
                };

                for (kname, kval) in kwargs {
                    if let Some(pos) = pyfn.code.params.iter().position(|p| p == &kname) {
                        if assigned[pos] {
                            return Err(PyroError::type_err(
                                format!(
                                    "{}() got multiple values for argument '{}'",
                                    pyfn.code.name, kname
                                ),
                                span,
                            ));
                        }
                        locals[pos] = kval;
                        assigned[pos] = true;
                    } else if let Some(kpos) = pyfn
                        .code
                        .kwonly_params
                        .iter()
                        .position(|(p, _)| p == &kname)
                    {
                        if kwonly_assigned[kpos] {
                            return Err(PyroError::type_err(
                                format!(
                                    "{}() got multiple values for argument '{}'",
                                    pyfn.code.name, kname
                                ),
                                span,
                            ));
                        }
                        locals[param_count + kpos] = kval;
                        kwonly_assigned[kpos] = true;
                    } else if let Some(ref mut kw_dict) = extra_kwargs {
                        kw_dict.insert_checked(PyValue::str_from(kname), kval, span)?;
                    } else {
                        return Err(PyroError::type_err(
                            format!(
                                "{}() got an unexpected keyword argument '{}'",
                                pyfn.code.name, kname
                            ),
                            span,
                        ));
                    }
                }

                // Fill missing positional parameters from defaults (right-aligned).
                let first_default = param_count.saturating_sub(pyfn.defaults.len());
                for i in 0..param_count {
                    if !assigned[i] {
                        if i >= first_default {
                            locals[i] = pyfn.defaults[i - first_default].clone();
                            assigned[i] = true;
                        } else {
                            return Err(PyroError::type_err(
                                format!(
                                    "{}() missing required positional argument: '{}'",
                                    pyfn.code.name, pyfn.code.params[i]
                                ),
                                span,
                            ));
                        }
                    }
                }

                // Fill missing keyword-only parameters from defaults or raise TypeError.
                let mut kw_def_idx = 0usize;
                for (i, (kname, has_def)) in pyfn.code.kwonly_params.iter().enumerate() {
                    if !kwonly_assigned[i] {
                        if *has_def {
                            locals[param_count + i] = pyfn.kwonly_defaults[kw_def_idx].clone();
                        } else {
                            return Err(PyroError::type_err(
                                format!(
                                    "{}() missing required keyword-only argument: '{}'",
                                    pyfn.code.name, kname
                                ),
                                span,
                            ));
                        }
                    }
                    if *has_def {
                        kw_def_idx += 1;
                    }
                }

                let mut next_slot = param_count + kwonly_count;
                if pyfn.code.has_vararg {
                    locals[next_slot] = PyValue::Tuple(Rc::new(vararg_items));
                    next_slot += 1;
                }
                if let Some(kw_dict) = extra_kwargs {
                    locals[next_slot] = PyValue::Dict(Rc::new(RefCell::new(kw_dict)));
                }

                let cells = if pyfn.code.cell_vars.is_empty() {
                    Vec::new()
                } else {
                    let mut c = Vec::with_capacity(pyfn.code.cell_vars.len());
                    for &slot in &pyfn.code.cell_vars {
                        let initial = locals[slot as usize].clone();
                        c.push((slot, Rc::new(RefCell::new(initial))));
                    }
                    c
                };
                let base_stack = self.stack.len();
                let defining_class = pyfn.defining_class.borrow().clone();
                self.frames.push(CallFrame {
                    code: pyfn.code.clone(),
                    ip: 0,
                    locals,
                    cells,
                    free_vars: pyfn.free_vars.clone(),
                    globals: pyfn.globals.clone(),
                    base_stack,
                    defining_class,
                    stop_on_return,
                });
                Ok(())
            }
            other => Err(PyroError::type_err(
                format!("'{}' object is not callable", other.type_name()),
                span,
            )),
        }
    }

    fn call_sync(
        &mut self,
        func: PyValue,
        args: Vec<PyValue>,
        kwargs: Vec<(String, PyValue)>,
        span: Span,
    ) -> PyroResult<PyValue> {
        let target_depth = self.frames.len();
        self.invoke(func, args, kwargs, span, true)?;
        if self.frames.len() > target_depth {
            self.run_until_depth(target_depth)
        } else {
            self.pop()
        }
    }

    fn format_str_with_dunder(&mut self, val: &PyValue, span: Span) -> PyroResult<String> {
        if let PyValue::Instance(inst) = val {
            if let Some(m) = inst.class.lookup("__str__") {
                let res = self.call_sync(m, vec![val.clone()], Vec::new(), span)?;
                return Ok(res.py_str());
            }
            if let Some(m) = inst.class.lookup("__repr__") {
                let res = self.call_sync(m, vec![val.clone()], Vec::new(), span)?;
                return Ok(res.py_str());
            }
        }
        Ok(val.py_str())
    }

    fn format_repr_with_dunder(&mut self, val: &PyValue, span: Span) -> PyroResult<String> {
        if let PyValue::Instance(inst) = val {
            if let Some(m) = inst.class.lookup("__repr__") {
                let res = self.call_sync(m, vec![val.clone()], Vec::new(), span)?;
                return Ok(res.py_str());
            }
        }
        Ok(val.py_repr())
    }

    fn get_attr(&self, obj: &PyValue, attr: &str, span: Span) -> PyroResult<PyValue> {
        match obj {
            PyValue::Instance(inst) => {
                if let Some(v) = inst.fields.borrow().get(attr) {
                    return Ok(v.clone());
                }
                if let Some(v) = inst.class.lookup(attr) {
                    return match v {
                        PyValue::Function(_) | PyValue::Builtin { .. } => {
                            Ok(PyValue::BoundMethod {
                                self_obj: Box::new(obj.clone()),
                                func: Box::new(v),
                            })
                        }
                        other => Ok(other),
                    };
                }
                Err(PyroError::attr_err(
                    format!("'{}' object has no attribute '{}'", inst.class.name, attr),
                    span,
                ))
            }
            PyValue::Super {
                start_class,
                self_obj,
            } => {
                if let Some(base) = start_class
                    && let Some(v) = base.lookup(attr)
                {
                    return match v {
                        PyValue::Function(_) | PyValue::Builtin { .. } => {
                            Ok(PyValue::BoundMethod {
                                self_obj: self_obj.clone(),
                                func: Box::new(v),
                            })
                        }
                        other => Ok(other),
                    };
                }
                Err(PyroError::attr_err(
                    format!("'super' object has no attribute '{}'", attr),
                    span,
                ))
            }
            PyValue::Module(m) => m.attrs.borrow().get(attr).cloned().ok_or_else(|| {
                PyroError::attr_err(
                    format!("module '{}' has no attribute '{}'", m.name, attr),
                    span,
                )
            }),
            PyValue::Class(cls) => cls.lookup(attr).ok_or_else(|| {
                PyroError::attr_err(
                    format!("type object '{}' has no attribute '{}'", cls.name, attr),
                    span,
                )
            }),
            other => lookup_builtin_method(other, attr).ok_or_else(|| {
                PyroError::attr_err(
                    format!("'{}' object has no attribute '{}'", other.type_name(), attr),
                    span,
                )
            }),
        }
    }
}

pub fn eval_add(lhs: &PyValue, rhs: &PyValue, span: Span) -> PyroResult<PyValue> {
    match (lhs, rhs) {
        (PyValue::Str(a), PyValue::Str(b)) => Ok(PyValue::str_from(format!("{}{}", a, b))),
        (PyValue::List(a), PyValue::List(b)) => {
            let mut out = a.borrow().clone();
            out.extend(b.borrow().iter().cloned());
            Ok(PyValue::List(Rc::new(RefCell::new(out))))
        }
        (PyValue::Tuple(a), PyValue::Tuple(b)) => {
            let mut out = a.as_ref().clone();
            out.extend(b.iter().cloned());
            Ok(PyValue::Tuple(Rc::new(out)))
        }
        _ => {
            if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
                a.checked_add(b)
                    .map(PyValue::Int)
                    .ok_or_else(|| PyroError::runtime("integer overflow in '+'", span))
            } else if let (Some(a), Some(b)) = (lhs.as_float(), rhs.as_float()) {
                Ok(PyValue::Float(a + b))
            } else {
                Err(PyroError::type_err(
                    format!(
                        "unsupported operand type(s) for +: '{}' and '{}'",
                        lhs.type_name(),
                        rhs.type_name()
                    ),
                    span,
                ))
            }
        }
    }
}

fn eval_sub(lhs: &PyValue, rhs: &PyValue, span: Span) -> PyroResult<PyValue> {
    match (lhs, rhs) {
        (PyValue::Set(a), PyValue::Set(b)) => {
            return Ok(PyValue::Set(Rc::new(RefCell::new(
                a.borrow().difference(&b.borrow(), span)?,
            ))));
        }
        (PyValue::Set(a), PyValue::FrozenSet(b)) => {
            return Ok(PyValue::Set(Rc::new(RefCell::new(
                a.borrow().difference(b, span)?,
            ))));
        }
        (PyValue::FrozenSet(a), PyValue::Set(b)) => {
            return Ok(PyValue::FrozenSet(Rc::new(a.difference(&b.borrow(), span)?)));
        }
        (PyValue::FrozenSet(a), PyValue::FrozenSet(b)) => {
            return Ok(PyValue::FrozenSet(Rc::new(a.difference(b, span)?)));
        }
        _ => {}
    }
    if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
        a.checked_sub(b)
            .map(PyValue::Int)
            .ok_or_else(|| PyroError::runtime("integer overflow in '-'", span))
    } else if let (Some(a), Some(b)) = (lhs.as_float(), rhs.as_float()) {
        Ok(PyValue::Float(a - b))
    } else {
        Err(PyroError::type_err(
            format!(
                "unsupported operand type(s) for -: '{}' and '{}'",
                lhs.type_name(),
                rhs.type_name()
            ),
            span,
        ))
    }
}

fn eval_mul(lhs: &PyValue, rhs: &PyValue, span: Span) -> PyroResult<PyValue> {
    match (lhs, rhs) {
        (PyValue::Str(s), other) | (other, PyValue::Str(s)) if other.as_int().is_some() => {
            let n = other.as_int().unwrap();
            if n <= 0 {
                Ok(PyValue::str_from(""))
            } else {
                Ok(PyValue::str_from(s.repeat(n as usize)))
            }
        }
        (PyValue::List(l), other) | (other, PyValue::List(l)) if other.as_int().is_some() => {
            let n = other.as_int().unwrap();
            let mut out = Vec::new();
            if n > 0 {
                let src = l.borrow();
                for _ in 0..n {
                    out.extend(src.iter().cloned());
                }
            }
            Ok(PyValue::List(Rc::new(RefCell::new(out))))
        }
        (PyValue::Tuple(t), other) | (other, PyValue::Tuple(t)) if other.as_int().is_some() => {
            let n = other.as_int().unwrap();
            let mut out = Vec::new();
            if n > 0 {
                for _ in 0..n {
                    out.extend(t.iter().cloned());
                }
            }
            Ok(PyValue::Tuple(Rc::new(out)))
        }
        _ => {
            if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
                a.checked_mul(b)
                    .map(PyValue::Int)
                    .ok_or_else(|| PyroError::runtime("integer overflow in '*'", span))
            } else if let (Some(a), Some(b)) = (lhs.as_float(), rhs.as_float()) {
                Ok(PyValue::Float(a * b))
            } else {
                Err(PyroError::type_err(
                    format!(
                        "unsupported operand type(s) for *: '{}' and '{}'",
                        lhs.type_name(),
                        rhs.type_name()
                    ),
                    span,
                ))
            }
        }
    }
}

fn eval_div(lhs: &PyValue, rhs: &PyValue, span: Span) -> PyroResult<PyValue> {
    let (Some(a), Some(b)) = (lhs.as_float(), rhs.as_float()) else {
        return Err(PyroError::type_err(
            format!(
                "unsupported operand type(s) for /: '{}' and '{}'",
                lhs.type_name(),
                rhs.type_name()
            ),
            span,
        ));
    };
    if b == 0.0 {
        return Err(PyroError::zero_div("division by zero", span));
    }
    Ok(PyValue::Float(a / b))
}

fn eval_floordiv(lhs: &PyValue, rhs: &PyValue, span: Span) -> PyroResult<PyValue> {
    if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
        Ok(PyValue::Int(py_floordiv_int(a, b, span)?))
    } else if let (Some(a), Some(b)) = (lhs.as_float(), rhs.as_float()) {
        Ok(PyValue::Float(py_floordiv_float(a, b, span)?))
    } else {
        Err(PyroError::type_err(
            format!(
                "unsupported operand type(s) for //: '{}' and '{}'",
                lhs.type_name(),
                rhs.type_name()
            ),
            span,
        ))
    }
}

fn eval_mod(lhs: &PyValue, rhs: &PyValue, span: Span) -> PyroResult<PyValue> {
    if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
        Ok(PyValue::Int(py_mod_int(a, b, span)?))
    } else if let (Some(a), Some(b)) = (lhs.as_float(), rhs.as_float()) {
        Ok(PyValue::Float(py_mod_float(a, b, span)?))
    } else {
        Err(PyroError::type_err(
            format!(
                "unsupported operand type(s) for %: '{}' and '{}'",
                lhs.type_name(),
                rhs.type_name()
            ),
            span,
        ))
    }
}

fn eval_pow(lhs: &PyValue, rhs: &PyValue, span: Span) -> PyroResult<PyValue> {
    if let (Some(a), Some(b)) = (lhs.as_int(), rhs.as_int()) {
        if b < 0 {
            if a == 0 {
                return Err(PyroError::zero_div(
                    "0.0 cannot be raised to a negative power",
                    span,
                ));
            }
            return Ok(PyValue::Float((a as f64).powf(b as f64)));
        }
        a.checked_pow(b as u32)
            .map(PyValue::Int)
            .ok_or_else(|| PyroError::runtime("integer overflow in '**'", span))
    } else if let (Some(a), Some(b)) = (lhs.as_float(), rhs.as_float()) {
        if a == 0.0 && b < 0.0 {
            return Err(PyroError::zero_div(
                "0.0 cannot be raised to a negative power",
                span,
            ));
        }
        Ok(PyValue::Float(a.powf(b)))
    } else {
        Err(PyroError::type_err(
            format!(
                "unsupported operand type(s) for **: '{}' and '{}'",
                lhs.type_name(),
                rhs.type_name()
            ),
            span,
        ))
    }
}

fn eval_subscript(obj: &PyValue, idx: &PyValue, span: Span) -> PyroResult<PyValue> {
    match obj {
        PyValue::List(l) => {
            let b = l.borrow();
            let i = resolve_index(idx, b.len(), span)?;
            Ok(b[i].clone())
        }
        PyValue::Tuple(t) => {
            let i = resolve_index(idx, t.len(), span)?;
            Ok(t[i].clone())
        }
        PyValue::Str(s) => {
            let chars: Vec<char> = s.chars().collect();
            let i = resolve_index(idx, chars.len(), span)?;
            Ok(PyValue::str_from(chars[i].to_string()))
        }
        PyValue::Range(r) => {
            let i = resolve_index(idx, r.len(), span)?;
            Ok(PyValue::Int(r.get(i).unwrap()))
        }
        PyValue::Dict(d) => d
            .borrow()
            .get_checked(idx, span)?
            .ok_or_else(|| PyroError::key_err(idx.py_repr(), span)),
        other => Err(PyroError::type_err(
            format!("'{}' object is not subscriptable", other.type_name()),
            span,
        )),
    }
}

fn eval_store_subscript(
    obj: &PyValue,
    idx: &PyValue,
    val: PyValue,
    span: Span,
) -> PyroResult<()> {
    match obj {
        PyValue::List(l) => {
            let mut b = l.borrow_mut();
            let i = resolve_index(idx, b.len(), span)?;
            b[i] = val;
            Ok(())
        }
        PyValue::Dict(d) => {
            d.borrow_mut().insert_checked(idx.clone(), val, span)?;
            Ok(())
        }
        other => Err(PyroError::type_err(
            format!(
                "'{}' object does not support item assignment",
                other.type_name()
            ),
            span,
        )),
    }
}

fn resolve_index(idx: &PyValue, len: usize, span: Span) -> PyroResult<usize> {
    let raw = idx.as_int().ok_or_else(|| {
        PyroError::type_err(
            format!("indices must be integers, not '{}'", idx.type_name()),
            span,
        )
    })?;
    let resolved = if raw < 0 { len as i64 + raw } else { raw };
    if resolved < 0 || resolved as usize >= len {
        return Err(PyroError::index_err("index out of range", span));
    }
    Ok(resolved as usize)
}

fn eval_slice(
    obj: &PyValue,
    start: &PyValue,
    stop: &PyValue,
    step: &PyValue,
    span: Span,
) -> PyroResult<PyValue> {
    let opt_int = |v: &PyValue| -> PyroResult<Option<i64>> {
        if matches!(v, PyValue::None) {
            Ok(None)
        } else {
            v.as_int().map(Some).ok_or_else(|| {
                PyroError::type_err("slice indices must be integers or None", span)
            })
        }
    };
    let s = opt_int(start)?;
    let e = opt_int(stop)?;
    let st = opt_int(step)?.unwrap_or(1);

    match obj {
        PyValue::List(l) => {
            let b = l.borrow();
            let (mut i, end) = adjust_slice_indices(b.len(), s, e, st, span)?;
            let mut out = Vec::new();
            while (st > 0 && i < end) || (st < 0 && i > end) {
                out.push(b[i as usize].clone());
                i += st;
            }
            Ok(PyValue::List(Rc::new(RefCell::new(out))))
        }
        PyValue::Tuple(t) => {
            let (mut i, end) = adjust_slice_indices(t.len(), s, e, st, span)?;
            let mut out = Vec::new();
            while (st > 0 && i < end) || (st < 0 && i > end) {
                out.push(t[i as usize].clone());
                i += st;
            }
            Ok(PyValue::Tuple(Rc::new(out)))
        }
        PyValue::Str(str_val) => {
            let chars: Vec<char> = str_val.chars().collect();
            let (mut i, end) = adjust_slice_indices(chars.len(), s, e, st, span)?;
            let mut out = String::new();
            while (st > 0 && i < end) || (st < 0 && i > end) {
                out.push(chars[i as usize]);
                i += st;
            }
            Ok(PyValue::str_from(out))
        }
        other => Err(PyroError::type_err(
            format!("'{}' object is not subscriptable", other.type_name()),
            span,
        )),
    }
}
