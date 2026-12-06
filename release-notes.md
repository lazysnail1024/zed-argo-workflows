# Argo Workflows Zed adapter - 0.0.1-alpha.8

This standalone Zed adapter pins native [`argo-workflows-lsp` `v0.0.1-alpha.7`](https://github.com/lazysnail1024/argo-workflows-lsp/releases/tag/v0.0.1-alpha.7) (built with `k8s-crd-toolkit` `v0.0.1-alpha.5`, `toolkit-design-8`), improving read-only Go to Definition (`textDocument/definition`) for unrendered Helm templates across split platform-base and business-chart workspaces while retaining automatic compatibility across 146 bundled Argo Workflows releases (**3.0.0-4.1.6**) and all eight official CRDs.

Key native improvements include O(1) workspace-index lookups from unrendered Helm `Workflow`/`CronWorkflow` templates to Chart-external plain YAML `WorkflowTemplate` and `ClusterWorkflowTemplate` definitions (honoring namespace, `clusterScope`, and open unsaved buffers, while prioritizing Chart-local hits), single-file fault-tolerant Chart `templates/` scanning so unrelated Helm templates do not block valid navigation, and allowlisted single-line scalar Helm expressions (`printf`, `default`, `trunc`, `trimSuffix`, `required`, and single-line `include`) while keeping existing diagnostics, rename safety gates, and explicit-only Helm rendering unchanged.

Install or upgrade using the [README instructions](https://github.com/lazysnail1024/zed-argo-workflows/blob/main/README.md), or download `zed-argo-workflows-0.0.1-alpha.8.zip` with `SHA256SUMS`. The adapter verifies its pinned native server from `lazysnail1024/argo-workflows-lsp`; explicit `serverPath` or `PATH` overrides must be updated separately.

The ZIP contains precompiled WASM, snippets, and original dependency notices. `zed-adapter.json` records source identity. Automated Rust/WASI/package checks and real Zed GUI acceptance remain separate boundaries.
