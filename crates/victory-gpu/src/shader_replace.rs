//! Our own compiled shaders in place of the translator's output, chosen by
//! the title program's hash (`VICTORY_SHADER_REPLACE=<folder>`; unset: off).
//!
//! The folder holds `<hash>.<stage>.dxil`: the 16 lower-case hex digits the
//! log prints for a program ("shader translated", `hash=`) and `vertex`,
//! `pixel`, `compute` or `mesh`, compiled for shader model 6.6 with entry
//! `main` (for example `dxc -T ps_6_6 -E main x.hlsl -Fo <hash>.pixel.dxil`).
//! Only the code is replaced: the translation still runs and its binding
//! interface (root signature, user data, views) is kept, so a replacement may
//! bind a part of what the translation binds and nothing else. That is
//! checked against the container's `PSV0` when it is applied; a file that is
//! not a usable container, or binds what the host does not declare, is
//! refused with one line and the translation is used.
//!
//! The folder is the user's and lives outside the repository: a replacement
//! written from a title program's translation is derived from the title, and
//! nothing of the title goes in the repository (`docs/asset-policy.md`).
//!
//! The mechanism follows larp's `shader_replace.rs` (GPL-3.0-or-later),
//! without its ray-query view declarations and untranslated programs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use victory_shader::emit::{HostShader, ROOT_CBV_SPACE, SAMPLER_SPACE, USER_DATA_SPACE};
use victory_shader::{Container, DxilProgram, FourCC, ShaderKind};

/// The stages a replacement can be for, as the layer names them.
const STAGES: [(&str, ShaderKind); 4] = [
    ("vertex", ShaderKind::Vertex),
    ("pixel", ShaderKind::Pixel),
    ("compute", ShaderKind::Compute),
    ("mesh", ShaderKind::Mesh),
];

/// One resource range a container binds (`PSV0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Binding {
    /// `PSVResourceType`: 1 sampler, 2 CBV, 3 typed SRV, 4 raw SRV, ...,
    /// 7 raw UAV.
    kind: u32,
    space: u32,
    lower: u32,
    upper: u32,
}

impl std::fmt::Display for Binding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let class = match self.kind {
            1 => "s",
            2 => "b",
            3..=6 => "t",
            _ => "u",
        };
        write!(f, "{class}{}..{} space{} (kind {})", self.lower, self.upper, self.space, self.kind)
    }
}

struct File {
    path: PathBuf,
    bytes: Vec<u8>,
    bindings: Vec<Binding>,
}

static REPLACED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// The folder, from `VICTORY_SHADER_REPLACE`.
fn folder() -> Option<PathBuf> {
    std::env::var_os("VICTORY_SHADER_REPLACE").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Every usable replacement, read once.
fn files() -> &'static HashMap<(String, &'static str), File> {
    static FILES: OnceLock<HashMap<(String, &'static str), File>> = OnceLock::new();
    FILES.get_or_init(|| {
        let Some(dir) = folder() else { return HashMap::new() };
        let Ok(read) = std::fs::read_dir(&dir) else {
            tracing::warn!(folder = %dir.display(), "shader replacements: the folder cannot be read; none used");
            return HashMap::new();
        };
        let mut files = HashMap::new();
        for path in read.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "dxil")) {
            match load(&path) {
                Ok((key, file)) => {
                    files.insert(key, file);
                }
                Err(why) => {
                    REFUSED.fetch_add(1, Relaxed);
                    tracing::warn!(file = %path.display(), "shader replacement refused: {why}");
                }
            }
        }
        tracing::info!(folder = %dir.display(), usable = files.len(), "shader replacements read");
        files
    })
}

/// `<hash>.<stage>.dxil` split, with the stage's kind.
fn key(name: &str) -> Option<(String, &'static str, ShaderKind)> {
    let stem = name.strip_suffix(".dxil")?;
    let (hash, stage) = stem.split_once('.')?;
    if hash.len() != 16 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let &(stage, kind) = STAGES.iter().find(|(s, _)| *s == stage)?;
    Some((hash.to_owned(), stage, kind))
}

fn load(path: &Path) -> Result<((String, &'static str), File), String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let (hash, stage, kind) =
        key(name).ok_or("not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.dxil")?;
    let mut bytes = std::fs::read(path).map_err(|e| format!("unreadable: {e}"))?;
    let c = Container::parse(&bytes).map_err(|e| format!("its container does not parse ({e:?})"))?;
    let part = c.part(FourCC::DXIL).ok_or("a container without a DXIL part")?;
    let program = DxilProgram::parse(part.data).map_err(|e| format!("its DXIL part does not parse: {e:?}"))?;
    if program.kind != kind {
        return Err(format!("a {:?} program, named {stage}", program.kind));
    }
    if c.part(FourCC::RTS0).is_some() {
        return Err("it has a root signature of its own (RTS0); the host's is made from the translation".to_owned());
    }
    let bindings = bindings(&c)?;
    // D3D12 checks the container's digest: set it if the compiler left it out.
    let digest = victory_shader::emit::container_digest(&bytes[20..]);
    if bytes[4..20] != digest {
        bytes[4..20].copy_from_slice(&digest);
    }
    Ok(((hash, stage), File { path: path.to_owned(), bytes, bindings }))
}

/// The resources a container binds by register (`PSV0`: the runtime info's
/// size and the info, the resource count, the record size, then the records,
/// each starting with type, space, lower and upper register).
fn bindings(c: &Container) -> Result<Vec<Binding>, String> {
    let psv = c.part(FourCC::PSV0).ok_or("no PSV0 part: its bindings cannot be checked")?.data;
    let word = |at: usize| {
        psv.get(at..at + 4)
            .map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
            .ok_or_else(|| "a PSV0 part cut short".to_owned())
    };
    let info = word(0)? as usize;
    let count = word(4 + info)? as usize;
    if count == 0 {
        return Ok(Vec::new());
    }
    let stride = word(8 + info)? as usize;
    if stride < 16 {
        return Err(format!("PSV0 resource records of {stride} bytes"));
    }
    (0..count)
        .map(|i| {
            let at = 12 + info + i * stride;
            Ok(Binding { kind: word(at)?, space: word(at + 4)?, lower: word(at + 8)?, upper: word(at + 12)? })
        })
        .collect()
}

/// Whether the host's root signature declares `register` of `b`'s kind for
/// a program translated as `host`: user data as root constants at `b0
/// space0`, root views at `b/t/u<root parameter> space1`, immediate samplers
/// at `s<n> space0`.
fn declared(host: &HostShader, b: &Binding, register: u32) -> bool {
    let root = |slots: &[u8]| b.space == ROOT_CBV_SPACE && u8::try_from(register).is_ok_and(|r| slots.contains(&r));
    match b.kind {
        2 => (b.space == USER_DATA_SPACE && register == 0 && host.user_data_dwords() > 0) || root(&host.root_cbvs),
        4 => root(&host.root_srvs),
        7 => root(&host.root_uavs),
        1 => b.space == SAMPLER_SPACE && (register as usize) < host.static_samplers.len(),
        _ => false,
    }
}

/// The first binding of `bindings` the host does not declare for `host`.
fn undeclared<'a>(host: &HostShader, bindings: &'a [Binding]) -> Option<&'a Binding> {
    bindings.iter().find(|b| {
        let unbounded = b.upper < b.lower || b.upper - b.lower >= 256;
        unbounded || (b.lower..=b.upper).any(|r| !declared(host, b, r))
    })
}

/// Puts the replacement for program `hash` of `stage`, if the folder has a
/// usable one, in place of `host`'s code; true when it did.
pub(crate) fn apply(hash: &str, stage: &str, host: &mut HostShader) -> bool {
    if folder().is_none() {
        return false;
    }
    let Some(file) = files().get(&(hash.to_owned(), stage)) else {
        return false;
    };
    if let Some(b) = undeclared(host, &file.bindings) {
        REFUSED.fetch_add(1, Relaxed);
        tracing::warn!(
            hash,
            stage,
            file = %file.path.display(),
            "shader replacement refused: it binds {b}, which the host does not declare for this program; \
             the translation is used"
        );
        return false;
    }
    host.dxil = file.bytes.clone();
    REPLACED.fetch_add(1, Relaxed);
    tracing::info!(hash, stage, file = %file.path.display(), size = file.bytes.len(), "shader replaced");
    true
}

/// Replacements used and refused since the start.
#[allow(dead_code)]
pub(crate) fn counts() -> [u64; 2] {
    [REPLACED.load(Relaxed), REFUSED.load(Relaxed)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_say_hash_and_stage() {
        assert_eq!(key("0123456789abcdef.pixel.dxil").map(|k| (k.1, k.2)), Some(("pixel", ShaderKind::Pixel)));
        assert_eq!(key("0123456789abcdef.compute.dxil").map(|k| k.1), Some("compute"));
        assert!(key("0123456789ABCDEF.pixel.dxil").is_none());
        assert!(key("0123456789abcde.pixel.dxil").is_none());
        assert!(key("0123456789abcdef.hull.dxil").is_none());
        assert!(key("0123456789abcdef.pixel.hlsl").is_none());
    }

    #[test]
    fn only_what_the_host_declares_binds() {
        let host = HostShader {
            stage: victory_shader::HwStage::Ps,
            dxil: Vec::new(),
            user_data: vec![victory_shader::emit::UserData {
                index: 0,
                slot: 0,
                root: victory_shader::RootType::Constants,
                dword: 0,
            }],
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: vec![3],
            root_srvs: vec![5],
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
        };
        let b = |kind, space, lower, upper| Binding { kind, space, lower, upper };
        assert!(undeclared(&host, &[b(2, USER_DATA_SPACE, 0, 0), b(2, ROOT_CBV_SPACE, 3, 3), b(4, ROOT_CBV_SPACE, 5, 5)]).is_none());
        assert!(undeclared(&host, &[b(7, ROOT_CBV_SPACE, 0, 0)]).is_some());
        assert!(undeclared(&host, &[b(4, ROOT_CBV_SPACE, 5, 6)]).is_some());
        assert!(undeclared(&host, &[b(1, SAMPLER_SPACE, 0, 0)]).is_some());
    }
}
