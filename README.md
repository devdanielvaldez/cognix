<div align="center">

<img src="app-icon.svg" width="88" alt="Cognix logo" />

# Cognix

**A local-first autonomous coding agent for [Ollama](https://ollama.com).**
Teams of local models, self-spawning agents, Claude Code–compatible skills, RAG and fine-tuning in one desktop app.

[![Release](https://img.shields.io/github/v/release/devdanielvaldez/cognix?color=f0a53a)](https://github.com/devdanielvaldez/cognix/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-f0a53a.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-1.95%2B-orange.svg)
![Tauri](https://img.shields.io/badge/tauri-2-24c8db.svg)
![Platforms](https://img.shields.io/badge/platform-macOS%20%7C%20Linux-lightgrey.svg)

<br />

<img src="docs/screenshots/cognix-app.png" alt="Cognix desktop app: a Swarm plan, an agent's output, the Ollama stream panel and telemetry" width="100%" />

</div>

---

Cognix reads your code, edits files, runs commands and checks its own work, all on your machine. It assigns a different local model to each role (coder, reasoner, architect, judge…), so you can combine models on tasks that a single small model can't handle. You can teach it your own documents with RAG and fine-tune models on your data without leaving the app.

Your code doesn't leave your computer. The only exception is an optional escalation to Claude Code, which is **off by default** and shows up in the chat every time it's used.

## Contents

- [Features](#features)
- [How it works](#how-it-works)
- [Getting started](#getting-started)
- [Choosing models](#choosing-models)
- [Usage](#usage)
- [Skills and agent templates](#skills-and-agent-templates)
- [Knowledge (RAG)](#knowledge-rag)
- [Forge: training on your data](#forge-training-on-your-data)
- [Git and Autopilot](#git-and-autopilot)
- [Claude Code escalation (optional)](#claude-code-escalation-optional)
- [Configuration](#configuration)
- [Performance on CPU-only machines](#performance-on-cpu-only-machines)
- [Project structure](#project-structure)
- [Roadmap](#roadmap)
- [Contributing](#contributing)
- [License](#license)

## Features

| | |
|---|---|
| **Autonomous agent** | Tool loop with `read_file`, `write_file`, `edit_file` (live diffs), `list_dir`, `glob`, `grep`, `bash`, `web_fetch`, `todo_write` and `remember`. It acts, verifies and summarizes. |
| **Self-spawning agents** | The agent designs and delegates to specialized sub-agents (`spawn_agent`) with their own role, instructions, model and tools. Nesting depth is configurable. |
| **Swarm mode** | An *Architect* turns a goal into a DAG of agents and runs independent steps in parallel. A *Reviewer* checks the result with real commands, a *Fixer* repairs failures, and a *Synthesizer* writes the final answer. |
| **Council mode** | Several models answer independently and a *Judge* merges the best answer (mixture-of-agents). With a single model, it uses three personas instead. |
| **Model roles** | Main, coder, reasoner, architect, judge, fast, vision and embeddings. Each role can use a different local model, and roles are assigned automatically from what you have installed. |
| **Claude Code skills** | Loads `SKILL.md` skills and agent templates from `~/.claude` (including plugins) and your project, and injects only the relevant ones. Agents can also **write new skills** for themselves. |
| **RAG** | Local collections with hybrid search (vectors + BM25, fused with RRF), line-aware chunking and incremental re-indexing. Agents query them as a tool, or you can attach them to every message. |
| **Forge** | Generate datasets from your documents, save good answers with **Teach**, bake instant specialists with a Modelfile, or run real LoRA fine-tuning (MLX / Unsloth) and import the result into Ollama. |
| **Git autopilot** | A full Git view (changes, diffs, staging, AI-written commit messages, history, branches, pull/push) plus **flows**: pipelines like *branch → stage → check → commit → push → pull request* that run manually, after each agent turn, on an interval or when changes go idle. Describe a flow in plain words and a local model builds it. Detects projects without a repository and sets them up: stack-aware `.gitignore`, secret and large-file checks, identity, first commit, and a new GitHub repo. |
| **Effort levels** | *Low / Medium / High / XHigh / Max* in the composer. Effort controls whether models reason (Low turns reasoning off, which is the biggest speed-up on CPU), the gpt-oss reasoning level, steps per agent, Swarm review rounds and how thorough the instructions are. It is also passed to Claude Code as `--effort`. |
| **Attach any file** | Drop, paste or pick any file. Cognix identifies it by its content (PDF, Word, Excel, PowerPoint, OpenDocument, EPUB, RTF, CSV, JSON, HTML, Markdown, 50+ code languages, images, archives, audio and video) and extracts the text for the model. Images go to the vision model. Documents that fit are passed in full. Larger ones are **read completely**: a *Reader* agent splits them at page, sheet, slide and section boundaries, takes detailed notes on every part, and merges the notes until they fit, so nothing is skipped. Agents can still fetch the exact text of any part with `read_document`. |
| **Live telemetry** | Watch the raw Ollama stream, the current stage (loading, reading the prompt, thinking, writing) with time estimates, tokens/s and a live graph of every agent. |
| **Prompt-cache aware** | Keeps the system prompt byte-identical across turns and pre-reads it while you type, so the next answer starts from Ollama's KV cache instead of re-reading thousands of tokens. |
| **Safety** | *Ask / Auto / Plan only* permission modes, detection of destructive commands, write protection outside the workspace, per-turn checkpoints with **undo**, and a stop button that aborts immediately. |
| **Project memory** | Reads `COGNIX.md`, `CLAUDE.md` and `AGENTS.md`, plus a global `~/.cognix/COGNIX.md`. The `remember` tool stores durable facts. |
| **Works with any model** | Uses native function calling when the model supports it, and a text `<tool_call>` protocol when it doesn't. Context is compacted automatically. |
| **Runs in the background** | Lives in the menu bar / system tray. Closing the window keeps Autopilot, Sync and running tasks going, and you get system notifications when a task finishes, an approval is needed or remote changes arrive. It can optionally start at login. |
| **Keyboard first** | `⌘K` command palette for every view, mode, action and session, plus `⌘N` for a new session and `⌘B` / `⌘⇧B` to hide either side panel. |
| **Headless CLI** | `cognix-cli` runs the same engine from your terminal or CI. |

## How it works

```mermaid
flowchart LR
    U([You]) --> UI[Tauri desktop app<br/>React + TypeScript]
    UI <-->|commands / events| Core[Rust core]
    Core --> A[Agent loop]
    Core --> S[Swarm<br/>architect → agents → reviewer → fixer]
    Core --> C[Council<br/>models → judge]
    A & S & C --> T[Tools<br/>files · bash · web · skills · RAG]
    A & S & C <-->|streaming chat, tools, thinking| O[(Ollama)]
    T --> R[(RAG index<br/>vectors + BM25)]
    T -.->|optional, opt-in| CC[Claude Code CLI]
```

Each turn streams events (tokens, reasoning, tool calls, diffs, plans, timings) from the Rust core to the UI. Sub-agents are nested futures inside the same turn, so the stop button cancels everything at once: in-flight requests to Ollama, running shell commands and child agents.

## Getting started

### Download (macOS)

Grab the latest `.dmg` from [Releases](https://github.com/devdanielvaldez/cognix/releases/latest). It's a universal build for Apple Silicon and Intel Macs. Open it, drag **Cognix** to Applications, and make sure [Ollama](https://ollama.com/download) is running.

Builds are not notarized by Apple yet. The first time, right-click the app and choose **Open**, or run:

```bash
xattr -dr com.apple.quarantine /Applications/Cognix.app
```

### Build from source

#### Prerequisites

- [Ollama](https://ollama.com/download), running (`ollama serve` or the desktop app)
- [Rust](https://rustup.rs) 1.95 or newer
- [Node.js](https://nodejs.org) 22+ and [pnpm](https://pnpm.io/installation)
- The [Tauri system dependencies](https://tauri.app/start/prerequisites/) for your OS (Xcode Command Line Tools on macOS, WebKitGTK on Linux, WebView2 on Windows)

#### Build and run

```bash
git clone https://github.com/devdanielvaldez/cognix.git
cd cognix
pnpm install
pnpm tauri dev      # run the desktop app in development mode
pnpm tauri build    # produce an installable bundle (.app/.dmg, .deb/.AppImage)
```

Cognix is developed and tested on macOS. Linux and Windows should build with Tauri's standard setup but are not tested yet.

### First run

1. Open **Models**. Cognix detects your RAM and acceleration and recommends a team.
2. Click **Install & apply** on the recommended team, or pull models one by one from the curated catalog.
3. Go back to **Chat**, choose a working folder at the top, and describe a task.

## Choosing models

Models load one at a time, so each one only has to fit in memory on its own, not all of them together.

| Role | 8 GB | 16 GB | 32 GB | 96 GB+ |
|---|---|---|---|---|
| Main | `qwen3:4b` | `qwen3:8b` | `qwen3-coder:30b` | `qwen3-coder:30b` |
| Coder | `qwen2.5-coder:7b` | `qwen2.5-coder:7b` | `qwen3-coder:30b` | `devstral:24b` |
| Reasoner | `qwen3:4b` | `deepseek-r1:8b` | `gpt-oss:20b` | `gpt-oss:120b` |
| Architect / Judge | = reasoner | `qwen3:8b` | `gpt-oss:20b` | `gpt-oss:120b` |
| Fast | `llama3.2:3b` | `qwen3:4b` | `qwen3:4b` | `qwen3:4b` |
| Vision | — | `qwen2.5vl:7b` | `qwen2.5vl:7b` | `mistral-small3.2:24b` |
| Embeddings | `qwen3-embedding:0.6b` | `qwen3-embedding:0.6b` | `qwen3-embedding:0.6b` | `qwen3-embedding:0.6b` |

Any Ollama model works. Models with native tool calling (`qwen3`, `qwen3-coder`, `gpt-oss`, `devstral`, `llama3.1`…) give the best results.

## Usage

### Modes

| Mode | Use it for |
|---|---|
| **Agent** | Most tasks. One agent with tools that spawns sub-agents when the work calls for it. |
| **Swarm** | Large goals that split into parts: new features, test suites, migrations. |
| **Council** | Hard questions where a second opinion helps: architecture, debugging hypotheses, trade-offs. |

<img src="docs/screenshots/cognix-swarm.png" alt="A Swarm in progress: a six-step plan, a coder agent writing a module, and the raw Ollama stream" width="100%" />

### Permissions

| Mode | Behavior |
|---|---|
| **Ask** (default) | Asks before every write or command. *Always allow* remembers your choice per tool. |
| **Auto** | Runs without asking, but still asks for destructive commands or writes outside the workspace. |
| **Plan only** | Read-only: the agent analyzes the code and proposes a step-by-step plan. |

### Slash commands

| Command | |
|---|---|
| `/swarm <goal>` | Run this message with a team of agents |
| `/council <question>` | Ask several models and merge their answers |
| `/plan <task>` | Analyze and plan without modifying files |
| `/skill <name> <task>` | Use a specific skill |
| `/undo` | Revert the files changed by the last turn |
| `/clear` | Start a new session |

Keyboard: `Enter` sends, `Shift+Enter` adds a new line, `Esc` stops the running turn. Stopped turns can be retried or edited and resent.

### Headless CLI

```bash
cd src-tauri
cargo run --bin cognix-cli -- -C ~/my-project "explain the architecture"
cargo run --bin cognix-cli -- --auto -C ~/my-project "fix the failing tests"
cargo run --bin cognix-cli -- --swarm --auto -C ~/my-project "add unit tests to utils"
cargo run --bin cognix-cli -- --council "Postgres or SQLite for this app?"
```

Flags: `--swarm` / `--council` set the mode, `--auto` / `--plan` set the permissions, `-m <model>` overrides the main model, and `-C <dir>` sets the workspace. In *Ask* mode, approvals are prompted in the terminal.

## Skills and agent templates

Cognix speaks the Claude Code skill format, so the skills you already have work as-is. It discovers them from:

- `~/.claude/skills/` and installed Claude Code plugins
- the project's `.claude/skills/` and `.cognix/skills/`
- `~/.cognix/skills/` (Cognix's own)

For each task, only the most relevant skills are suggested to the agent, which loads the full instructions with `use_skill`. Agent templates (`~/.claude/agents/*.md`) can be passed to `spawn_agent`. In the **Skills & agents** view you can browse everything, or describe a skill and have a local model draft its `SKILL.md`.

## Knowledge (RAG)

Index folders or files into named collections from the **Knowledge** view. Cognix supports Markdown, plain text and 40+ programming languages, and respects `.gitignore`. Search is hybrid: cosine similarity on embeddings plus BM25, fused with reciprocal rank fusion. Agents query collections with `rag_search` and cite sources. You can also attach collections to every message automatically. Re-indexing only re-embeds the files that changed.

## Forge: training on your data

1. **Datasets.** Synthesize question/answer pairs from a RAG collection (self-instruct), import JSONL, or click **Teach** under any chat answer.
2. **Specialize (instant, any machine).** Bake a system prompt and few-shot examples into a new Ollama model with a Modelfile.
3. **LoRA fine-tuning.** Uses MLX on Apple Silicon (`pip install mlx-lm`) or Unsloth on NVIDIA GPUs. Cognix trains the adapters, fuses them and creates the Ollama model with the correct chat template.
4. **No GPU?** Export a ready-to-run bundle for Colab or a GPU box, then import the resulting GGUF.

## Git and Autopilot

The **Git** view shows the current project's repository: staged and unstaged changes with diffs, commit history, branches, and pull/push. **Generate** writes a Conventional Commits message for the changes with your local model.

**Repository detection.** When you open a folder, the chat bar shows its branch and pending changes. If the folder isn't a repository, Cognix offers to set one up. Setup can:

- detect the stack (Node, Rust, Python, Go, Java, .NET, Swift, Flutter) and write a matching `.gitignore`
- find likely secrets (`.env`, keys, credentials) and files over 50 MB before the first commit
- configure your git identity if none is set
- make the first commit
- connect an existing remote, or create a public or private GitHub repository with the GitHub CLI and push

It also flags folders nested inside another repository and refuses to set up a repository in your home folder.

**Flows** are ordered steps:

| Step | What it does |
|---|---|
| `branch` | On a protected branch (`main`, `master`), switch to a new branch named from a pattern such as `cognix/{date}-{slug}` |
| `stage` | Stage every change |
| `check` | Run a command such as `npm test`; a failure stops the flow |
| `commit` | Commit with an AI-written or template message; never commits directly to a protected branch |
| `pull` | Rebase on, or fast-forward to, the remote |
| `push` | Push the branch; never forced, and protected branches are refused unless allowed |
| `pr` | Open a (draft) pull request with an AI-written description via the GitHub CLI |

Each flow has a trigger: **manual**, **after each agent turn**, **every N minutes**, or **when changes stop moving** for N minutes. Three presets are included: *Checkpoint commits*, *Ship as pull request* and *Auto-save idle changes*. You can also describe a flow in plain words and a local model builds it for you.

**Sync (remote watch).** Turn it on per project to keep each one up to date with its remote. It keeps running for projects you don't have open. On the interval you choose (10 minutes by default), Cognix fetches the upstream branch. When teammates have pushed, it documents the update before touching your code: an AI summary (what changed, notable files, and heads-ups such as new dependencies, migrations or config changes), the list of commits and the diffstat. The summary is saved to the in-app update log and to `.cognix/UPDATES.md` in the project, which is excluded from git locally so your tree stays clean. Then it pulls, fast-forward only by default or rebasing your commits with autostash, but only when it's safe. It won't pull over uncommitted changes in fast-forward mode, while an agent is working in that project, or during a merge or rebase. A pull that fails mid-rebase is aborted so the repository is never left half-synced.

**Autopilot** runs the enabled flows on their own in the open project. It waits while an agent is working, so it never commits half-finished changes. It also pauses during a merge or rebase and runs one flow at a time. Every run appears under **Activity**.

## Claude Code escalation (optional)

When enabled in **Settings**, agents get a `claude_code` tool to hand a task they are stuck on to the [Claude Code](https://docs.claude.com/en/docs/claude-code) CLI. For example, after two failed attempts at the same bug.

- It is **off by default**. The task and any files Claude Code reads are sent to Anthropic and billed to your plan or API key.
- Every call appears in the chat and follows the current permission mode. In *Plan only* mode it runs read-only.
- Your Claude plan usage (current session and week, with reset times) shows in the inspector and in Settings. It is read from Claude Code's local `/usage` report, which makes no model call and costs nothing.
- You can set the model, a per-call budget and a timeout. Edits made by Claude Code are not covered by Cognix's undo.

## Configuration

Settings live in `~/.cognix/config.json` and can be edited from the **Settings** view.

| Key | Default | |
|---|---|---|
| `ollama_url` | `http://127.0.0.1:11434` | Ollama server |
| `roles` | auto-assigned | Model per role |
| `permission_mode` | `ask` | `ask`, `auto` or `plan` |
| `num_ctx` | `16384` | Context window sent to Ollama |
| `temperature` | `0.4` | Sampling temperature |
| `keep_alive` | `15m` | How long models stay loaded |
| `show_thinking` | `true` | Enable reasoning on models that support it |
| `max_steps` | `40` | Tool iterations per agent |
| `max_depth` | `2` | Levels of agents spawning agents |
| `max_parallel` | `1` | Swarm steps run at the same time |
| `verify` | `true` | Reviewer/fixer rounds in Swarm |
| `council_models` | `[]` | Models in the council (empty = main, coder, reasoner) |
| `rag_auto` | `[]` | Collections attached to every message |
| `claude_code` | `false` | Allow escalation to Claude Code |
| `git_autopilot` | `false` | Run enabled git flows automatically |
| `effort` | `medium` | `low`, `medium`, `high`, `xhigh` or `max` |
| `background` | `true` | Keep running in the menu bar when the window is closed |

Everything Cognix stores lives in `~/.cognix/`: config, sessions, skills, RAG indexes and Forge datasets.

## Performance on CPU-only machines

On machines without a GPU (for example, Intel Macs), the slowest part of a turn is often not writing the answer but **reading the prompt**: about 15–20 tokens/s for an 8B model. Cognix is built around that:

- The system prompt stays identical across turns, so Ollama reuses its KV cache and only reads what's new.
- When you start typing, Cognix loads the model and pre-reads the prompt. In testing this cut the first-token wait for a short message from about 110 s to 1.4 s.
- Every helper call uses the same `num_ctx`, so Ollama never reloads the model between calls.
- The live status line shows which stage you're waiting on and an estimate based on your machine's measured speed.

Tips: prefer the 3–8B team, use **Agent** mode rather than Swarm, and keep `max_parallel` at 1.

## Project structure

```
src-tauri/src/
  agent.rs         agent loop, system prompt, approvals, checkpoints, prompt-cache warm-up
  orchestrator.rs  Swarm (planned DAG + verification) and Council (mixture-of-agents)
  tools.rs         tool definitions, execution and permissions
  tray.rs          menu bar icon, background mode and system notifications
  docs.rs          file identification, text extraction and structural chunking for attachments
  digest.rs        complete reading of large attachments: per-chunk notes and lossless merging
  ollama.rs        streaming Ollama client (chat, tools, thinking, structured output, embed, pull)
  claude.rs        optional Claude Code escalation
  git.rs           git status, diffs, history, branches, sync and guided repository setup
  gitflow.rs       git flows, AI commit/PR messages and the autopilot scheduler
  watch.rs         per-project remote watch: fetch, document incoming changes, safe pull
  skills.rs        Claude Code–compatible skills and agent templates
  rag.rs           vector + BM25 index with RRF fusion
  forge.rs         datasets, Modelfile baking, LoRA training, import/export
  catalog.rs       curated model catalog and hardware-aware teams
  lib.rs           app state, sessions, Tauri commands, headless CLI
  bin/cognix-cli.rs
src/               React + TypeScript UI (chat, models, skills, knowledge, forge, settings)
```

## Roadmap

- [ ] MCP server support
- [x] Prebuilt macOS releases (universal)
- [ ] Notarized macOS builds, and Linux and Windows releases
- [ ] Shared team configs and skill packs
- [ ] Evaluation cognix to compare model teams on your own tasks

Ideas and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Contributing

Contributions are welcome: bug reports, model recommendations, new tools and UI improvements. Read the [contributing guide](CONTRIBUTING.md) and the [code of conduct](CODE_OF_CONDUCT.md) first. To report a vulnerability, follow [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE) © Daniel Valdez
