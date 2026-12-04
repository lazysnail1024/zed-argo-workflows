# Argo Workflows Zed adapter - 0.0.1-alpha.6

This standalone Zed adapter pins native [`argo-workflows-lsp` `v0.0.1-alpha.5`](https://github.com/lazysnail1024/argo-workflows-lsp/releases/tag/v0.0.1-alpha.5) (built with `k8s-crd-toolkit` `v0.0.1-alpha.2`), covering Argo Workflows **3.0.0-4.1.6** across all eight official CRDs.

Install or upgrade using the [README instructions](https://github.com/lazysnail1024/zed-argo-workflows/blob/main/README.md), or download `zed-argo-workflows-0.0.1-alpha.6.zip` with `SHA256SUMS`. The adapter verifies its pinned native server from `lazysnail1024/argo-workflows-lsp`; explicit `serverPath` or `PATH` overrides must be updated separately.

The ZIP contains precompiled WASM, snippets, and original dependency notices. `zed-adapter.json` records source identity. Automated Rust/WASI/package checks and real Zed GUI acceptance remain separate boundaries.
