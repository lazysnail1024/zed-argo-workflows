use crate::toml_min;
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::process::Command;

fn gh_api(path: &str) -> Result<Value, String> {
    let out = Command::new("gh")
        .args(["api", path])
        .output()
        .map_err(|e| format!("gh api {path} failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gh api {path} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

pub fn run(root: &Path) -> Result<(), String> {
    let repo = std::env::var("GITHUB_REPOSITORY").map_err(|_| "Missing GITHUB_REPOSITORY")?;
    let event_path = std::env::var("GITHUB_EVENT_PATH").map_err(|_| "Missing GITHUB_EVENT_PATH")?;
    let event: Value = serde_json::from_slice(&fs::read(&event_path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let run = &event["workflow_run"];
    if run["repository"]["full_name"].as_str() != Some(repo.as_str())
        || run["head_repository"]["full_name"].as_str() != Some(repo.as_str())
    {
        return Err("foreign release source".into());
    }
    let run_id = run["id"].as_u64().ok_or("missing workflow_run.id")?;
    let actual = gh_api(&format!("/repos/{repo}/actions/runs/{run_id}"))?;
    let workflow = gh_api(&format!("/repos/{repo}/actions/workflows/release.yml"))?;
    if actual["workflow_id"] != workflow["id"]
        || actual["path"].as_str() != Some(".github/workflows/release.yml")
    {
        return Err("wrong release workflow".into());
    }
    if actual["conclusion"].as_str() != Some("success")
        || actual["status"].as_str() != Some("completed")
    {
        return Err("upstream did not succeed".into());
    }
    if !matches!(actual["event"].as_str(), Some("push" | "workflow_dispatch")) {
        return Err("untrusted release event".into());
    }
    if actual["run_attempt"] != run["run_attempt"] || actual["head_sha"] != run["head_sha"] {
        return Err("release attempt/source mismatch".into());
    }

    let head_out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root)
        .output()
        .map_err(|e| e.to_string())?;
    let commit = String::from_utf8_lossy(&head_out.stdout).trim().to_string();
    if Some(commit.as_str()) != actual["head_sha"].as_str() {
        return Err("checkout differs from release source".into());
    }

    let ext = toml_min::parse(
        &fs::read_to_string(root.join("extension.toml")).map_err(|e| e.to_string())?,
    )?;
    let version = ext["version"]
        .as_str()
        .ok_or("missing version")?
        .to_string();
    let tag = format!("v{version}");

    let mut obj = gh_api(&format!("/repos/{repo}/git/ref/tags/{tag}"))?["object"].clone();
    for _ in 0..16 {
        if obj["type"].as_str() != Some("tag") {
            break;
        }
        let sha = obj["sha"].as_str().ok_or("missing tag object sha")?;
        obj = gh_api(&format!("/repos/{repo}/git/tags/{sha}"))?["object"].clone();
    }
    if obj["type"].as_str() != Some("commit") || obj["sha"].as_str() != Some(commit.as_str()) {
        return Err("tag source mismatch".into());
    }

    let release = gh_api(&format!("/repos/{repo}/releases/tags/{tag}"))?;
    if release["tag_name"].as_str() != Some(tag.as_str())
        || release["draft"].as_bool() != Some(false)
        || release["published_at"].as_str().unwrap_or("").is_empty()
    {
        return Err("release not published".into());
    }

    let repo_name = repo.split('/').next_back().unwrap();
    let required = [
        format!("{repo_name}-{version}.zip"),
        "SHA256SUMS".into(),
        "zed-adapter.json".into(),
    ];
    let assets = release["assets"]
        .as_array()
        .ok_or("missing release assets")?;
    for name in &required {
        let matches: Vec<&Value> = assets
            .iter()
            .filter(|a| a["name"].as_str() == Some(name.as_str()))
            .collect();
        if matches.len() != 1
            || matches[0]["state"].as_str() != Some("uploaded")
            || matches[0]["size"].as_i64().unwrap_or(0) <= 0
        {
            return Err(format!("missing or duplicate release asset: {name}"));
        }
    }

    let out_dir = root.join("artifacts/released-install");
    fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let record = json!({
        "schemaVersion": 1,
        "repository": repo,
        "sourceCommit": commit,
        "version": version,
        "releaseID": release["id"],
        "runID": actual["id"],
        "attempt": actual["run_attempt"],
        "assets": release["assets"],
    });
    fs::write(
        out_dir.join("release-identity.json"),
        format!("{}\n", serde_json::to_string_pretty(&record).unwrap()),
    )
    .map_err(|e| e.to_string())?;

    if let Ok(gh_out) = std::env::var("GITHUB_OUTPUT") {
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(gh_out)
            .map_err(|e| e.to_string())?;
        writeln!(f, "version={version}").map_err(|e| e.to_string())?;
        writeln!(f, "source={commit}").map_err(|e| e.to_string())?;
    }
    Ok(())
}
