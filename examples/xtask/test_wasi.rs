use crate::package::{sha256_hex, NATIVE_OWNER, NATIVE_REPO, SERVER_ID};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Barrier};
use std::time::{SystemTime, UNIX_EPOCH};

const RUNTIME_VERSION: &str = "48.0.7";
const LINUX_WASMTIME_SHA256: &str =
    "2192e2b5b911dc42321b9eac2b7f1f0b0d03356058c1e2b2c2b892625bdd0f45";
const WINDOWS_WASMTIME_SHA256: &str =
    "23b43be8720d8fed20caee24d78104c9093717b90f2b4b0bdd171b6dd7f224af";
const TEST_CASE: &str = "distribution::tests::runtime::wasi_cache_runtime";
const PREFIX: &str = "ARGO_CACHE_HOST:";

#[cfg(windows)]
mod win_locks {
    use std::collections::HashMap;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    type Handle = *mut std::ffi::c_void;
    const INVALID_HANDLE_VALUE: Handle = (-1isize) as Handle;
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_SHARE_READ_WRITE: u32 = 3; // denies FILE_SHARE_DELETE
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *mut std::ffi::c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: Handle,
        ) -> Handle;
        fn CloseHandle(h_object: Handle) -> i32;
    }

    pub struct DeleteLocks {
        handles: HashMap<PathBuf, Handle>,
    }

    impl DeleteLocks {
        pub fn new() -> Self {
            Self {
                handles: HashMap::new(),
            }
        }

        pub fn hold(&mut self, path: &Path) -> Result<(), String> {
            let mut items = Vec::new();
            if let Some(parent) = path.parent() {
                items.push(parent.to_path_buf());
            }
            items.push(path.to_path_buf());
            for item in items {
                if self.handles.contains_key(&item) {
                    continue;
                }
                let flags = if item.is_dir() {
                    FILE_FLAG_BACKUP_SEMANTICS
                } else {
                    FILE_ATTRIBUTE_NORMAL
                };
                let wide: Vec<u16> = OsStr::new(&item)
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let handle = unsafe {
                    CreateFileW(
                        wide.as_ptr(),
                        GENERIC_READ,
                        FILE_SHARE_READ_WRITE,
                        std::ptr::null_mut(),
                        OPEN_EXISTING,
                        flags,
                        std::ptr::null_mut(),
                    )
                };
                if handle == INVALID_HANDLE_VALUE || handle.is_null() {
                    return Err(format!(
                        "CreateFileW failed for {}: {}",
                        item.display(),
                        std::io::Error::last_os_error()
                    ));
                }
                self.handles.insert(item, handle);
            }
            Ok(())
        }

        pub fn len(&self) -> usize {
            self.handles.len()
        }

        pub fn close_all(&mut self) -> Result<(), String> {
            let mut failures = Vec::new();
            for (_path, handle) in self.handles.drain() {
                let ok = unsafe { CloseHandle(handle) };
                if ok == 0 {
                    failures.push(std::io::Error::last_os_error().to_string());
                }
            }
            if !failures.is_empty() {
                return Err(format!("CloseHandle failed: {:?}", failures));
            }
            Ok(())
        }
    }

    impl Drop for DeleteLocks {
        fn drop(&mut self) {
            let _ = self.close_all();
        }
    }
}

#[cfg(not(windows))]
mod win_locks {
    use std::path::Path;

    pub struct DeleteLocks;

    impl DeleteLocks {
        pub fn new() -> Self {
            Self
        }
        pub fn hold(&mut self, _path: &Path) -> Result<(), String> {
            Ok(())
        }
        pub fn len(&self) -> usize {
            0
        }
        pub fn close_all(&mut self) -> Result<(), String> {
            Ok(())
        }
    }
}

fn download(url: &str, dest: &Path, limit: usize) -> Result<(), String> {
    let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
    let status = Command::new(curl)
        .args([
            "-fLsS",
            "--retry",
            "3",
            "--connect-timeout",
            "15",
            "--max-time",
            "120",
            "-H",
            "User-Agent: zed-workflows-cache-acceptance",
            url,
            "-o",
        ])
        .arg(dest)
        .status()
        .map_err(|e| format!("Failed invoking {curl}: {e}"))?;
    if !status.success() {
        return Err(format!("Failed downloading {url}"));
    }
    let size = fs::metadata(dest).map_err(|e| e.to_string())?.len() as usize;
    if size > limit {
        return Err(format!("Oversized download ({size} > {limit}): {url}"));
    }
    Ok(())
}

fn fetch_wasmtime(scratch: &Path, system: &str) -> Result<(PathBuf, &'static str), String> {
    let (ext, expected_sha) = match system {
        "linux" => ("tar.xz", LINUX_WASMTIME_SHA256),
        "windows" => ("zip", WINDOWS_WASMTIME_SHA256),
        other => return Err(format!("Unsupported WASI host OS: {other}")),
    };
    let stem = format!("wasmtime-v{RUNTIME_VERSION}-x86_64-{system}");
    let archive = scratch.join(format!("{stem}.{ext}"));
    let url = format!(
        "https://github.com/bytecodealliance/wasmtime/releases/download/v{RUNTIME_VERSION}/{stem}.{ext}"
    );
    download(&url, &archive, 64 * 1024 * 1024)?;
    let actual = sha256_hex(&fs::read(&archive).map_err(|e| e.to_string())?);
    if actual != expected_sha {
        return Err(format!("Wasmtime checksum mismatch: {actual}"));
    }
    let bin_name = if system == "windows" {
        "wasmtime.exe"
    } else {
        "wasmtime"
    };
    let extract_dir = scratch.join("wasmtime-extract");
    fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;
    let member = format!("{stem}/{bin_name}");
    if ext == "zip" {
        let status = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &format!(
                    "Expand-Archive -LiteralPath '{}' -DestinationPath '{}'",
                    archive.display(),
                    extract_dir.display()
                ),
            ])
            .status()
            .map_err(|e| format!("Expand-Archive failed: {e}"))?;
        if !status.success() {
            return Err("Failed extracting wasmtime zip".into());
        }
    } else {
        let status = Command::new("tar")
            .args(["-xJf"])
            .arg(&archive)
            .arg("-C")
            .arg(&extract_dir)
            .arg(&member)
            .status()
            .map_err(|e| format!("tar extraction failed: {e}"))?;
        if !status.success() {
            return Err("Failed extracting wasmtime tar.xz".into());
        }
    }
    let target = scratch.join(bin_name);
    fs::copy(extract_dir.join(&member), &target).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&target)
            .map_err(|e| e.to_string())?
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&target, perms).map_err(|e| e.to_string())?;
    }
    Ok((target, expected_sha))
}

#[allow(clippy::too_many_arguments)]
fn run_guest(
    wasmtime: &Path,
    wasm: &Path,
    work: &Path,
    assets: &HashMap<String, PathBuf>,
    base_url: &str,
    platform: &str,
    scenario: &str,
    client: &str,
    evidence: &Path,
    barrier: Option<Arc<Barrier>>,
) -> Result<Value, String> {
    fs::create_dir_all(work).map_err(|e| e.to_string())?;
    fs::create_dir_all(evidence).map_err(|e| e.to_string())?;

    let mut cmd = Command::new(wasmtime);
    cmd.args([
        "run",
        "--dir",
        ".",
        "--env",
        &format!("ARGO_CACHE_PLATFORM={platform}"),
        "--env",
        &format!("ARGO_CACHE_SCENARIO={scenario}"),
        "--env",
        &format!("ARGO_CACHE_CLIENT={client}"),
    ])
    .arg(wasm)
    .args(["--exact", TEST_CASE, "--nocapture", "--test-threads=1"])
    .current_dir(work)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed launching wasmtime for {scenario}/{client}: {e}"))?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();

    let err_path = evidence.join("stderr.log");
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut r = stderr;
        let _ = std::io::Read::read_to_end(&mut r, &mut buf);
        let _ = fs::write(&err_path, &buf);
    });

    let mut locks = win_locks::DeleteLocks::new();
    let mut requests: Vec<Value> = Vec::new();
    let mut interrupted = false;
    let mut probes: usize = 0;
    let mut stdout_log = String::new();
    let canonical_work = fs::canonicalize(work).map_err(|e| e.to_string())?;

    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        stdout_log.push_str(&line);
        let Some((_, json_part)) = line.split_once(PREFIX) else {
            continue;
        };
        let mut request: Value =
            serde_json::from_str(json_part.trim()).map_err(|e| e.to_string())?;
        let reply = (|| -> Result<Value, String> {
            let op = request["op"].as_str().ok_or("Missing op")?;
            let relative = request["path"]
                .as_str()
                .unwrap_or("lock-control/server.exe");
            let path = work.join(relative);
            let parent_check = if path.exists() {
                fs::canonicalize(&path).map_err(|e| e.to_string())?
            } else {
                let p = path.parent().ok_or("Invalid guest path")?;
                fs::create_dir_all(p).map_err(|e| e.to_string())?;
                fs::canonicalize(p)
                    .map_err(|e| e.to_string())?
                    .join(path.file_name().ok_or("Invalid guest file name")?)
            };
            if !parent_check.starts_with(&canonical_work) {
                return Err("Guest path escaped work directory".into());
            }

            match op {
                "fetch" => {
                    let url = request["url"].as_str().ok_or("Missing url")?;
                    let limit = request["limit"].as_u64().ok_or("Missing limit")? as usize;
                    let expected_prefix = format!("{base_url}/");
                    let name = url
                        .strip_prefix(&expected_prefix)
                        .ok_or("Unexpected fetch URL")?;
                    let src = assets
                        .get(name)
                        .ok_or_else(|| format!("Unknown fetch asset: {name}"))?;
                    let data = fs::read(src).map_err(|e| e.to_string())?;
                    if data.len() > limit {
                        return Err("Asset exceeds guest limit".into());
                    }
                    if scenario == "interrupted" && name != "SHA256SUMS" && !interrupted {
                        interrupted = true;
                        let cut = data.len().min(4096);
                        fs::write(&path, &data[..cut]).map_err(|e| e.to_string())?;
                        locks.hold(&path)?;
                        return Err("runtime fixture interrupted transfer".into());
                    }
                    fs::write(&path, &data).map_err(|e| e.to_string())?;
                    Ok(json!({"result": Value::Null}))
                }
                "chmod" => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let mut perms = fs::metadata(&path)
                            .map_err(|e| e.to_string())?
                            .permissions();
                        perms.set_mode(0o755);
                        fs::set_permissions(&path, perms).map_err(|e| e.to_string())?;
                    }
                    Ok(json!({"result": Value::Null}))
                }
                "corrupt" => {
                    if path.file_name().and_then(|s| s.to_str()) != Some("SHA256SUMS") {
                        return Err("corrupt op requires SHA256SUMS".into());
                    }
                    fs::write(&path, b"corrupted in-use cached manifest")
                        .map_err(|e| e.to_string())?;
                    Ok(json!({"result": Value::Null}))
                }
                "lock-control" => {
                    fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
                    let bin_src = assets
                        .iter()
                        .find(|(k, _)| k.as_str() != "SHA256SUMS")
                        .map(|(_, v)| v)
                        .ok_or("Missing native binary asset")?;
                    fs::copy(bin_src, &path).map_err(|e| e.to_string())?;
                    locks.hold(&path)?;
                    Ok(json!({"result": Value::Null}))
                }
                "identity" => {
                    let out = Command::new(&path)
                        .args(["version", "--json"])
                        .output()
                        .map_err(|e| format!("identity probe failed: {e}"))?;
                    if !out.status.success() {
                        return Err(String::from_utf8_lossy(&out.stderr).to_string());
                    }
                    locks.hold(&path)?;
                    probes += 1;
                    if let Some(ref b) = barrier {
                        if probes == 1 {
                            b.wait();
                        }
                    }
                    Ok(json!({"result": String::from_utf8_lossy(&out.stdout).to_string()}))
                }
                other => Err(format!("Unexpected host operation: {other}")),
            }
        })();

        let response = match reply {
            Ok(v) => v,
            Err(err) => json!({"error": err}),
        };
        request["reply"] = response.clone();
        requests.push(request);
        let payload = format!("{}\n", serde_json::to_string(&response).unwrap());
        stdin
            .write_all(payload.as_bytes())
            .map_err(|e| e.to_string())?;
        stdin.flush().map_err(|e| e.to_string())?;
    }

    drop(stdin);
    let status = child.wait().map_err(|e| e.to_string())?;
    let _ = stderr_thread.join();
    let retained_handles = locks.len();
    locks.close_all()?;

    fs::write(evidence.join("stdout.log"), &stdout_log).map_err(|e| e.to_string())?;
    fs::write(
        evidence.join("requests.json"),
        format!("{}\n", serde_json::to_string_pretty(&requests).unwrap()),
    )
    .map_err(|e| e.to_string())?;

    if !status.success() {
        return Err(format!("Guest {scenario}/{client} failed ({status})"));
    }
    if !stdout_log.contains("test result: ok. 1 passed; 0 failed;") {
        return Err(format!(
            "Expected WASI test did not run for {scenario}/{client}"
        ));
    }
    let report_path = work.join(format!("guest-report-{client}.json"));
    let mut report: Value = serde_json::from_slice(
        &fs::read(&report_path).map_err(|e| format!("Missing guest report: {e}"))?,
    )
    .map_err(|e| e.to_string())?;
    if report["passed"].as_bool() != Some(true) || report["target"].as_str() != Some("wasm32") {
        return Err("Guest report failed or had wrong target".into());
    }
    report["hostProbes"] = json!(probes);
    report["windowsDeleteSharingDenied"] = json!(cfg!(windows));
    report["retainedNativeHandles"] = json!(retained_handles);
    report["requests"] = Value::Array(requests);
    fs::write(
        evidence.join("report.json"),
        format!("{}\n", serde_json::to_string_pretty(&report).unwrap()),
    )
    .map_err(|e| e.to_string())?;
    Ok(report)
}

pub fn run(root: &Path, output: &Path) -> Result<(), String> {
    let out = if output.is_absolute() {
        output.to_path_buf()
    } else {
        std::env::current_dir().unwrap().join(output)
    };
    if out.exists() {
        return Err(format!("Output already exists: {}", out.display()));
    }
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;

    if !(cfg!(target_os = "linux") || cfg!(target_os = "windows")) {
        return Err("Only Windows/Linux runtime hosts are supported".into());
    }
    if std::env::consts::ARCH != "x86_64" {
        return Err("This runtime test requires x86_64".into());
    }

    let system = if cfg!(windows) { "windows" } else { "linux" };
    let platform = format!("{system}-amd64");
    let version = fs::read_to_string(root.join("native-server-version"))
        .map_err(|e| e.to_string())?
        .trim()
        .to_string();
    let asset = format!(
        "{SERVER_ID}-{version}-{platform}{}",
        if cfg!(windows) { ".exe" } else { "" }
    );
    let base =
        format!("https://github.com/{NATIVE_OWNER}/{NATIVE_REPO}/releases/download/v{version}");

    let mut report = json!({
        "passed": false,
        "cases": [],
        "scope": "WASI installer with native host adapters, not Zed GUI",
        "platform": platform,
        "nativeVersion": version,
        "wasmtimeVersion": RUNTIME_VERSION,
    });

    let res = (|| -> Result<(), String> {
        let cargo_bin = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let built = Command::new(&cargo_bin)
            .args([
                "test",
                "--locked",
                "--target",
                "wasm32-wasip2",
                "--no-run",
                "--message-format=json",
            ])
            .current_dir(root)
            .output()
            .map_err(|e| format!("Failed compiling WASI test binary: {e}"))?;
        fs::write(out.join("build.stdout"), &built.stdout).map_err(|e| e.to_string())?;
        fs::write(out.join("build.stderr"), &built.stderr).map_err(|e| e.to_string())?;
        if !built.status.success() {
            return Err("WASI test compilation failed".into());
        }
        let mut binaries = Vec::new();
        for line in String::from_utf8_lossy(&built.stdout).lines() {
            if !line.starts_with('{') {
                continue;
            }
            if let Ok(item) = serde_json::from_str::<Value>(line) {
                if item["reason"].as_str() == Some("compiler-artifact")
                    && item["profile"]["test"].as_bool() == Some(true)
                {
                    if let Some(exe) = item["executable"].as_str() {
                        binaries.push(PathBuf::from(exe));
                    }
                }
            }
        }
        if binaries.len() != 1 || !binaries[0].is_file() {
            return Err(format!(
                "Missing/ambiguous WASI test binary: {:?}",
                binaries
            ));
        }
        let wasm_bin = binaries.remove(0);
        report["wasmSHA256"] = json!(sha256_hex(&fs::read(&wasm_bin).map_err(|e| e.to_string())?));

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch =
            std::env::temp_dir().join(format!("argo-wasi-cache-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;

        let inner = (|| -> Result<(), String> {
            let (wasmtime, wt_sha) = fetch_wasmtime(&scratch, system)?;
            report["wasmtimeArchiveSHA256"] = json!(wt_sha);
            let wt_ver = Command::new(&wasmtime)
                .arg("--version")
                .output()
                .map_err(|e| e.to_string())?;
            let wt_id = String::from_utf8_lossy(&wt_ver.stdout).trim().to_string();
            if !wt_id.contains(&format!("wasmtime {RUNTIME_VERSION}")) {
                return Err(format!("Unexpected wasmtime identity: {wt_id}"));
            }
            report["wasmtimeIdentity"] = json!(wt_id);

            let mut assets = HashMap::new();
            for (name, limit) in [
                ("SHA256SUMS", 64 * 1024usize),
                (asset.as_str(), 128 * 1024 * 1024),
            ] {
                let p = scratch.join(name);
                download(&format!("{base}/{name}"), &p, limit)?;
                assets.insert(name.to_string(), p);
            }
            let sums = fs::read_to_string(&assets["SHA256SUMS"]).map_err(|e| e.to_string())?;
            let expected: Vec<&str> = sums
                .lines()
                .filter_map(|l| {
                    let (h, n) = l.split_once("  ")?;
                    (n == asset).then_some(h)
                })
                .collect();
            let actual = sha256_hex(&fs::read(&assets[&asset]).map_err(|e| e.to_string())?);
            if expected != vec![actual.as_str()] {
                return Err("Native release checksum missing/duplicated/mismatched".into());
            }
            report["nativeAssetSHA256"] = json!(actual);

            let mut cases = Vec::new();
            for scenario in ["fresh", "interrupted", "corrupt"] {
                let row = run_guest(
                    &wasmtime,
                    &wasm_bin,
                    &scratch.join(scenario),
                    &assets,
                    &base,
                    &platform,
                    scenario,
                    "a",
                    &out.join(scenario),
                    None,
                )?;
                if row["sha256"].as_str() != Some(actual.as_str()) {
                    return Err(format!("WASI scenario {scenario} returned wrong sha256"));
                }
                cases.push(row);
            }

            let barrier = Arc::new(Barrier::new(2));
            let mut handles = Vec::new();
            for client in ["a", "b"] {
                let wt = wasmtime.clone();
                let wb = wasm_bin.clone();
                let work = scratch.join("concurrent");
                let assets_clone = assets.clone();
                let base_clone = base.clone();
                let plat_clone = platform.clone();
                let ev = out.join(format!("concurrent-{client}"));
                let b = Arc::clone(&barrier);
                handles.push(std::thread::spawn(move || {
                    run_guest(
                        &wt,
                        &wb,
                        &work,
                        &assets_clone,
                        &base_clone,
                        &plat_clone,
                        "concurrent",
                        client,
                        &ev,
                        Some(b),
                    )
                }));
            }
            for h in handles {
                let row = h.join().map_err(|_| "Concurrent WASI thread panicked")??;
                if row["sha256"].as_str() != Some(actual.as_str()) {
                    return Err("Concurrent WASI scenario returned wrong sha256".into());
                }
                cases.push(row);
            }

            let mut src_hashes = BTreeMap::new();
            for rel in [
                "src/distribution.rs",
                "src/distribution/tests.rs",
                "src/distribution/tests/runtime.rs",
                "Cargo.toml",
                "Cargo.lock",
                "rust-toolchain.toml",
                "native-server-version",
            ] {
                src_hashes.insert(
                    rel.to_string(),
                    sha256_hex(&fs::read(root.join(rel)).map_err(|e| e.to_string())?),
                );
            }
            report["sourceSHA256"] = json!(src_hashes);
            report["passed"] = json!(cases.len() == 5);
            report["cases"] = Value::Array(cases);
            Ok(())
        })();
        let _ = fs::remove_dir_all(&scratch);
        inner
    })();

    if let Err(ref e) = res {
        report["error"] = json!(e);
    }
    fs::write(
        out.join("report.json"),
        format!("{}\n", serde_json::to_string_pretty(&report).unwrap()),
    )
    .map_err(|e| e.to_string())?;
    println!(
        "{}",
        json!({
            "passed": report["passed"],
            "cases": report["cases"].as_array().map_or(0, Vec::len),
            "error": report.get("error"),
        })
    );
    res
}
