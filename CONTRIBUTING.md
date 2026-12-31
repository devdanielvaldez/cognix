# Contributing to Cognix

Thanks for your interest in improving Cognix! This guide covers how to set up the project, the conventions we follow, and how to get a change merged.

## Ways to help

- **Report bugs** with the [bug report form](https://github.com/devdanielvaldez/cognix/issues/new?template=bug_report.yml). Include your OS, hardware, Ollama version and the models you used.
- **Suggest features** with the [feature request form](https://github.com/devdanielvaldez/cognix/issues/new?template=feature_request.yml).
- **Share model results.** Which teams work well on which hardware is valuable information for the catalog (`src-tauri/src/catalog.rs`).
- **Send pull requests** for fixes, tools, UI improvements and docs.

## Development setup

You need Rust 1.95+, Node.js 22+, pnpm, Ollama and the [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your OS.

```bash
pnpm install
pnpm tauri dev
```

Useful commands:

| Command | What it does |
|---|---|
| `pnpm build` | Type-checks and builds the frontend |
| `cd src-tauri && cargo test` | Runs the Rust unit tests |
| `cd src-tauri && cargo run --bin cognix-cli -- "prompt"` | Runs the agent headless |

Some tests are marked `#[ignore]` because they need a running Ollama or the Claude Code CLI. Run them with `cargo test -- --ignored`.

## Project layout

- `src-tauri/src/` holds the Rust core: the agent loop, orchestration, tools, the Ollama client, skills, RAG and Forge.
- `src/` holds the React + TypeScript UI. State lives in `src/store.ts`, and events from the core are handled in `handle()`.

New agent tools go in `src-tauri/src/tools.rs`. Add the name to `ALL`, a JSON schema in `spec_for`, and the implementation in `run`. Tools that change files or run commands must go through `approve()`.

## Releases

Releases are built by GitHub Actions (`.github/workflows/release.yml`). To publish one:

1. Bump the version in `package.json`, `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`.
2. Move the `Unreleased` notes in `CHANGELOG.md` under the new version.
3. Commit, then tag and push: `git tag v0.3.0 && git push origin main v0.3.0`.

The workflow builds a universal macOS `.dmg` and `.app`, and publishes them as a GitHub release with that version's CHANGELOG notes. To sign and notarize the build, add the `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD` and `APPLE_TEAM_ID` repository secrets.

## Pull requests

1. Fork the repository and create a branch from `main`.
2. Keep each change focused. Unrelated refactors belong in their own PR.
3. Make sure `pnpm build` and `cargo test` pass.
4. Match the style of the surrounding code, and add comments only where the *why* isn't obvious.
5. For UI changes, include a screenshot or a short recording.
6. Describe what changed and why in the PR, and link related issues.

## Design principles

- **Local first.** Nothing leaves the machine unless the user explicitly opts in, and anything that does is visible in the UI.
- **Works on modest hardware.** Every feature should degrade gracefully on CPU-only machines with 16 GB of RAM.
- **The user stays in control.** Actions that change files or run commands go through permissions and can be undone.

By contributing, you agree that your contributions will be licensed under the [MIT License](LICENSE), and you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).
