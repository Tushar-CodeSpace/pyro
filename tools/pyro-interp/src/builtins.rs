use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::rc::Rc;

use crate::error::{PyroError, PyroResult, Span};
use crate::value::{PyDict, PyRange, PySet, PyValue};

/// Registers all core built-in functions into the VM global namespace.
pub fn register_builtins(globals: &mut HashMap<String, PyValue>) {
    let entries: &[(&'static str, crate::value::BuiltinFn)] = &[
        ("print", builtin_print),
        ("len", builtin_len),
        ("range", builtin_range),
        ("type", builtin_type),
        ("int", builtin_int),
        ("float", builtin_float),
        ("str", builtin_str),
        ("bool", builtin_bool),
        ("list", builtin_list),
        ("tuple", builtin_tuple),
        ("dict", builtin_dict),
        ("set", builtin_set),
        ("frozenset", builtin_frozenset),
        ("abs", builtin_abs),
        ("min", builtin_min),
        ("max", builtin_max),
        ("sum", builtin_sum),
        ("enumerate", builtin_enumerate),
        ("zip", builtin_zip),
        ("sorted", builtin_sorted),
        ("repr", builtin_repr),
        ("input", builtin_input),
        ("super", builtin_super_placeholder),
    ];
    for &(name, func) in entries {
        globals.insert(name.to_string(), PyValue::Builtin { name, func });
    }
}

fn no_kwargs(name: &str, kwargs: &[(String, PyValue)], span: Span) -> PyroResult<()> {
    if let Some((k, _)) = kwargs.first() {
        return Err(PyroError::type_err(
            format!("{}() got an unexpected keyword argument '{}'", name, k),
            span,
        ));
    }
    Ok(())
}

pub fn builtin_print(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    let mut sep = " ".to_string();
    let mut end = "\n".to_string();
    for (k, v) in kwargs {
        match k.as_str() {
            "sep" => match v {
                PyValue::None => sep = " ".to_string(),
                PyValue::Str(s) => sep = s.as_ref().clone(),
                other => {
                    return Err(PyroError::type_err(
                        format!("sep must be None or a string, not {}", other.type_name()),
                        span,
                    ));
                }
            },
            "end" => match v {
                PyValue::None => end = "\n".to_string(),
                PyValue::Str(s) => end = s.as_ref().clone(),
                other => {
                    return Err(PyroError::type_err(
                        format!("end must be None or a string, not {}", other.type_name()),
                        span,
                    ));
                }
            },
            other => {
                return Err(PyroError::type_err(
                    format!("print() got an unexpected keyword argument '{}'", other),
                    span,
                ));
            }
        }
    }
    let parts: Vec<String> = args.iter().map(PyValue::py_str).collect();
    let mut stdout = io::stdout().lock();
    let _ = write!(stdout, "{}{}", parts.join(&sep), end);
    let _ = stdout.flush();
    Ok(PyValue::None)
}

pub fn builtin_len(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("len", &kwargs, span)?;
    if args.len() != 1 {
        return Err(PyroError::type_err(
            format!("len() takes exactly one argument ({} given)", args.len()),
            span,
        ));
    }
    Ok(PyValue::Int(args[0].py_len(span)? as i64))
}

pub fn builtin_range(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("range", &kwargs, span)?;
    let get_int = |v: &PyValue| -> PyroResult<i64> {
        v.as_int().ok_or_else(|| {
            PyroError::type_err(
                format!("'{}' object cannot be interpreted as an integer", v.type_name()),
                span,
            )
        })
    };
    let (start, stop, step) = match args.as_slice() {
        [stop] => (0, get_int(stop)?, 1),
        [start, stop] => (get_int(start)?, get_int(stop)?, 1),
        [start, stop, step] => (get_int(start)?, get_int(stop)?, get_int(step)?),
        [] => {
            return Err(PyroError::type_err(
                "range expected at least 1 argument, got 0",
                span,
            ));
        }
        _ => {
            return Err(PyroError::type_err(
                format!("range expected at most 3 arguments, got {}", args.len()),
                span,
            ));
        }
    };
    if step == 0 {
        return Err(PyroError::value_err("range() arg 3 must not be zero", span));
    }
    Ok(PyValue::Range(PyRange { start, stop, step }))
}

pub fn builtin_type(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("type", &kwargs, span)?;
    if args.len() != 1 {
        return Err(PyroError::type_err(
            format!("type() takes 1 argument ({} given)", args.len()),
            span,
        ));
    }
    Ok(PyValue::str_from(format!("<class '{}'>", args[0].type_name())))
}

pub fn builtin_int(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("int", &kwargs, span)?;
    match args.as_slice() {
        [] => Ok(PyValue::Int(0)),
        [v] => match v {
            PyValue::Int(n) => Ok(PyValue::Int(*n)),
            PyValue::Bool(b) => Ok(PyValue::Int(if *b { 1 } else { 0 })),
            PyValue::Float(f) => {
                if !f.is_finite() {
                    return Err(PyroError::value_err("cannot convert float NaN/inf to integer", span));
                }
                Ok(PyValue::Int(f.trunc() as i64))
            }
            PyValue::Str(s) => {
                let trimmed = s.trim().replace('_', "");
                trimmed.parse::<i64>().map(PyValue::Int).map_err(|_| {
                    PyroError::value_err(format!("invalid literal for int() with base 10: {:?}", s), span)
                })
            }
            other => Err(PyroError::type_err(
                format!("int() argument must be a string, a bytes-like object or a real number, not '{}'", other.type_name()),
                span,
            )),
        },
        [PyValue::Str(s), base_val] => {
            let base = base_val.as_int().ok_or_else(|| {
                PyroError::type_err("int() base must be an integer", span)
            })?;
            if !(2..=36).contains(&base) {
                return Err(PyroError::value_err("int() base must be >= 2 and <= 36", span));
            }
            let trimmed = s.trim().replace('_', "");
            i64::from_str_radix(&trimmed, base as u32)
                .map(PyValue::Int)
                .map_err(|_| {
                    PyroError::value_err(
                        format!("invalid literal for int() with base {}: {:?}", base, s),
                        span,
                    )
                })
        }
        _ => Err(PyroError::type_err("invalid arguments to int()", span)),
    }
}

pub fn builtin_float(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("float", &kwargs, span)?;
    match args.as_slice() {
        [] => Ok(PyValue::Float(0.0)),
        [v] => match v {
            PyValue::Float(f) => Ok(PyValue::Float(*f)),
            PyValue::Int(n) => Ok(PyValue::Float(*n as f64)),
            PyValue::Bool(b) => Ok(PyValue::Float(if *b { 1.0 } else { 0.0 })),
            PyValue::Str(s) => {
                let trimmed = s.trim().replace('_', "");
                trimmed.parse::<f64>().map(PyValue::Float).map_err(|_| {
                    PyroError::value_err(format!("could not convert string to float: {:?}", s), span)
                })
            }
            other => Err(PyroError::type_err(
                format!("float() argument must be a string or a real number, not '{}'", other.type_name()),
                span,
            )),
        },
        _ => Err(PyroError::type_err(
            format!("float expected at most 1 argument, got {}", args.len()),
            span,
        )),
    }
}

pub fn builtin_str(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("str", &kwargs, span)?;
    match args.as_slice() {
        [] => Ok(PyValue::str_from("")),
        [v] => Ok(PyValue::str_from(v.py_str())),
        _ => Err(PyroError::type_err("str() takes at most 1 argument", span)),
    }
}

pub fn builtin_repr(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("repr", &kwargs, span)?;
    if args.len() != 1 {
        return Err(PyroError::type_err("repr() takes exactly 1 argument", span));
    }
    Ok(PyValue::str_from(args[0].py_repr()))
}

pub fn builtin_bool(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("bool", &kwargs, span)?;
    match args.as_slice() {
        [] => Ok(PyValue::Bool(false)),
        [v] => Ok(PyValue::Bool(v.is_truthy())),
        _ => Err(PyroError::type_err("bool() takes at most 1 argument", span)),
    }
}

pub fn builtin_list(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("list", &kwargs, span)?;
    match args.as_slice() {
        [] => Ok(PyValue::List(Rc::new(RefCell::new(Vec::new())))),
        [v] => Ok(PyValue::List(Rc::new(RefCell::new(v.collect_iter(span)?)))),
        _ => Err(PyroError::type_err("list expected at most 1 argument", span)),
    }
}

pub fn builtin_tuple(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("tuple", &kwargs, span)?;
    match args.as_slice() {
        [] => Ok(PyValue::Tuple(Rc::new(Vec::new()))),
        [v] => Ok(PyValue::Tuple(Rc::new(v.collect_iter(span)?))),
        _ => Err(PyroError::type_err("tuple expected at most 1 argument", span)),
    }
}

pub fn builtin_dict(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    let mut dict = PyDict::new();
    match args.as_slice() {
        [] => {}
        [PyValue::Dict(existing)] => {
            for (k, v) in existing.borrow().entries.iter() {
                dict.insert(k.clone(), v.clone());
            }
        }
        [iterable] => {
            for item in iterable.collect_iter(span)? {
                let pair = item.collect_iter(span)?;
                if pair.len() != 2 {
                    return Err(PyroError::value_err(
                        "dictionary update sequence element must have length 2",
                        span,
                    ));
                }
                dict.insert_checked(pair[0].clone(), pair[1].clone(), span)?;
            }
        }
        _ => return Err(PyroError::type_err("dict expected at most 1 argument", span)),
    }
    for (k, v) in kwargs {
        dict.insert_checked(PyValue::str_from(k), v, span)?;
    }
    Ok(PyValue::Dict(Rc::new(RefCell::new(dict))))
}

pub fn builtin_set(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("set", &kwargs, span)?;
    let mut set = PySet::new();
    match args.as_slice() {
        [] => {}
        [iterable] => {
            for item in iterable.collect_iter(span)? {
                set.insert_checked(item, span)?;
            }
        }
        _ => {
            return Err(PyroError::type_err(
                format!("set expected at most 1 argument, got {}", args.len()),
                span,
            ));
        }
    }
    Ok(PyValue::Set(Rc::new(RefCell::new(set))))
}

pub fn builtin_frozenset(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("frozenset", &kwargs, span)?;
    let mut set = PySet::new();
    match args.as_slice() {
        [] => {}
        [iterable] => {
            for item in iterable.collect_iter(span)? {
                set.insert_checked(item, span)?;
            }
        }
        _ => {
            return Err(PyroError::type_err(
                format!("frozenset expected at most 1 argument, got {}", args.len()),
                span,
            ));
        }
    }
    Ok(PyValue::FrozenSet(Rc::new(set)))
}

pub fn builtin_abs(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("abs", &kwargs, span)?;
    if args.len() != 1 {
        return Err(PyroError::type_err("abs() takes exactly one argument", span));
    }
    match &args[0] {
        PyValue::Int(n) => n
            .checked_abs()
            .map(PyValue::Int)
            .ok_or_else(|| PyroError::runtime("integer overflow in abs()", span)),
        PyValue::Bool(b) => Ok(PyValue::Int(if *b { 1 } else { 0 })),
        PyValue::Float(f) => Ok(PyValue::Float(f.abs())),
        other => Err(PyroError::type_err(
            format!("bad operand type for abs(): '{}'", other.type_name()),
            span,
        )),
    }
}

pub fn builtin_min(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("min", &kwargs, span)?;
    let items = if args.len() == 1 {
        args[0].collect_iter(span)?
    } else if !args.is_empty() {
        args
    } else {
        return Err(PyroError::type_err("min expected at least 1 argument, got 0", span));
    };
    let mut iter = items.into_iter();
    let mut best = iter
        .next()
        .ok_or_else(|| PyroError::value_err("min() iterable argument is empty", span))?;
    for v in iter {
        if v.py_cmp(&best, span)? == Some(std::cmp::Ordering::Less) {
            best = v;
        }
    }
    Ok(best)
}

pub fn builtin_max(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("max", &kwargs, span)?;
    let items = if args.len() == 1 {
        args[0].collect_iter(span)?
    } else if !args.is_empty() {
        args
    } else {
        return Err(PyroError::type_err("max expected at least 1 argument, got 0", span));
    };
    let mut iter = items.into_iter();
    let mut best = iter
        .next()
        .ok_or_else(|| PyroError::value_err("max() iterable argument is empty", span))?;
    for v in iter {
        if v.py_cmp(&best, span)? == Some(std::cmp::Ordering::Greater) {
            best = v;
        }
    }
    Ok(best)
}

pub fn builtin_sum(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("sum", &kwargs, span)?;
    let (iterable, mut acc) = match args.as_slice() {
        [it] => (it, PyValue::Int(0)),
        [it, start] => (it, start.clone()),
        _ => return Err(PyroError::type_err("sum() takes 1 or 2 arguments", span)),
    };
    for v in iterable.collect_iter(span)? {
        acc = crate::vm::eval_add(&acc, &v, span)?;
    }
    Ok(acc)
}

pub fn builtin_enumerate(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    let mut start = 0i64;
    for (k, v) in kwargs {
        if k == "start" {
            start = v.as_int().ok_or_else(|| {
                PyroError::type_err("enumerate() start must be an integer", span)
            })?;
        } else {
            return Err(PyroError::type_err(
                format!("enumerate() got an unexpected keyword argument '{}'", k),
                span,
            ));
        }
    }
    let items = match args.as_slice() {
        [it] => it.collect_iter(span)?,
        [it, s] => {
            start = s.as_int().ok_or_else(|| {
                PyroError::type_err("enumerate() start must be an integer", span)
            })?;
            it.collect_iter(span)?
        }
        _ => {
            return Err(PyroError::type_err(
                "enumerate() takes 1 or 2 arguments",
                span,
            ));
        }
    };
    let out: Vec<PyValue> = items
        .into_iter()
        .enumerate()
        .map(|(i, v)| PyValue::Tuple(Rc::new(vec![PyValue::Int(start + i as i64), v])))
        .collect();
    Ok(PyValue::List(Rc::new(RefCell::new(out))))
}

pub fn builtin_zip(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("zip", &kwargs, span)?;
    if args.is_empty() {
        return Ok(PyValue::List(Rc::new(RefCell::new(Vec::new()))));
    }
    let mut seqs = Vec::with_capacity(args.len());
    let mut min_len = usize::MAX;
    for arg in &args {
        let v = arg.collect_iter(span)?;
        min_len = min_len.min(v.len());
        seqs.push(v);
    }
    let mut out = Vec::with_capacity(min_len);
    for i in 0..min_len {
        let tuple: Vec<PyValue> = seqs.iter().map(|s| s[i].clone()).collect();
        out.push(PyValue::Tuple(Rc::new(tuple)));
    }
    Ok(PyValue::List(Rc::new(RefCell::new(out))))
}

pub fn builtin_sorted(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    let mut reverse = false;
    for (k, v) in kwargs {
        if k == "reverse" {
            reverse = v.is_truthy();
        } else {
            return Err(PyroError::type_err(
                format!("sorted() got an unexpected keyword argument '{}'", k),
                span,
            ));
        }
    }
    if args.len() != 1 {
        return Err(PyroError::type_err(
            "sorted() takes 1 positional argument",
            span,
        ));
    }
    let mut items = args[0].collect_iter(span)?;
    let mut sort_err: Option<PyroError> = None;
    items.sort_by(|a, b| {
        if sort_err.is_some() {
            return std::cmp::Ordering::Equal;
        }
        match a.py_cmp(b, span) {
            Ok(Some(ord)) => {
                if reverse {
                    ord.reverse()
                } else {
                    ord
                }
            }
            Ok(None) => std::cmp::Ordering::Equal,
            Err(e) => {
                sort_err = Some(e);
                std::cmp::Ordering::Equal
            }
        }
    });
    if let Some(e) = sort_err {
        return Err(e);
    }
    Ok(PyValue::List(Rc::new(RefCell::new(items))))
}

pub fn builtin_input(
    args: Vec<PyValue>,
    kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    no_kwargs("input", &kwargs, span)?;
    if args.len() > 1 {
        return Err(PyroError::type_err(
            "input expected at most 1 argument",
            span,
        ));
    }
    if let Some(prompt) = args.first() {
        let mut stdout = io::stdout().lock();
        let _ = write!(stdout, "{}", prompt.py_str());
        let _ = stdout.flush();
    }
    let mut line = String::new();
    let stdin = io::stdin();
    stdin
        .lock()
        .read_line(&mut line)
        .map_err(|e| PyroError::runtime(format!("I/O error reading input: {}", e), span))?;
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    Ok(PyValue::str_from(line))
}

fn builtin_super_placeholder(
    _args: Vec<PyValue>,
    _kwargs: Vec<(String, PyValue)>,
    span: Span,
) -> PyroResult<PyValue> {
    Err(PyroError::runtime(
        "super(): must be called inside a class method",
        span,
    ))
}

/// Dispatches built-in methods on `list`, `dict`, and `str`.
pub fn lookup_builtin_method(
    receiver: &PyValue,
    method: &str,
) -> Option<PyValue> {
    let func: Option<crate::value::BuiltinFn> = match receiver {
        PyValue::List(_) => match method {
            "append" => Some(list_append),
            "pop" => Some(list_pop),
            "extend" => Some(list_extend),
            _ => None,
        },
        PyValue::Dict(_) => match method {
            "get" => Some(dict_get),
            "keys" => Some(dict_keys),
            "values" => Some(dict_values),
            "items" => Some(dict_items),
            _ => None,
        },
        PyValue::Set(_) => match method {
            "add" => Some(set_add),
            "discard" => Some(set_discard),
            "remove" => Some(set_remove),
            "pop" => Some(set_pop),
            "clear" => Some(set_clear),
            "update" => Some(set_update),
            "union" => Some(set_union),
            "intersection" => Some(set_intersection),
            _ => None,
        },
        PyValue::FrozenSet(_) => match method {
            "union" => Some(frozenset_union),
            "intersection" => Some(frozenset_intersection),
            _ => None,
        },
        PyValue::Str(_) => match method {
            "upper" => Some(str_upper),
            "lower" => Some(str_lower),
            "strip" => Some(str_strip),
            "split" => Some(str_split),
            "join" => Some(str_join),
            "replace" => Some(str_replace),
            "startswith" => Some(str_startswith),
            "endswith" => Some(str_endswith),
            _ => None,
        },
        _ => None,
    };
    let name: &'static str = match method {
        "append" => "append",
        "pop" => "pop",
        "extend" => "extend",
        "get" => "get",
        "keys" => "keys",
        "values" => "values",
        "items" => "items",
        "add" => "add",
        "discard" => "discard",
        "remove" => "remove",
        "clear" => "clear",
        "update" => "update",
        "union" => "union",
        "intersection" => "intersection",
        "upper" => "upper",
        "lower" => "lower",
        "strip" => "strip",
        "split" => "split",
        "join" => "join",
        "replace" => "replace",
        "startswith" => "startswith",
        "endswith" => "endswith",
        _ => return None,
    };
    func.map(|f| PyValue::BoundMethod {
        self_obj: Box::new(receiver.clone()),
        func: Box::new(PyValue::Builtin { name, func: f }),
    })
}

fn list_append(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("list.append", &kwargs, span)?;
    if args.len() != 2 {
        return Err(PyroError::type_err("list.append() takes exactly one argument", span));
    }
    let PyValue::List(l) = &args[0] else {
        return Err(PyroError::type_err("expected list", span));
    };
    l.borrow_mut().push(args[1].clone());
    Ok(PyValue::None)
}

fn list_pop(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("list.pop", &kwargs, span)?;
    let PyValue::List(l) = &args[0] else {
        return Err(PyroError::type_err("expected list", span));
    };
    let mut b = l.borrow_mut();
    if b.is_empty() {
        return Err(PyroError::index_err("pop from empty list", span));
    }
    let idx = match args.len() {
        1 => b.len() - 1,
        2 => {
            let raw = args[1]
                .as_int()
                .ok_or_else(|| PyroError::type_err("pop index must be an integer", span))?;
            let resolved = if raw < 0 { b.len() as i64 + raw } else { raw };
            if resolved < 0 || resolved as usize >= b.len() {
                return Err(PyroError::index_err("pop index out of range", span));
            }
            resolved as usize
        }
        _ => return Err(PyroError::type_err("list.pop() takes at most 1 argument", span)),
    };
    Ok(b.remove(idx))
}

fn list_extend(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("list.extend", &kwargs, span)?;
    if args.len() != 2 {
        return Err(PyroError::type_err("list.extend() takes exactly one argument", span));
    }
    let PyValue::List(l) = &args[0] else {
        return Err(PyroError::type_err("expected list", span));
    };
    let extra = args[1].collect_iter(span)?;
    l.borrow_mut().extend(extra);
    Ok(PyValue::None)
}

fn dict_get(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("dict.get", &kwargs, span)?;
    let PyValue::Dict(d) = &args[0] else {
        return Err(PyroError::type_err("expected dict", span));
    };
    let (key, default) = match args.as_slice() {
        [_, k] => (k, PyValue::None),
        [_, k, def] => (k, def.clone()),
        _ => return Err(PyroError::type_err("dict.get() takes 1 or 2 arguments", span)),
    };
    Ok(d.borrow().get_checked(key, span)?.unwrap_or(default))
}

fn dict_keys(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("dict.keys", &kwargs, span)?;
    let PyValue::Dict(d) = &args[0] else {
        return Err(PyroError::type_err("expected dict", span));
    };
    let keys: Vec<PyValue> = d.borrow().entries.iter().map(|(k, _)| k.clone()).collect();
    Ok(PyValue::List(Rc::new(RefCell::new(keys))))
}

fn dict_values(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("dict.values", &kwargs, span)?;
    let PyValue::Dict(d) = &args[0] else {
        return Err(PyroError::type_err("expected dict", span));
    };
    let vals: Vec<PyValue> = d.borrow().entries.iter().map(|(_, v)| v.clone()).collect();
    Ok(PyValue::List(Rc::new(RefCell::new(vals))))
}

fn dict_items(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("dict.items", &kwargs, span)?;
    let PyValue::Dict(d) = &args[0] else {
        return Err(PyroError::type_err("expected dict", span));
    };
    let items: Vec<PyValue> = d
        .borrow()
        .entries
        .iter()
        .map(|(k, v)| PyValue::Tuple(Rc::new(vec![k.clone(), v.clone()])))
        .collect();
    Ok(PyValue::List(Rc::new(RefCell::new(items))))
}

fn set_add(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("set.add", &kwargs, span)?;
    if args.len() != 2 {
        return Err(PyroError::type_err("set.add() takes exactly one argument", span));
    }
    let PyValue::Set(s) = &args[0] else {
        return Err(PyroError::type_err("expected set", span));
    };
    s.borrow_mut().insert_checked(args[1].clone(), span)?;
    Ok(PyValue::None)
}

fn set_discard(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("set.discard", &kwargs, span)?;
    if args.len() != 2 {
        return Err(PyroError::type_err("set.discard() takes exactly one argument", span));
    }
    let PyValue::Set(s) = &args[0] else {
        return Err(PyroError::type_err("expected set", span));
    };
    let _ = s.borrow_mut().remove_checked(&args[1], span)?;
    Ok(PyValue::None)
}

fn set_remove(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("set.remove", &kwargs, span)?;
    if args.len() != 2 {
        return Err(PyroError::type_err("set.remove() takes exactly one argument", span));
    }
    let PyValue::Set(s) = &args[0] else {
        return Err(PyroError::type_err("expected set", span));
    };
    if !s.borrow_mut().remove_checked(&args[1], span)? {
        return Err(PyroError::key_err(args[1].py_repr(), span));
    }
    Ok(PyValue::None)
}

fn set_pop(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("set.pop", &kwargs, span)?;
    if args.len() != 1 {
        return Err(PyroError::type_err("set.pop() takes no arguments", span));
    }
    let PyValue::Set(s) = &args[0] else {
        return Err(PyroError::type_err("expected set", span));
    };
    s.borrow_mut()
        .pop()
        .ok_or_else(|| PyroError::key_err("pop from an empty set", span))
}

fn set_clear(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("set.clear", &kwargs, span)?;
    if args.len() != 1 {
        return Err(PyroError::type_err("set.clear() takes no arguments", span));
    }
    let PyValue::Set(s) = &args[0] else {
        return Err(PyroError::type_err("expected set", span));
    };
    s.borrow_mut().clear();
    Ok(PyValue::None)
}

fn set_update(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("set.update", &kwargs, span)?;
    let PyValue::Set(s) = &args[0] else {
        return Err(PyroError::type_err("expected set", span));
    };
    let mut extra = Vec::new();
    for other in &args[1..] {
        extra.extend(other.collect_iter(span)?);
    }
    let mut borrow = s.borrow_mut();
    for item in extra {
        borrow.insert_checked(item, span)?;
    }
    Ok(PyValue::None)
}

fn frozenset_union(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("frozenset.union", &kwargs, span)?;
    let PyValue::FrozenSet(s) = &args[0] else {
        return Err(PyroError::type_err("expected frozenset", span));
    };
    let mut out = s.as_ref().clone();
    for other in &args[1..] {
        for item in other.collect_iter(span)? {
            out.insert_checked(item, span)?;
        }
    }
    Ok(PyValue::FrozenSet(Rc::new(out)))
}

fn frozenset_intersection(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("frozenset.intersection", &kwargs, span)?;
    let PyValue::FrozenSet(s) = &args[0] else {
        return Err(PyroError::type_err("expected frozenset", span));
    };
    let mut out = s.as_ref().clone();
    for other in &args[1..] {
        let mut rhs = PySet::new();
        for item in other.collect_iter(span)? {
            rhs.insert_checked(item, span)?;
        }
        out = out.intersection(&rhs, span)?;
    }
    Ok(PyValue::FrozenSet(Rc::new(out)))
}

fn set_union(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("set.union", &kwargs, span)?;
    let PyValue::Set(s) = &args[0] else {
        return Err(PyroError::type_err("expected set", span));
    };
    let mut out = s.borrow().clone();
    for other in &args[1..] {
        for item in other.collect_iter(span)? {
            out.insert_checked(item, span)?;
        }
    }
    Ok(PyValue::Set(Rc::new(RefCell::new(out))))
}

fn set_intersection(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("set.intersection", &kwargs, span)?;
    let PyValue::Set(s) = &args[0] else {
        return Err(PyroError::type_err("expected set", span));
    };
    let mut out = s.borrow().clone();
    for other in &args[1..] {
        let mut rhs = PySet::new();
        for item in other.collect_iter(span)? {
            rhs.insert_checked(item, span)?;
        }
        out = out.intersection(&rhs, span)?;
    }
    Ok(PyValue::Set(Rc::new(RefCell::new(out))))
}

fn str_upper(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("str.upper", &kwargs, span)?;
    let PyValue::Str(s) = &args[0] else {
        return Err(PyroError::type_err("expected str", span));
    };
    Ok(PyValue::str_from(s.to_uppercase()))
}

fn str_lower(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("str.lower", &kwargs, span)?;
    let PyValue::Str(s) = &args[0] else {
        return Err(PyroError::type_err("expected str", span));
    };
    Ok(PyValue::str_from(s.to_lowercase()))
}

fn str_strip(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("str.strip", &kwargs, span)?;
    let PyValue::Str(s) = &args[0] else {
        return Err(PyroError::type_err("expected str", span));
    };
    let out = match args.as_slice() {
        [_] => s.trim().to_string(),
        [_, PyValue::Str(chars)] => {
            let set: Vec<char> = chars.chars().collect();
            s.trim_matches(|c| set.contains(&c)).to_string()
        }
        _ => return Err(PyroError::type_err("strip() takes at most 1 str argument", span)),
    };
    Ok(PyValue::str_from(out))
}

fn str_split(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("str.split", &kwargs, span)?;
    let PyValue::Str(s) = &args[0] else {
        return Err(PyroError::type_err("expected str", span));
    };
    let parts: Vec<PyValue> = match args.as_slice() {
        [_] | [_, PyValue::None] => s
            .split_whitespace()
            .map(PyValue::str_from)
            .collect(),
        [_, PyValue::Str(sep)] => {
            if sep.is_empty() {
                return Err(PyroError::value_err("empty separator", span));
            }
            s.split(sep.as_str()).map(PyValue::str_from).collect()
        }
        _ => return Err(PyroError::type_err("split() expects str or None separator", span)),
    };
    Ok(PyValue::List(Rc::new(RefCell::new(parts))))
}

fn str_join(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("str.join", &kwargs, span)?;
    if args.len() != 2 {
        return Err(PyroError::type_err("str.join() takes exactly one argument", span));
    }
    let PyValue::Str(sep) = &args[0] else {
        return Err(PyroError::type_err("expected str", span));
    };
    let items = args[1].collect_iter(span)?;
    let mut parts = Vec::with_capacity(items.len());
    for item in items {
        match item {
            PyValue::Str(s) => parts.push(s.as_ref().clone()),
            other => {
                return Err(PyroError::type_err(
                    format!("sequence item: expected str instance, {} found", other.type_name()),
                    span,
                ));
            }
        }
    }
    Ok(PyValue::str_from(parts.join(sep.as_str())))
}

fn str_replace(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("str.replace", &kwargs, span)?;
    let PyValue::Str(s) = &args[0] else {
        return Err(PyroError::type_err("expected str", span));
    };
    match args.as_slice() {
        [_, PyValue::Str(old), PyValue::Str(new)] => {
            Ok(PyValue::str_from(s.replace(old.as_str(), new.as_str())))
        }
        [_, PyValue::Str(old), PyValue::Str(new), count_val] => {
            let count = count_val.as_int().ok_or_else(|| {
                PyroError::type_err("replace() count must be an integer", span)
            })?;
            if count < 0 {
                Ok(PyValue::str_from(s.replace(old.as_str(), new.as_str())))
            } else {
                Ok(PyValue::str_from(s.replacen(old.as_str(), new.as_str(), count as usize)))
            }
        }
        _ => Err(PyroError::type_err("replace() expects (str, str[, int])", span)),
    }
}

fn str_startswith(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("str.startswith", &kwargs, span)?;
    let PyValue::Str(s) = &args[0] else {
        return Err(PyroError::type_err("expected str", span));
    };
    match args.as_slice() {
        [_, PyValue::Str(prefix)] => Ok(PyValue::Bool(s.starts_with(prefix.as_str()))),
        _ => Err(PyroError::type_err("startswith() expects a str argument", span)),
    }
}

fn str_endswith(args: Vec<PyValue>, kwargs: Vec<(String, PyValue)>, span: Span) -> PyroResult<PyValue> {
    no_kwargs("str.endswith", &kwargs, span)?;
    let PyValue::Str(s) = &args[0] else {
        return Err(PyroError::type_err("expected str", span));
    };
    match args.as_slice() {
        [_, PyValue::Str(suffix)] => Ok(PyValue::Bool(s.ends_with(suffix.as_str()))),
        _ => Err(PyroError::type_err("endswith() expects a str argument", span)),
    }
}
