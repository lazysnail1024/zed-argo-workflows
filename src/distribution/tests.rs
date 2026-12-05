use super::*;
use serde_json::{json, Value};
#[cfg(target_os = "wasi")]
mod runtime;

const V: &str = "0.0.1-alpha.1";
const LIN: &str = "linux-amd64";
const WIN: &str = "windows-amd64";
const PLATS: &str = "linux-amd64 linux-arm64 darwin-amd64 darwin-arm64 windows-amd64";
const BYTES: &[u8] = b"test executable bytes";

macro_rules! chk {
    ($e:expr => $p:expr) => {{ let e = $e; for p in $p.split('|') { assert!(e.contains(p), "missing {p:?}: {e}"); } }};
    ($($c:expr);+ $(;)?) => { $(assert!($c);)+ };
}
fn id_json(v: &str) -> Value {
    json!({"product":"argo-workflows","adapterContractVersion":1,"analysisReady":true,"configSchemaVersions":[1],"reportSchemaVersions":[1],"toolkitVersion":"0.2.3","catalogHash":"fixture","dirty":false,"buildMode":"release","serverVersion":v,"sourceCommit":"a".repeat(40)})
}
#[derive(Default)]
struct T {
    tmp: Option<PathBuf>,
    root: PathBuf,
    sums: Option<Vec<u8>>,
    id: Value,
    fail: Option<&'static str>,
    dl_err: Option<(String, String)>,
    ev: Vec<String>,
    path_bin: Option<String>,
    lookups: usize,
    saved: Option<PathBuf>,
    on_probe: Option<Box<dyn FnMut(&Path, &mut Option<PathBuf>) -> Res<()>>>,
}
impl T {
    fn new(v: &str) -> Self {
        let d = std::env::temp_dir().join(format!("wf-inst-test-{}", nonce().unwrap()));
        dir(&d);
        let mut t = Self::at(v, d.join("servers"));
        t.tmp = Some(d);
        t
    }
    fn at(v: &str, root: PathBuf) -> Self {
        let mut t = Self::default();
        (t.root, t.id) = (root, id_json(v));
        t
    }
    fn new_ok() -> (Self, PathBuf) {
        let mut t = Self::new(V);
        let p = t.ok();
        (t, p)
    }
    fn cnt(&self) -> [usize; 3] {
        let f = |p| self.ev.iter().filter(|e| e.starts_with(p)).count();
        [f("fetch:"), f("chmod:"), f("probe:")]
    }
    fn n(&self) -> usize {
        fs::read_dir(&self.root).unwrap().count()
    }
    fn go(&mut self, p: &str, v: &str) -> Res<PathBuf> {
        let r = self.root.clone();
        install(&r, p, v, self)
    }
    fn ok(&mut self) -> PathBuf {
        self.go(LIN, V).unwrap()
    }
    fn err(&mut self) -> String {
        self.go(LIN, V).unwrap_err()
    }
    fn off(&mut self) {
        (self.fail, self.ev) = (Some("offline"), vec![]);
    }
    fn res(&mut self, p: Option<&str>, w: bool, cfg: Option<&Value>) -> Res<PathBuf> {
        let r = self.root.clone();
        resolve(&r, p, w, cfg, self)
    }
    fn probe(&mut self, f: impl FnMut(&Path, &mut Option<PathBuf>) -> Res<()> + 'static) {
        self.on_probe = Some(Box::new(f));
    }
}
impl Drop for T {
    fn drop(&mut self) {
        let _ = self.tmp.as_ref().map(fs::remove_dir_all);
    }
}
impl Host for T {
    fn which(&mut self) -> Option<String> {
        self.lookups += 1;
        self.path_bin.clone()
    }
    fn fetch(&mut self, url: &str, dest: &Path, _: u64) -> Res<()> {
        self.ev.push(format!("fetch:{url}"));
        ensure!(self.dl_err.as_ref().is_none_or(|(u, _)| u != url) => self.dl_err.as_ref().unwrap().1.clone());
        ensure!(self.fail != Some("offline") => "network unavailable");
        let data = [BYTES, &[]][(self.fail == Some("empty")) as usize];
        if url.ends_with("/SHA256SUMS") {
            let v = self.id["serverVersion"].as_str().unwrap();
            let d = format!("{:x}", Sha256::digest(data));
            let mut s = String::new();
            for p in PLATS.split(' ') {
                s += &format!("{d}  {}\n", asset_name(v, p).unwrap());
            }
            wr(dest, self.sums.as_deref().unwrap_or(s.as_bytes()));
        } else {
            wr(dest, data);
            if self.fail == Some("oversized") {
                let f = fs::OpenOptions::new().write(true).open(dest).unwrap();
                f.set_len(MAX_BINARY + 1).unwrap();
            }
            ensure!(self.fail != Some("interrupted") => "connection interrupted after partial file");
        }
        Ok(())
    }
    fn make_executable(&mut self, p: &Path) -> Res<()> {
        self.ev.push(format!("chmod:{}", p.display()));
        ensure!(self.fail != Some("permissions") => "permission denied");
        Ok(())
    }
    fn identity(&mut self, p: &Path) -> Res<Vec<u8>> {
        self.ev.push(format!("probe:{}", p.display()));
        ensure!(self.fail != Some("identity") => "execution failed");
        if let Some(f) = &mut self.on_probe {
            f(p, &mut self.saved)?;
        }
        Ok(serde_json::to_vec(&self.id).unwrap())
    }
}
fn off_run(root: &Path) -> (Res<PathBuf>, [usize; 3]) {
    let mut h = T::at(V, root.to_path_buf());
    h.fail = Some("offline");
    (h.go(LIN, V), h.cnt())
}
fn fixture(d: &Path, plat: &str) -> PathBuf {
    dir(d);
    let a = asset_name(V, plat).unwrap();
    let ln = format!("{:x}  {a}\n", Sha256::digest(BYTES));
    wr(&d.join("SHA256SUMS"), ln.as_bytes());
    wr(&d.join(&a), BYTES);
    d.join(a)
}
fn dir(p: &Path) {
    fs::create_dir(p).unwrap();
}
fn rd(p: &Path) -> Vec<u8> {
    fs::read(p).unwrap()
}
fn wr(p: &Path, b: &[u8]) {
    fs::write(p, b).unwrap();
}
fn done(p: &Path) -> PathBuf {
    p.with_file_name(COMPLETE)
}
#[test]
fn pinned_versions_platforms_and_cache_reuse() {
    let pin = include_str!("../../native-server-version").trim();
    let mut t = T::new(pin);
    let tail = format!("/v{pin}/argo-workflows-ls-{pin}-{LIN}");
    chk!(server_version() == pin; rd(&t.res(Some(LIN), false, None).unwrap()) == BYTES; t.ev.iter().any(|e| e.ends_with(&tail)));
    for v in "0.0.1 0.0.1-alpha.1 1.2.3-rc.0 2.0.0-beta-test.2".split(' ') {
        let mut t = T::new(v);
        chk!(rd(&t.go(LIN, v).unwrap()) == BYTES; t.ev[0].ends_with(&format!("/v{v}/SHA256SUMS")));
    }
    let bad = "../0.1.0 0.1.0/other latest v0.1.0 0.1 00.1.0 0.1.0-alpha..1 0.1.0-alpha.01 0.1.0- 0.1.0+build.1 0.1.0-alpha/1";
    for b in bad.split(' ').chain(["0.1.0\n"]) {
        let mut t = T::new(b);
        chk!(t.go(LIN, b).is_err(); t.ev.is_empty(); !t.root.exists());
    }
    let mut t = T::new(V);
    for plat in PLATS.split(' ') {
        let (p, exp) = (t.go(plat, V).unwrap(), asset_name(V, plat).unwrap());
        chk!(p.file_name().unwrap() == exp.as_str(); p.extension().is_some_and(|e| e == "exe") == (plat == WIN); rd(&p) == BYTES; t.ev.last() == Some(&format!("probe:{}", p.display())));
    }
    chk!(t.n() == 5; t.go("windows-arm64", V).is_err(); asset_name("../unsafe", LIN).is_err());
    let (mut t, p) = T::new_ok();
    chk!(rd(&p) == BYTES; t.cnt() == [2, 1, 1]; t.ev[0].ends_with("/v0.0.1-alpha.1/SHA256SUMS"); t.ev[1].ends_with("/v0.0.1-alpha.1/argo-workflows-ls-0.0.1-alpha.1-linux-amd64"); t.ev[2].starts_with("chmod:"); t.ev[3].starts_with("probe:"));
    t.off();
    chk!(t.ok() == p; t.cnt() == [0, 1, 1]; t.n() == 1);
}
#[test]
fn atomic_publication_concurrency_and_legacy_generations() {
    let mut t = T::new(V);
    let root = t.root.clone();
    t.probe(move |p, _| {
        let (r, c) = off_run(&root);
        chk!(!done(p).exists(); r.unwrap_err().contains("network unavailable"); c == [1, 0, 0]);
        Ok(())
    });
    let sel = t.ok();
    chk!(done(&sel).is_dir(); t.n() == 1; off_run(&t.root) == (Ok(sel), [0, 1, 1]));
    for repair in [false, true] {
        let mut t = T::new(V);
        let corrupt = repair.then(|| t.ok());
        let _ = corrupt
            .as_ref()
            .map(|p| wr(p, b"corrupted published server"));
        let root = t.root.clone();
        t.probe(move |p, saved| {
            let other = T::at(V, root.clone()).ok();
            wr(&other.with_file_name("winner-sentinel"), b"still in use");
            *saved = Some(other);
            chk!(!done(p).exists());
            Ok(())
        });
        let (sel, win) = (t.ok(), t.saved.take().unwrap());
        let (r, c) = off_run(&t.root);
        chk!(sel != win; rd(&sel) == BYTES; rd(&win) == BYTES; done(&sel).is_dir(); done(&win).is_dir(); rd(&win.with_file_name("winner-sentinel")) == b"still in use"; corrupt.as_ref().is_none_or(|p| rd(p) == b"corrupted published server"); t.n() == [2, 3][repair as usize]; r.is_ok_and(|x| x == sel || x == win); c == [0, 1, 1]);
    }
    for g in ":0 .gen-old-publisher:0 .gen2-crashed:1".split(' ') {
        let (sfx, c) = g.split_once(':').unwrap();
        let (plat, ok) = ([WIN, LIN][(c == "1") as usize], c == "0");
        let mut t = T::new(V);
        directory(&t.root).unwrap();
        let d = t.root.join(format!("v{V}-{plat}{sfx}"));
        let bin = fixture(&d, plat);
        t.off();
        if !ok {
            chk!(t.go(plat, V).is_err(); t.cnt() == [1, 0, 0]; rd(&bin) == BYTES; !d.join(COMPLETE).exists(); t.n() == 1);
            dir(&d.join(COMPLETE));
            t.ev.clear();
        }
        chk!(t.go(plat, V).unwrap() == bin; t.cnt() == [0, 1, 1]; d.join(COMPLETE).exists() == !ok; t.n() == 1);
    }
}
#[test]
fn collisions_markers_cleanup_and_shared_root() {
    let t = T::new(V);
    directory(&t.root).unwrap();
    let slot = format!("v{V}-{LIN}");
    let g = |i| t.root.join(format!("{slot}.gen2-{i}"));
    let bin = fixture(&g(0), LIN);
    dir(&g(0).join(COMPLETE));
    dir(&g(1));
    wr(&g(1).join("keep"), b"another installer");
    wr(&g(2), b"unexpected file");
    let (mut n, mut it) = (0, 0usize..);
    chk!(generation(&t.root, &slot, || Ok(it.next().unwrap().to_string())).unwrap() == g(3); it.next() == Some(4); rd(&bin) == BYTES; rd(&g(1).join("keep")) == b"another installer"; rd(&g(2)) == b"unexpected file");
    chk!(generation(&t.root, &slot, || { n += 1; Ok("0".into()) }).unwrap_err().contains("repeated collisions"); (n, t.n()) == (8, 4));
    let mut t = T::new(V);
    t.probe(|p, _| Ok(wr(&done(p), b"obstruct marker")));
    chk!(t.go(WIN, V).unwrap_err() => &format!("Cannot publish verified server cache|v{V} for {WIN}|settings.serverPath"));
    t.on_probe = None;
    chk!(t.n() == 0; done(&t.go(WIN, V).unwrap()).is_dir());
    let mut t = T::new(V);
    t.probe(|p, saved| {
        let d = p.parent().unwrap();
        fs::remove_dir_all(d).unwrap();
        wr(d, b"unexpected replacement");
        *saved = Some(d.to_path_buf());
        Err("native identity probe denied".into())
    });
    chk!(t.go(WIN, V).unwrap_err() => &format!("native identity probe denied|Refusing to remove non-directory|incomplete cache cleanup deferred|{WIN}|{V}|settings.serverPath"));
    chk!(rd(t.saved.as_ref().unwrap()) == b"unexpected replacement");
    fs::remove_file(t.saved.take().unwrap()).unwrap();
    t.on_probe = None;
    chk!(t.go(WIN, V).is_ok());
    let (mut t, p) = T::new_ok();
    let m = done(&p);
    fs::remove_dir(&m).unwrap();
    wr(&m, b"not an atomic completion marker");
    t.ev.clear();
    chk!(t.err().contains("regular directory"); t.cnt() == [0, 0, 0]);
    let t = T::new(V);
    directory(&t.root).unwrap();
    wr(&t.root.join("keep"), b"shared root");
    directory(&t.root).unwrap();
    let raced = t.root.with_file_name("raced");
    let blocked = t.root.with_file_name("blocked");
    dir(&raced);
    wr(&blocked, b"unexpected file");
    chk!(rd(&t.root.join("keep")) == b"shared root"; directory(&raced).is_ok(); directory(&blocked).unwrap_err().contains("regular directory"); rd(&blocked) == b"unexpected file");
}
#[test]
fn corruption_checksums_downloads_and_fault_recovery() {
    for cs in [false, true] {
        let (mut t, p) = T::new_ok();
        let bad = [p.clone(), p.with_file_name("SHA256SUMS")][cs as usize].clone();
        wr(&bad, b"broken");
        t.off();
        chk!(t.err().contains("network unavailable"); t.cnt()[1..] == [0, 0]);
        (t.fail, t.ev) = (None, vec![]);
        let rep = t.ok();
        chk!(rep != p; t.cnt() == [2, 1, 1]; t.n() == 2; rd(&rep) == BYTES; rd(&bad) == b"broken");
    }
    let mut t = T::new(V);
    let asset = asset_name(V, LIN).unwrap();
    t.sums = Some(format!("{}  {asset}\n", "0".repeat(64)).into_bytes());
    chk!(t.err().contains("SHA-256 mismatch"); t.cnt() == [2, 0, 0]; t.n() == 0);
    let a64 = "a".repeat(64);
    let ln = format!("{a64}  {asset}\n");
    let raw =
        format!("|truncated|{ln}{ln}|{a64}  other-server\n|{a64}  ../{asset}\n|{a64} *{asset}\n");
    let extra = [b"\xff".to_vec(), vec![b'a'; MAX_CHECKSUMS as usize + 1]];
    for bad in raw.split('|').map(|s| s.as_bytes().to_vec()).chain(extra) {
        let mut t = T::new(V);
        t.sums = Some(bad);
        chk!(t.go(LIN, V).is_err(); t.cnt() == [1, 0, 0]; t.n() == 0);
    }
    let a2 = asset_name("0.2.0", LIN).unwrap();
    let cm = "checksum manifest";
    for msg in "HTTP 403 Forbidden|HTTP 404 Not Found|request timed out".split('|') {
        for (item, phase) in [("SHA256SUMS", cm), (&a2, "native server")] {
            let (mut t, old_p) = T::new_ok();
            let url = format!("{REPO}/releases/download/v0.2.0/{item}");
            let mut next = T::at("0.2.0", t.root.clone());
            next.dl_err = Some((url.clone(), msg.into()));
            chk!(next.go(LIN, "0.2.0").unwrap_err() => &format!("{phase}|{url}|{msg}|v0.2.0|{LIN}|settings.serverPath"));
            chk!(next.ev.last() == Some(&format!("fetch:{url}")); next.cnt()[1..] == [0, 0]; t.n() == 1);
            t.off();
            chk!(t.ok() == old_p; t.cnt()[0] == 0; rd(&old_p) == BYTES);
            next.dl_err = None;
            chk!(next.go(LIN, "0.2.0").is_ok_and(|np| np != old_p && rd(&np) == BYTES); rd(&old_p) == BYTES; t.n() == 2);
        }
    }
    let url = format!("{REPO}/releases/download/v{V}/{asset}");
    for spec in "interrupted:1 permissions:2 identity:3 oversized:1 empty:1".split(' ') {
        let (f, c) = spec.split_once(':').unwrap();
        let mut t = T::new(V);
        t.fail = Some(f);
        let err = t.err();
        chk!(t.n() == 0; t.cnt()[c.parse::<usize>().unwrap()..].iter().all(|&x| x == 0); f != "interrupted" || (err.contains(&url) && err.contains("connection interrupted after partial file")));
        t.fail = None;
        chk!(t.ok().is_file(); t.n() == 1);
    }
    let (mut t, p) = T::new_ok();
    (t.fail, t.ev) = (Some("identity"), vec![]);
    chk!(t.err() => "Cannot validate cached server|remove this version directory");
    chk!(t.cnt()[0] == 0; p.is_file());
    t.fail = Some("offline");
    chk!(t.ok() == p);
}
#[test]
fn identity_upgrades_and_abandoned_partials() {
    let bad: Value = serde_json::from_str(r#"{"product":"argocd","adapterContractVersion":2,"analysisReady":false,"configSchemaVersions":[2],"reportSchemaVersions":[],"sourceCommit":null,"dirty":true,"buildMode":"development"}"#).unwrap();
    for (k, v) in bad.as_object().unwrap() {
        let mut t = T::new(V);
        t.id[k] = v.clone();
        chk!(t.go(LIN, V).is_err(); t.n() == 0);
    }
    let mut t = T::new(V);
    let a2 = asset_name("0.2.0", LIN).unwrap();
    t.sums = Some(format!("{:x}  {a2}\n", Sha256::digest(BYTES)).into_bytes());
    chk!(t.go(LIN, "0.2.0").unwrap_err() => "clean release build of 0.2.0");
    let mut t = T::new("0.1.0");
    let old = t.go(LIN, "0.1.0").unwrap();
    t.id = id_json("0.2.0");
    t.off();
    chk!(t.go(LIN, "0.2.0").is_err(); old.is_file(); t.cnt()[2] == 0);
    t.fail = None;
    chk!(t.go(LIN, "0.2.0").is_ok_and(|n| n != old && n.is_file()); old.is_file(); t.n() == 2);
    let mut t = T::new(V);
    let ab = t.root.join(".download-interrupted-process");
    fs::create_dir_all(&ab).unwrap();
    wr(&ab.join("partial"), b"incomplete");
    chk!(t.ok().is_file(); ab.exists());
}
#[test]
fn resolve_overrides_path_and_windows_rules() {
    let sp = |v: Value| json!({"serverPath":v});
    let mut t = T::new("0.1.0-dev");
    (t.id["buildMode"], t.id["dirty"]) = (json!("development"), json!(true));
    chk!(t.res(None, false, Some(&sp(json!("/opt/custom/argo-workflows-ls")))).unwrap() == Path::new("/opt/custom/argo-workflows-ls"); t.lookups == 0; t.cnt() == [0, 0, 1]; !t.root.exists());
    for bad in [json!("relative"), json!(""), json!(null), json!(false)] {
        let mut t = T::new(V);
        t.path_bin = Some("/usr/bin/argo-workflows-ls".into());
        chk!(t.res(Some(LIN), false, Some(&sp(bad))).is_err(); t.lookups == 0; t.cnt() == [0, 0, 0]);
    }
    let mut t = T::new("local-build");
    t.path_bin = Some("/usr/bin/argo-workflows-ls".into());
    chk!(t.res(Some(LIN), false, None).unwrap() == Path::new("/usr/bin/argo-workflows-ls"); t.lookups == 1; t.cnt() == [0, 0, 1]);
    t.id["product"] = json!("other");
    chk!(t.res(Some(LIN), false, Some(&sp(json!("/custom/server")))).is_err(); t.cnt()[0] == 0);
    (t.id["product"], t.id["analysisReady"]) = (json!("argo-workflows"), json!(false));
    chk!(t.res(Some(LIN), false, None).is_err(); t.cnt()[0] == 0);
    t.id["analysisReady"] = json!(true);
    let wc = r"1:C:\Tools\server.exe 1:D:/tools/server.exe 1:\\host\share\server.exe 1://host/share/server.exe 0:C:relative.exe 0:/unix/path 0:1:/bad-drive.exe";
    for item in wc.split(' ') {
        let (ok, p) = item.split_once(':').unwrap();
        chk!(t.res(None, true, Some(&sp(json!(p)))).is_ok() == (ok == "1"));
    }
}
#[cfg(unix)]
#[test]
fn cache_symlinks_are_never_executed_or_overwritten() {
    use std::os::unix::fs::symlink;
    let t = T::new(V);
    let out = t.tmp.as_ref().unwrap().join("outside-root");
    dir(&out);
    symlink(&out, &t.root).unwrap();
    chk!(directory(&t.root).unwrap_err().contains("regular directory"); fs::read_dir(&out).unwrap().count() == 0);
    let (mut t, p) = T::new_ok();
    let out = t.tmp.as_ref().unwrap().join("outside");
    wr(&out, b"untrusted");
    fs::remove_file(&p).unwrap();
    symlink(&out, &p).unwrap();
    t.ev.clear();
    chk!(t.go(LIN, V).is_err(); t.cnt() == [0, 0, 0]; rd(&out) == b"untrusted");
}
