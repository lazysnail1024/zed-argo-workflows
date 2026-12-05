use crate::package::*;
use crate::{toml_min, zip_store};

const PW_A: &str =
    "    Move-Item -LiteralPath $staged -Destination $target\n    $activated = $true";
const SH_A: &str = "mv \"$staged\" \"$target\"\nactivated=true";
const PW_M: &str = "    throw \"injected activation failure\"\n    $activated = $true";
const SH_M: &str = "false # injected activation failure\nactivated=true";

fn snapshot_tree(dir: &Path) -> Res<Option<BTreeMap<String, String>>> {
    if !dir.exists() {
        return Ok(None);
    }
    let (mut map, mut stack) = (BTreeMap::new(), vec![dir.to_path_buf()]);
    while let Some(cur) = stack.pop() {
        for p in dir_paths(&cur)? {
            if p.is_dir() {
                stack.push(p);
            } else if p.is_file() {
                let rel = p.strip_prefix(dir).unwrap().to_string_lossy();
                map.insert(rel.replace('\\', "/"), sha256_hex(&rd(&p)?));
            }
        }
    }
    Ok(Some(map))
}

pub fn run(root: &Path, a: &[String]) -> Res<()> {
    let (commit, req_ver) = (flag(a, "--source-commit")?, flag(a, "--version")?);
    let assets_dir = flag(a, "--assets-dir")?.map(PathBuf::from);
    let report_dir = flag(a, "--report")?.map(PathBuf::from);
    ensure!(commit.as_deref().is_none_or(|s| s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))) => "Expected 40-char lowercase hex --source-commit");
    let ext = toml_min::parse(&rd_s(&root.join("extension.toml"))?)?;
    let (id, sver) = (vs(&ext, "id").to_string(), vs(&ext, "version").to_string());
    let ver = req_ver.unwrap_or_else(|| sver.clone());
    let raw_repo = vs(&ext, "repository");
    let repo = raw_repo.trim_start_matches("https://github.com/");
    let nat = native_ver(root)?;
    let mode = ["published-release", "candidate-assets"][assets_dir.is_some() as usize];
    let (mut cases, mut manifest) = (Vec::new(), Value::Null);
    let res = with_temp("zed-alpha-file-install-", |tmp| {
        ensure!(rd_s(&root.join("install.sh"))?.lines().filter_map(|l| l.strip_prefix("version=")).eq([sver.as_str()]) => "Shell installer default differs");
        ensure!(rd_s(&root.join("install.ps1"))?.lines().filter_map(|l| l.trim().strip_prefix("[string]$Version = '")?.strip_suffix("',")).eq([sver.as_str()]) => "PowerShell installer default differs");
        let home = tmp.join("User Home With Spaces");
        let xdg = tmp.join("XDG Data With Spaces");
        let local = tmp.join("Local App Data With Spaces");
        fs::create_dir_all(&home).map_err(err)?;
        let installed = if cfg!(windows) {
            local.join("Zed/extensions/installed")
        } else if cfg!(target_os = "macos") {
            home.join("Library/Application Support/Zed/extensions/installed")
        } else {
            xdg.join("zed/extensions/installed")
        };
        let target = installed.join(&id);
        let state_dir = installed.parent().unwrap().join(".alpha-installer");
        let prev = state_dir.join(format!("{id}.previous"));
        let mut env: BTreeMap<String, String> = std::env::vars().collect();
        env.insert("HOME".into(), home.to_string_lossy().into());
        env.insert("XDG_DATA_HOME".into(), xdg.to_string_lossy().into());
        env.insert("LOCALAPPDATA".into(), local.to_string_lossy().into());
        let orig_script = root.join(win("install.ps1", "install.sh"));
        let (mut script, mut host) = (orig_script.clone(), "powershell.exe".to_string());
        let zip_name = format!("{}-{ver}.zip", repo.split('/').next_back().unwrap());
        let af = win("-AssetsDir", "--assets-dir");
        let aopt = |d: &Path| [af.to_string(), d.to_string_lossy().into()];
        let rb = [win("-Rollback", "--rollback").to_string()];
        let assets = tmp.join("actual release assets");
        let check_id = |dir: &Path| -> Res<Value> {
            let m = rd_j(&dir.join("MANIFEST.json"))?;
            ensure!(m["extensionId"] == id && m["version"] == ver => "Installed MANIFEST.json mismatch");
            ensure!(fs::metadata(dir.join("extension.wasm")).map_err(err)?.len() > 1000 && dir.join("extension.toml").is_file() => "Installed extension files invalid");
            if let Some(c) = &commit {
                ensure!(ver == sver && m["sourceCommit"] == *c && m["nativeServerVersion"] == nat => "Installed source commit, version, or native pin differs");
            }
            for (n, dig) in m["files"].as_object().unwrap() {
                let p = dir.join(n);
                ensure!(p.is_file() && sha256_hex(&rd(&p)?) == dig.as_str().unwrap() => "Installed payload differs: {n}");
            }
            Ok(m)
        };
        macro_rules! run_c {
            ($lbl:expr => $opts:expr => $ok:expr) => {{
                let mut full: Vec<String> = vec![win("-Version", "--version").into(), ver.clone()];
                full.extend_from_slice($opts);
                let mut cmd = if cfg!(windows) {
                    let mut c = Command::new(&host);
                    c.args("-NoProfile -NonInteractive -ExecutionPolicy Bypass -File".split(' '));
                    c
                } else {
                    Command::new("sh")
                };
                cmd.arg(&script).args(&full).env_clear().envs(&env);
                let out = ok!(cmd.output() => e => "{}: failed running installer: {e}", $lbl);
                let code = out.status.code().unwrap_or(-1);
                let so = String::from_utf8_lossy(&out.stdout);
                let se = String::from_utf8_lossy(&out.stderr);
                let comb = format!("{so}{se}");
                let st = comb.char_indices().rev().nth(799).map_or(0, |(i, _)| i);
                cases.push(json!({"case":$lbl,"exitCode":code,"requestedVersion":ver,"expectedSuccess":$ok,"passed":(code == 0) == $ok,"output":&comb[st..]}));
                ensure!((code == 0) == $ok => "{}: exit={code}\n{so}\n{se}", $lbl);
                let pfx = format!(".{id}.install.");
                if state_dir.exists() {
                    ensure!(!dir_paths(&state_dir)?.iter().any(|p| p.file_name().unwrap().to_string_lossy().starts_with(&pfx)) => "{}: staging dir left", $lbl);
                }
                ensure!(dir_paths(&installed)?.iter().map(|p| p.file_name().unwrap()).eq([std::ffi::OsStr::new(&id)]) => "{}: unexpected installed entries", $lbl);
                so.into_owned()
            }};
            ($lbl:expr => $opts:expr => $ok:expr => $et:expr => $ep:expr => $msg:expr) => {{
                run_c!($lbl => $opts => $ok);
                ensure!(snapshot_tree(&target)? == $et && snapshot_tree(&prev)? == $ep => "{}", $msg);
            }};
        }
        fs::create_dir_all(&assets).map_err(err)?;
        if let Some(cand) = &assets_dir {
            for n in ["SHA256SUMS", zip_name.as_str()] {
                fs::copy(cand.join(n), assets.join(n)).map_err(err)?;
            }
            run_c!("initial-offline-install" => &aopt(&assets) => true);
        } else {
            run_c!("online-real-release" => &[] => true);
            dl_rel(repo, &ver, &assets, &zip_name, [0, 0])?;
        }
        manifest = check_id(&target)?;
        let orig = snapshot_tree(&target)?;
        ensure!(orig.is_some() && !prev.exists() => "Unexpected initial install state");
        let wp = target.join("extension.wasm");
        let t0 = fs::metadata(&wp).and_then(|x| x.modified()).map_err(err)?;
        run_c!("no-backup-rollback-refused" => &rb => false);
        ensure!(snapshot_tree(&target)? == orig => "Failed rollback mutated installed directory");
        let idemp = run_c!("idempotent-reinstall" => &aopt(&assets) => true);
        ensure!(idemp.contains("Already installed") && snapshot_tree(&target)? == orig && !prev.exists() && fs::metadata(&wp).and_then(|x| x.modified()).map_err(err)? == t0 => "Idempotence failed: {idemp}");
        wr(&target.join("old-adapter-marker.txt"), "previous install\n")?;
        let (old, ao) = (snapshot_tree(&target)?, aopt(&assets));
        run_c!("upgrade-and-retain-backup" => &ao => true => orig => old => "upgrade-and-retain-backup");
        run_c!("explicit-rollback" => &rb => true => old => orig => "explicit-rollback");
        run_c!("rollback-is-reversible" => &rb => true => orig => old => "rollback-is-reversible");
        let orig_zip = rd(&assets.join(&zip_name))?;
        let mut bad_e = BTreeMap::new();
        let wm = format!("{id}/MANIFEST.json");
        let from = format!("\"extensionId\": \"{id}\"");
        for (name, _, mut data) in zip_store::read_store(&orig_zip)? {
            if name == wm {
                let s = String::from_utf8(data).map_err(err)?;
                data = s.replace(&from, "\"extensionId\": \"wrong-lsp\"").into();
            }
            bad_e.insert(name, data);
        }
        let bad_zip = zip_store::write_deterministic(&bad_e)?;
        let s0 = rd_s(&assets.join("SHA256SUMS"))?;
        let bad_sums = s0.replace(&sha256_hex(&orig_zip), &"0".repeat(64));
        let sl = |b: &[u8]| format!("{}  {zip_name}\n", sha256_hex(b));
        macro_rules! reject {
            ($lbl:expr => $dn:expr => $z:expr => $s:expr) => {{
                let d = tmp.join($dn);
                copy_tree(&assets, &d, &[])?;
                if let Some(z) = $z { wr(&d.join(&zip_name), z)?; }
                if let Some(s) = $s { wr(&d.join("SHA256SUMS"), s)?; }
                run_c!($lbl => &aopt(&d) => false => orig => old => "Rejected install mutated tree");
            }};
        }
        reject!("reject-mismatched-checksum" => "bad checksum" => Option::<Vec<u8>>::None => Some(bad_sums));
        reject!("reject-corrupt-download" => "corrupt archive" => Some([orig_zip.as_slice(), b"corrupt!"].concat()) => Option::<String>::None);
        reject!("reject-invalid-zip-even-when-hash-matches" => "invalid zip" => Some(b"invalid zip".to_vec()) => Some(sl(b"invalid zip")));
        reject!("reject-wrong-adapter-identity" => "wrong id" => Some(bad_zip.clone()) => Some(sl(&bad_zip)));
        let inj = tmp.join(orig_script.file_name().unwrap());
        let txt = rd_s(&orig_script)?.replace("\r\n", "\n");
        let (anc, mut_c) = (win(PW_A, SH_A), win(PW_M, SH_M));
        ensure!(txt.matches(anc).count() == 1 => "Activation fault injection lost its target");
        wr(&inj, txt.replace(anc, mut_c))?;
        wr(&target.join("need-replacement.txt"), "mutated\n")?;
        let before = snapshot_tree(&target)?;
        script = inj;
        run_c!("recover-after-activation-failure" => &ao => false => before => old => "Activation failure did not restore prior state");
        script = orig_script;
        run_c!("repair-after-failure" => &ao => true => orig => before => "Repair after failure mismatch");
        fs::rename(&target, tmp.join("active-before-interruption")).map_err(err)?;
        run_c!("recover-missing-active-directory" => &ao => true => orig => before => "Recovery of missing active dir failed");
        if cfg!(windows) {
            host = "pwsh".into();
            run_c!("powershell-7-compatibility" => &ao => true);
        }
        if cfg!(target_os = "linux") {
            env.remove("XDG_DATA_HOME");
            run_c!("linux-home-default" => &ao => true);
            check_id(&home.join(".local/share/zed/extensions/installed").join(&id))?;
        }
        Ok(())
    });
    let rep = json!({"repository":repo,"nativeRepository":NATIVE_GH,"serverId":SERVER_ID,"mode":mode,"sourceAdapterVersion":sver,"exercisedReleaseVersion":ver,"platform":std::env::consts::OS,"installerDefaultsMatchSource":true,"scope":"filesystem-only; Zed GUI not launched","cases":cases,"passed":res.is_ok(),"sourceCommit":commit,"installedManifest":manifest,"error":res.as_ref().err()});
    if let Some(rdir) = report_dir {
        fs::create_dir_all(&rdir).map_err(err)?;
        wr_j(&rdir.join("report.json"), &rep)?;
    }
    if res.is_ok() {
        let n = rep["cases"].as_array().unwrap().len();
        println!("PASS {repo} ({mode}): source adapter {sver}, exercised {ver}; {n} isolated filesystem acceptance cases on {}", std::env::consts::OS);
    }
    res
}
