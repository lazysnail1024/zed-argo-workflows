#!/usr/bin/env python3
"""Black-box file-install acceptance for the standalone Argo Workflows Zed adapter.

Supports both online public GitHub Release verification and --assets-dir
candidate verification. Does not start Zed or claim GUI/LSP acceptance.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import urllib.request
import zipfile


ROOT = Path(__file__).resolve().parents[1]
EXTENSION = tomllib.loads((ROOT / "extension.toml").read_text())
ID = EXTENSION["id"]
SOURCE_VERSION = EXTENSION["version"]
REPO = EXTENSION["repository"].removeprefix("https://github.com/")
IS_WINDOWS = sys.platform == "win32"
SCRIPT = ROOT / ("install.ps1" if IS_WINDOWS else "install.sh")


def execution_identity():
    tested_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    return {
        "repository": os.environ.get("GITHUB_REPOSITORY", REPO),
        "testedSHA": tested_sha,
        "runID": os.environ.get("GITHUB_RUN_ID", "local"),
        "attempt": os.environ.get("GITHUB_RUN_ATTEMPT", "1"),
    }


def download(version, output):
    output.mkdir(parents=True)
    name = f"{REPO.split('/')[-1]}-{version}.zip"
    base = f"https://github.com/{REPO}/releases/download/v{version}"
    for asset in ("SHA256SUMS", name):
        request = urllib.request.Request(f"{base}/{asset}", headers={"User-Agent": "zed-install-e2e"})
        with urllib.request.urlopen(request, timeout=120) as response:
            (output / asset).write_bytes(response.read())
    digest = hashlib.sha256((output / name).read_bytes()).hexdigest()
    lines = (output / "SHA256SUMS").read_text().splitlines()
    assert lines.count(f"{digest}  {name}") == 1, f"Published SHA256SUMS mismatch: {name}"
    return name


def snapshot(folder):
    if not folder.exists():
        return None
    return {str(p.relative_to(folder)): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in folder.rglob("*") if p.is_file()}


def check_identity(folder, version):
    manifest = json.loads((folder / "MANIFEST.json").read_text())
    assert manifest["extensionId"] == ID and manifest["version"] == version
    assert (folder / "extension.wasm").stat().st_size > 1000
    assert (folder / "extension.toml").is_file()
    for name, digest in manifest["files"].items():
        path = folder / name
        assert path.is_file() and hashlib.sha256(path.read_bytes()).hexdigest() == digest, (
            "Installed payload differs: " + name
        )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--report", type=Path)
    parser.add_argument("--source-commit", help="Require the current candidate or published source commit")
    parser.add_argument("--version", default=SOURCE_VERSION,
                        help="Exact adapter version; defaults to the source version, never falls back")
    parser.add_argument("--assets-dir", type=Path,
                        help="Verify a local candidate package directory instead of downloading a published GitHub Release")
    args = parser.parse_args()
    version = args.version
    archive_name = f"{REPO.split('/')[-1]}-{version}.zip"
    mode = "candidate-assets" if args.assets_dir is not None else "published-release"
    cases = []
    report = {
        "executionIdentity": execution_identity(),
        "testSha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "installerSha256": hashlib.sha256(SCRIPT.read_bytes()).hexdigest(),
        "repository": REPO,
        "mode": mode,
        "sourceAdapterVersion": SOURCE_VERSION,
        "exercisedReleaseVersion": version,
        "platform": sys.platform,
        "scope": "filesystem-only; Zed GUI not launched",
        "passed": False,
        "cases": cases,
    }

    def save_report():
        if args.report:
            args.report.mkdir(parents=True, exist_ok=True)
            (args.report / "report.json").write_text(json.dumps(report, indent=2) + "\n")

    save_report()
    shell_defaults = re.findall(r"(?m)^version=([^\r\n]+)$", (ROOT / "install.sh").read_text())
    powershell_defaults = re.findall(
        r"(?m)^\s*\[string\]\$Version\s*=\s*'([^']+)',\s*$",
        (ROOT / "install.ps1").read_text(),
    )
    assert shell_defaults == [SOURCE_VERSION], "Shell installer default differs from source adapter version"
    assert powershell_defaults == [SOURCE_VERSION], "PowerShell installer default differs from source adapter version"
    report["installerDefaultsMatchSource"] = True
    save_report()

    with tempfile.TemporaryDirectory(prefix="zed-alpha-file-install-") as temporary:
        root = Path(temporary)
        home = root / "User Home With Spaces"
        home.mkdir()
        env = os.environ.copy()
        env["HOME"] = str(home)
        env["XDG_DATA_HOME"] = str(root / "XDG Data With Spaces")
        env["LOCALAPPDATA"] = str(root / "Local App Data With Spaces")
        installed = ((Path(env["LOCALAPPDATA"]) / "Zed/extensions/installed") if IS_WINDOWS
                     else ((home / "Library/Application Support/Zed/extensions/installed")
                           if sys.platform == "darwin" else
                           (Path(env["XDG_DATA_HOME"]) / "zed/extensions/installed")))
        target = installed / ID
        state_dir = installed.parent / ".alpha-installer"
        previous = state_dir / f"{ID}.previous"

        def run(label, *options, expected_success=True, script=SCRIPT, process_env=env,
                windows_host="powershell.exe"):
            version_flag = "-Version" if IS_WINDOWS else "--version"
            if version_flag not in options:
                options = (version_flag, version, *options)
            requested_version = options[options.index(version_flag) + 1]
            if IS_WINDOWS:
                command = [windows_host, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                           "-File", str(script), *options]
            else:
                command = ["sh", str(script), *options]
            result = subprocess.run(command, env=process_env, capture_output=True, text=True,
                                    timeout=240)
            successful = result.returncode == 0
            cases.append({
                "case": label, "exitCode": result.returncode,
                "requestedVersion": requested_version,
                "expectedSuccess": expected_success,
                "output": (result.stdout + result.stderr)[-800:],
            })
            save_report()
            assert successful == expected_success, f"{label}: {result.stdout}\n{result.stderr}"
            assert not list(state_dir.glob(f".{ID}.install.*")), f"{label}: staging was not cleaned"
            assert sorted(p.name for p in installed.iterdir()) == [ID], (
                f"{label}: backup or staging leaked into Zed's installed directory"
            )
            return result

        def opts(assets_path):
            return (["-AssetsDir", str(assets_path)] if IS_WINDOWS else
                    ["--assets-dir", str(assets_path)])

        def rollback():
            return ("-Rollback",) if IS_WINDOWS else ("--rollback",)

        assets = root / "actual release assets"
        if args.assets_dir is not None:
            candidate_dir = args.assets_dir.resolve()
            assets.mkdir(parents=True)
            for asset in ("SHA256SUMS", archive_name):
                shutil.copyfile(candidate_dir / asset, assets / asset)
            run("initial-offline-install", *opts(assets))
        else:
            # Exercise the actual online download path (shell curl / Windows Invoke-WebRequest).
            run("online-real-release")
            download(version, assets)

        check_identity(target, version)
        if args.source_commit:
            installed_manifest = json.loads((target / "MANIFEST.json").read_text())
            assert installed_manifest["sourceCommit"] == args.source_commit, (
                "Installed source differs from release workflow"
            )
            assert version == SOURCE_VERSION, "Current publication version differs from checkout"
            assert installed_manifest["nativeServerVersion"] == (ROOT / "native-server-version").read_text().strip(), (
                "Installed native pin differs from source"
            )
            report["sourceCommit"] = args.source_commit
            report["installedManifest"] = installed_manifest
            save_report()
        original = snapshot(target)
        assert original and previous.exists() is False
        original_timestamp = (target / "extension.wasm").stat().st_mtime_ns
        run("no-backup-rollback-refused", *rollback(), expected_success=False)
        assert snapshot(target) == original

        result = run("idempotent-reinstall", *opts(assets))
        assert "Already installed" in result.stdout, (
            f"Idempotence was not detected: {result.stdout!r} {result.stderr!r}; "
            f"same tree: {snapshot(target) == original}; backup: {previous.exists()}"
        )
        assert snapshot(target) == original and not previous.exists()
        assert (target / "extension.wasm").stat().st_mtime_ns == original_timestamp

        (target / "old-adapter-marker.txt").write_text("previous install\n")
        old = snapshot(target)
        run("upgrade-and-retain-backup", *opts(assets))
        assert snapshot(target) == original and snapshot(previous) == old
        run("explicit-rollback", *rollback())
        assert snapshot(target) == old and snapshot(previous) == original
        run("rollback-is-reversible", *rollback())
        assert snapshot(target) == original and snapshot(previous) == old

        def unchanged():
            assert snapshot(target) == original and snapshot(previous) == old

        bad_hash = root / "bad checksum"
        shutil.copytree(assets, bad_hash)
        sums = bad_hash / "SHA256SUMS"
        sums.write_text(sums.read_text().replace(
            hashlib.sha256((assets / archive_name).read_bytes()).hexdigest(), "0" * 64))
        run("reject-mismatched-checksum", *opts(bad_hash), expected_success=False)
        unchanged()

        bad_zip = root / "corrupt downloaded archive"
        shutil.copytree(assets, bad_zip)
        with (bad_zip / archive_name).open("ab") as stream:
            stream.write(b"corrupt!")
        run("reject-corrupt-download", *opts(bad_zip), expected_success=False)
        unchanged()

        bad_payload = root / "invalid zip with matching checksum"
        shutil.copytree(assets, bad_payload)
        (bad_payload / archive_name).write_bytes(b"invalid zip")
        checksum = hashlib.sha256((bad_payload / archive_name).read_bytes()).hexdigest()
        (bad_payload / "SHA256SUMS").write_text(f"{checksum}  {archive_name}\n")
        run("reject-invalid-zip-even-when-hash-matches", *opts(bad_payload),
            expected_success=False)
        unchanged()

        bad_identity = root / "wrong identity with matching checksum"
        shutil.copytree(assets, bad_identity)
        archive = bad_identity / archive_name
        replacement = root / "wrong-identity.zip"
        with zipfile.ZipFile(archive) as source, zipfile.ZipFile(replacement, "w") as output:
            for member in source.infolist():
                data = source.read(member)
                if member.filename == f"{ID}/MANIFEST.json":
                    data = data.replace(f'"extensionId": "{ID}"'.encode(),
                                        b'"extensionId": "wrong-lsp"')
                output.writestr(member, data)
        shutil.move(replacement, archive)
        checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
        (bad_identity / "SHA256SUMS").write_text(f"{checksum}  {archive_name}\n")
        run("reject-wrong-adapter-identity", *opts(bad_identity), expected_success=False)
        unchanged()

        # Fault-inject the activation move *after* the active and previous trees
        # have been rotated. Verify full recovery, including the older backup.
        injected = root / SCRIPT.name
        contents = SCRIPT.read_text()
        if IS_WINDOWS:
            anchor = ("    Move-Item -LiteralPath $staged -Destination $target\n"
                      "    $activated = $true")
            mutation = '    throw "injected activation failure"\n    $activated = $true'
        else:
            anchor = 'mv "$staged" "$target"\nactivated=true'
            mutation = 'false # injected activation failure\nactivated=true'
        assert contents.count(anchor) == 1, "Activation fault injection lost its target"
        injected.write_text(contents.replace(anchor, mutation))
        # Make the current tree different so the activation path is reached.
        (target / "need-replacement.txt").write_text("mutated\n")
        before_failure = snapshot(target)
        run("recover-after-activation-failure", *opts(assets), expected_success=False,
            script=injected)
        assert snapshot(target) == before_failure and snapshot(previous) == old
        run("repair-after-failure", *opts(assets))
        assert snapshot(target) == original and snapshot(previous) == before_failure

        # A hard interruption may leave only the last backup. The next invocation
        # restores it before proceeding with the requested installation.
        shutil.move(target, root / "active-before-interruption")
        run("recover-missing-active-directory", *opts(assets))
        assert snapshot(target) == original and snapshot(previous) == before_failure
        if IS_WINDOWS:
            run("powershell-7-compatibility", *opts(assets), windows_host="pwsh")

        # Check Linux's HOME fallback separately from XDG_DATA_HOME.
        if sys.platform == "linux":
            fallback = env.copy()
            fallback.pop("XDG_DATA_HOME")
            run("linux-home-default", *opts(assets), process_env=fallback)
            check_identity(home / ".local/share/zed/extensions/installed" / ID, version)

    report["passed"] = True
    save_report()
    print(f"PASS {REPO} ({mode}): source adapter {SOURCE_VERSION}, exercised {version}; "
          f"{len(cases)} isolated filesystem acceptance cases on {sys.platform}")


if __name__ == "__main__":
    main()
