use crate::package::{sha256_hex, NATIVE_OWNER, NATIVE_REPO, SERVER_ID};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const EXPECTED_KINDS: [&str; 4] = [
    "Workflow",
    "WorkflowTemplate",
    "ClusterWorkflowTemplate",
    "CronWorkflow",
];

fn expand_snippet_body(lines: &[Value]) -> String {
    let mut joined = lines
        .iter()
        .map(|v| v.as_str().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    joined.push('\n');

    let bytes = joined.as_bytes();
    let mut out = String::with_capacity(joined.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            if let Some(close) = joined[i + 2..].find('}') {
                let inner = &joined[i + 2..i + 2 + close];
                if let Some((num, default)) = inner.split_once(':') {
                    if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
                        out.push_str(default);
                        i = i + 2 + close + 1;
                        continue;
                    }
                }
            }
        }
        if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            continue;
        }
        let ch = joined[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn download_pinned_binary(root: &Path, work: &Path) -> Result<PathBuf, String> {
    let native_version = fs::read_to_string(root.join("native-server-version"))
        .map_err(|e| e.to_string())?
        .trim()
        .to_string();
    let asset = format!("{SERVER_ID}-{native_version}-linux-amd64");
    let base = format!(
        "https://github.com/{NATIVE_OWNER}/{NATIVE_REPO}/releases/download/v{native_version}"
    );
    fs::create_dir_all(work).map_err(|e| e.to_string())?;
    for name in ["SHA256SUMS", asset.as_str()] {
        let dest = work.join(name);
        let status = Command::new("curl")
            .args([
                "-fLsS",
                "--retry",
                "3",
                "--connect-timeout",
                "15",
                "--max-time",
                "120",
                "-H",
                "User-Agent: zed-argo-workflows-ci",
                &format!("{base}/{name}"),
                "-o",
            ])
            .arg(&dest)
            .status()
            .map_err(|e| format!("Failed invoking curl for {name}: {e}"))?;
        if !status.success() {
            return Err(format!("Failed downloading {base}/{name}"));
        }
    }
    let sums = fs::read_to_string(work.join("SHA256SUMS")).map_err(|e| e.to_string())?;
    let expected: Vec<&str> = sums
        .lines()
        .filter_map(|line| {
            let (h, n) = line.split_once("  ")?;
            (n == asset).then_some(h)
        })
        .collect();
    let binary = work.join(&asset);
    let actual = sha256_hex(&fs::read(&binary).map_err(|e| e.to_string())?);
    if expected != vec![actual.as_str()] {
        return Err(format!("Pinned native SHA256 mismatch for {asset}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&binary)
            .map_err(|e| e.to_string())?
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&binary, perms).map_err(|e| e.to_string())?;
    }
    Ok(binary)
}

fn eval_snippets(snippets: &Value, binary: &Path, out: &Path) -> Result<Vec<Value>, String> {
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let map = snippets
        .as_object()
        .ok_or("snippets/yaml.json must be an object")?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let work = std::env::temp_dir().join(format!("wf-snippets-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&work).map_err(|e| e.to_string())?;

    let mut rows = Vec::new();
    let mut seen = Vec::new();

    let eval_res = (|| -> Result<(), String> {
        for (name, snippet) in map {
            let body = snippet["body"]
                .as_array()
                .ok_or("Snippet body must be an array")?;
            let text = expand_snippet_body(body);
            let kind = text
                .lines()
                .find_map(|l| l.strip_prefix("kind:").map(|s| s.trim().to_string()))
                .unwrap_or_default();
            seen.push(kind.clone());
            fs::write(work.join("case.yaml"), &text).map_err(|e| e.to_string())?;
            fs::write(out.join(format!("{kind}.input.yaml")), &text).map_err(|e| e.to_string())?;
            let run_out = Command::new(binary)
                .args([
                    "check",
                    "--root",
                    work.to_str().unwrap(),
                    "--target-version",
                    "3.6.0",
                    "--format",
                    "json",
                ])
                .output()
                .map_err(|e| format!("Failed invoking {}: {e}", binary.display()))?;
            fs::write(out.join(format!("{kind}.stdout")), &run_out.stdout)
                .map_err(|e| e.to_string())?;
            fs::write(out.join(format!("{kind}.stderr")), &run_out.stderr)
                .map_err(|e| e.to_string())?;
            let report: Value =
                serde_json::from_slice(&run_out.stdout).map_err(|e| e.to_string())?;
            let exit_zero = run_out.status.code() == Some(0);
            let complete = report["analysisComplete"].as_bool() == Some(true)
                && report["notEvaluated"].as_array().is_some_and(Vec::is_empty)
                && report["configurationErrors"]
                    .as_array()
                    .is_some_and(Vec::is_empty);
            let one_resource = report["filesAnalyzed"].as_i64() == Some(1)
                && report["resourcesAnalyzed"].as_i64() == Some(1);
            let clean_diags = report["diagnostics"].as_array().is_some_and(Vec::is_empty);
            let doc_target = snippet["prefix"]
                .as_str()
                .is_some_and(|p| p.starts_with("argo-wf-"))
                && snippet["description"]
                    .as_str()
                    .is_some_and(|d| d.contains("3.6.0"));
            let pass = exit_zero && complete && one_resource && clean_diags && doc_target;
            rows.push(json!({
                "name": name,
                "kind": kind,
                "exitCode": run_out.status.code().unwrap_or(-1),
                "assertions": {
                    "exitZero": exit_zero,
                    "completeAnalysis": complete,
                    "oneActualResource": one_resource,
                    "cleanDiagnostics": clean_diags,
                    "documentedTarget": doc_target,
                },
                "pass": pass,
            }));
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&work);
    eval_res?;

    let expected_set: BTreeSet<String> = EXPECTED_KINDS.iter().map(|s| s.to_string()).collect();
    let seen_set: BTreeSet<String> = seen.iter().cloned().collect();
    let exact_kinds = seen_set == expected_set;
    let one_per_kind = seen.len() == seen_set.len() && seen.len() == 4;
    rows.push(json!({
        "name": "four-owned-resource-kinds",
        "assertions": {
            "exactKinds": exact_kinds,
            "oneSnippetPerKind": one_per_kind,
        },
        "pass": exact_kinds && one_per_kind,
    }));

    fs::write(
        out.join("results.json"),
        format!("{}\n", serde_json::to_string_pretty(&rows).unwrap()),
    )
    .map_err(|e| e.to_string())?;
    let bin_bytes = fs::read(binary).map_err(|e| e.to_string())?;
    fs::write(
        out.join("manifest.json"),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&json!({
                "binarySha256": sha256_hex(&bin_bytes),
                "expectedKinds": EXPECTED_KINDS,
            }))
            .unwrap()
        ),
    )
    .map_err(|e| e.to_string())?;
    Ok(rows)
}

pub fn run(
    root: &Path,
    binary: Option<&Path>,
    download_pinned: bool,
    output: &Path,
) -> Result<(), String> {
    let out = if output.is_absolute() {
        output.to_path_buf()
    } else {
        std::env::current_dir().unwrap().join(output)
    };
    if out.exists() {
        return Err(format!("Output already exists: {}", out.display()));
    }
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dl_tmp =
        std::env::temp_dir().join(format!("wf-snippets-native-{}-{stamp}", std::process::id()));
    let resolved_bin = match (binary, download_pinned) {
        (Some(p), false) => p.to_path_buf(),
        (None, true) => download_pinned_binary(root, &dl_tmp)?,
        _ => return Err("Provide exactly one of --binary PATH or --download-pinned".into()),
    };

    let res = (|| -> Result<(), String> {
        let snippets_bytes =
            fs::read(root.join("snippets/yaml.json")).map_err(|e| e.to_string())?;
        let snippets: Value = serde_json::from_slice(&snippets_bytes).map_err(|e| e.to_string())?;
        let baseline = eval_snippets(&snippets, &resolved_bin, &out.join("baseline"))?;
        if baseline.len() != 5 || !baseline.iter().all(|r| r["pass"].as_bool() == Some(true)) {
            return Err("Unchanged snippet baseline failed".into());
        }

        // Single-fault negative control: strip spec: from the Workflow snippet only.
        let mut mutated = snippets.clone();
        let map = mutated.as_object_mut().unwrap();
        let wf_names: Vec<String> = map
            .iter()
            .filter(|(_, v)| {
                v["body"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|l| l.as_str() == Some("kind: Workflow")))
            })
            .map(|(k, _)| k.clone())
            .collect();
        if wf_names.len() != 1 {
            return Err("Mutation must select exactly one Workflow snippet".into());
        }
        let wf_name = &wf_names[0];
        let body = map[wf_name]["body"].as_array_mut().unwrap();
        let spec_idx = body
            .iter()
            .position(|l| l.as_str() == Some("spec:"))
            .ok_or("Workflow snippet missing spec: line")?;
        body.truncate(spec_idx);
        fs::write(
            out.join("mutant-snippets.json"),
            format!("{}\n", serde_json::to_string_pretty(&mutated).unwrap()),
        )
        .map_err(|e| e.to_string())?;

        let actual = eval_snippets(&mutated, &resolved_bin, &out.join("mutant"))?;
        let failed: Vec<String> = actual
            .iter()
            .filter(|r| r["pass"].as_bool() != Some(true))
            .map(|r| r["name"].as_str().unwrap_or("").to_string())
            .collect();
        let wf_row = actual
            .iter()
            .find(|r| r["name"].as_str() == Some(wf_name.as_str()))
            .ok_or("Missing mutated Workflow row")?;
        let pass = failed == vec![wf_name.clone()]
            && wf_row["assertions"]["exitZero"].as_bool() == Some(false)
            && wf_row["assertions"]["cleanDiagnostics"].as_bool() == Some(false);

        let report = json!({
            "pass": pass,
            "mutation": "remove only the Workflow spec",
            "binarySha256": sha256_hex(&fs::read(&resolved_bin).map_err(|e| e.to_string())?),
            "snippetSha256": sha256_hex(&snippets_bytes),
            "failedCases": failed,
        });
        fs::write(
            out.join("report.json"),
            format!("{}\n", serde_json::to_string_pretty(&report).unwrap()),
        )
        .map_err(|e| e.to_string())?;
        println!(
            "{}",
            json!({"passed": pass, "failedCases": report["failedCases"]})
        );
        if pass {
            Ok(())
        } else {
            Err("Workflow snippet negative control failed".into())
        }
    })();

    let _ = fs::remove_dir_all(&dl_tmp);
    res
}
