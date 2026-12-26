//! Transitive build cache stored under `.oxpy-cache/` (opt-in via `--cache`).
//! Metadata records the entry source hash, toolchain fingerprint (`rustc -vV`,
//! compiler version, `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`, and `TARGET`),
//! debug flag, and canonical path + source hash of every directly or
//! transitively imported `.oxp` module.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use crate::ir_verify::VERIFIER_CONTRACT_VERSION;

const MAGIC: &[u8; 7] = b"OXPYBC\0";
/// Public wire format version shared across Stage-1 and Stage-2 backends.
pub const CACHE_FORMAT_VERSION: u32 = 2;

/// Identifies input source syntax/mode so cache entries never collide across modes.
/// `Oxp` is retained strictly as a non-user-facing legacy shim for existing internal fixtures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SourceKind {
    Oxp = 0,
    Py = 1,
}

impl SourceKind {
    pub fn from_path(path: &Path) -> Result<Self, String> {
        match path.extension().and_then(|e| e.to_str()) {
            Some("py") => Ok(SourceKind::Py),
            // Legacy internal shim; user-facing CLI/docs accept `.py` files and directories only.
            Some("oxp") => Ok(SourceKind::Oxp),
            other => Err(format!(
                "unsupported input extension '{}'; expected '.py' file or project directory",
                other.unwrap_or("<none>")
            )),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            SourceKind::Oxp => "oxp",
            SourceKind::Py => "py",
        }
    }
}

/// Identifies which lowering backend produced a cached artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BackendKind {
    RustcStage1 = 0,
    CraneliftStage2 = 1,
}

impl BackendKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            BackendKind::RustcStage1 => "rustc-stage1",
            BackendKind::CraneliftStage2 => "cranelift-stage2",
        }
    }
}

/// Computes deterministic FNV-1a 64-bit hash of raw bytes.
pub fn content_hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn source_hash(src: &str) -> u64 {
    content_hash(src.as_bytes())
}

fn rustc_version_text() -> &'static str {
    static RUSTC_INFO: OnceLock<String> = OnceLock::new();
    RUSTC_INFO.get_or_init(|| match Command::new("rustc").arg("-vV").output() {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
        _ => "rustc:unknown".to_string(),
    })
}

/// Computes a deterministic toolchain fingerprint from explicit backend, source kind,
/// and env values so unit tests and Stage-2 backends share one contract.
pub fn toolchain_fingerprint_with_source_kind(
    backend: BackendKind,
    source_kind: SourceKind,
    rustflags: Option<&str>,
    encoded_rustflags: Option<&str>,
    target: Option<&str>,
    target_isa: Option<&str>,
) -> u64 {
    let mut raw = String::new();
    raw.push_str("oxpyc:");
    raw.push_str(env!("CARGO_PKG_VERSION"));
    raw.push_str("\nverifier:");
    raw.push_str(&VERIFIER_CONTRACT_VERSION.to_string());
    raw.push_str("\nbackend:");
    raw.push_str(backend.as_str());
    raw.push_str("\nsource_kind:");
    raw.push_str(source_kind.as_str());
    raw.push('\n');
    raw.push_str(rustc_version_text());
    raw.push_str("\nRUSTFLAGS=");
    raw.push_str(rustflags.unwrap_or(""));
    raw.push_str("\nCARGO_ENCODED_RUSTFLAGS=");
    raw.push_str(encoded_rustflags.unwrap_or(""));
    raw.push_str("\nTARGET=");
    raw.push_str(target.unwrap_or(""));
    raw.push_str("\nOXPY_TARGET_ISA=");
    raw.push_str(target_isa.unwrap_or(""));
    source_hash(&raw)
}

/// Computes a deterministic toolchain fingerprint from explicit backend/env values
/// (defaulting to `SourceKind::Oxp` for callers that do not distinguish source mode).
pub fn toolchain_fingerprint_with_backend(
    backend: BackendKind,
    rustflags: Option<&str>,
    encoded_rustflags: Option<&str>,
    target: Option<&str>,
    target_isa: Option<&str>,
) -> u64 {
    toolchain_fingerprint_with_source_kind(
        backend,
        SourceKind::Oxp,
        rustflags,
        encoded_rustflags,
        target,
        target_isa,
    )
}

/// Computes a Stage-1 toolchain fingerprint from explicit env values.
pub fn toolchain_fingerprint_with_env(
    rustflags: Option<&str>,
    encoded_rustflags: Option<&str>,
    target: Option<&str>,
) -> u64 {
    toolchain_fingerprint_with_source_kind(
        BackendKind::RustcStage1,
        SourceKind::Oxp,
        rustflags,
        encoded_rustflags,
        target,
        None,
    )
}

/// Returns a deterministic fingerprint for the active `oxpyc` + `rustc` toolchain,
/// `source_kind`, and build-affecting environment variables (`RUSTFLAGS`,
/// `CARGO_ENCODED_RUSTFLAGS`, `TARGET`, and `OXPY_TARGET_ISA`).
pub fn toolchain_fingerprint_for_source(source_kind: SourceKind) -> u64 {
    let rustflags = env::var("RUSTFLAGS").ok();
    let encoded = env::var("CARGO_ENCODED_RUSTFLAGS").ok();
    let target = env::var("TARGET").ok();
    let target_isa = env::var("OXPY_TARGET_ISA").ok();
    toolchain_fingerprint_with_source_kind(
        BackendKind::RustcStage1,
        source_kind,
        rustflags.as_deref(),
        encoded.as_deref(),
        target.as_deref(),
        target_isa.as_deref(),
    )
}

/// Returns a Stage-1 fingerprint defaulting to `SourceKind::Oxp`.
pub fn toolchain_fingerprint() -> u64 {
    toolchain_fingerprint_for_source(SourceKind::Oxp)
}

pub struct CacheKeyPaths {
    pub meta_path: PathBuf,
    pub bin_path: PathBuf,
}

pub fn cache_paths(cache_dir: &Path, entry_path: &Path, debug: bool) -> CacheKeyPaths {
    let canon = fs::canonicalize(entry_path).unwrap_or_else(|_| entry_path.to_path_buf());
    let key = format!("{}:{debug}", canon.to_string_lossy());
    let id = format!("{:016x}", source_hash(&key));
    CacheKeyPaths {
        meta_path: cache_dir.join(format!("{id}.meta")),
        bin_path: cache_dir.join(format!("{id}.bin")),
    }
}

pub fn encode_meta(
    entry_hash: u64,
    toolchain_hash: u64,
    debug: bool,
    deps: &[(PathBuf, u64)],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&CACHE_FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&entry_hash.to_le_bytes());
    out.extend_from_slice(&toolchain_hash.to_le_bytes());
    out.push(if debug { 1 } else { 0 });
    out.extend_from_slice(&(deps.len() as u32).to_le_bytes());
    for (path, hash) in deps {
        let s = path.to_string_lossy();
        let bytes = s.as_bytes();
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(bytes);
        out.extend_from_slice(&hash.to_le_bytes());
    }
    out
}

pub fn decode_meta(bytes: &[u8]) -> Result<(u64, u64, bool, Vec<(PathBuf, u64)>), String> {
    let mut pos = 0usize;
    let take = |pos: &mut usize, n: usize| -> Result<&[u8], String> {
        let end = pos
            .checked_add(n)
            .ok_or_else(|| "cache offset overflow".to_string())?;
        if end > bytes.len() {
            return Err("truncated cache metadata".into());
        }
        let s = &bytes[*pos..end];
        *pos = end;
        Ok(s)
    };

    if take(&mut pos, MAGIC.len())? != MAGIC {
        return Err("invalid cache magic".into());
    }
    let ver = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap());
    if ver != CACHE_FORMAT_VERSION {
        return Err(format!("cache version mismatch: {ver}"));
    }
    let entry_hash = u64::from_le_bytes(take(&mut pos, 8)?.try_into().unwrap());
    let toolchain_hash = u64::from_le_bytes(take(&mut pos, 8)?.try_into().unwrap());
    let debug = match take(&mut pos, 1)?[0] {
        0 => false,
        1 => true,
        other => return Err(format!("invalid debug flag {other}")),
    };
    let dep_count = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap()) as usize;
    let mut deps = Vec::with_capacity(dep_count.min(256));
    for _ in 0..dep_count {
        let len = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap()) as usize;
        let path_bytes = take(&mut pos, len)?;
        let path_str = std::str::from_utf8(path_bytes)
            .map_err(|_| "invalid utf-8 in cache dependency path".to_string())?;
        let dep_hash = u64::from_le_bytes(take(&mut pos, 8)?.try_into().unwrap());
        deps.push((PathBuf::from(path_str), dep_hash));
    }
    if pos != bytes.len() {
        return Err("trailing bytes in cache metadata".into());
    }
    Ok((entry_hash, toolchain_hash, debug, deps))
}

/// Checks whether a cached binary is valid for `entry_path`, `toolchain_hash`,
/// `debug` flag, and all recorded transitive module dependencies.
pub fn load_cached_bin(
    cache_dir: &Path,
    entry_path: &Path,
    entry_src: &str,
    toolchain_hash: u64,
    debug: bool,
) -> Option<PathBuf> {
    let paths = cache_paths(cache_dir, entry_path, debug);
    if !paths.bin_path.is_file() {
        return None;
    }
    let meta_bytes = fs::read(&paths.meta_path).ok()?;
    let (entry_hash, cached_tc, cached_debug, deps) = decode_meta(&meta_bytes).ok()?;
    if cached_tc != toolchain_hash || cached_debug != debug || entry_hash != source_hash(entry_src)
    {
        return None;
    }
    for (dep_path, expected_hash) in deps {
        let dep_src = fs::read_to_string(&dep_path).ok()?;
        if source_hash(&dep_src) != expected_hash {
            return None;
        }
    }
    Some(paths.bin_path)
}

/// Stores compiled binary and transitive dependency metadata inside `cache_dir`.
pub fn store_cached_bin(
    cache_dir: &Path,
    entry_path: &Path,
    entry_src: &str,
    toolchain_hash: u64,
    debug: bool,
    deps: &[(PathBuf, u64)],
    built_bin: &Path,
) -> Result<(), String> {
    fs::create_dir_all(cache_dir)
        .map_err(|e| format!("failed to create cache dir '{}': {e}", cache_dir.display()))?;
    let paths = cache_paths(cache_dir, entry_path, debug);
    let meta = encode_meta(source_hash(entry_src), toolchain_hash, debug, deps);
    fs::copy(built_bin, &paths.bin_path)
        .map_err(|e| format!("failed to copy cached binary: {e}"))?;
    fs::write(&paths.meta_path, meta)
        .map_err(|e| format!("failed to write cache metadata: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_roundtrip_and_corruption_rejection() {
        let deps = vec![
            (PathBuf::from("/tmp/a.oxp"), source_hash("def a(): pass\n")),
            (PathBuf::from("/tmp/b.oxp"), source_hash("def b(): pass\n")),
        ];
        let eh = source_hash("def main(): pass\n");
        let tc = toolchain_fingerprint();
        let encoded = encode_meta(eh, tc, false, &deps);
        let (dec_hash, dec_tc, dec_dbg, dec_deps) = decode_meta(&encoded).unwrap();
        assert_eq!(dec_hash, eh);
        assert_eq!(dec_tc, tc);
        assert!(!dec_dbg);
        assert_eq!(dec_deps, deps);

        assert!(decode_meta(&encoded[..encoded.len() / 2]).is_err());
        let mut bad_magic = encoded.clone();
        bad_magic[0] = b'Z';
        assert!(decode_meta(&bad_magic).is_err());
        let mut bad_ver = encoded.clone();
        bad_ver[7] = 1; // legacy v1 rejected
        assert!(decode_meta(&bad_ver).is_err());
        let mut tail = encoded;
        tail.push(1);
        assert!(decode_meta(&tail).is_err());
    }

    #[test]
    fn load_rejects_toolchain_and_flag_mismatch() {
        let dir = std::env::temp_dir().join(format!("oxpy_tc_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let entry = dir.join("prog.oxp");
        let bin = dir.join("prog.bin");
        let cache_dir = dir.join(".oxpy-cache");
        let src = "def main():\n    print(1)\n";
        fs::write(&entry, src).unwrap();
        fs::write(&bin, b"fakebin").unwrap();

        let tc = source_hash("toolchain-A");
        store_cached_bin(&cache_dir, &entry, src, tc, false, &[], &bin).unwrap();

        assert!(load_cached_bin(&cache_dir, &entry, src, tc, false).is_some());
        assert!(load_cached_bin(&cache_dir, &entry, src, source_hash("toolchain-B"), false).is_none());
        assert!(load_cached_bin(&cache_dir, &entry, src, tc, true).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn toolchain_fingerprint_sensitive_to_rustflags_and_target() {
        let base = toolchain_fingerprint_with_env(None, None, None);
        let with_rf = toolchain_fingerprint_with_env(Some("-C opt-level=2"), None, None);
        let with_enc = toolchain_fingerprint_with_env(None, Some("-C\x1fopt-level=2"), None);
        let with_tgt = toolchain_fingerprint_with_env(None, None, Some("x86_64-unknown-linux-gnu"));

        assert_ne!(base, with_rf);
        assert_ne!(base, with_enc);
        assert_ne!(base, with_tgt);
        assert_ne!(with_rf, with_enc);
        assert_eq!(
            with_rf,
            toolchain_fingerprint_with_env(Some("-C opt-level=2"), None, None)
        );
    }

    #[test]
    fn toolchain_fingerprint_sensitive_to_backend_and_isa() {
        let stage1 = toolchain_fingerprint_with_backend(
            BackendKind::RustcStage1,
            None,
            None,
            Some("x86_64-unknown-linux-gnu"),
            Some("baseline"),
        );
        let stage2 = toolchain_fingerprint_with_backend(
            BackendKind::CraneliftStage2,
            None,
            None,
            Some("x86_64-unknown-linux-gnu"),
            Some("baseline"),
        );
        let stage2_avx = toolchain_fingerprint_with_backend(
            BackendKind::CraneliftStage2,
            None,
            None,
            Some("x86_64-unknown-linux-gnu"),
            Some("x86-64-v3"),
        );
        assert_ne!(stage1, stage2);
        assert_ne!(stage2, stage2_avx);
        assert_ne!(stage1, stage2_avx);
    }

    #[test]
    fn toolchain_fingerprint_sensitive_to_source_kind() {
        let oxp = toolchain_fingerprint_with_source_kind(
            BackendKind::RustcStage1,
            SourceKind::Oxp,
            None,
            None,
            None,
            None,
        );
        let py = toolchain_fingerprint_with_source_kind(
            BackendKind::RustcStage1,
            SourceKind::Py,
            None,
            None,
            None,
            None,
        );
        assert_ne!(oxp, py);
        assert_eq!(SourceKind::from_path(Path::new("a.oxp")).unwrap(), SourceKind::Oxp);
        assert_eq!(SourceKind::from_path(Path::new("a.py")).unwrap(), SourceKind::Py);
        assert!(SourceKind::from_path(Path::new("a.txt")).is_err());
    }
}
