use crate::package::*;
use crate::{toml_min, zip_store};

fn pkg_key(v: &Value) -> String {
    format!("{}-{}", vs(v, "name"), vs(v, "version"))
}
fn commit_all(root: &Path) -> Res<String> {
    git(root, "add|.")?;
    git(
        root,
        "commit|--quiet|--allow-empty|-m|Zed package acceptance fixture",
    )?;
    git(root, "rev-parse|HEAD")
}
fn custom_sec(name: &str, pay: &[u8]) -> Vec<u8> {
    let leb = |mut v: usize| {
        let mut out = Vec::new();
        while v >= 128 {
            out.push(((v & 127) | 128) as u8);
            v >>= 7;
        }
        out.push(v as u8);
        out
    };
    let body = [leb(name.len()).as_slice(), name.as_bytes(), pay].concat();
    [&[0u8][..], &leb(body.len()), &body].concat()
}
fn find_sub(h: &[u8], n: &[u8], s: usize) -> Option<usize> {
    let ok = !n.is_empty() && s + n.len() <= h.len();
    ok.then(|| h[s..].windows(n.len()).position(|w| w == n).map(|i| s + i))?
}
fn rep_once(h: &[u8], n: &[u8], rep: &[u8]) -> Res<Vec<u8>> {
    let i = opt!(find_sub(h, n, 0) => "Missing expected bytes for mutation");
    Ok([&h[..i], rep, &h[i + n.len()..]].concat())
}

fn verify_package(folder: &Path, source: &Path, wasm: &[u8], sha: &str) -> Res<Value> {
    let z = Some(std::ffi::OsStr::new("zip"));
    let ps = dir_paths(folder)?;
    let zips: Vec<_> = ps.iter().filter(|p| p.extension() == z).collect();
    ensure!(zips.len() == 1 => "Expected one installable adapter ZIP");
    let archive_name = zips[0].file_name().unwrap().to_string_lossy().to_string();
    let idx_bytes = rd(&folder.join("zed-adapter.json"))?;
    let idx: Value = serde_json::from_slice(&idx_bytes).map_err(err)?;
    let ext = toml_min::parse(&rd_s(&source.join("extension.toml"))?)?;
    let (ext_id, ext_ver) = (vs(&ext, "id"), vs(&ext, "version"));
    let ls = ext["language_servers"].as_object().unwrap();
    let srv = ls.keys().next().unwrap();
    ensure!(idx["sourceCommit"] == sha && idx["extensionId"] == ext_id && idx["version"] == ext_ver && idx["nativeServerVersion"] == native_ver(source)? && idx["target"] == "wasm32-wasip2" && idx["apiVersion"] == "0.7.0" && idx["editorAcceptance"] == "not-executed" => "zed-adapter.json metadata mismatch");
    ensure!(rd_s(&folder.join("SHA256SUMS"))?.lines().count() == 2 => "Unexpected SHA256SUMS entries");
    for n in [archive_name.as_str(), "zed-adapter.json"] {
        chk_sha(folder, n)?;
    }
    let zip_bytes = rd(zips[0])?;
    let (pfx, mut files) = (format!("{ext_id}/"), BTreeMap::new());
    for (name, attr, data) in zip_store::read_store(&zip_bytes)? {
        ensure!(name.starts_with(&pfx) && !name.contains("..") => "Unexpected member: {name}");
        ensure!(attr == zip_store::UNIX_REGULAR_FILE_ATTR => "Bad mode: {name}");
        let rel = name.strip_prefix(&pfx).unwrap().to_string();
        ensure!("extension.wasm extension.toml LICENSE MANIFEST.json".split(' ').any(|x| x == rel) || rel.starts_with("snippets/") || rel.starts_with("licenses/") => "Leaked: {rel}");
        files.insert(rel, data);
    }
    let idx_files = idx["files"].as_object().unwrap();
    ensure!(files.len() == idx_files.len() + 1 && !idx_files.contains_key("MANIFEST.json") && files.contains_key("MANIFEST.json") && idx_files.iter().all(|(n, h)| files.get(n).is_some_and(|b| sha256_hex(b) == h.as_str().unwrap())) => "Inventory or payload hash mismatch");
    ensure!(files["MANIFEST.json"] == idx_bytes && files["extension.wasm"] == wasm && files["LICENSE"] == rd(&source.join("LICENSE"))? => "Archive core payload differs");
    let packed = toml_min::parse(std::str::from_utf8(&files["extension.toml"]).map_err(err)?)?;
    ensure!(packed["id"] == ext_id && packed["lib"] == json!({"kind":"Rust","version":"0.7.0"}) && packed["language_servers"][srv]["language_ids"] == json!({"YAML":"yaml","Helm":"helm"}) => "Packed extension.toml mismatch");
    for sn in packed["snippets"].as_array().unwrap() {
        let n = sn.as_str().unwrap();
        ensure!(files[n] == rd(&source.join(n))? => "Packed snippet differs: {n}");
        ensure!(serde_json::from_slice::<Value>(&files[n]).map_err(err)?.as_object().is_some_and(|m| !m.is_empty()) => "Invalid snippet JSON: {n}");
    }
    let mut exp_pkgs = BTreeMap::new();
    for p in cargo_metadata_pkgs(source)? {
        exp_pkgs.insert(pkg_key(&p), p);
    }
    let notices =
        ok!(serde_json::from_slice::<Value>(&files["licenses/THIRD_PARTY.json"]) => e => "{e}");
    let arr = notices.as_array().unwrap();
    ensure!(arr.iter().map(pkg_key).collect::<BTreeSet<_>>() == exp_pkgs.keys().cloned().collect() => "Dependency notice inventory incomplete");
    let pins = rd_j(&source.join("licenses/upstream.json"))?;
    for n in arr {
        let (key, nfiles) = (pkg_key(n), n["files"].as_object().unwrap());
        let pkg = &exp_pkgs[&key];
        let dir = Path::new(vs(pkg, "manifest_path")).parent().unwrap();
        ensure!(n["license"] == pkg["license"] && !nfiles.is_empty() => "Bad license metadata: {key}");
        for (fname, hash) in nfiles {
            let mut orig = dir.join(fname);
            if n["source"]["kind"] == "upstream" {
                ensure!(n["source"]["commit"] == rd_j(&dir.join(".cargo_vcs_info.json"))?["git"]["sha1"] => "Upstream commit mismatch: {key}");
                orig = source.join(vs(&pins[&key]["files"][fname], "path"));
            } else if !orig.exists() {
                orig = dir.join(vs(pkg, "license_file"));
            }
            let act = &files[&format!("licenses/{key}/{fname}")];
            ensure!(act == &rd(&orig)? && sha256_hex(act) == hash.as_str().unwrap() => "License text mismatch: {key}/{fname}");
        }
    }
    let sys = rustc_sysroot(source)?.join("share/doc/rust");
    for s in "licenses/Apache-2.0.txt licenses/MIT.txt COPYRIGHT-library.html".split(' ') {
        let d = s.rsplit('/').next().unwrap();
        ensure!(files[&format!("licenses/rust/{d}")] == rd(&sys.join(s))? => "Rust license mismatch: {d}");
    }
    let inst = folder.join("installed");
    zip_store::extract_store(&zip_bytes, &inst)?;
    ensure!(dir_paths(&inst)?.iter().map(|p| p.file_name().unwrap()).eq([std::ffi::OsStr::new(ext_id)]) && rd(&inst.join(ext_id).join("extension.wasm"))? == wasm => "Extracted archive verification failed");
    let res = json!({"archive":archive_name,"sha256":sha256_hex(&zip_bytes),"files":idx_files.len(),"dependencies":arr.len()});
    Ok(res)
}

pub fn run(root: &Path, a: &[String]) -> Res<()> {
    let wp = req(a, "--wasm", "test-package")?;
    let orig = read_bounded(Path::new(&wp), 16 * 1024 * 1024)?;
    let out = init_out(Path::new(&req(a, "--output", "test-package")?))?;
    let (mut cases, mut pkg) = (Vec::new(), Value::Null);
    let err = with_temp("zed-package-acceptance-", |scratch| {
        let (exe, source) = (std::env::current_exe().map_err(err)?, scratch.join("source"));
        let skip = ["target", ".git", "artifacts", "__pycache__"];
        copy_tree(root, &source, &skip)?;
        let g = "init|--quiet;config|user.name|Adapter acceptance;config|user.email|adapter-acceptance@example.invalid;config|core.autocrlf|false";
        for spec in g.split(';') {
            git(&source, spec)?;
        }
        let mut sha = commit_all(&source)?;
        let wasm = scratch.join("adapter.wasm");
        wr(&wasm, &orig)?;
        let mtext = rd_s(&source.join("extension.toml"))?;
        let parsed = toml_min::parse(&mtext)?;
        let (ver, ext_id) = (vs(&parsed, "version").to_string(), vs(&parsed, "id").to_string());
        macro_rules! call {
            ($name:expr => $exp:expr => $msg:expr => $tag:expr => $s:expr) => {{
                let dest = scratch.join(format!("result-{}", $name));
                let tv = if $tag.is_empty() { format!("v{ver}") } else { $tag.into() };
                let mut c = Command::new(&exe);
                c.args(["package", "--wasm"]).arg(&wasm).arg("--output").arg(&dest);
                c.args(["--source-commit", $s, "--tag", &tv]).current_dir(&source);
                let res = ok!(c.output() => e => "{}: {e}", $name);
                wr(&out.join(format!("{}.stdout", $name)), &res.stdout)?;
                wr(&out.join(format!("{}.stderr", $name)), &res.stderr)?;
                let se = String::from_utf8_lossy(&res.stderr);
                let code = res.status.code().unwrap_or(-1);
                let ok = code == $exp && ($msg.is_empty() || se.contains($msg)) && ($exp == 0 || !dest.exists());
                let mut row = json!({"name":$name,"exitCode":code,"expectedExitCode":$exp,"passed":ok});
                if $exp != 0 {
                    row["noOutputOnFailure"] = (!dest.exists()).into();
                }
                cases.push(row);
                ensure!(ok => "{}: exit={code}, stderr={se}", $name);
                dest
            }};
        }
        let first = call!("real-wasm-package" => 0 => "" => "" => &sha);
        pkg = verify_package(&first, &source, &orig, &sha)?;
        let second = call!("repeat-package" => 0 => "" => "" => &sha);
        for n in [vs(&pkg, "archive"), "zed-adapter.json", "SHA256SUMS"] {
            ensure!(rd(&first.join(n))? == rd(&second.join(n))? => "Not deterministic: {n}");
        }
        call!("wrong-source-commit" => 2 => "exact clean committed source" => "" => &"0".repeat(40));
        call!("wrong-release-tag" => 2 => "Release tag" => &format!("zed-v{ver}") => &sha);

        let sn = parsed["snippets"][0].as_str().unwrap().to_string();
        let up = rd_j(&source.join("licenses/upstream.json"))?;
        let pin0 = up.as_object().unwrap().values().next().unwrap();
        let lrel = vs(pin0["files"].as_object().unwrap().values().next().unwrap(), "path");
        let (cb, lb) = (rd(&source.join("Cargo.toml"))?, rd(&source.join(lrel))?);
        macro_rules! src_case {
            ($n:expr => $rel:expr => $rep:expr => $exp:expr) => {{
                let p = source.join($rel);
                let bak = rd(&p)?;
                wr(&p, $rep)?;
                let cur = commit_all(&source)?;
                call!($n => 2 => $exp => "" => &cur);
                wr(&p, bak)?;
                commit_all(&source)?;
            }};
        }
        src_case!("wrong-extension-id" => "extension.toml" => mtext.replacen("id = \"", "id = \"other-", 1) => "Unexpected extension ID");
        src_case!("wrong-language-id" => "extension.toml" => mtext.replace("Helm = \"helm\"", "Helm = \"yaml\"") => "language IDs");
        src_case!("wrong-cargo-version" => "Cargo.toml" => rep_once(&cb, ver.as_bytes(), b"9.9.8-alpha.1")? => "Cargo and extension versions");
        src_case!("stale-native-pin" => "native-server-version" => b"9.9.8-alpha.1\n" => "WASM release metadata");
        src_case!("wrong-download-capability" => "extension.toml" => mtext.replacen("[\"lazysnail1024\", \"argo-workflows-lsp\",", "[\"lazysnail1024\", \"zed-argo-workflows\",", 1) => "download capability");
        src_case!("wrong-library-api" => "extension.toml" => format!("{mtext}\n[lib]\nkind=\"Rust\"\nversion=\"9.9.9\"\n") => "library declaration");
        src_case!("unsafe-resource" => "extension.toml" => mtext.replace(&sn, "../outside.json") => "Unsafe or duplicate adapter resource");
        src_case!("duplicate-resource" => "extension.toml" => mtext.replace(&format!("snippets = [\"{sn}\"]"), &format!("snippets = [\"{sn}\", \"{sn}\"]")) => "Unsafe or duplicate adapter resource");
        src_case!("invalid-snippet" => &sn => b"[]" => "Snippet resource must be a JSON object");
        src_case!("tampered-original-license" => lrel => [lb.as_slice(), b"changed"].concat() => "upstream license checksum mismatch");

        let (readme, snp) = (source.join("README.md"), source.join(&sn));
        let (rbak, sbak) = (rd(&readme)?, rd(&snp)?);
        sha = git(&source, "rev-parse|HEAD")?;
        wr(&readme, [rbak.as_slice(), b"dirty source\n"].concat())?;
        call!("dirty-adapter-source" => 2 => "exact clean committed source" => "" => &sha);
        wr(&readme, rbak)?;
        fs::remove_file(&snp).map_err(err)?;
        sha = commit_all(&source)?;
        call!("missing-snippet" => 2 => "bounded regular file" => "" => &sha);
        wr(&snp, sbak)?;
        sha = commit_all(&source)?;

        let api_at = opt!(find_sub(&orig, b"zed:api-version", 0) => "Missing zed:api-version") + 15;
        let nested = opt!(find_sub(&orig, b"\0asm", 4) => "Missing nested WASM module");
        let (mut wrong_api, mut bad_nested) = (orig.to_vec(), orig.to_vec());
        wrong_api[api_at..api_at + 6].copy_from_slice(b"\0\0\0\x08\0\0");
        bad_nested[nested..nested + 4].copy_from_slice(b"BAD!");
        let nb = rd_s(&source.join("native-server-version"))?;
        let rel = format!("{ext_id}\n{ver}\n{nb}");
        let rsec = format!("argo:release{rel}");
        ensure!(find_sub(&orig, rsec.as_bytes(), 0).is_some_and(|i| find_sub(&orig, rsec.as_bytes(), i + rsec.len()).is_none()) => "Expected one compiler-emitted release metadata section");
        let ch = ['9', '8'][ver.starts_with('9') as usize];
        let wrel = format!("argo:release{ext_id}\n{ch}{}\n{nb}", &ver[1..]);
        let no_api = rep_once(&orig, b"zed:api-version", b"bad:api-version")?;
        macro_rules! wasm_case {
            ($n:expr => $d:expr => $e:expr) => {{ wr(&wasm, $d)?; call!($n => 2 => $e => "" => &sha); }};
        }
        wasm_case!("truncated-wasm" => &orig[..orig.len() - 1] => "WASM");
        wasm_case!("native-bytes" => b"not a WASM component" => "wasm32-wasip2");
        wasm_case!("core-module-instead-of-component" => b"\0asm\x01\0\0\0" => "wasm32-wasip2");
        wasm_case!("invalid-nested-header" => &bad_nested => "nested WASM header");
        wasm_case!("missing-api-section" => &no_api => "Missing or duplicate");
        wasm_case!("wrong-api-section" => &wrong_api => "API version differs");
        wasm_case!("duplicate-api-section" => [orig.as_slice(), &custom_sec("zed:api-version", b"\0\0\0\x07\0\0")].concat() => "Missing or duplicate");
        wasm_case!("invalid-api-length" => [no_api.as_slice(), &custom_sec("zed:api-version", b"short")].concat() => "Invalid Zed API version section");
        wasm_case!("wrong-wasm-adapter-version" => rep_once(&orig, rsec.as_bytes(), wrel.as_bytes())? => "WASM release metadata");
        wasm_case!("wrong-wasm-extension-id" => rep_once(&orig, rsec.as_bytes(), format!("argo:releasex{}", &rel[1..]).as_bytes())? => "WASM release metadata");
        wasm_case!("duplicate-release-section" => [orig.as_slice(), &custom_sec("argo:release", rel.as_bytes())].concat() => "Missing or duplicate");
        wasm_case!("missing-release-section" => rep_once(&orig, b"argo:release", b"gone:release")? => "Missing or duplicate");
        wasm_case!("overflowing-section-length" => b"\0asm\x0d\0\x01\0\0\xff\xff\xff\xff\x1f" => "Overflowing WASM length");
        wr(&wasm, &orig)
    }).err();
    let ok = err.is_none() && !cases.is_empty() && cases.iter().all(|c| c["passed"] == true);
    let rep =
        json!({"passed":ok,"cases":cases,"package":pkg,"wasmSHA256":sha256_hex(&orig),"error":err});
    wr_j(&out.join("report.json"), &rep)?;
    let sum = json!({"passed":ok,"cases":rep["cases"].as_array().unwrap().len(),"package":rep["package"],"error":rep["error"]});
    println!("{sum}");
    ensure!(ok => err.unwrap_or_else(|| "test-package failed".into()));
    Ok(())
}
