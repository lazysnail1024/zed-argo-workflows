# Argo Workflows Zed adapter - 0.0.1-alpha.7

This standalone Zed adapter pins native [`argo-workflows-lsp` `v0.0.1-alpha.6`](https://github.com/lazysnail1024/argo-workflows-lsp/releases/tag/v0.0.1-alpha.6) (built with `k8s-crd-toolkit` `v0.0.1-alpha.5`, `toolkit-design-8`), delivering faster embedded CRD schema compilation and lower allocations, explicit LSP subsystem lifecycle management and slow-operation watchdog, zero-dependency structured logging, enriched `version --json` metadata, and automatic compatibility across 146 bundled Argo Workflows releases (**3.0.0-4.1.6**) and all eight official CRDs.

This release is published directly from the standalone [`lazysnail1024/zed-argo-workflows`](https://github.com/lazysnail1024/zed-argo-workflows) repository with compacted Rust adapter code and pure-Rust `xtask` packaging and verification tooling. Workflow semantic diagnostics, cross-file template navigation, safe renames, static Helm-source definitions, and explicit chart rendering remain available.

Install or upgrade using the [README instructions](https://github.com/lazysnail1024/zed-argo-workflows/blob/main/README.md), or download `zed-argo-workflows-0.0.1-alpha.7.zip` with `SHA256SUMS`. The adapter verifies its pinned native server from `lazysnail1024/argo-workflows-lsp`; explicit `serverPath` or `PATH` overrides must be updated separately.

The ZIP contains precompiled WASM, snippets, and original dependency notices. `zed-adapter.json` records source identity. Automated Rust/WASI/package checks and real Zed GUI acceptance remain separate boundaries.
