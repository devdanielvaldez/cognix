# Changelog

All notable changes to this project are documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.0] - 2026-12-31

### Added

- Claude Code plans heavy turns (Swarm, High effort or above, long or implementation-style requests) from a read-only look at the repository, and the local models build every step, review and write the final answer; "Let Claude Code plan" in Settings picks heavy turns, every turn or never
- A Swarm step that fails twice on the local model is handed to Claude Code
- Claude Code actions appear live in the chat while it works

### Changed

- If Claude Code declines or fails to plan, the local Architect plans instead and the turn continues
- Local models only reason at High effort or above, and the default context window is 8192 tokens, so turns on CPU-only machines start sooner

### Fixed

- Universal macOS builds failed to bundle because `cognix-cli` was not merged for both architectures; it is now included as a universal binary

## [0.2.0] - 2026-12-31

### Added

- Git view: changes with diffs, staging, AI-written Conventional Commit messages, history, branch switching and creation, pull and push
- Repository detection in the chat bar, with guided setup for folders without git: stack-aware `.gitignore`, secret and large-file checks, identity, first commit, and connecting a remote or creating a GitHub repository
- Git flows (branch, stage, check, commit, pull, push, pull request) with manual, after-turn, interval and idle triggers, three presets, and flows built from a plain-language description
- Git Autopilot, which runs enabled flows in the background and waits for agent turns to finish
- Background mode: menu bar / tray icon (Open, Git Autopilot, Keep running when closed, Quit), close-to-tray, system notifications while the window is hidden, and start at login
- Attach any file by drag and drop, paste or picker: content-based identification and text extraction for PDF, Word, Excel, PowerPoint, OpenDocument, EPUB, RTF, HTML, CSV, JSON, code, archives and media; images go to the vision model; large documents are read completely by a Reader agent (structural chunks with overlap, notes on every part, merge passes), and `read_document` returns any part verbatim
- Effort levels (Low to Max) that control reasoning, steps, Swarm review rounds and prompt thoroughness, also passed to Claude Code as `--effort`
- Claude plan usage (session and weekly limits with reset times) in the inspector and Settings, read from Claude Code's local `/usage` report
- Command palette (`⌘K`), `⌘N` for a new session, and collapsible side panels (`⌘B`, `⌘⇧B`)
- Sessions sidebar with search and date groups, clean titles without markdown, readable durations
- Sync: per-project remote watch that fetches on an interval, documents incoming commits with an AI summary (in-app log and `.cognix/UPDATES.md`) and pulls them when it is safe

### Changed

- Faster and smoother UI: skills are cached and scanned off the main thread, disk-bound commands no longer block the window, components re-render only for the state they use, backend events are applied once per frame, off-screen turns and list items skip rendering, and code highlighting no longer auto-detects languages
- Structured helper calls (commit messages, flow drafting, skill drafting) no longer spend time on hidden reasoning
- Swarm's Architect streams its reasoning and plan instead of blocking silently
- macOS release builds (universal: Apple Silicon and Intel) are published automatically when a version tag is pushed

## [0.1.0] - 2026-12-30

### Added

- Autonomous agent with file, shell, web, task-list, memory, skill and RAG tools, using native or text-based tool calling
- Self-spawning sub-agents with configurable depth and agent templates
- Swarm mode (Architect DAG, parallel execution, Reviewer/Fixer verification, Synthesizer) and Council mode (mixture-of-agents with a Judge)
- Model roles with hardware-aware team recommendations and a curated Ollama catalog
- Claude Code–compatible skills and agent templates, plus AI-drafted skill creation
- Local RAG with hybrid vector + BM25 search and RRF fusion
- Forge: dataset synthesis, Teach button, Modelfile specialization, MLX/Unsloth LoRA training, Colab export and GGUF import
- Live Ollama telemetry: raw stream, stage tracking with time estimates, agent graph
- Prompt-cache-aware prompts and warm-up while typing
- Permission modes, dangerous-command detection, per-turn undo, immediate cancellation, retry and edit of stopped turns
- Optional, opt-in escalation to the Claude Code CLI
- Headless `cognix-cli`

[Unreleased]: https://github.com/devdanielvaldez/cognix/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/devdanielvaldez/cognix/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/devdanielvaldez/cognix/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/devdanielvaldez/cognix/releases/tag/v0.1.0
