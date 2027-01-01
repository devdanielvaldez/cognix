import { create } from "zustand";
import { api, cleanTitle, Config, DocInfo, HEvent, Mode, PlanStep, Status } from "./api";

export type Item =
  | { k: "text"; text: string }
  | { k: "think"; text: string }
  | { k: "tool"; id: string; name: string; args: any; status: "run" | "ok" | "err"; output?: string; diff?: string | null }
  | { k: "agent"; id: string }
  | { k: "plan"; analysis: string; steps: PlanStep[] }
  | { k: "phase"; phase: string; detail: string };

export type Agent = {
  id: string; parentId: string | null; name: string; role: string; model: string; task: string;
  primary: boolean; status: "run" | "ok" | "err"; items: Item[]; summary?: string;
  stats?: { tps: number; out: number; prompt: number; calls: number };
  /** What Ollama is doing for this agent right now (cleared between requests). */
  live?: Live;
  /** Timings reported by the last finished request. */
  last?: { load: number; promptSecs: number; promptTok: number; tps: number; out: number };
  started: number; ended?: number;
};

export type Live = {
  stage: "loading" | "prompt" | "thinking" | "writing" | "data" | "tools";
  model: string; since: number; est: number; tokens: number; first?: number;
};

/** One chunk of the raw Ollama stream, as shown in the inspector. */
export type RawChunk = { k: "think" | "text" | "info"; text: string };

export type Turn = {
  id: string; user: string; images: string[]; mode: Mode; rootId?: string;
  /** Attached documents (paths are re-read on retry). */
  docs?: Pick<DocInfo, "name" | "path" | "kind" | "label" | "size" | "chars" | "mime" | "preview" | "image_b64" | "error">[];
  agents: Record<string, Agent>; order: string[];
  status: "run" | "ok" | "err"; error?: string | null;
  todos?: { content: string; status: string }[];
  steps: Record<string, string>; phase?: string;
  started: number; ended?: number;
};

export type Approval = { id: string; agent_id: string; tool: string; args: any; reason: string };
export type View = "chat" | "git" | "models" | "skills" | "knowledge" | "forge" | "settings";

export type GitEntry = { run_id: string; flow: string; step: string; status: string; detail: string; at: string };

type State = {
  view: View;
  config: Config | null;
  status: Status | null;
  sessionId: string;
  title: string;
  turns: Turn[];
  mode: Mode;
  running: boolean;
  approvals: Approval[];
  pulls: Record<string, { status: string; completed: number; total: number }>;
  rag: Record<string, { done: number; total: number; current: string; finished: boolean }>;
  forge: Record<string, { lines: string[]; finished: boolean; ok: boolean }>;
  sessions: { id: string; title: string; updated: string; workspace?: string }[];
  raw: RawChunk[];
  gitLog: GitEntry[];
  /** Bumped on every remote-watch event so views refresh. */
  watchTick: number;
  /** Chat side panels (persisted per viewer). */
  panels: { sessions: boolean; inspector: boolean };
  togglePanel: (p: "sessions" | "inspector") => void;
  /** Measured prompt-reading speed per model (tokens/s), used for time estimates. */
  promptRate: Record<string, number>;
  toast: { text: string; kind: "ok" | "err" } | null;
  setView: (v: View) => void;
  setMode: (m: Mode) => void;
  setConfig: (c: Config) => void;
  refreshStatus: () => Promise<void>;
  refreshSessions: () => Promise<void>;
  notify: (text: string, kind?: "ok" | "err") => void;
  send: (text: string, images: string[], mode?: Mode, docs?: DocInfo[], kind?: "new" | "continue" | "retry") => Promise<void>;
  retry: (index: number) => void;
  /** Continue the latest, stopped turn from where it left off. */
  resume: () => void;
  newSession: () => void;
  /** Ask which folder the new session is for, then start it (see NewSessionDialog). */
  askNewSession: () => void;
  newSessionAsk: boolean;
  openSession: (id: string) => Promise<void>;
  handle: (e: HEvent) => void;
};

const newId = () => `s${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;

function patchAgent(turn: Turn, id: string, f: (a: Agent) => Agent): Turn {
  const a = turn.agents[id];
  if (!a) return turn;
  return { ...turn, agents: { ...turn.agents, [id]: f(a) } };
}

const PANELS_KEY = "cognix.panels";
function loadPanels(): { sessions: boolean; inspector: boolean } {
  try { return { sessions: true, inspector: true, ...JSON.parse(localStorage.getItem(PANELS_KEY) ?? "{}") }; } catch { return { sessions: true, inspector: true }; }
}

const RATE_KEY = "cognix.promptRate";
function loadRates(): Record<string, number> {
  try { return JSON.parse(localStorage.getItem(RATE_KEY) ?? "{}"); } catch { return {}; }
}

const RAW_MAX = 6000;
function appendRaw(raw: RawChunk[], k: RawChunk["k"], text: string): RawChunk[] {
  const last = raw[raw.length - 1];
  const out = last && last.k === k && k !== "info" ? [...raw.slice(0, -1), { k, text: last.text + text }] : [...raw, { k, text }];
  let total = out.reduce((n, c) => n + c.text.length, 0);
  while (total > RAW_MAX && out.length > 1) total -= out.shift()!.text.length;
  if (total > RAW_MAX) out[0] = { ...out[0], text: out[0].text.slice(total - RAW_MAX) };
  return out;
}

/** Count a streamed chunk and move the agent's live stage to thinking/writing. */
function onChunk(a: Agent, stage: "thinking" | "writing" | "data"): Agent {
  const now = Date.now();
  const l = a.live ?? { stage, model: a.model, since: now, est: 0, tokens: 0 };
  return { ...a, live: { ...l, stage, first: l.first ?? now, tokens: l.tokens + 1 } };
}

function appendStream(items: Item[], k: "text" | "think", text: string): Item[] {
  const last = items[items.length - 1];
  if (last && last.k === k) return [...items.slice(0, -1), { k, text: last.text + text }];
  return [...items, { k, text }];
}

export const useStore = create<State>((set, get) => ({
  view: "chat",
  config: null,
  status: null,
  sessionId: newId(),
  title: "New session",
  turns: [],
  mode: "agent",
  running: false,
  newSessionAsk: false,
  approvals: [],
  pulls: {},
  rag: {},
  forge: {},
  sessions: [],
  raw: [],
  gitLog: [],
  watchTick: 0,
  panels: loadPanels(),
  togglePanel: (p) => {
    const panels = { ...get().panels, [p]: !get().panels[p] };
    try { localStorage.setItem(PANELS_KEY, JSON.stringify(panels)); } catch { /* storage unavailable */ }
    set({ panels });
  },
  promptRate: loadRates(),
  toast: null,

  setView: (view) => set({ view }),
  setMode: (mode) => set({ mode }),
  setConfig: (config) => set({ config }),
  refreshStatus: async () => {
    try { set({ status: await api.status() }); } catch { /* backend not ready */ }
  },
  refreshSessions: async () => set({ sessions: await api.listSessions().catch(() => []) }),
  notify: (text, kind = "ok") => {
    set({ toast: { text, kind } });
    setTimeout(() => get().toast?.text === text && set({ toast: null }), 3800);
  },

  retry: (index) => {
    const { turns, running } = get();
    const t = turns[index];
    if (!t || running) return;
    // The latest turn's partial work is discarded by the backend ("retry"), so drop it here too and send it again.
    const latest = index === turns.length - 1;
    if (latest) set({ turns: turns.slice(0, -1) });
    get().send(t.user, t.images, t.mode, t.docs as DocInfo[] | undefined, latest ? "retry" : "new");
  },

  resume: () => {
    const { turns, running } = get();
    const t = turns[turns.length - 1];
    if (!t || running) return;
    get().send("Continue where you left off.", [], t.mode, [], "continue");
  },

  send: async (text, images, mode, docs = [], kind = "new") => {
    const m = mode ?? get().mode;
    const turn: Turn = {
      id: "pending", user: text, images, mode: m, agents: {}, order: [],
      docs: docs.map(({ image_b64: _, preview: __, ...d }) => ({ ...d, image_b64: null, preview: "" })),
      status: "run", steps: {}, started: Date.now(),
    };
    const first = get().turns.length === 0;
    const title = first ? cleanTitle(text) || "Untitled" : get().title;
    const sessionId = get().sessionId;
    set({ turns: [...get().turns, turn], running: true, title, raw: [] });
    if (first) {
      // Show the session in the sidebar right away instead of waiting for the first answer.
      const now = new Date().toISOString();
      set({ sessions: [{ id: sessionId, title, updated: now }, ...get().sessions.filter((x) => x.id !== sessionId)] });
    }
    api.saveSession(sessionId, title, { turns: get().turns }).then(() => get().refreshSessions()).catch(() => {});
    try {
      await api.send(get().sessionId, text, m, images, docs.filter((d) => d.kind !== "image" && !d.error).map((d) => d.path), kind);
    } catch (e) {
      get().handle({ type: "turn_end", session_id: get().sessionId, turn_id: "pending", ok: false, error: String(e) });
    }
  },

  newSession: () => {
    if (get().running) return;
    set({ sessionId: newId(), turns: [], title: "New session", view: "chat", newSessionAsk: false });
  },

  askNewSession: () => {
    if (!get().running) set({ newSessionAsk: true });
  },

  openSession: async (id) => {
    if (get().running) return;
    const ui = await api.loadSession(id);
    const s = get().sessions.find((x) => x.id === id);
    // A turn saved while running (app closed mid-answer) can't resume; mark it stopped.
    const turns: Turn[] = (ui?.turns ?? []).map((t: Turn) => (t.status === "run" ? { ...t, status: "err", error: "cancelled", phase: undefined } : t));
    set({ sessionId: id, turns, title: s?.title ?? "Session", view: "chat" });
  },

  handle: (e) => {
    const s = get();
    if (e.type === "pull_progress") {
      set({ pulls: { ...s.pulls, [e.model]: { status: e.status, completed: e.completed, total: e.total } } });
      return;
    }
    if (e.type === "rag_progress") {
      set({ rag: { ...s.rag, [e.collection]: e } });
      return;
    }
    if (e.type === "forge_log") {
      const j = s.forge[e.job] ?? { lines: [], finished: false, ok: true };
      set({ forge: { ...s.forge, [e.job]: { lines: [...j.lines, e.line].slice(-400), finished: e.finished, ok: e.ok } } });
      return;
    }
    if (e.type === "git_log") {
      set({ gitLog: [...s.gitLog, e].slice(-600) });
      // Autopilot works in the background; surface the outcome wherever the user is.
      if (e.step === "flow" && (e.status === "done" || e.status === "err") && s.view !== "git") {
        s.notify(e.status === "done" ? `${e.flow}: done` : `${e.flow}: ${e.detail || "failed"}`, e.status === "done" ? "ok" : "err");
      }
      return;
    }
    if (e.type === "config_changed") {
      set({ config: e.config });
      return;
    }
    if (e.type === "git_watch") {
      set({ watchTick: s.watchTick + 1 });
      if (e.kind === "pulled") s.notify(`${e.project}: ${e.detail}`);
      else if (e.kind === "incoming" || e.kind === "pending") s.notify(`${e.project}: ${e.detail}`, "ok");
      else if (e.kind === "error") s.notify(`${e.project}: ${e.detail}`, "err");
      return;
    }
    if (e.type === "approval") {
      set({ approvals: [...s.approvals, e] });
      return;
    }
    const turns = [...s.turns];
    const i = turns.length - 1;
    if (i < 0) return;
    let t = turns[i];

    switch (e.type) {
      case "turn_start":
        t = { ...t, id: e.turn_id };
        break;
      case "agent_start": {
        const a: Agent = {
          id: e.agent_id, parentId: e.parent_id, name: e.name, role: e.role, model: e.model, task: e.task,
          primary: e.primary, status: "run", started: Date.now(),
          // Children can start before their parent (e.g. the Reader for large attachments): adopt them.
          items: Object.values(t.agents).filter((x) => x.parentId === e.agent_id).map((x) => ({ k: "agent", id: x.id }) as Item),
        };
        t = { ...t, agents: { ...t.agents, [a.id]: a }, order: [...t.order, a.id] };
        if (!e.parent_id) t.rootId = a.id;
        if (e.parent_id && t.agents[e.parent_id]) {
          t = patchAgent(t, e.parent_id, (p) => {
            // Attach the child under the spawn_agent tool card that created it, if any.
            const items = [...p.items];
            const idx = items.findIndex((x) => x.k === "tool" && x.name === "spawn_agent" && x.status === "run" && !(x as any).child);
            if (idx >= 0) items[idx] = { ...(items[idx] as any), child: a.id };
            else items.push({ k: "agent", id: a.id });
            return { ...p, items };
          });
        }
        break;
      }
      case "request": {
        const a = t.agents[e.agent_id];
        const live: Live = { stage: e.loaded ? "prompt" : "loading", model: e.model, since: Date.now(), est: e.prompt_tokens_est, tokens: 0 };
        t = patchAgent(t, e.agent_id, (x) => ({ ...x, live }));
        const who = a ? `${a.name.toLowerCase()} → ` : "";
        set({ raw: appendRaw(s.raw, "info", `\n▸ ${who}${e.model} · ${e.loaded ? "" : "loading model · "}reading ~${e.prompt_tokens_est.toLocaleString()} prompt tokens\n`) });
        break;
      }
      case "token":
        t = patchAgent(t, e.agent_id, (a) => ({ ...onChunk(a, "writing"), items: appendStream(a.items, "text", e.text) }));
        set({ raw: appendRaw(get().raw, "text", e.text) });
        break;
      case "raw":
        t = patchAgent(t, e.agent_id, (a) => onChunk(a, "data"));
        set({ raw: appendRaw(get().raw, "text", e.text) });
        break;
      case "thinking":
        t = patchAgent(t, e.agent_id, (a) => ({ ...onChunk(a, "thinking"), items: appendStream(a.items, "think", e.text) }));
        set({ raw: appendRaw(get().raw, "think", e.text) });
        break;
      case "tool_call":
        t = patchAgent(t, e.agent_id, (a) => ({
          ...a, live: a.live && { ...a.live, stage: "tools" },
          items: [...a.items, { k: "tool", id: e.call_id, name: e.name, args: e.args, status: "run" }],
        }));
        set({ raw: appendRaw(get().raw, "info", `\n⚙ ${e.name} ${JSON.stringify(e.args).slice(0, 200)}\n`) });
        break;
      case "tool_result":
        t = patchAgent(t, e.agent_id, (a) => ({
          ...a,
          items: a.items.map((x) => x.k === "tool" && x.id === e.call_id
            ? { ...x, status: e.ok ? "ok" : "err", output: e.output, diff: e.diff } : x),
        }));
        break;
      case "agent_end":
        t = patchAgent(t, e.agent_id, (a) => ({ ...a, status: e.ok ? "ok" : "err", summary: e.summary, ended: Date.now(), live: undefined }));
        break;
      case "stats": {
        // Only uncached reads say how fast this machine reads prompts.
        if (e.prompt_secs > 3 && e.prompt_tokens > 200) {
          const promptRate = { ...s.promptRate, [e.model]: e.prompt_tokens / e.prompt_secs };
          try { localStorage.setItem(RATE_KEY, JSON.stringify(promptRate)); } catch { /* storage unavailable */ }
          set({ promptRate });
        }
        set({ raw: appendRaw(get().raw, "info", `\n✓ load ${e.load_secs.toFixed(1)}s · prompt ${e.prompt_tokens} tok in ${e.prompt_secs.toFixed(1)}s · ${e.output_tokens} tok at ${e.tokens_per_sec.toFixed(1)} t/s\n`) });
        t = patchAgent(t, e.agent_id, (a) => ({
          ...a, model: e.model, live: a.live && { ...a.live, stage: "tools" },
          last: { load: e.load_secs, promptSecs: e.prompt_secs, promptTok: e.prompt_tokens, tps: e.tokens_per_sec, out: e.output_tokens },
          stats: {
            tps: e.tokens_per_sec, prompt: e.prompt_tokens,
            out: (a.stats?.out ?? 0) + e.output_tokens, calls: (a.stats?.calls ?? 0) + 1,
          },
        }));
        break;
      }
      case "todos":
        t = { ...t, todos: e.todos };
        break;
      case "plan":
        t = patchAgent(t, e.agent_id, (a) => ({ ...a, items: [...a.items, { k: "plan", analysis: e.plan.analysis, steps: e.plan.steps }] }));
        break;
      case "step_status":
        t = { ...t, steps: { ...t.steps, [e.step_id]: e.status } };
        break;
      case "phase":
        t = { ...t, phase: e.detail };
        if (t.rootId) t = patchAgent(t, t.rootId, (a) => ({ ...a, items: [...a.items, { k: "phase", phase: e.phase, detail: e.detail }] }));
        break;
      case "turn_end": {
        // Close anything still marked running (e.g. after cancel).
        const agents = Object.fromEntries(Object.entries(t.agents).map(([k, a]) => [k, a.status === "run" ? { ...a, status: e.ok ? "ok" : "err", ended: Date.now(), live: undefined } as Agent : { ...a, live: undefined }]));
        t = { ...t, agents, status: e.ok ? "ok" : "err", error: e.error, ended: Date.now(), phase: undefined };
        turns[i] = t;
        set({ turns, running: false, approvals: [] });
        api.saveSession(s.sessionId, s.title, { turns }).then(() => get().refreshSessions()).catch(() => {});
        return;
      }
    }
    turns[i] = t;
    set({ turns });
  },
}));
