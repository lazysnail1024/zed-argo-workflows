# zed-argo-workflows

[![Zed adapter acceptance](https://github.com/lazysnail1024/zed-argo-workflows/actions/workflows/ci.yml/badge.svg)](https://github.com/lazysnail1024/zed-argo-workflows/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/lazysnail1024/zed-argo-workflows)](https://github.com/lazysnail1024/zed-argo-workflows/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Argo Workflows language support for the [Zed](https://zed.dev) editor.

`zed-argo-workflows` is a lightweight Rust/WASM Zed extension that pairs with the native Go language server [`argo-workflows-ls`](https://github.com/lazysnail1024/argo-workflows-lsp) to provide offline diagnostics, workflow semantics, schema completion, hover documentation, navigation, safe refactoring, Helm chart rendering actions, and starter snippets for Argo Workflows YAML.

## What You Get in Zed

- **Zero-config multi-version coverage** across **146 bundled Argo Workflows releases (`3.0.0` - `4.1.6`)** and all **8 official CRDs**, with deep workflow semantics on `Workflow`, `WorkflowTemplate`, `ClusterWorkflowTemplate`, and `CronWorkflow`.
- **Workflow semantic checks**: catches missing local templates, missing required input parameters, duplicate symbols, missing DAG tasks, DAG dependency cycles, invalid `depends` expressions, and undeclared `{{inputs.*}}` / `{{workflow.parameters.*}}` references—all statically without cluster access.
- **Navigation and safe edits**: jump between templates, DAG tasks, parameters, and cross-file `templateRef`/`workflowTemplateRef` targets; apply verified Quick Fixes and safe local or cross-file resource renames.
- **Helm chart support**: conservative Go to Definition on static Helm template references plus an explicit **Argo Workflows: render and check saved chart** code action (Helm 3 & 4).
- **Read-only analysis explanations**: run **Argo Workflows: explain current analysis** from the code-action menu to inspect scope completeness, rename refusal reasons, and compatible Argo Workflows versions.

### Example Diagnostics

```yaml
apiVersion: argoproj.io/v1alpha1
kind: Workflow
metadata:
  name: demo
spec:
  entrypoint: main
  templates:
    - name: worker
      container:
        image: alpine:3.20
    - name: main
      dag:
        tasks:
          - name: build
            template: worker
          - name: deploy
            template: worker
            dependencies: [buil]   # typo -> WF_DEPENDENCY_MISSING
```

```text
workflow.yaml:18:28: WF_DEPENDENCY_MISSING DAG task does not exist: buil
```

### Built-in YAML Snippets

| Trigger Prefix | Resource |
| --- | --- |
| `argo-wf-workflow` | `Workflow` manifest |
| `argo-wf-template` | `WorkflowTemplate` manifest |
| `argo-wf-cluster-template` | `ClusterWorkflowTemplate` manifest |
| `argo-wf-cron` | `CronWorkflow` manifest |

## Installation

### Zed Extensions

Open Zed, run **zed: extensions**, search for **Argo Workflows** (`argo-workflows-lsp`), and click **Install**.

On first activation in a project containing Argo Workflows YAML, the extension automatically downloads and SHA-256-verifies the matching platform binary of [`argo-workflows-ls`](https://github.com/lazysnail1024/argo-workflows-lsp/releases) (Linux amd64/arm64, macOS amd64/arm64, Windows amd64). No Rust or Go toolchain is required.

### Manual / Offline Precompiled Install

If you want to install a GitHub Release directly (or offline), close Zed and run one command:

**Linux / macOS:**

```sh
curl -fsSL https://raw.githubusercontent.com/lazysnail1024/zed-argo-workflows/main/install.sh | sh
```

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/lazysnail1024/zed-argo-workflows/main/install.ps1 | iex
```

Restart Zed after installing.

### Upgrade, Rollback, and Offline Install

- **Upgrade:** Close Zed and re-run the install command above. The installer verifies `SHA256SUMS`, preserves one previous installation for rollback, and leaves Zed's downloaded native server cache untouched.
- **Rollback (Linux / macOS):**
  ```sh
  curl -fsSL https://raw.githubusercontent.com/lazysnail1024/zed-argo-workflows/main/install.sh | sh -s -- --rollback
  ```
- **Rollback (Windows):** Download `install.ps1` and run:
  ```powershell
  powershell -ExecutionPolicy Bypass -File ./install.ps1 -Rollback
  ```
- **Offline install:** Place the release ZIP and `SHA256SUMS` in one directory and pass `--assets-dir DIR` (`-AssetsDir DIR` on Windows).

## Zed Configuration

The extension ID is `argo-workflows-lsp`; the language server and settings key is `argo-workflows-ls`.

### Routing Rename Requests in YAML

To prioritize `argo-workflows-ls` for Rename while keeping Zed's generic YAML language server active, add to your Zed `settings.json` (this extension never modifies user settings automatically):

```json
{
  "languages": {
    "YAML": {
      "language_servers": ["argo-workflows-ls", "..."]
    }
  }
}
```

### Helm Templates

With Zed's Helm extension installed, scope Helm associations to your actual chart paths in global `settings.json`:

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

### Custom Server Binary (`serverPath`)

The adapter resolves `argo-workflows-ls` in order:

1. Explicit absolute `lsp.argo-workflows-ls.settings.serverPath`.
2. `argo-workflows-ls` on Zed's worktree shell `PATH`.
3. Cached/downloaded binary for the pinned `native-server-version` from [`lazysnail1024/argo-workflows-lsp`](https://github.com/lazysnail1024/argo-workflows-lsp/releases), verified against `SHA256SUMS` and `version --json`.

```json
{
  "lsp": {
    "argo-workflows-ls": {
      "settings": {
        "serverPath": "/absolute/path/to/argo-workflows-ls"
      }
    }
  }
}
```

For `.argo-workflows-ls.yaml` project configuration, multi-version compatibility, Helm profiles, and standalone CLI documentation, see [`lazysnail1024/argo-workflows-lsp`](https://github.com/lazysnail1024/argo-workflows-lsp).

## Ecosystem

| Repository | Role |
| --- | --- |
| [`lazysnail1024/zed-argo-workflows`](https://github.com/lazysnail1024/zed-argo-workflows) | Zed Rust/WASM extension, snippets, and installer (this repo) |
| [`lazysnail1024/argo-workflows-lsp`](https://github.com/lazysnail1024/argo-workflows-lsp) | Standalone Go language server & CLI for Argo Workflows |
| [`lazysnail1024/zed-argocd`](https://github.com/lazysnail1024/zed-argocd) | Zed Rust/WASM extension for Argo CD |
| [`lazysnail1024/argocd-lsp`](https://github.com/lazysnail1024/argocd-lsp) | Standalone Go language server & CLI for Argo CD |
| [`lazysnail1024/k8s-crd-toolkit`](https://github.com/lazysnail1024/k8s-crd-toolkit) | Shared Go library for YAML CST, schema queries, indexing, and edits |

## Development

Requires Rust matching [`rust-toolchain.toml`](rust-toolchain.toml) (pinned to `1.90` to match the [Zed Extension Registry](https://github.com/zed-industries/extensions)):

```sh
cargo test --locked
cargo build --locked --release --target wasm32-wasip2
cargo xtask version
cargo xtask lint-repo
```

To test a local checkout in Zed, run **zed: install dev extension** and select the root of this repository.

## License

[MIT](LICENSE). Precompiled adapter ZIPs include original Rust dependency and standard library license notices (`licenses/`).
