//! Versioned binary bytecode cache (`.pyrobc`) validated against source hash
//! and `Chunk::verify()`. Opt-in via `pyro --cache <file.py>`.

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::bytecode::{CallArgOp, Chunk, Constant, FunctionCode, OpCode, UpvalueDesc};

const MAGIC: &[u8; 7] = b"PYROBC\0";
const FORMAT_VERSION: u32 = 2;

/// Computes the deterministic FNV-1a 64-bit hash of the source bytes.
pub fn source_hash(src: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in src.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Returns the sidecar `.pyrobc` path for a given `.py` script path.
pub fn cache_path_for(script_path: &Path) -> PathBuf {
    let mut os = script_path.as_os_str().to_os_string();
    os.push(".pyrobc");
    PathBuf::from(os)
}

/// Serializes a compiled `Chunk` into versioned binary bytes tagged with `src_hash`
/// and optional imported module dependency `(canonical_path, source_hash)` entries.
pub fn encode(chunk: &Chunk, src_hash: u64) -> Vec<u8> {
    encode_with_deps(chunk, src_hash, &[])
}

pub fn encode_with_deps(chunk: &Chunk, src_hash: u64, deps: &[(PathBuf, u64)]) -> Vec<u8> {
    let mut w = Writer::new();
    w.buf.extend_from_slice(MAGIC);
    w.u32(FORMAT_VERSION);
    w.u64(src_hash);
    w.u32(deps.len() as u32);
    for (path, hash) in deps {
        w.str(&path.to_string_lossy());
        w.u64(*hash);
    }
    write_chunk(&mut w, chunk);
    w.buf
}

/// Decodes and validates a binary bytecode blob against `expected_hash` and `Chunk::verify()`.
pub fn decode(bytes: &[u8], expected_hash: u64) -> Result<Chunk, String> {
    let (chunk, _) = decode_with_deps(bytes, expected_hash)?;
    Ok(chunk)
}

/// Decodes a v2 cache blob returning both the verified `Chunk` and its recorded dependencies.
pub fn decode_with_deps(
    bytes: &[u8],
    expected_hash: u64,
) -> Result<(Chunk, Vec<(PathBuf, u64)>), String> {
    let mut r = Reader::new(bytes);
    let magic = r.take(MAGIC.len())?;
    if magic != MAGIC {
        return Err("invalid bytecode cache magic".into());
    }
    let version = r.u32()?;
    if version != FORMAT_VERSION {
        return Err(format!("bytecode cache version mismatch (got {})", version));
    }
    let hash = r.u64()?;
    if hash != expected_hash {
        return Err("bytecode cache source hash mismatch".into());
    }
    let dep_count = r.u32()? as usize;
    let mut deps = Vec::with_capacity(dep_count.min(256));
    for _ in 0..dep_count {
        let p = r.str()?;
        let h = r.u64()?;
        deps.push((PathBuf::from(p), h));
    }
    let chunk = read_chunk(&mut r)?;
    if r.pos != r.data.len() {
        return Err("trailing bytes in bytecode cache".into());
    }
    chunk.verify()?;
    Ok((chunk, deps))
}

/// Attempts to load a valid cached chunk from disk, verifying that all recorded
/// imported module dependencies still exist with matching source hashes.
pub fn load_cached(script_path: &Path, src: &str) -> Option<Chunk> {
    let path = cache_path_for(script_path);
    let bytes = fs::read(path).ok()?;
    let (chunk, deps) = decode_with_deps(&bytes, source_hash(src)).ok()?;
    for (dep_path, expected_hash) in deps {
        let dep_src = fs::read_to_string(&dep_path).ok()?;
        if source_hash(&dep_src) != expected_hash {
            return None;
        }
    }
    Some(chunk)
}

/// Writes a verified compiled chunk to the sidecar `.pyrobc` file.
pub fn store_cached(script_path: &Path, src: &str, chunk: &Chunk) -> Result<(), String> {
    store_cached_with_deps(script_path, src, chunk, &[])
}

/// Writes a verified compiled chunk along with imported module dependency hashes.
pub fn store_cached_with_deps(
    script_path: &Path,
    src: &str,
    chunk: &Chunk,
    deps: &[(PathBuf, u64)],
) -> Result<(), String> {
    chunk.verify()?;
    let bytes = encode_with_deps(chunk, source_hash(src), deps);
    let path = cache_path_for(script_path);
    fs::write(path, bytes).map_err(|e| format!("failed to write bytecode cache: {}", e))
}

struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    fn new() -> Self {
        Self { buf: Vec::new() }
    }

    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn bool(&mut self, v: bool) {
        self.u8(if v { 1 } else { 0 });
    }

    fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.buf.extend_from_slice(s.as_bytes());
    }

    fn opt_usize(&mut self, v: Option<usize>) {
        match v {
            None => self.u8(0),
            Some(n) => {
                self.u8(1);
                self.u32(n as u32);
            }
        }
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "cache offset overflow".to_string())?;
        if end > self.data.len() {
            return Err("truncated bytecode cache".into());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn bool(&mut self) -> Result<bool, String> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(format!("invalid bool tag {}", other)),
        }
    }

    fn u16(&mut self) -> Result<u16, String> {
        let b: [u8; 2] = self.take(2)?.try_into().unwrap();
        Ok(u16::from_le_bytes(b))
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(u32::from_le_bytes(b))
    }

    fn u64(&mut self) -> Result<u64, String> {
        let b: [u8; 8] = self.take(8)?.try_into().unwrap();
        Ok(u64::from_le_bytes(b))
    }

    fn i64(&mut self) -> Result<i64, String> {
        let b: [u8; 8] = self.take(8)?.try_into().unwrap();
        Ok(i64::from_le_bytes(b))
    }

    fn f64(&mut self) -> Result<f64, String> {
        let b: [u8; 8] = self.take(8)?.try_into().unwrap();
        Ok(f64::from_le_bytes(b))
    }

    fn str(&mut self) -> Result<String, String> {
        let len = self.u32()? as usize;
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(String::from)
            .map_err(|_| "invalid utf-8 in bytecode cache".into())
    }

    fn opt_usize(&mut self) -> Result<Option<usize>, String> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.u32()? as usize)),
            other => Err(format!("invalid option tag {}", other)),
        }
    }
}

fn write_chunk(w: &mut Writer, chunk: &Chunk) {
    w.u32(chunk.code.len() as u32);
    for op in &chunk.code {
        write_op(w, op);
    }
    w.u32(chunk.constants.len() as u32);
    for c in &chunk.constants {
        match c {
            Constant::None => w.u8(0),
            Constant::Bool(b) => {
                w.u8(1);
                w.bool(*b);
            }
            Constant::Int(n) => {
                w.u8(2);
                w.i64(*n);
            }
            Constant::Float(f) => {
                w.u8(3);
                w.f64(*f);
            }
            Constant::Str(s) => {
                w.u8(4);
                w.str(s.as_str());
            }
            Constant::Code(fc) => {
                w.u8(5);
                write_fn_code(w, fc);
            }
        }
    }
    w.u32(chunk.names.len() as u32);
    for n in &chunk.names {
        w.str(n);
    }
    w.u32(chunk.lines.len() as u32);
    for &(line, col) in &chunk.lines {
        w.u32(line as u32);
        w.u32(col as u32);
    }
}

fn read_chunk(r: &mut Reader<'_>) -> Result<Chunk, String> {
    let code_len = r.u32()? as usize;
    let mut code = Vec::with_capacity(code_len.min(1024));
    for _ in 0..code_len {
        code.push(read_op(r)?);
    }
    let const_len = r.u32()? as usize;
    let mut constants = Vec::with_capacity(const_len.min(1024));
    for _ in 0..const_len {
        let c = match r.u8()? {
            0 => Constant::None,
            1 => Constant::Bool(r.bool()?),
            2 => Constant::Int(r.i64()?),
            3 => Constant::Float(r.f64()?),
            4 => Constant::Str(Rc::new(r.str()?)),
            5 => Constant::Code(Box::new(read_fn_code(r)?)),
            other => return Err(format!("invalid constant tag {}", other)),
        };
        constants.push(c);
    }
    let name_len = r.u32()? as usize;
    let mut names = Vec::with_capacity(name_len.min(1024));
    for _ in 0..name_len {
        names.push(r.str()?);
    }
    let line_len = r.u32()? as usize;
    let mut lines = Vec::with_capacity(line_len.min(1024));
    for _ in 0..line_len {
        let line = r.u32()? as usize;
        let col = r.u32()? as usize;
        lines.push((line, col));
    }
    Ok(Chunk {
        code,
        constants,
        names,
        lines,
    })
}

fn write_fn_code(w: &mut Writer, fc: &FunctionCode) {
    w.str(&fc.name);
    w.u32(fc.params.len() as u32);
    for p in &fc.params {
        w.str(p);
    }
    w.u32(fc.kwonly_params.len() as u32);
    for (name, has_def) in &fc.kwonly_params {
        w.str(name);
        w.bool(*has_def);
    }
    w.bool(fc.has_vararg);
    w.bool(fc.has_kwarg);
    w.u32(fc.default_count as u32);
    w.u32(fc.local_count as u32);
    w.u32(fc.cell_vars.len() as u32);
    for &c in &fc.cell_vars {
        w.u16(c);
    }
    w.u32(fc.free_vars.len() as u32);
    for fv in &fc.free_vars {
        w.bool(fv.is_local);
        w.u16(fv.index);
    }
    write_chunk(w, &fc.chunk);
}

fn read_fn_code(r: &mut Reader<'_>) -> Result<FunctionCode, String> {
    let name = r.str()?;
    let param_len = r.u32()? as usize;
    let mut params = Vec::with_capacity(param_len.min(256));
    for _ in 0..param_len {
        params.push(r.str()?);
    }
    let kw_len = r.u32()? as usize;
    let mut kwonly_params = Vec::with_capacity(kw_len.min(256));
    for _ in 0..kw_len {
        let kn = r.str()?;
        let hd = r.bool()?;
        kwonly_params.push((kn, hd));
    }
    let has_vararg = r.bool()?;
    let has_kwarg = r.bool()?;
    let default_count = r.u32()? as usize;
    let local_count = r.u32()? as usize;
    let cell_len = r.u32()? as usize;
    let mut cell_vars = Vec::with_capacity(cell_len.min(256));
    for _ in 0..cell_len {
        cell_vars.push(r.u16()?);
    }
    let free_len = r.u32()? as usize;
    let mut free_vars = Vec::with_capacity(free_len.min(256));
    for _ in 0..free_len {
        let is_local = r.bool()?;
        let index = r.u16()?;
        free_vars.push(UpvalueDesc { is_local, index });
    }
    let chunk = read_chunk(r)?;
    Ok(FunctionCode {
        name,
        params,
        kwonly_params,
        has_vararg,
        has_kwarg,
        default_count,
        local_count,
        cell_vars,
        free_vars,
        chunk,
    })
}

fn write_op(w: &mut Writer, op: &OpCode) {
    match op {
        OpCode::LoadConst(i) => { w.u8(0); w.u16(*i); }
        OpCode::LoadNone => w.u8(1),
        OpCode::LoadTrue => w.u8(2),
        OpCode::LoadFalse => w.u8(3),
        OpCode::Pop => w.u8(4),
        OpCode::Dup => w.u8(5),
        OpCode::Dup2 => w.u8(6),
        OpCode::Rot2 => w.u8(7),
        OpCode::Rot3 => w.u8(8),
        OpCode::LoadGlobal(i) => { w.u8(9); w.u16(*i); }
        OpCode::StoreGlobal(i) => { w.u8(10); w.u16(*i); }
        OpCode::LoadLocal(i) => { w.u8(11); w.u16(*i); }
        OpCode::StoreLocal(i) => { w.u8(12); w.u16(*i); }
        OpCode::LoadCell(i) => { w.u8(13); w.u16(*i); }
        OpCode::StoreCell(i) => { w.u8(14); w.u16(*i); }
        OpCode::LoadFree(i) => { w.u8(15); w.u16(*i); }
        OpCode::StoreFree(i) => { w.u8(16); w.u16(*i); }
        OpCode::UnaryNeg => w.u8(17),
        OpCode::UnaryPos => w.u8(18),
        OpCode::UnaryNot => w.u8(19),
        OpCode::Add => w.u8(20),
        OpCode::InplaceAdd => w.u8(21),
        OpCode::Sub => w.u8(22),
        OpCode::Mul => w.u8(23),
        OpCode::Div => w.u8(24),
        OpCode::BitOr => w.u8(25),
        OpCode::BitXor => w.u8(26),
        OpCode::BitAnd => w.u8(27),
        OpCode::FloorDiv => w.u8(28),
        OpCode::Mod => w.u8(29),
        OpCode::Pow => w.u8(30),
        OpCode::CmpEq => w.u8(31),
        OpCode::CmpNotEq => w.u8(32),
        OpCode::CmpLt => w.u8(33),
        OpCode::CmpLtEq => w.u8(34),
        OpCode::CmpGt => w.u8(35),
        OpCode::CmpGtEq => w.u8(36),
        OpCode::CmpIn => w.u8(37),
        OpCode::CmpNotIn => w.u8(38),
        OpCode::CmpIs => w.u8(39),
        OpCode::CmpIsNot => w.u8(40),
        OpCode::Jump(t) => { w.u8(41); w.u32(*t as u32); }
        OpCode::JumpIfFalse(t) => { w.u8(42); w.u32(*t as u32); }
        OpCode::JumpIfTrue(t) => { w.u8(43); w.u32(*t as u32); }
        OpCode::JumpIfFalseOrPop(t) => { w.u8(44); w.u32(*t as u32); }
        OpCode::JumpIfTrueOrPop(t) => { w.u8(45); w.u32(*t as u32); }
        OpCode::UnwindJump { target_ip, target_try_depth } => {
            w.u8(46);
            w.u32(*target_ip as u32);
            w.u32(*target_try_depth as u32);
        }
        OpCode::GetIter => w.u8(47),
        OpCode::ForIter(t) => { w.u8(48); w.u32(*t as u32); }
        OpCode::BuildList(n) => { w.u8(49); w.u16(*n); }
        OpCode::ListAppend => w.u8(50),
        OpCode::BuildTuple(n) => { w.u8(51); w.u16(*n); }
        OpCode::BuildDict(n) => { w.u8(52); w.u16(*n); }
        OpCode::DictSet => w.u8(53),
        OpCode::BuildSet(n) => { w.u8(54); w.u16(*n); }
        OpCode::SetAdd => w.u8(55),
        OpCode::BuildString(n) => { w.u8(56); w.u16(*n); }
        OpCode::UnpackSequence(n) => { w.u8(57); w.u16(*n); }
        OpCode::LoadSubscript => w.u8(58),
        OpCode::StoreSubscript => w.u8(59),
        OpCode::Slice => w.u8(60),
        OpCode::MakeFunction { code_idx, default_count, kwonly_default_count } => {
            w.u8(61);
            w.u16(*code_idx);
            w.u16(*default_count);
            w.u16(*kwonly_default_count);
        }
        OpCode::CallPos(n) => { w.u8(62); w.u16(*n); }
        OpCode::Call { pos_count, kw_names } => {
            w.u8(63);
            w.u16(*pos_count);
            w.u32(kw_names.len() as u32);
            for k in kw_names {
                w.str(k);
            }
        }
        OpCode::CallEx { args } => {
            w.u8(64);
            w.u32(args.len() as u32);
            for a in args {
                match a {
                    CallArgOp::Positional => w.u8(0),
                    CallArgOp::Keyword(name) => { w.u8(1); w.str(name); }
                    CallArgOp::Starred => w.u8(2),
                    CallArgOp::DoubleStarred => w.u8(3),
                }
            }
        }
        OpCode::Return => w.u8(65),
        OpCode::LoadAttr(i) => { w.u8(66); w.u16(*i); }
        OpCode::StoreAttr(i) => { w.u8(67); w.u16(*i); }
        OpCode::BuildClass { has_base, name_idx } => {
            w.u8(68);
            w.bool(*has_base);
            w.u16(*name_idx);
        }
        OpCode::StoreMethod(i) => { w.u8(69); w.u16(*i); }
        OpCode::SetupTry { catch_ip, finally_ip } => {
            w.u8(70);
            w.opt_usize(*catch_ip);
            w.opt_usize(*finally_ip);
        }
        OpCode::PopTry => w.u8(71),
        OpCode::Raise => w.u8(72),
        OpCode::Reraise => w.u8(73),
        OpCode::EndFinally => w.u8(74),
        OpCode::WithEnter => w.u8(75),
        OpCode::WithExit => w.u8(76),
        OpCode::LoadException => w.u8(77),
        OpCode::MatchException(i) => { w.u8(78); w.u16(*i); }
        OpCode::ImportModule(i) => { w.u8(79); w.u16(*i); }
        OpCode::ImportFrom { module_idx, name_idx } => {
            w.u8(80);
            w.u16(*module_idx);
            w.u16(*name_idx);
        }
    }
}

fn read_op(r: &mut Reader<'_>) -> Result<OpCode, String> {
    Ok(match r.u8()? {
        0 => OpCode::LoadConst(r.u16()?),
        1 => OpCode::LoadNone,
        2 => OpCode::LoadTrue,
        3 => OpCode::LoadFalse,
        4 => OpCode::Pop,
        5 => OpCode::Dup,
        6 => OpCode::Dup2,
        7 => OpCode::Rot2,
        8 => OpCode::Rot3,
        9 => OpCode::LoadGlobal(r.u16()?),
        10 => OpCode::StoreGlobal(r.u16()?),
        11 => OpCode::LoadLocal(r.u16()?),
        12 => OpCode::StoreLocal(r.u16()?),
        13 => OpCode::LoadCell(r.u16()?),
        14 => OpCode::StoreCell(r.u16()?),
        15 => OpCode::LoadFree(r.u16()?),
        16 => OpCode::StoreFree(r.u16()?),
        17 => OpCode::UnaryNeg,
        18 => OpCode::UnaryPos,
        19 => OpCode::UnaryNot,
        20 => OpCode::Add,
        21 => OpCode::InplaceAdd,
        22 => OpCode::Sub,
        23 => OpCode::Mul,
        24 => OpCode::Div,
        25 => OpCode::BitOr,
        26 => OpCode::BitXor,
        27 => OpCode::BitAnd,
        28 => OpCode::FloorDiv,
        29 => OpCode::Mod,
        30 => OpCode::Pow,
        31 => OpCode::CmpEq,
        32 => OpCode::CmpNotEq,
        33 => OpCode::CmpLt,
        34 => OpCode::CmpLtEq,
        35 => OpCode::CmpGt,
        36 => OpCode::CmpGtEq,
        37 => OpCode::CmpIn,
        38 => OpCode::CmpNotIn,
        39 => OpCode::CmpIs,
        40 => OpCode::CmpIsNot,
        41 => OpCode::Jump(r.u32()? as usize),
        42 => OpCode::JumpIfFalse(r.u32()? as usize),
        43 => OpCode::JumpIfTrue(r.u32()? as usize),
        44 => OpCode::JumpIfFalseOrPop(r.u32()? as usize),
        45 => OpCode::JumpIfTrueOrPop(r.u32()? as usize),
        46 => OpCode::UnwindJump {
            target_ip: r.u32()? as usize,
            target_try_depth: r.u32()? as usize,
        },
        47 => OpCode::GetIter,
        48 => OpCode::ForIter(r.u32()? as usize),
        49 => OpCode::BuildList(r.u16()?),
        50 => OpCode::ListAppend,
        51 => OpCode::BuildTuple(r.u16()?),
        52 => OpCode::BuildDict(r.u16()?),
        53 => OpCode::DictSet,
        54 => OpCode::BuildSet(r.u16()?),
        55 => OpCode::SetAdd,
        56 => OpCode::BuildString(r.u16()?),
        57 => OpCode::UnpackSequence(r.u16()?),
        58 => OpCode::LoadSubscript,
        59 => OpCode::StoreSubscript,
        60 => OpCode::Slice,
        61 => OpCode::MakeFunction {
            code_idx: r.u16()?,
            default_count: r.u16()?,
            kwonly_default_count: r.u16()?,
        },
        62 => OpCode::CallPos(r.u16()?),
        63 => {
            let pos_count = r.u16()?;
            let len = r.u32()? as usize;
            let mut kw_names = Vec::with_capacity(len.min(256));
            for _ in 0..len {
                kw_names.push(r.str()?);
            }
            OpCode::Call { pos_count, kw_names }
        }
        64 => {
            let len = r.u32()? as usize;
            let mut args = Vec::with_capacity(len.min(256));
            for _ in 0..len {
                let kind = match r.u8()? {
                    0 => CallArgOp::Positional,
                    1 => CallArgOp::Keyword(r.str()?),
                    2 => CallArgOp::Starred,
                    3 => CallArgOp::DoubleStarred,
                    other => return Err(format!("invalid CallArgOp tag {}", other)),
                };
                args.push(kind);
            }
            OpCode::CallEx { args }
        }
        65 => OpCode::Return,
        66 => OpCode::LoadAttr(r.u16()?),
        67 => OpCode::StoreAttr(r.u16()?),
        68 => OpCode::BuildClass {
            has_base: r.bool()?,
            name_idx: r.u16()?,
        },
        69 => OpCode::StoreMethod(r.u16()?),
        70 => OpCode::SetupTry {
            catch_ip: r.opt_usize()?,
            finally_ip: r.opt_usize()?,
        },
        71 => OpCode::PopTry,
        72 => OpCode::Raise,
        73 => OpCode::Reraise,
        74 => OpCode::EndFinally,
        75 => OpCode::WithEnter,
        76 => OpCode::WithExit,
        77 => OpCode::LoadException,
        78 => OpCode::MatchException(r.u16()?),
        79 => OpCode::ImportModule(r.u16()?),
        80 => OpCode::ImportFrom {
            module_idx: r.u16()?,
            name_idx: r.u16()?,
        },
        other => return Err(format!("invalid opcode tag {}", other)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile_source;

    #[test]
    fn cache_roundtrip_and_validation() {
        let src = "\
def make(a, *, scale=2):
    s = {x * scale for x in range(a) if x % 2 == 0}
    return lambda y: len(s) + y
print(make(6)(3))
";
        let chunk = compile_source(src).unwrap();
        let hash = source_hash(src);
        let bytes = encode(&chunk, hash);
        let decoded = decode(&bytes, hash).unwrap();
        assert_eq!(decoded.code, chunk.code);
        assert_eq!(decoded.names, chunk.names);

        // Stale source hash rejected.
        assert!(decode(&bytes, source_hash("print(1)")).is_err());

        // Truncated blob rejected cleanly without panic.
        assert!(decode(&bytes[..bytes.len() / 2], hash).is_err());

        // Trailing garbage rejected cleanly.
        let mut with_tail = bytes.clone();
        with_tail.push(0x42);
        assert!(decode(&with_tail, hash).is_err());

        // Bad magic rejected cleanly.
        let mut bad_magic = bytes;
        bad_magic[0] = b'X';
        assert!(decode(&bad_magic, hash).is_err());
    }
}
