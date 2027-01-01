import { invoke } from "@tauri-apps/api/core";

export type Roles = {
  main: string; planner: string; coder: string; reasoner: string;
  fast: string; judge: string; embed: string; vision: string;
};

export type Config = {
  ollama_url: string;
  engine: "ollama" | "llamacpp";
  llamacpp_path: string;
  llamacpp_port: number;
  roles: Roles;
  permission_mode: "ask" | "auto" | "plan";
  max_steps: number;
  max_parallel: number;
  max_depth: number;
  num_ctx: number;
  temperature: number;
  show_thinking: boolean;
  verify: boolean;
  council_models: string[];
  rag_auto: string[];
  workspace: string | null;
  keep_alive: string;
  claude_code: boolean;
  claude_path: string;
  claude_model: string;
  claude_budget_usd: number;
  claude_timeout_secs: number;
  claude_route: "off" | "auto" | "always";
  git_autopilot: boolean;
  background: boolean;
  effort: Effort;
};

export type Mode = "agent" | "swarm" | "council";

export type OllamaModel = {
  name: string; size: number; modified_at: string;
  details?: { family?: string; parameter_size?: string; quantization_level?: string };
};

export type Status = {
  online: boolean; version?: string; url: string; error?: string;
  models: OllamaModel[]; running: { name: string; size_vram?: number; size?: number }[];
};

export type CatalogEntry = {
  name: string; label: string; roles: string[]; size_gb: number; min_ram_gb: number;
  tools: boolean; thinking: boolean; vision: boolean; note: string;
};

export type Combo = { id: string; name: string; min_ram: number; description: string; roles: Partial<Roles> };

export type Catalog = {
  hardware: { ram_gb: number; arch: string; os: string; accel: string; cpu: string; cores: number };
  entries: CatalogEntry[];
  combos: { combos: Combo[]; recommended: string };
};

export type Skill = { name: string; description: string; path: string; dir: string; source: string };
export type AgentTemplate = { name: string; description: string; model?: string; tools?: string[]; system: string; source: string; path: string };
export type Collection = { name: string; embed_model: string; sources: string[]; chunks: number; files: number; created: string };
export type Hit = { collection: string; source: string; line: number; text: string; score: number };
export type Backends = { arch: string; os: string; python?: string; mlx: boolean; unsloth: boolean; cuda: boolean; recommended: string; note: string };
export type Dataset = { name: string; examples: number; source: string; created: string };

export type GitFile = { path: string; orig: string | null; x: string; y: string; staged: boolean; unstaged: boolean; untracked: boolean; conflict: boolean };
export type GitStatus = { repo: boolean; root: string; branch: string; upstream: string | null; ahead: number; behind: number; files: GitFile[]; detached: boolean; busy: string | null };
export type GitCommit = { hash: string; short: string; author: string; when: string; subject: string; refs: string[] };
export type GitBranch = { name: string; current: boolean; upstream: string };
export type RepoInfo = {
  git_installed: boolean; repo: boolean; root: string; inside_parent: boolean; is_home: boolean; folder: string;
  has_commits: boolean; remotes: { name: string; url: string }[]; user_name: string; user_email: string;
  gh: boolean; gh_user: string; stacks: string[]; has_gitignore: boolean; sensitive: string[]; large: string[]; file_count: number;
};
export type SetupReq = {
  init: boolean; branch: string; gitignore: boolean; stacks: string[]; extra_ignore: string[]; user_name: string; user_email: string;
  initial_commit: boolean; message: string; remote: "none" | "url" | "github"; url: string;
  gh_name: string; gh_private: boolean; gh_description: string; push: boolean;
};
export type FlowStep = {
  kind: "branch" | "stage" | "check" | "commit" | "pull" | "push" | "pr";
  pattern: string; protected: string[]; command: string; ai: boolean; rebase: boolean; base: string; draft: boolean; allow_protected: boolean;
};
export type Flow = {
  id: string; name: string; description: string; enabled: boolean;
  trigger: { kind: "manual" | "after_turn" | "interval" | "on_change"; minutes: number; idle_secs: number };
  steps: FlowStep[];
};

export type WatchCfg = { enabled: boolean; interval_min: number; auto_pull: boolean; pull_mode: "ff" | "rebase"; document: boolean; doc_file: string };
export type WatchProject = { root: string; name: string; cfg: WatchCfg; last_check: string | null; last_error: string | null; incoming: number; updates: number };
export type WatchUpdate = {
  id: string; at: string; branch: string; upstream: string; from: string; to: string;
  commits: { short: string; author: string; when: string; subject: string }[]; stat: string; summary: string; pulled: boolean; note: string;
};

export type DocInfo = {
  name: string; path: string; kind: string; label: string; mime: string; size: number; chars: number;
  preview: string; image_b64: string | null; error: string | null;
};

export type Effort = "low" | "medium" | "high" | "xhigh" | "max";
export type ClaudeUsage = {
  logged_in: boolean; plan: string; email: string; auth_method: string;
  limits: { label: string; used_pct: number; resets: string }[]; details: string; error: string | null;
};

export type HEvent =
  | { type: "turn_start"; session_id: string; turn_id: string; mode: string }
  | { type: "agent_start"; turn_id: string; agent_id: string; parent_id: string | null; name: string; role: string; model: string; task: string; primary: boolean }
  | { type: "token"; agent_id: string; text: string }
  | { type: "raw"; agent_id: string; text: string }
  | { type: "thinking"; agent_id: string; text: string }
  | { type: "tool_call"; agent_id: string; call_id: string; name: string; args: any }
  | { type: "tool_result"; agent_id: string; call_id: string; ok: boolean; output: string; diff: string | null }
  | { type: "agent_end"; agent_id: string; ok: boolean; summary: string }
  | { type: "request"; agent_id: string; model: string; loaded: boolean; prompt_tokens_est: number }
  | { type: "stats"; agent_id: string; model: string; prompt_tokens: number; output_tokens: number; tokens_per_sec: number; prompt_secs: number; load_secs: number }
  | { type: "todos"; agent_id: string; todos: { content: string; status: string }[] }
  | { type: "plan"; agent_id: string; plan: { analysis: string; steps: PlanStep[] } }
  | { type: "step_status"; step_id: string; status: string; agent_id: string | null }
  | { type: "phase"; turn_id: string; phase: string; detail: string }
  | { type: "approval"; id: string; agent_id: string; tool: string; args: any; reason: string }
  | { type: "turn_end"; session_id: string; turn_id: string; ok: boolean; error: string | null }
  | { type: "pull_progress"; model: string; status: string; completed: number; total: number }
  | { type: "rag_progress"; collection: string; done: number; total: number; current: string; finished: boolean }
  | { type: "git_log"; run_id: string; flow: string; step: string; status: string; detail: string; at: string }
  | { type: "git_watch"; root: string; project: string; kind: string; count: number; detail: string }
  | { type: "config_changed"; config: Config }
  | { type: "forge_log"; job: string; line: string; finished: boolean; ok: boolean };

export type PlanStep = {
  id: string; title: string; agent_name: string; role: string; model_role: string;
  instructions: string; task: string; depends_on: string[];
};

export const api = {
  /** kind: "continue" picks up a stopped turn where it left off; "retry" discards its partial work first. */
  send: (sessionId: string, text: string, mode: Mode, images: string[], attachments: string[] = [], kind: "new" | "continue" | "retry" = "new") =>
    invoke<void>("send_message", { sessionId, text, mode, images, attachments, kind }),
  inspectFiles: (paths: string[]) => invoke<DocInfo[]>("inspect_files", { paths }),
  uploadFile: (name: string, data: string) => invoke<DocInfo>("upload_file", { name, data }),
  warmUp: (sessionId: string) => invoke<void>("warm_up", { sessionId }),
  cancel: () => invoke<void>("cancel_turn"),
  approve: (id: string, decision: "allow" | "deny" | "always", tool: string) =>
    invoke<void>("respond_approval", { id, decision, tool }),
  undo: (sessionId: string) => invoke<string[]>("undo_last_turn", { sessionId }),
  undoDepth: (sessionId: string) => invoke<number>("undo_depth", { sessionId }),

  listSessions: () => invoke<{ id: string; title: string; updated: string; workspace: string }[]>("list_sessions"),
  saveSession: (id: string, title: string, ui: unknown) => invoke<void>("save_session", { id, title, ui }),
  loadSession: (id: string) => invoke<any>("load_session", { id }),
  deleteSession: (id: string) => invoke<void>("delete_session", { id }),
  clearSession: (id: string) => invoke<void>("clear_session", { id }),

  getConfig: () => invoke<Config>("get_config"),
  saveConfig: (config: Config) => invoke<Config>("save_config", { config }),
  setWorkspace: (path: string) => invoke<Config>("set_workspace", { path }),
  createProject: (parent: string, name: string, gitInit: boolean) => invoke<Config>("create_project", { parent, name, gitInit }),
  status: () => invoke<Status>("ollama_status"),
  claudeStatus: () => invoke<string | null>("claude_status"),
  gpuEngineStatus: (path: string) => invoke<{ binary: string | null; device: string | null }>("gpu_engine_status", { path }),
  claudeUsage: () => invoke<ClaudeUsage>("claude_usage"),
  autostartGet: () => invoke<boolean>("autostart_get"),
  autostartSet: (enabled: boolean) => invoke<boolean>("autostart_set", { enabled }),

  gitStatus: () => invoke<GitStatus>("git_status"),
  gitRepoInfo: () => invoke<RepoInfo>("git_repo_info"),
  gitDiff: (path: string, staged: boolean, untracked: boolean) => invoke<string>("git_diff", { path, staged, untracked }),
  gitLog: (limit?: number) => invoke<GitCommit[]>("git_log", { limit }),
  gitShow: (hash: string) => invoke<string>("git_show", { hash }),
  gitBranches: () => invoke<GitBranch[]>("git_branches"),
  gitStage: (paths: string[]) => invoke<void>("git_stage", { paths }),
  gitUnstage: (paths: string[]) => invoke<void>("git_unstage", { paths }),
  gitCommit: (subject: string, body: string) => invoke<string>("git_commit", { subject, body }),
  gitPush: () => invoke<string>("git_push"),
  gitPull: (rebase: boolean) => invoke<string>("git_pull", { rebase }),
  gitCheckout: (branch: string, create: boolean) => invoke<void>("git_checkout", { branch, create }),
  gitCommitMessage: () => invoke<[string, string]>("git_commit_message"),
  gitGitignore: (stacks: string[]) => invoke<string>("git_gitignore_preview", { stacks }),
  gitSetup: (req: SetupReq) => invoke<void>("git_setup", { req }),
  gitFlows: () => invoke<Flow[]>("git_flows"),
  gitSaveFlows: (flows: Flow[]) => invoke<void>("git_save_flows", { flows }),
  gitPresets: () => invoke<Flow[]>("git_flow_presets"),
  gitDraftFlow: (description: string) => invoke<Flow>("git_draft_flow", { description }),
  gitRunFlow: (id: string) => invoke<void>("git_run_flow", { id }),
  watchGet: () => invoke<[WatchProject, WatchUpdate[]]>("watch_get"),
  watchSet: (cfg: WatchCfg) => invoke<WatchProject>("watch_set", { cfg }),
  watchProjects: () => invoke<WatchProject[]>("watch_projects"),
  watchDisable: (root: string) => invoke<void>("watch_disable", { root }),
  watchClear: () => invoke<void>("watch_clear"),
  watchNow: (pull: boolean) => invoke<WatchUpdate | null>("watch_now", { pull }),
  caps: (model: string) => invoke<string[]>("model_capabilities", { model }),
  autoAssign: () => invoke<Config>("auto_assign_roles"),
  catalog: () => invoke<Catalog>("model_catalog"),
  pull: (model: string) => invoke<void>("pull_model", { model }),
  deleteModel: (model: string) => invoke<void>("delete_model", { model }),

  skills: () => invoke<Skill[]>("list_skills"),
  templates: () => invoke<AgentTemplate[]>("list_agent_templates"),
  readText: (path: string) => invoke<string>("read_text", { path }),
  createSkill: (name: string, description: string, instructions: string, scope: string) =>
    invoke<string>("create_skill", { name, description, instructions, scope }),
  deleteSkill: (path: string) => invoke<void>("delete_skill", { path }),
  draftSkill: (idea: string) => invoke<{ name: string; description: string; instructions: string }>("draft_skill", { idea }),

  ragList: () => invoke<Collection[]>("rag_list"),
  ragIndex: (name: string, paths: string[], embedModel: string) => invoke<Collection>("rag_index", { name, paths, embedModel }),
  ragSearch: (name: string, query: string, k = 6) => invoke<Hit[]>("rag_search", { name, query, k }),
  ragDelete: (name: string) => invoke<void>("rag_delete", { name }),

  forgeDetect: () => invoke<Backends>("forge_detect"),
  datasets: () => invoke<Dataset[]>("forge_datasets"),
  examples: (name: string) => invoke<any[]>("forge_examples", { name }),
  synthesize: (a: { name: string; collection: string; model: string; system: string; maxChunks: number; pairs: number }) =>
    invoke<Dataset>("forge_synthesize", a),
  importJsonl: (name: string, path: string) => invoke<Dataset>("forge_import_jsonl", { name, path }),
  addExample: (name: string, system: string, prompt: string, response: string) =>
    invoke<Dataset>("forge_add_example", { name, system, prompt, response }),
  bake: (req: object) => invoke<string>("forge_bake", { req }),
  train: (req: object) => invoke<string>("forge_train", { req }),
  exportBundle: (req: object) => invoke<string>("forge_export", { req }),
  importModel: (name: string, path: string, base: string, system: string) =>
    invoke<string>("forge_import_model", { name, path, base, system }),
};

/** A readable one-line title from a message: drops markdown syntax and extra whitespace. */
export function cleanTitle(text: string, max = 60) {
  const line = text.split("\n").map((l) => l.trim()).find(Boolean) ?? "";
  const t = line.replace(/^#{1,6}\s+|^[-*>]\s+|[*_`~]/g, "").replace(/\[(.*?)\]\(.*?\)/g, "$1").replace(/\s+/g, " ").trim();
  return t.length > max ? t.slice(0, max - 1).trimEnd() + "…" : t;
}

/** 42s · 5m 13s · 1h 04m */
export function fmtSecs(secs: number) {
  const s = Math.max(0, Math.round(secs));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, "0")}s`;
  return `${Math.floor(s / 3600)}h ${String(Math.floor((s % 3600) / 60)).padStart(2, "0")}m`;
}

export const fmtBytes = (n: number) => {
  if (!n) return "—";
  const u = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.min(Math.floor(Math.log(n) / Math.log(1024)), u.length - 1);
  return `${(n / 1024 ** i).toFixed(i >= 3 ? 1 : 0)} ${u[i]}`;
};

export const roleHue = (s: string) => {
  const r = s.toLowerCase();
  if (/(review|qa|judge|critic|skeptic)/.test(r)) return 330;
  if (/(plan|architect|orchestr|swarm|council)/.test(r)) return 265;
  if (/(test)/.test(r)) return 40;
  if (/(research|analy|reason|innovat)/.test(r)) return 200;
  if (/(code|engineer|fix|build|develop|pragmat)/.test(r)) return 160;
  if (/(final|synth)/.test(r)) return 285;
  let h = 0;
  for (const c of s) h = (h * 31 + c.charCodeAt(0)) % 360;
  return h;
};
