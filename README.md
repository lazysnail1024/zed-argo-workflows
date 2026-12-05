# Argo Workflows extension for Zed

Standalone Zed extension (`argo-workflows-lsp`) for Argo Workflows YAML and
Helm templates. This Rust/WASM adapter discovers or downloads the verified
native Go language server
[`argo-workflows-ls`](https://github.com/lazysnail1024/argo-workflows-lsp) and
starts `argo-workflows-ls serve --stdio`. YAML analysis and schemas live in
[`lazysnail1024/argo-workflows-lsp`](https://github.com/lazysnail1024/argo-workflows-lsp);
this repository contains no Go server code or native binaries.

## Install precompiled adapter

Close Zed, then run one command:

Linux / macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/lazysnail1024/zed-argo-workflows/main/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/lazysnail1024/zed-argo-workflows/main/install.ps1 | iex
```

Restart Zed and open a project with Argo Workflows YAML. Re-run the same
command to upgrade. The installer verifies the release ZIP against
`SHA256SUMS`, retains one previous installation for rollback, and leaves Zed's
downloaded native server cache untouched. No Rust or Go toolchain is required.

Roll back on Linux / macOS (with Zed closed):

```sh
curl -fsSL https://raw.githubusercontent.com/lazysnail1024/zed-argo-workflows/main/install.sh | sh -s -- --rollback
```

On Windows, download `install.ps1` and run:

```powershell
powershell -ExecutionPolicy Bypass -File ./install.ps1 -Rollback
```

For offline installation, place the release ZIP and `SHA256SUMS` in one
directory and pass `--assets-dir DIR` (`-AssetsDir DIR` on Windows).

## Zed settings and server selection

The extension ID is `argo-workflows-lsp`; the language server and settings key
is `argo-workflows-ls`.

To route Rename requests to `argo-workflows-ls` while keeping the generic YAML
language server active, add this to your Zed `settings.json` (this extension
never edits user settings automatically):

```json
{
  "languages": {
    "YAML": {
      "language_servers": ["argo-workflows-ls", "..."]
    }
  }
}
```

For Helm charts (with Zed's Helm extension installed), configure chart paths
explicitly in global `settings.json`:

```json
{
  "file_types": {
    "Helm": ["**/charts/*/templates/**/*.yaml", "**/charts/*/templates/**/*.yml"]
  },
  "languages": {
    "Helm": {
      "language_servers": ["helm", "argo-workflows-ls", "..."]
    }
  }
}
```

The adapter selects the native server in order:

1. An explicit absolute `lsp.argo-workflows-ls.settings.serverPath`.
2. `argo-workflows-ls` on Zed's worktree shell `PATH`.
3. The platform binary from the exact `native-server-version` release on
   [`lazysnail1024/argo-workflows-lsp`](https://github.com/lazysnail1024/argo-workflows-lsp/releases),
   verified against `SHA256SUMS` and `version --json` before activation.

A verified cached server works offline. Explicit `serverPath` or `PATH`
installations keep priority on adapter upgrades and must be updated
independently. See
[`lazysnail1024/argo-workflows-lsp`](https://github.com/lazysnail1024/argo-workflows-lsp)
for `.argo-workflows-ls.yaml` configuration, multi-version support, Helm
profiles, and standalone CLI usage.

## Develop this extension

With Rust installed via `rustup` (matching `rust-toolchain.toml`):

```sh
cargo test --locked
cargo build --locked --release --target wasm32-wasip2
cargo xtask version
cargo xtask lint-repo
```

For source development in Zed, run **Install Dev Extension** and select the
root of this repository. To test local Go server builds, configure an absolute
`lsp.argo-workflows-ls.settings.serverPath`.

## License

MIT (`LICENSE`). Precompiled adapter ZIPs include original Rust dependency and
standard library notices (`licenses/`).
