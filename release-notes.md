# Argo Workflows Zed adapter - 0.0.1

This is the first stable `0.0.1` release of the standalone Zed extension (`argo-workflows-lsp`), aligned with the official [Zed Extension Registry](https://github.com/zed-industries/extensions) build and packaging requirements (Rust `1.90` + `wasm32-wasip2`, `zed_extension_api` `0.7.0`, strict `major.minor.patch` versioning, MIT license, and CI validation against the official `zed-extension` CLI).

This release pins native [`argo-workflows-lsp` `v0.0.1`](https://github.com/lazysnail1024/argo-workflows-lsp/releases/tag/v0.0.1) (built with `k8s-crd-toolkit` `v0.0.1`, `toolkit-design-8`), providing offline diagnostics, workflow semantics, schema completion, hover documentation, cross-file template navigation, safe renames, read-only CST recovery for damaged YAML definition and document-symbol queries, improved unrendered Helm Go to Definition across split workspaces, explicit Helm chart rendering, formal-verification-hardened concurrency and render-cache safety, and starter YAML snippets across 146 bundled Argo Workflows releases (**3.0.0-4.1.6**) and all eight official CRDs.

Install from Zed Extensions once listed in the Zed Extension Registry, or install/upgrade directly using the [README instructions](https://github.com/lazysnail1024/zed-argo-workflows/blob/main/README.md) or `zed-argo-workflows-0.0.1.zip` with `SHA256SUMS`. The adapter verifies its pinned native server from `lazysnail1024/argo-workflows-lsp`; explicit `serverPath` or `PATH` overrides must be updated separately.

The ZIP contains precompiled WASM, snippets, and original dependency notices. `zed-adapter.json` records source identity. Automated Rust/WASI/package/`zed-extension` checks and real Zed GUI acceptance remain separate boundaries.
