use crate::package::*;
use crate::toml_min;
use std::io::Write;
fn gh_api(path: &str) -> Res<Value> {
    serde_json::from_slice(&cmd_out("gh", &["api", path], None)?).map_err(err)
}
pub fn run(root: &Path) -> Res<()> {
    let repo = ok!(std::env::var("GITHUB_REPOSITORY") => "Missing GITHUB_REPOSITORY");
    let ev = ok!(std::env::var("GITHUB_EVENT_PATH") => "Missing GITHUB_EVENT_PATH");
    let run = rd_j(Path::new(&ev))?["workflow_run"].clone();
    let r = repo.as_str();
    ensure!(run["repository"]["full_name"] == r && run["head_repository"]["full_name"] == r => "foreign release source");
    let id = opt!(run["id"].as_u64() => "missing workflow_run.id");
    let act = gh_api(&format!("/repos/{repo}/actions/runs/{id}"))?;
    let wf = gh_api(&format!("/repos/{repo}/actions/workflows/release.yml"))?;
    ensure!(act["workflow_id"] == wf["id"] && act["path"] == ".github/workflows/release.yml" => "wrong release workflow");
    ensure!(act["conclusion"] == "success" && act["status"] == "completed" => "upstream did not succeed");
    ensure!(matches!(act["event"].as_str(), Some("push" | "workflow_dispatch")) => "untrusted release event");
    ensure!(act["run_attempt"] == run["run_attempt"] && act["head_sha"] == run["head_sha"] => "release attempt/source mismatch");
    let commit = git(root, "rev-parse|HEAD")?;
    ensure!(act["head_sha"] == commit.as_str() => "checkout differs from release source");
    let ext = toml_min::parse(&rd_s(&root.join("extension.toml"))?)?;
    let ver = opt!(ext["version"].as_str() => "missing version").to_string();
    let tag = format!("v{ver}");
    let mut obj = gh_api(&format!("/repos/{repo}/git/ref/tags/{tag}"))?["object"].clone();
    for _ in 0..16 {
        if obj["type"] != "tag" {
            break;
        }
        let sha = opt!(obj["sha"].as_str() => "missing tag object sha");
        obj = gh_api(&format!("/repos/{repo}/git/tags/{sha}"))?["object"].clone();
    }
    ensure!(obj["type"] == "commit" && obj["sha"] == commit.as_str() => "tag source mismatch");
    let rel = gh_api(&format!("/repos/{repo}/releases/tags/{tag}"))?;
    ensure!(rel["tag_name"] == tag.as_str() && rel["draft"] == false && !vs(&rel, "published_at").is_empty() => "release not published");
    let assets = opt!(rel["assets"].as_array() => "missing release assets");
    let zip = format!("{}-{ver}.zip", repo.split('/').next_back().unwrap());
    for n in [zip.as_str(), "SHA256SUMS", "zed-adapter.json"] {
        let m: Vec<_> = assets.iter().filter(|a| a["name"] == n).collect();
        ensure!(m.len() == 1 && m[0]["state"] == "uploaded" && m[0]["size"].as_i64().unwrap_or(0) > 0 => "missing or duplicate release asset: {n}");
    }
    let out = root.join("artifacts/released-install");
    fs::create_dir_all(&out).map_err(err)?;
    let rec = json!({"schemaVersion":1,"repository":repo,"sourceCommit":commit,"version":ver,"releaseID":rel["id"],"runID":act["id"],"attempt":act["run_attempt"],"assets":rel["assets"]});
    wr_j(&out.join("release-identity.json"), &rec)?;
    if let Ok(p) = std::env::var("GITHUB_OUTPUT") {
        let mut o = fs::OpenOptions::new();
        let mut f = o.create(true).append(true).open(p).map_err(err)?;
        write!(f, "version={ver}\nsource={commit}\n").map_err(err)?;
    }
    Ok(())
}
