use crate::package::*;
const KINDS: &str = "Workflow WorkflowTemplate ClusterWorkflowTemplate CronWorkflow";
fn expand_body(lines: &[Value]) -> String {
    let mut s = String::new();
    for l in lines {
        s.push_str(l.as_str().unwrap_or(""));
        s.push('\n');
    }
    let (b, mut out, mut i) = (s.as_bytes(), String::with_capacity(s.len()), 0);
    while i < b.len() {
        if b[i] == b'$' && b.get(i + 1) == Some(&b'{') {
            if let Some(e) = s[i + 2..].find('}') {
                if let Some((n, d)) = s[i + 2..i + 2 + e].split_once(':') {
                    if !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) {
                        out.push_str(d);
                        i += e + 3;
                        continue;
                    }
                }
            }
        } else if b[i] == b'$' && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            i += 1 + b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}
fn eval_snippets(snippets: &Value, bin: &Path, out: &Path) -> Res<Vec<Value>> {
    fs::create_dir_all(out).map_err(err)?;
    let map = opt!(snippets.as_object() => "snippets/yaml.json must be an object");
    let (mut rows, mut seen) = (Vec::new(), Vec::new());
    with_temp("wf-snippets-", |work| {
        for (name, sn) in map {
            let text = expand_body(opt!(sn["body"].as_array() => "Snippet body must be an array"));
            let ln = text.lines().find(|l| l.starts_with("kind:")).unwrap_or("");
            let k = ln.trim_start_matches("kind:").trim();
            seen.push(k.to_string());
            wr(&work.join("case.yaml"), &text)?;
            wr(&out.join(format!("{k}.input.yaml")), &text)?;
            let mut c = Command::new(bin);
            c.args(["check", "--root"]).arg(work);
            c.args(["--target-version", "3.6.0", "--format", "json"]);
            let r = ok!(c.output() => e => "Failed invoking {}: {e}", bin.display());
            wr(&out.join(format!("{k}.stdout")), &r.stdout)?;
            wr(&out.join(format!("{k}.stderr")), &r.stderr)?;
            let j: Value = serde_json::from_slice(&r.stdout).map_err(err)?;
            let z = |f: &str| j[f].as_array().is_some_and(Vec::is_empty);
            let (e0, cl) = (r.status.code() == Some(0), z("diagnostics"));
            let cp = j["analysisComplete"] == true && z("notEvaluated") && z("configurationErrors");
            let one = j["filesAnalyzed"] == 1 && j["resourcesAnalyzed"] == 1;
            let doc =
                vs(sn, "prefix").starts_with("argo-wf-") && vs(sn, "description").contains("3.6.0");
            rows.push(json!({"name":name,"kind":k,"exitCode":r.status.code().unwrap_or(-1),"assertions":{"exitZero":e0,"completeAnalysis":cp,"oneActualResource":one,"cleanDiagnostics":cl,"documentedTarget":doc},"pass":e0 && cp && one && cl && doc}));
        }
        Ok(())
    })?;
    let kinds: Vec<&str> = KINDS.split(' ').collect();
    let set: BTreeSet<&str> = seen.iter().map(String::as_str).collect();
    let ex = set == kinds.iter().copied().collect();
    let one = seen.len() == 4 && set.len() == 4;
    rows.push(json!({"name":"four-owned-resource-kinds","assertions":{"exactKinds":ex,"oneSnippetPerKind":one},"pass":ex && one}));
    wr_j(&out.join("results.json"), &Value::Array(rows.clone()))?;
    let man = json!({"binarySha256":sha256_hex(&rd(bin)?),"expectedKinds":kinds});
    wr_j(&out.join("manifest.json"), &man)?;
    Ok(rows)
}
pub fn run(root: &Path, a: &[String]) -> Res<()> {
    let bin_arg = flag(a, "--binary")?.map(PathBuf::from);
    let download = a.iter().any(|x| x == "--download-pinned");
    let out = init_out(Path::new(&req(a, "--output", "test-snippets")?))?;
    with_temp("wf-snippets-native-", |tmp| {
        let bin = match (bin_arg.as_deref(), download) {
            (Some(p), false) => p.to_path_buf(),
            (None, true) => {
                let ver = native_ver(root)?;
                let asset = format!("{SERVER_ID}-{ver}-linux-amd64");
                dl_rel(NATIVE_GH, &ver, tmp, &asset, [0, 0])?;
                let p = tmp.join(&asset);
                set_exec(&p)?;
                p
            }
            _ => return Err("Provide exactly one of --binary PATH or --download-pinned".into()),
        };
        let bytes = rd(&root.join("snippets/yaml.json"))?;
        let mut snips: Value = serde_json::from_slice(&bytes).map_err(err)?;
        let base = eval_snippets(&snips, &bin, &out.join("baseline"))?;
        ensure!(base.len() == 5 && base.iter().all(|r| r["pass"] == true) => "Unchanged snippet baseline failed");
        let map = snips.as_object_mut().unwrap();
        let (kw, mut wfs) = (json!("kind: Workflow"), Vec::new());
        for (k, v) in map.iter() {
            if v["body"].as_array().is_some_and(|a| a.contains(&kw)) {
                wfs.push(k.clone());
            }
        }
        ensure!(wfs.len() == 1 => "Mutation must select exactly one Workflow snippet");
        let body = map[&wfs[0]]["body"].as_array_mut().unwrap();
        let i = opt!(body.iter().position(|l| l == "spec:") => "Missing spec: line");
        body.truncate(i);
        wr_j(&out.join("mutant-snippets.json"), &snips)?;
        let actual = eval_snippets(&snips, &bin, &out.join("mutant"))?;
        let fail = actual.iter().filter(|r| r["pass"] != true);
        let failed: Vec<_> = fail.map(|r| vs(r, "name").to_string()).collect();
        let row = opt!(actual.iter().find(|r| r["name"] == wfs[0]) => "Missing Workflow row");
        let a = &row["assertions"];
        let pass = failed == wfs && a["exitZero"] == false && a["cleanDiagnostics"] == false;
        let rep = json!({"pass":pass,"mutation":"remove only the Workflow spec","binarySha256":sha256_hex(&rd(&bin)?),"snippetSha256":sha256_hex(&bytes),"failedCases":failed});
        wr_j(&out.join("report.json"), &rep)?;
        let sum = json!({"passed":pass,"failedCases":rep["failedCases"]});
        println!("{sum}");
        ensure!(pass => "Workflow snippet negative control failed");
        Ok(())
    })
}
