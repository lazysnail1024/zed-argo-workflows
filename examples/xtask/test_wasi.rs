use crate::package::*;
use std::ffi::c_void;
use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::sync::{Arc, Barrier};
const RUNTIME_VERSION: &str = "48.0.7";
const LINUX_SHA: &str = "2192e2b5b911dc42321b9eac2b7f1f0b0d03356058c1e2b2c2b892625bdd0f45";
const WINDOWS_SHA: &str = "23b43be8720d8fed20caee24d78104c9093717b90f2b4b0bdd171b6dd7f224af";
const TEST_CASE: &str = "distribution::tests::runtime::wasi_cache_runtime";
const PREFIX: &str = "ARGO_CACHE_HOST:";
type P = *mut c_void;
type Bar = Option<Arc<Barrier>>;
#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn CreateFileW(n: *const u16, a: u32, s: u32, sa: P, d: u32, f: u32, t: P) -> P;
    fn CloseHandle(h: P) -> i32;
}
#[derive(Default)]
struct DeleteLocks(HashMap<PathBuf, P>);
impl DeleteLocks {
    fn hold(&mut self, _path: &Path) -> Res<()> {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            for p in _path.parent().into_iter().chain([_path]) {
                if !self.0.contains_key(p) {
                    let fl = [0x80, 0x0200_0000][p.is_dir() as usize];
                    let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
                    let z = std::ptr::null_mut();
                    let h = unsafe { CreateFileW(w.as_ptr(), 0x8000_0000, 3, z, 3, fl, z) };
                    ensure!(h != (-1isize) as P && !h.is_null() => "CreateFileW {}: {}", p.display(), std::io::Error::last_os_error());
                    self.0.insert(p.to_path_buf(), h);
                }
            }
        }
        Ok(())
    }
    fn close_all(&mut self) -> Res<()> {
        #[cfg(windows)]
        {
            let bad = self
                .0
                .drain()
                .fold(false, |b, (_, h)| b | (unsafe { CloseHandle(h) } == 0));
            ensure!(!bad => "CloseHandle failed: {}", std::io::Error::last_os_error());
        }
        Ok(())
    }
}
impl Drop for DeleteLocks {
    fn drop(&mut self) {
        let _ = self.close_all();
    }
}

fn fetch_wasmtime(scratch: &Path) -> Res<(PathBuf, &'static str)> {
    let ext = win("zip", "tar.xz");
    let sha = win(WINDOWS_SHA, LINUX_SHA);
    let bin = win("wasmtime.exe", "wasmtime");
    let os = win("windows", "linux");
    let stem = format!("wasmtime-v{RUNTIME_VERSION}-x86_64-{os}");
    let arc = scratch.join(format!("{stem}.{ext}"));
    let xdir = scratch.join("wasmtime-extract");
    let url = format!("https://github.com/bytecodealliance/wasmtime/releases/download/v{RUNTIME_VERSION}/{stem}.{ext}");
    dl(&url, &arc, 64 * 1024 * 1024)?;
    ensure!(sha256_hex(&rd(&arc)?) == sha => "Wasmtime checksum mismatch");
    fs::create_dir_all(&xdir).map_err(err)?;
    let mem = format!("{stem}/{bin}");
    let (ad, xd) = (arc.to_str().unwrap(), xdir.to_str().unwrap());
    if cfg!(windows) {
        let ps = format!("Expand-Archive -LiteralPath '{ad}' -DestinationPath '{xd}'");
        let a = ["-NoProfile", "-NonInteractive", "-Command", &ps];
        cmd_out("powershell.exe", &a, None)?;
    } else {
        cmd_out("tar", &["-xJf", ad, "-C", xd, &mem], None)?;
    }
    let target = xdir.join(&mem);
    set_exec(&target)?;
    Ok((target, sha))
}
struct Ctx(PathBuf, PathBuf, PathBuf, String, String, String);
fn run_guest(c: &Ctx, work: &Path, scen: &str, cli: &str, ev: &Path, bar: Bar) -> Res<Value> {
    fs::create_dir_all(work).map_err(err)?;
    fs::create_dir_all(ev).map_err(err)?;
    let err_f = fs::File::create(ev.join("stderr.log")).map_err(err)?;
    let mut cmd = Command::new(&c.0);
    cmd.args(["run", "--dir", "."]).current_dir(work);
    cmd.args(["--env", &format!("ARGO_CACHE_PLATFORM={}", c.5)]);
    cmd.args(["--env", &format!("ARGO_CACHE_SCENARIO={scen}")]);
    cmd.args(["--env", &format!("ARGO_CACHE_CLIENT={cli}")]);
    cmd.arg(&c.1)
        .args(["--exact", TEST_CASE, "--nocapture", "--test-threads=1"]);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
    cmd.stderr(Stdio::from(err_f));
    let mut child = ok!(cmd.spawn() => e => "Failed launching wasmtime for {scen}/{cli}: {e}");
    let (mut stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
    let mut locks = DeleteLocks::default();
    let (mut reqs, mut intr, mut probes, mut log) = (Vec::new(), false, 0usize, String::new());
    let cwork = fs::canonicalize(work).map_err(err)?;
    let (mut rdr, mut line) = (BufReader::new(stdout), String::new());
    while rdr.read_line(&mut line).map_err(err)? > 0 {
        log.push_str(&line);
        let rest = line.split_once(PREFIX).map(|(_, j)| j.trim().to_string());
        line.clear();
        let Some(jp) = rest else { continue };
        let mut req: Value = serde_json::from_str(&jp).map_err(err)?;
        let reply = (|| -> Res<Value> {
            let op = opt!(req["op"].as_str() => "Missing op");
            let path = work.join(req["path"].as_str().unwrap_or("lock-control/server.exe"));
            let chk_p = if path.exists() {
                fs::canonicalize(&path).map_err(err)?
            } else {
                let p = opt!(path.parent() => "Invalid guest path");
                fs::create_dir_all(p).map_err(err)?;
                let n = opt!(path.file_name() => "Invalid guest file name");
                fs::canonicalize(p).map_err(err)?.join(n)
            };
            ensure!(chk_p.starts_with(&cwork) => "Guest path escaped work directory");
            match op {
                "fetch" => {
                    let url = opt!(req["url"].as_str() => "Missing url");
                    let lim = opt!(req["limit"].as_u64() => "Missing limit") as usize;
                    let n = opt!(url.strip_prefix(&format!("{}/", c.4)) => "Unexpected fetch URL");
                    ensure!(n == "SHA256SUMS" || n == c.3 => "Unknown asset: {n}");
                    let data = rd(&c.2.join(n))?;
                    ensure!(data.len() <= lim => "Asset exceeds guest limit");
                    if scen == "interrupted" && n != "SHA256SUMS" && !intr {
                        intr = true;
                        wr(&path, &data[..data.len().min(4096)])?;
                        locks.hold(&path)?;
                        return Err("runtime fixture interrupted transfer".into());
                    }
                    wr(&path, &data).map(|()| Value::Null)
                }
                "chmod" => set_exec(&path).map(|()| Value::Null),
                "corrupt" => {
                    ensure!(path.file_name() == Some("SHA256SUMS".as_ref()) => "corrupt op requires SHA256SUMS");
                    wr(&path, b"corrupted in-use cached manifest").map(|()| Value::Null)
                }
                "lock-control" => {
                    fs::create_dir_all(path.parent().unwrap()).map_err(err)?;
                    fs::copy(c.2.join(&c.3), &path).map_err(err)?;
                    locks.hold(&path).map(|()| Value::Null)
                }
                "identity" => {
                    let out = cmd_out(path.to_str().unwrap(), &["version", "--json"], None)?;
                    locks.hold(&path)?;
                    probes += 1;
                    let _ = (probes == 1).then(|| bar.as_ref().map(|b| b.wait()));
                    Ok(json!(String::from_utf8_lossy(&out)))
                }
                other => Err(format!("Unexpected host operation: {other}")),
            }
        })();
        let resp = reply.map_or_else(|e| json!({"error": e}), |v| json!({"result": v}));
        req["reply"] = resp.clone();
        reqs.push(req);
        writeln!(stdin, "{}", serde_json::to_string(&resp).unwrap()).map_err(err)?;
        stdin.flush().map_err(err)?;
    }
    drop(stdin);
    let st = child.wait().map_err(err)?;
    let retained = locks.0.len();
    locks.close_all()?;
    wr(&ev.join("stdout.log"), &log)?;
    wr_j(&ev.join("requests.json"), &Value::Array(reqs.clone()))?;
    ensure!(st.success() => "Guest {scen}/{cli} failed ({st})");
    ensure!(log.contains("test result: ok. 1 passed; 0 failed;") => "Expected WASI test did not run: {scen}/{cli}");
    let mut rep = ok!(rd_j(&work.join(format!("guest-report-{cli}.json"))) => e => "Missing guest report: {e}");
    ensure!(rep["passed"] == true && rep["target"] == "wasm32" => "Guest report failed or had wrong target");
    rep["hostProbes"] = json!(probes);
    rep["windowsDeleteSharingDenied"] = json!(cfg!(windows));
    rep["retainedNativeHandles"] = json!(retained);
    rep["requests"] = Value::Array(reqs);
    wr_j(&ev.join("report.json"), &rep)?;
    Ok(rep)
}

pub fn run(root: &Path, a: &[String]) -> Res<()> {
    let out = init_out(Path::new(&req(a, "--output", "test-wasi")?))?;
    ensure!(cfg!(target_os = "linux") || cfg!(target_os = "windows") => "Only Windows/Linux hosts supported");
    ensure!(std::env::consts::ARCH == "x86_64" => "This runtime test requires x86_64");
    let plat = win("windows-amd64", "linux-amd64").to_string();
    let ver = native_ver(root)?;
    let asset = format!("{SERVER_ID}-{ver}-{plat}{}", win(".exe", ""));
    let base = format!("https://github.com/{NATIVE_GH}/releases/download/v{ver}");
    let mut rep = json!({"passed":false,"cases":[],"scope":"WASI installer with native host adapters, not Zed GUI","platform":plat,"nativeVersion":ver,"wasmtimeVersion":RUNTIME_VERSION});
    let res = (|| -> Res<()> {
        let mut c = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
        c.args("test --locked --target wasm32-wasip2 --no-run --message-format=json".split(' '));
        let built = ok!(c.current_dir(root).output() => e => "Failed compiling WASI test: {e}");
        wr(&out.join("build.stdout"), &built.stdout)?;
        wr(&out.join("build.stderr"), &built.stderr)?;
        ensure!(built.status.success() => "WASI test compilation failed");
        let mut bins = Vec::new();
        for l in String::from_utf8_lossy(&built.stdout).lines() {
            if let Ok(v) = serde_json::from_str::<Value>(l) {
                if v["reason"] == "compiler-artifact" && v["profile"]["test"] == true {
                    bins.extend(v["executable"].as_str().map(PathBuf::from));
                }
            }
        }
        ensure!(bins.len() == 1 && bins[0].is_file() => "Missing/ambiguous WASI test binary: {bins:?}");
        rep["wasmSHA256"] = sha256_hex(&rd(&bins[0])?).into();
        with_temp("argo-wasi-cache-", |scratch| {
            let (wt, wt_sha) = fetch_wasmtime(scratch)?;
            rep["wasmtimeArchiveSHA256"] = wt_sha.into();
            let wo = cmd_out(wt.to_str().unwrap(), &["--version"], None)?;
            let wt_id = String::from_utf8_lossy(&wo).trim().to_string();
            ensure!(wt_id.contains(&format!("wasmtime {RUNTIME_VERSION}")) => "Unexpected wasmtime: {wt_id}");
            rep["wasmtimeIdentity"] = wt_id.into();
            let actual = dl_rel(NATIVE_GH, &ver, scratch, &asset, [64 << 10, 128 << 20])?;
            rep["nativeAssetSHA256"] = actual.clone().into();
            let ctx = Arc::new(Ctx(wt, bins[0].clone(), scratch.into(), asset, base, plat));
            let mut cases = Vec::new();
            for sc in ["fresh", "interrupted", "corrupt"] {
                let row = run_guest(&ctx, &scratch.join(sc), sc, "a", &out.join(sc), None)?;
                ensure!(row["sha256"] == actual => "WASI scenario {sc} returned wrong sha256");
                cases.push(row);
            }
            let bar = Arc::new(Barrier::new(2));
            let mut hs = Vec::new();
            for cli in ["a", "b"] {
                let (c, b) = (Arc::clone(&ctx), Arc::clone(&bar));
                let w = scratch.join("concurrent");
                let e = out.join(format!("concurrent-{cli}"));
                let f = move || run_guest(&c, &w, "concurrent", cli, &e, Some(b));
                hs.push(std::thread::spawn(f));
            }
            for h in hs {
                let row = ok!(h.join() => "Concurrent WASI thread panicked")?;
                ensure!(row["sha256"] == actual => "Concurrent WASI scenario returned wrong sha256");
                cases.push(row);
            }
            let srcs = "src/distribution.rs src/distribution/tests.rs src/distribution/tests/runtime.rs Cargo.toml Cargo.lock rust-toolchain.toml native-server-version";
            let mut sh = BTreeMap::new();
            for r in srcs.split(' ') {
                sh.insert(r, sha256_hex(&rd(&root.join(r))?));
            }
            rep["sourceSHA256"] = json!(sh);
            rep["passed"] = json!(cases.len() == 5);
            rep["cases"] = Value::Array(cases);
            Ok(())
        })
    })();
    if let Err(ref e) = res {
        rep["error"] = json!(e);
    }
    wr_j(&out.join("report.json"), &rep)?;
    let sum = json!({"passed":rep["passed"],"cases":rep["cases"].as_array().map_or(0, Vec::len),"error":rep.get("error")});
    println!("{sum}");
    res
}
