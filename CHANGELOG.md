# Changelog

All notable changes to this project are documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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

[Unreleased]: https://github.com/devdanielvaldez/cognix/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/devdanielvaldez/cognix/releases/tag/v0.1.0
