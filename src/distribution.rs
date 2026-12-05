//! Pinned, checksum-verified downloads in the extension's private work directory.
//! The host boundary is injected so acceptance tests exercise this exact installer.
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

type Res<T> = Result<T, String>;
pub const MAX_BINARY: u64 = 128 * 1024 * 1024;
pub const MAX_CHECKSUMS: u64 = 64 * 1024;
const REPO: &str = "https://github.com/lazysnail1024/argo-workflows-lsp";
const COMPLETE: &str = ".complete";
static ATTEMPT: AtomicU64 = AtomicU64::new(0);

macro_rules! ensure {
    ($c:expr => $f:literal $($t:tt)*) => { if !$c { return Err(format!($f $($t)*)); } };
    ($c:expr => $m:expr) => { if !$c { return Err($m.into()); } };
}
macro_rules! ok {
    ($e:expr => $v:ident => $($t:tt)+) => { match $e { Ok(v) => v, Err($v) => return Err(format!($($t)+)) } };
    ($e:expr => $f:literal $($t:tt)*) => { match $e { Ok(v) => v, Err(_) => return Err(format!($f $($t)*)) } };
}
macro_rules! opt {
    ($e:expr => $f:literal $($t:tt)*) => { match $e { Some(v) => v, None => return Err(format!($f $($t)*)) } };
    ($e:expr => $m:expr) => { match $e { Some(v) => v, None => return Err($m.into()) } };
}
pub(crate) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub fn server_version() -> &'static str {
    include_str!("../native-server-version").trim()
}
fn valid_release_version(v: &str) -> bool {
    let dig = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let num = |s: &str| !s.is_empty() && dig(s) && (s == "0" || !s.starts_with('0'));
    let ok_b = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    let ok_p = |s: &str| !s.is_empty() && s.bytes().all(ok_b) && (!dig(s) || num(s));
    let (core, pre) = v.split_once('-').map_or((v, None), |(c, p)| (c, Some(p)));
    let ok_c = core.split('.').count() == 3 && core.split('.').all(num);
    ok_c && pre.is_none_or(|p| p.split('.').all(ok_p))
}
pub trait Host {
    fn which(&mut self) -> Option<String> {
        None
    }
    fn fetch(&mut self, url: &str, dest: &Path, limit: u64) -> Res<()>;
    fn make_executable(&mut self, path: &Path) -> Res<()>;
    fn identity(&mut self, path: &Path) -> Res<Vec<u8>>;
}
pub fn asset_name(ver: &str, plat: &str) -> Res<String> {
    let ps = "linux-amd64 linux-arm64 darwin-amd64 darwin-arm64 windows-amd64";
    ensure!(ps.split(' ').any(|p| p == plat) => "Unsupported server platform {plat}; configure settings.serverPath for a compatible native build");
    ensure!(valid_release_version(ver) => "Invalid pinned release version");
    let ext = ["", ".exe"][plat.starts_with("win") as usize];
    Ok(format!("argo-workflows-ls-{ver}-{plat}{ext}"))
}
fn inspect(path: &Path, dir: bool, lim: u64) -> Res<bool> {
    let p = path.display();
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("Cannot inspect server cache {p}: {e}")),
    };
    let ft = m.file_type();
    ensure!(!dir || ft.is_dir() => "Server cache must be a regular directory: {p}");
    ensure!(dir || ft.is_file() => "Server cache entry must be a regular file: {p}");
    Ok(dir || (m.len() > 0 && m.len() <= lim))
}
fn directory(path: &Path) -> Res<()> {
    let p = path.display();
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists && inspect(path, true, 0)? => Ok(()),
        Err(e) => Err(format!("Cannot create server cache {p}: {e}")),
    }
}
pub fn checksum(m: &[u8], asset: &str) -> Res<String> {
    ensure!(m.len() as u64 <= MAX_CHECKSUMS => "Release checksum manifest exceeds its size limit");
    let text = ok!(std::str::from_utf8(m) => "Release checksum manifest is not UTF-8");
    let mut found = None;
    for line in text.lines() {
        let (hex, name) = opt!(line.split_once("  ") => "Malformed SHA256SUMS entry");
        let ok_h = hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        ensure!(ok_h && !name.is_empty() && !name.contains(['/', '\\']) && !name.bytes().any(|b| b.is_ascii_whitespace()) => "Malformed SHA256SUMS digest or asset name");
        ensure!(name != asset || found.replace(hex.to_owned()).is_none() => "Duplicate SHA256SUMS entry for {asset}");
    }
    Ok(opt!(found => "Release checksum missing for {asset}"))
}
pub fn digest(path: &Path) -> Res<String> {
    let mut f = ok!(File::open(path) => e => "Cannot read server binary: {e}");
    let (mut h, mut buf, mut tot) = (Sha256::new(), [0_u8; 64 * 1024], 0_u64);
    loop {
        let n = ok!(f.read(&mut buf) => e => "Cannot hash server binary: {e}");
        if n == 0 {
            return Ok(format!("{:x}", h.finalize()));
        }
        tot += n as u64;
        ensure!(tot <= MAX_BINARY => "Server binary exceeds its size limit");
        h.update(&buf[..n]);
    }
}
fn nonce() -> Res<String> {
    let d = UNIX_EPOCH.elapsed().map_err(err)?;
    let n = ATTEMPT.fetch_add(1, Ordering::Relaxed);
    Ok(format!("{}-{n}", d.as_nanos()))
}
fn generation(root: &Path, slot: &str, mut next: impl FnMut() -> Res<String>) -> Res<PathBuf> {
    for _ in 0..8 {
        let path = root.join(format!("{slot}.gen2-{}", next()?));
        let p = path.display();
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Cannot create server generation {p}: {e}")),
        }
    }
    Err("Cannot allocate a server generation after repeated collisions".into())
}
fn cached<H: Host>(root: &Path, slot: &str, a: &str, v: &str, h: &mut H) -> Res<Option<PathBuf>> {
    let (old_pfx, pfx) = (format!("{slot}.gen-"), format!("{slot}.gen2-"));
    let mut gens = Vec::new();
    for entry in fs::read_dir(root).map_err(err)? {
        let entry = entry.map_err(err)?;
        let raw = entry.file_name();
        let Some(n) = raw.to_str() else { continue };
        let m = n.starts_with(&pfx) && n.len() > pfx.len();
        if m || (n.starts_with(&old_pfx) && n.len() > old_pfx.len()) {
            gens.push((entry.path(), m));
        }
    }
    gens.sort();
    for (dir, m) in std::iter::once((root.join(slot), false)).chain(gens) {
        if !inspect(&dir, true, 0)? || (m && !inspect(&dir.join(COMPLETE), true, 0)?) {
            continue;
        }
        let (sums, bin) = (dir.join("SHA256SUMS"), dir.join(a));
        if !inspect(&sums, false, MAX_CHECKSUMS)? || !inspect(&bin, false, MAX_BINARY)? {
            continue;
        }
        let Ok(exp) = checksum(&fs::read(&sums).map_err(err)?, a) else {
            continue;
        };
        if digest(&bin)? != exp {
            continue;
        }
        let id = h.make_executable(&bin).and_then(|()| h.identity(&bin));
        let r = id.and_then(|b| crate::identity::validate(&b, Some(v)));
        ok!(r => e => "Cannot validate cached server {}: {e}. Stop the language server and remove this version directory before retrying installation, or configure settings.serverPath.", dir.display());
        return Ok(Some(bin));
    }
    Ok(None)
}
fn stage_install<H: Host>(stage: &Path, asset: &str, ver: &str, host: &mut H) -> Res<PathBuf> {
    let base = format!("{REPO}/releases/download/v{ver}");
    let (sums, surl) = (stage.join("SHA256SUMS"), format!("{base}/SHA256SUMS"));
    ok!(host.fetch(&surl, &sums, MAX_CHECKSUMS) => e => "Cannot download checksum manifest from {surl}: {e}");
    ensure!(inspect(&sums, false, MAX_CHECKSUMS)? => "Missing or oversized release checksum manifest");
    let exp = checksum(&fs::read(&sums).map_err(err)?, asset)?;
    let (bin, burl) = (stage.join(asset), format!("{base}/{asset}"));
    ok!(host.fetch(&burl, &bin, MAX_BINARY) => e => "Cannot download native server from {burl}: {e}");
    ensure!(inspect(&bin, false, MAX_BINARY)? && digest(&bin)? == exp => "SHA-256 mismatch for {asset}; refusing to execute downloaded bytes");
    host.make_executable(&bin)?;
    crate::identity::validate(&host.identity(&bin)?, Some(ver))?;
    ok!(fs::create_dir(stage.join(COMPLETE)) => e => "Cannot publish verified server cache {}: {e}", stage.display());
    Ok(bin)
}
pub fn install<H: Host>(root: &Path, plat: &str, ver: &str, host: &mut H) -> Res<PathBuf> {
    let asset = asset_name(ver, plat)?;
    directory(root)?;
    let slot = format!("v{ver}-{plat}");
    if let Some(bin) = cached(root, &slot, &asset, ver, host)? {
        return Ok(bin);
    }
    let stage = generation(root, &slot, nonce)?;
    let res = stage_install(&stage, &asset, ver, host).map_err(|e| {
        let clean = (|| -> Res<()> {
            if stage.try_exists().map_err(err)? {
                ensure!(fs::symlink_metadata(&stage).map_err(err)?.file_type().is_dir() => "Refusing to remove non-directory cache entry {}", stage.display());
                ok!(fs::remove_dir_all(&stage) => c => "Cannot clean temporary cache {}: {c}", stage.display());
            }
            Ok(())
        })();
        match clean {
            Ok(()) => e,
            Err(c) => format!("{e}; {c}; incomplete cache cleanup deferred"),
        }
    });
    res.map_err(|e| format!("Cannot install Workflows server v{ver} for {plat}: {e}. Check network access and release assets, or configure lsp.argo-workflows-ls.settings.serverPath for an offline installation. Existing versions are retained; no older release is selected automatically."))
}
pub fn resolve<H: Host>(
    root: &Path,
    plat: Option<&str>,
    win: bool,
    cfg: Option<&serde_json::Value>,
    host: &mut H,
) -> Res<PathBuf> {
    let exp = cfg.and_then(|v| v.get("serverPath"));
    let path = match exp {
        Some(v) => Some(opt!(v.as_str().filter(|s| !s.is_empty()) => "settings.serverPath must be an absolute path string").into()),
        None => host.which(),
    };
    if let Some(p) = path {
        let b = p.as_bytes();
        ensure!(if win { p.starts_with("\\\\") || p.starts_with("//") || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b"\\/".contains(&b[2])) } else { p.starts_with('/') } => "Server executable path must be absolute");
        let path = PathBuf::from(p);
        let d =
            ["PATH executable argo-workflows-ls", "settings.serverPath"][exp.is_some() as usize];
        let id = ok!(host.identity(&path) => e => "Cannot run {d} {path:?}: {e}. Correct the executable path or remove the override/PATH entry to use the managed release.");
        ok!(crate::identity::validate(&id, None) => e => "Invalid {d} {path:?}: {e}. Correct the executable or remove it to use the managed release.");
        return Ok(path);
    }
    let plat = opt!(plat => "No published server for this platform; configure settings.serverPath");
    install(root, plat, server_version(), host)
}
#[cfg(test)]
mod tests;
#[cfg(not(test))]
pub struct ZedHost<'a>(pub &'a zed_extension_api::Worktree);
#[cfg(not(test))]
impl Host for ZedHost<'_> {
    fn which(&mut self) -> Option<String> {
        self.0.which("argo-workflows-ls")
    }
    fn fetch(&mut self, url: &str, dest: &Path, limit: u64) -> Res<()> {
        let s = opt!(dest.to_str() => "Server path is not UTF-8");
        let k = zed_extension_api::DownloadedFileType::Uncompressed;
        zed_extension_api::download_file(url, s, k)?;
        ensure!(inspect(dest, false, limit)? => "Missing, empty, or oversized download (limit {limit} bytes)");
        Ok(())
    }
    fn make_executable(&mut self, path: &Path) -> Res<()> {
        zed_extension_api::make_file_executable(opt!(path.to_str() => "Server path is not UTF-8"))
    }
    fn identity(&mut self, path: &Path) -> Res<Vec<u8>> {
        let mut abs = path.to_path_buf();
        if path.starts_with("servers") {
            abs = std::env::current_dir().map_err(err)?.join(path);
        }
        let s = opt!(abs.to_str() => "Server path is not UTF-8");
        let cmd = zed_extension_api::process::Command::new(s);
        let out = cmd.args(["version", "--json"]).output()?;
        ensure!(out.status == Some(0) => "Server identity command failed");
        Ok(out.stdout)
    }
}
