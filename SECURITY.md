# Security Policy

Cognix runs AI agents that can read and write files and execute shell commands on your machine, so we take security reports seriously.

## Supported versions

Security fixes are released for the latest version on the `main` branch.

## Reporting a vulnerability

**Please do not open a public issue for security problems.** Instead, use GitHub's [private vulnerability reporting](https://github.com/devdanielvaldez/cognix/security/advisories/new).

Include a description of the issue, the steps to reproduce it, the potential impact and, if possible, a suggested fix. You can expect an initial response within a few days.

## Scope

The following are especially relevant:

- Ways for an agent to bypass the permission system (`ask`, `auto`, `plan`) or the workspace boundary
- Destructive commands that are not flagged by the dangerous-command check
- Prompt injection from files, web pages or RAG documents that leads to unapproved actions
- Any path by which data leaves the machine without the user opting in

## Safe use

- Prefer **Ask** mode on unfamiliar repositories, and review commands before approving them.
- Treat content fetched from the web or indexed into RAG as untrusted input.
- Keep the Claude Code escalation disabled when working with code that must not leave your machine.
