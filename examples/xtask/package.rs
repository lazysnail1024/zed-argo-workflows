use crate::{toml_min, zip_store};
pub use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
pub use std::collections::{BTreeMap, BTreeSet, HashMap};
pub use std::fs;
use std::io::Read;
use std::path::Component;
pub use std::path::{Path, PathBuf};
pub use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

pub type Res<T> = Result<T, String>;
pub const EXTENSION_ID: &str = "argo-workflows-lsp";
pub const SERVER_ID: &str = "argo-workflows-ls";
pub const NATIVE_OWNER: &str = "lazysnail1024";
pub const NATIVE_REPO: &str = "argo-workflows-lsp";
pub const NATIVE_GH: &str = "lazysnail1024/argo-workflows-lsp";
const MAX_META: usize = 32 * 1024 * 1024;
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub fn vs<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
pub fn win<'a>(w: &'a str, u: &'a str) -> &'a str {
    [u, w][cfg!(windows) as usize]
}
pub fn sha256_hex(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
pub fn rd(p: &Path) -> Res<Vec<u8>> {
    fs::read(p).map_err(err)
}
pub fn rd_s(p: &Path) -> Res<String> {
    fs::read_to_string(p).map_err(err)
}
pub fn rd_j(p: &Path) -> Res<Value> {
    serde_json::from_slice(&rd(p)?).map_err(err)
}
pub fn wr(p: &Path, d: impl AsRef<[u8]>) -> Res<()> {
    fs::write(p, d).map_err(err)
}
pub fn wr_j(p: &Path, v: &Value) -> Res<()> {
    wr(p, format!("{}\n", serde_json::to_string_pretty(v).unwrap()))
}
pub fn native_ver(root: &Path) -> Res<String> {
    Ok(rd_s(&root.join("native-server-version"))?.trim().into())
}
pub fn flag(a: &[String], n: &str) -> Res<Option<String>> {
    match a.iter().position(|x| x == n) {
        None => Ok(None),
        Some(i) => Ok(Some(opt!(a.get(i + 1) => "{n} requires a value").clone())),
    }
}
pub fn req(a: &[String], n: &str, ctx: &str) -> Res<String> {
    Ok(opt!(flag(a, n)? => "{ctx} needs {n}"))
}
pub fn dir_paths(dir: &Path) -> Res<Vec<PathBuf>> {
    let it = fs::read_dir(dir).map_err(err)?;
    let mut ps: Vec<_> = it.filter_map(|e| Some(e.ok()?.path())).collect();
    ps.sort();
    Ok(ps)
}
pub fn with_temp<T>(pfx: &str, f: impl FnOnce(&Path) -> Res<T>) -> Res<T> {
    let t = UNIX_EPOCH.elapsed().unwrap().as_nanos();
    let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("{pfx}{}-{t}-{n}", std::process::id()));
    fs::create_dir_all(&d).map_err(err)?;
    let r = f(&d);
    let _ = fs::remove_dir_all(&d);
    r
}
pub fn init_out(out: &Path) -> Res<PathBuf> {
    let p = std::env::current_dir().unwrap().join(out);
    ensure!(!p.exists() => "Output already exists: {}", p.display());
    fs::create_dir_all(&p).map_err(err)?;
    Ok(p)
}
pub fn copy_tree(src: &Path, dst: &Path, skip: &[&str]) -> Res<()> {
    fs::create_dir_all(dst).map_err(err)?;
    for p in dir_paths(src)? {
        let name = p.file_name().unwrap();
        if skip.contains(&name.to_string_lossy().as_ref()) {
            continue;
        }
        let (to, m) = (dst.join(name), fs::symlink_metadata(&p).map_err(err)?);
        if m.is_dir() {
            copy_tree(&p, &to, skip)?;
        } else if m.is_file() {
            fs::copy(&p, &to).map_err(err)?;
        }
    }
    Ok(())
}
pub fn set_exec(_p: &Path) -> Res<()> {
    #[cfg(unix)]
    fs::set_permissions(_p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(err)?;
    Ok(())
}
pub fn cmd_out(bin: &str, args: &[&str], dir: Option<&Path>) -> Res<Vec<u8>> {
    let mut c = Command::new(bin);
    c.args(args);
    let _ = dir.map(|d| c.current_dir(d));
    let out = ok!(c.output() => e => "{bin} {args:?} failed: {e}");
    ensure!(out.status.success() => "{bin} {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    Ok(out.stdout)
}
pub fn dl(url: &str, dest: &Path, lim: usize) -> Res<()> {
    let fl = "-fLsS --retry 3 --connect-timeout 15 --max-time 120 -H";
    let mut a: Vec<&str> = fl.split(' ').collect();
    a.push("User-Agent: zed-argo-workflows-xtask");
    a.extend([url, "-o", dest.to_str().unwrap()]);
    cmd_out(win("curl.exe", "curl"), &a, None)?;
    ensure!(lim == 0 || fs::metadata(dest).map_err(err)?.len() as usize <= lim => "Oversized download: {url}");
    Ok(())
}
pub fn chk_sha(dir: &Path, asset: &str) -> Res<String> {
    let act = sha256_hex(&rd(&dir.join(asset))?);
    let want = format!("{act}  {asset}");
    let hit = |l: &&str| l.split_once("  ").is_some_and(|(_, n)| n == asset);
    ensure!(rd_s(&dir.join("SHA256SUMS"))?.lines().filter(hit).eq([want.as_str()]) => "SHA256SUMS mismatch for {asset}");
    Ok(act)
}
pub fn dl_rel(repo: &str, ver: &str, dir: &Path, asset: &str, lims: [usize; 2]) -> Res<String> {
    let base = format!("https://github.com/{repo}/releases/download/v{ver}");
    for (n, l) in [("SHA256SUMS", lims[0]), (asset, lims[1])] {
        dl(&format!("{base}/{n}"), &dir.join(n), l)?;
    }
    chk_sha(dir, asset)
}
pub fn git(root: &Path, spec: &str) -> Res<String> {
    let mut a = vec!["-c", "commit.gpgsign=false"];
    a.extend(spec.split('|'));
    let out = cmd_out("git", &a, Some(root))?;
    Ok(String::from_utf8_lossy(&out).trim().into())
}
pub fn cargo_metadata_pkgs(root: &Path) -> Res<Vec<Value>> {
    let bin = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mf = root.join("Cargo.toml");
    let fl = "metadata --locked --offline --format-version=1 --filter-platform wasm32-wasip2 --manifest-path";
    let args: Vec<&str> = fl.split(' ').chain([mf.to_str().unwrap()]).collect();
    let meta: Value = ok!(serde_json::from_slice(&cmd_out(&bin, &args, Some(root))?) => e => "Invalid cargo metadata: {e}");
    let rid = opt!(meta["resolve"]["root"].as_str() => "Missing root package in cargo metadata");
    let arr = opt!(meta["packages"].as_array() => "Missing packages in cargo metadata");
    let mut pkgs: Vec<Value> = arr.iter().filter(|p| p["id"] != rid).cloned().collect();
    pkgs.sort_by(|a, b| (vs(a, "name"), vs(a, "version")).cmp(&(vs(b, "name"), vs(b, "version"))));
    Ok(pkgs)
}
pub fn rustc_sysroot(root: &Path) -> Res<PathBuf> {
    let bin = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let out = cmd_out(&bin, &["--print", "sysroot"], Some(root))?;
    Ok(PathBuf::from(String::from_utf8_lossy(&out).trim()))
}
pub fn read_bounded(path: &Path, lim: usize) -> Res<Vec<u8>> {
    let p = path.display();
    let m = ok!(fs::symlink_metadata(path) => "Expected a bounded regular file: {p}");
    ensure!(!m.file_type().is_symlink() && m.file_type().is_file() && m.len() as usize <= lim => "Expected a bounded regular file: {p}");
    let mut buf = Vec::new();
    let f = ok!(fs::File::open(path) => "Expected a bounded regular file: {p}");
    ok!(f.take((lim + 1) as u64).read_to_end(&mut buf) => e => "Failed reading {p}: {e}");
    ensure!(buf.len() <= lim => "File exceeds its size limit: {p}");
    Ok(buf)
}
fn rbm(p: &Path) -> Res<Vec<u8>> {
    read_bounded(p, MAX_META)
}
fn r_utf8(root: &Path, rel: &str) -> Res<String> {
    Ok(ok!(String::from_utf8(rbm(&root.join(rel))?) => "{rel} is not UTF-8"))
}
fn is_valid_version(v: &str) -> bool {
    let dig = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let dec = |s: &str| !s.is_empty() && dig(s) && (s == "0" || !s.starts_with('0'));
    let ok_t = |t: &str| matches!(t, "alpha" | "beta" | "rc");
    let ok_p = |p: &str| p.split_once('.').is_some_and(|(t, n)| ok_t(t) && dec(n));
    let (c, pre) = v.split_once('-').map_or((v, None), |(c, p)| (c, Some(p)));
    c.split('.').count() == 3 && c.split('.').all(dec) && pre.is_none_or(ok_p)
}
pub fn identity(root: &Path, tag: Option<&str>) -> Res<(Value, Value, String, String)> {
    let cargo = toml_min::parse(&r_utf8(root, "Cargo.toml")?)?;
    let man = toml_min::parse(&r_utf8(root, "extension.toml")?)?;
    let ver =
        opt!(man["version"].as_str() => "Missing adapter version in extension.toml").to_owned();
    let nat = r_utf8(root, "native-server-version")?.trim().to_string();
    ensure!(is_valid_version(&ver) && is_valid_version(&nat) => "Invalid adapter or native release version");
    ensure!(cargo["package"]["version"] == ver => "Adapter Cargo and extension versions must match");
    ensure!(man["id"] == EXTENSION_ID && man["schema_version"] == 1 => "Unexpected extension ID or manifest schema version");
    let srvs = opt!(man["language_servers"].as_object() => "Unexpected language server ID");
    ensure!(srvs.len() == 1 && srvs.contains_key(SERVER_ID) => "Unexpected language server ID");
    ensure!(srvs[SERVER_ID]["languages"] == json!(["YAML", "Helm"]) && srvs[SERVER_ID]["language_ids"] == json!({"YAML":"yaml","Helm":"helm"}) => "YAML and Helm language IDs must match the native LSP protocol");
    let repo = vs(&man, "repository");
    let ok_b = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-');
    let seg = |p: &str| !p.is_empty() && p.bytes().all(ok_b);
    ensure!(repo.strip_prefix("https://github.com/").and_then(|r| r.trim_end_matches('/').split_once('/')).is_some_and(|(a, b)| seg(a) && seg(b) && cargo["package"]["repository"] == repo) => "Adapter repository must match its Cargo package");
    let caps = opt!(man["capabilities"].as_array() => "Required Zed process or download capability is missing");
    ensure!(caps.contains(&json!({"kind":"process:exec","command":"*","args":["version","--json"]})) && caps.contains(&json!({"kind":"download_file","host":"github.com","path":[NATIVE_OWNER,NATIVE_REPO,"releases","download","**"]})) => "Required Zed process or download capability is missing");
    ensure!(tag.is_none_or(|t| t == format!("v{ver}")) => "Release tag must match v plus the adapter version");
    Ok((cargo, man, ver, nat))
}
fn wasm_identity(data: &[u8]) -> Res<(String, Vec<String>)> {
    ensure!(data.len() > 8 && &data[..8] == b"\0asm\x0d\0\x01\0" => "Expected a wasm32-wasip2 component");
    fn leb(v: &[u8], mut i: usize) -> Res<(usize, usize)> {
        let mut r = 0usize;
        for sh in (0..35).step_by(7) {
            let b = *opt!(v.get(i) => "Truncated WASM length");
            ensure!(sh != 28 || b < 16 => "Overflowing WASM length");
            (r, i) = (r | (((b & 127) as usize) << sh), i + 1);
            if b < 128 {
                return Ok((r, i));
            }
        }
        Err("Invalid WASM length".into())
    }
    fn walk<'a>(v: &'a [u8], d: usize, out: &mut [Vec<&'a [u8]>; 2]) -> Res<()> {
        ensure!(d <= 16 => "Excessive nested WASM components");
        ensure!(v.len() >= 8 && &v[..4] == b"\0asm" && matches!(&v[4..8], b"\x01\0\0\0" | b"\x0d\0\x01\0") => "Invalid nested WASM header");
        let is_c = &v[4..8] == b"\x0d\0\x01\0";
        let (max_s, mut pos) = ([13, 11][is_c as usize], 8);
        while pos < v.len() {
            let (sec, (sz, nxt)) = (v[pos], leb(v, pos + 1)?);
            let end = opt!(nxt.checked_add(sz) => "Invalid WASM section");
            ensure!(end <= v.len() && sec <= max_s => "Invalid WASM section");
            let pay = &v[nxt..end];
            if sec == 0 {
                let (nl, st) = leb(pay, 0)?;
                let ne = opt!(st.checked_add(nl) => "Invalid WASM custom section");
                ensure!(ne <= pay.len() => "Invalid WASM custom section");
                match ok!(std::str::from_utf8(&pay[st..ne]) => "Invalid WASM custom section name") {
                    "zed:api-version" => out[0].push(&pay[ne..]),
                    "argo:release" => out[1].push(&pay[ne..]),
                    _ => {}
                }
            } else if is_c && matches!(sec, 1 | 4) {
                walk(pay, d + 1, out)?;
            }
            pos = end;
        }
        Ok(())
    }
    let mut out = [vec![], vec![]];
    walk(data, 0, &mut out)?;
    ensure!(out[0].len() == 1 && out[1].len() == 1 => "Missing or duplicate Zed API or release metadata section");
    let v = out[0][0];
    ensure!(v.len() == 6 => "Invalid Zed API version section");
    let u = |i| u16::from_be_bytes([v[i], v[i + 1]]);
    let txt = ok!(std::str::from_utf8(out[1][0]) => "Invalid adapter release metadata");
    let rel: Vec<String> = txt.lines().map(str::to_owned).collect();
    ensure!(rel.len() == 3 => "Invalid adapter release metadata");
    Ok((format!("{}.{}.{}", u(0), u(2), u(4)), rel))
}
fn dependency_notices(root: &Path) -> Res<BTreeMap<String, Vec<u8>>> {
    let upstream: Value = ok!(serde_json::from_slice(&rbm(&root.join("licenses/upstream.json"))?) => e => "Invalid licenses/upstream.json: {e}");
    let (mut files, mut pkgs) = (BTreeMap::new(), Vec::new());
    let lpfxs = "LICENSE LICENCE NOTICE COPYING COPYRIGHT PATENTS";
    for pkg in cargo_metadata_pkgs(root)? {
        let name = opt!(pkg["name"].as_str() => "Package missing name");
        let ver = opt!(pkg["version"].as_str() => "Package missing version");
        let dir = opt!(Path::new(vs(&pkg, "manifest_path")).parent() => "Invalid manifest_path");
        let mut found = BTreeMap::new();
        for p in dir_paths(dir)?.into_iter().filter(|p| p.is_file()) {
            let n = p.file_name().unwrap().to_string_lossy();
            let u = n.to_ascii_uppercase();
            if lpfxs.split(' ').any(|x| u.starts_with(x)) {
                found.insert(n.into(), rbm(&p)?);
            }
        }
        if let Some(lf) = pkg["license_file"].as_str() {
            let p = dir.join(lf);
            let f = opt!(p.file_name() => "Invalid license_file");
            found.insert(f.to_string_lossy().into(), rbm(&p)?);
        }
        let key = format!("{name}-{ver}");
        let origin = if found.is_empty() {
            let pin = opt!(upstream.get(&key) => "Missing original license text for {name}");
            let vcs: Value = ok!(serde_json::from_slice(&rbm(&dir.join(".cargo_vcs_info.json"))?) => e => "Invalid .cargo_vcs_info.json: {e}");
            ensure!(pin.get("repository") == pkg.get("repository") && pin.get("commit") == vcs.get("git").and_then(|g| g.get("sha1")) && pin.get("pathInVcs") == vcs.get("path_in_vcs") => "Upstream license source differs from the locked crate");
            let fobj = opt!(pin["files"].as_object() => "Upstream license inventory is empty");
            for (n, src) in fobj {
                let rel = Path::new(opt!(src["path"].as_str() => "Unsafe upstream license path"));
                ensure!(rel.starts_with("licenses/upstream") && rel.components().count() >= 3 && rel.components().all(|c| matches!(c, Component::Normal(_))) => "Unsafe upstream license path");
                let val = rbm(&root.join(rel))?;
                ensure!(src["sha256"] == sha256_hex(&val).as_str() => "Pinned upstream license checksum mismatch");
                found.insert(n.clone(), val);
            }
            ensure!(!found.is_empty() => "Upstream license inventory is empty");
            let mut obj = pin.clone();
            obj["kind"] = "upstream".into();
            obj
        } else {
            json!({"kind": "crate"})
        };
        let mut digs = Map::new();
        for (n, v) in found {
            digs.insert(n.clone(), sha256_hex(&v).into());
            files.insert(format!("licenses/{key}/{n}"), v);
        }
        pkgs.push(json!({"files":Value::Object(digs),"license":pkg["license"],"name":name,"source":origin,"version":ver}));
    }
    let legal = rustc_sysroot(root)?.join("share/doc/rust");
    for (sub, pfx, suf) in [("", "COPYRIGHT", ".html"), ("licenses", "", ".txt")] {
        for p in dir_paths(&legal.join(sub)).unwrap_or_default() {
            let n = p.file_name().unwrap().to_string_lossy();
            if n.starts_with(pfx) && n.ends_with(suf) {
                files.insert(format!("licenses/rust/{n}"), rbm(&p)?);
            }
        }
    }
    ensure!(["Apache-2.0.txt", "MIT.txt", "COPYRIGHT-library.html"].iter().all(|r| files.contains_key(&format!("licenses/rust/{r}"))) => "Rust standard library license text is missing");
    let tp = format!("{}\n", serde_json::to_string_pretty(&pkgs).unwrap());
    files.insert("licenses/THIRD_PARTY.json".into(), tp.into_bytes());
    Ok(files)
}
pub fn run_cli(root: &Path, a: &[String]) -> Res<String> {
    let w = req(a, "--wasm", "Packaging")?;
    let o = req(a, "--output", "Packaging")?;
    let (commit, tag) = (req(a, "--source-commit", "Packaging")?, flag(a, "--tag")?);
    let out = Path::new(&o);
    let clean = || -> Res<()> {
        let head = git(root, "rev-parse|HEAD").ok();
        let st = git(root, "status|--porcelain|--untracked-files=all|--|.").ok();
        ensure!(head.as_deref() == Some(commit.as_str()) && st.is_some_and(|s| s.is_empty()) && commit.len() == 40 && commit.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) => "Adapter release requires the exact clean committed source");
        Ok(())
    };
    let (cargo, man, ver, nat) = identity(root, tag.as_deref())?;
    clean()?;
    let data = read_bounded(Path::new(&w), 16 * 1024 * 1024)?;
    let (api, rel) = wasm_identity(&data)?;
    let dep = &cargo["dependencies"]["zed_extension_api"];
    let exp = opt!(dep.as_str().or_else(|| dep["version"].as_str()) => "Invalid zed_extension_api dependency");
    ensure!(exp.starts_with('=') && api == &exp[1..] => "WASM API version differs from the pinned dependency");
    ensure!(rel == [EXTENSION_ID, ver.as_str(), nat.as_str()] => "WASM release metadata differs from the extension ID, version, or native pin");
    ensure!(fs::symlink_metadata(out).is_err() => "Output must not already exist");
    let mut mtext = r_utf8(root, "extension.toml")?;
    match man.get("lib") {
        Some(lib) => {
            ensure!(lib == &json!({"kind":"Rust","version":api}) => "Extension library declaration differs from the compiled WASM API")
        }
        None => mtext.push_str(&format!("\n[lib]\nkind = \"Rust\"\nversion = \"{api}\"\n")),
    }
    let mut files = BTreeMap::new();
    files.insert("extension.toml".into(), mtext.into_bytes());
    files.insert("extension.wasm".into(), data);
    files.insert("LICENSE".into(), rbm(&root.join("LICENSE"))?);
    let snips = opt!(man["snippets"].as_array().filter(|a| !a.is_empty()) => "Adapter manifest has no snippet resources");
    for item in snips {
        let n = opt!(item.as_str() => "Unsafe or duplicate adapter resource path");
        ensure!(n.starts_with("snippets/") && n.ends_with(".json") && !files.contains_key(n) && !n.starts_with('/') && !n.contains("..") && !n.contains(['\\', ':']) && !n.contains("//") => "Unsafe or duplicate adapter resource path");
        let val = rbm(&root.join(n))?;
        ensure!(serde_json::from_slice::<Value>(&val).is_ok_and(|v| v.is_object()) => "Snippet resource must be a JSON object");
        files.insert(n.into(), val);
    }
    files.extend(dependency_notices(root)?);
    let (mut hashes, mut pfx) = (Map::new(), BTreeMap::new());
    for (k, v) in &files {
        hashes.insert(k.clone(), sha256_hex(v).into());
        pfx.insert(format!("{EXTENSION_ID}/{k}"), v.clone());
    }
    let mut rec = json!({"apiVersion":api,"editorAcceptance":"not-executed","extensionId":EXTENSION_ID,"files":Value::Object(hashes),"kind":"zed-adapter","nativeServerVersion":nat,"schemaVersion":1,"sourceCommit":commit,"target":"wasm32-wasip2","version":ver});
    let enc = format!("{}\n", serde_json::to_string_pretty(&rec).unwrap()).into_bytes();
    pfx.insert(format!("{EXTENSION_ID}/MANIFEST.json"), enc.clone());
    let pkg = opt!(cargo["package"]["name"].as_str() => "Missing package.name in Cargo.toml");
    let zip_name = format!("{pkg}-{ver}.zip");
    let zip = zip_store::write_deterministic(&pfx)?;
    let parent = opt!(out.parent() => "Invalid output path");
    let t = UNIX_EPOCH.elapsed().unwrap().as_nanos();
    let stage = parent.join(format!(".zed-package-{}-{t}", std::process::id()));
    fs::create_dir_all(&stage).map_err(err)?;
    let res = (|| {
        let mut pair = [(zip_name.as_str(), &zip), ("zed-adapter.json", &enc)];
        pair.sort_by_key(|x| x.0);
        let mut stxt = String::new();
        for (k, v) in pair {
            wr(&stage.join(k), v)?;
            stxt += &format!("{}  {k}\n", sha256_hex(v));
        }
        wr(&stage.join("SHA256SUMS"), stxt)?;
        clean()?;
        ok!(fs::rename(&stage, out) => e => "Failed activating output: {e}");
        rec["archive"] = out.join(&zip_name).to_string_lossy().into_owned().into();
        Ok(rec.to_string())
    })();
    let _ = fs::remove_dir_all(&stage);
    res
}
