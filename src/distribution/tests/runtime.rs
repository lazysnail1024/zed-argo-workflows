//! Installer + filesystem operations execute in WASI; parent supplies Zed's host hooks.
use crate::distribution::{self, err, Host};
use serde_json::{json, Value};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::{env, fs};

fn req(val: Value) -> Result<Value, String> {
    let mut out = io::stdout().lock();
    writeln!(out, "\nARGO_CACHE_HOST:{val}").map_err(err)?;
    out.flush().map_err(err)?;
    drop(out);
    let mut line = String::new();
    io::stdin().read_line(&mut line).map_err(err)?;
    ensure!(!line.is_empty() && line.len() <= 64 * 1024 => "Missing or oversized runtime host reply");
    let r: Value = serde_json::from_str(&line).map_err(err)?;
    ensure!(r.get("error").and_then(Value::as_str).is_none() => "{}", r["error"].as_str().unwrap());
    Ok(opt!(r.get("result") => "Malformed runtime host reply").clone())
}
#[derive(Default)]
struct RuntimeHost(bool, usize, Vec<PathBuf>);
impl Host for RuntimeHost {
    fn fetch(&mut self, url: &str, dest: &Path, limit: u64) -> Result<(), String> {
        ensure!(!self.0 => "Runtime fixture is offline");
        self.1 += 1;
        req(json!({"op":"fetch","url":url,"path":dest,"limit":limit})).map(|_| ())
    }
    fn make_executable(&mut self, path: &Path) -> Result<(), String> {
        req(json!({"op":"chmod","path":path})).map(|_| ())
    }
    fn identity(&mut self, path: &Path) -> Result<Vec<u8>, String> {
        self.2.push(path.to_path_buf());
        let v = req(json!({"op":"identity","path":path}))?;
        Ok(opt!(v.as_str() => "Runtime identity is not a string").into())
    }
}
#[test]
fn wasi_cache_runtime() {
    let plat = env::var("ARGO_CACHE_PLATFORM").unwrap();
    let scen = env::var("ARGO_CACHE_SCENARIO").unwrap();
    let cli = env::var("ARGO_CACHE_CLIENT").unwrap();
    assert!(matches!(cli.as_str(), "a" | "b"));
    let mut ctrl = json!({"applicable":false});
    if plat == "windows-amd64" && scen == "fresh" {
        req(json!({"op":"lock-control"})).unwrap();
        let ren = fs::rename("lock-control", "lock-control-moved").unwrap_err();
        let rem = fs::remove_dir_all("lock-control").unwrap_err();
        assert!([ren.kind(), rem.kind()] == [io::ErrorKind::PermissionDenied; 2]);
        assert!(Path::new("lock-control/server.exe").is_file());
        ctrl = json!({"applicable":true,"rename":ren.to_string(),"remove":rem.to_string()});
    }
    let (mut h, ver) = (RuntimeHost::default(), distribution::server_version());
    let run = |h: &mut RuntimeHost| distribution::install(Path::new("servers"), &plat, ver, h);
    let intr = (scen == "interrupted").then(|| {
        let e = run(&mut h).unwrap_err();
        assert!(e.contains("runtime fixture interrupted transfer") && h.2.is_empty());
        e
    });
    let first = run(&mut h).unwrap();
    let mut sel = first.clone();
    if scen == "corrupt" {
        let man = first.with_file_name("SHA256SUMS");
        req(json!({"op":"corrupt","path":man})).unwrap();
        sel = run(&mut h).unwrap();
        assert!(first != sel && fs::read(&man).unwrap() == b"corrupted in-use cached manifest");
        assert!(distribution::digest(&first) == distribution::digest(&sel));
    }
    let fetches = h.1;
    h.0 = true;
    let off = run(&mut h).unwrap();
    let sha = distribution::digest(&sel).unwrap();
    assert!((scen == "concurrent" || sel == off) && sha == distribution::digest(&off).unwrap());
    assert!(h.2.iter().all(|p| p.is_file()) && fetches == h.1);
    let rep = json!({"passed":true,"target":env::consts::ARCH,"platform":plat,"scenario":scen,"client":cli,"first":first,"selected":sel,"offline":off,"sha256":sha,"fetches":h.1,"probePaths":h.2,"lockControl":ctrl,"interrupted":intr});
    fs::write(format!("guest-report-{cli}.json"), rep.to_string()).unwrap();
}
