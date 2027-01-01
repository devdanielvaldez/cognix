import { memo, useCallback, useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  ArrowUp, Bot, Copy, Pencil, RefreshCw, FolderOpen, GraduationCap, Network, Paperclip, RotateCcw, Scale,
  ShieldCheck, ShieldAlert, Eye, Square, Users, Workflow, Zap, AlertTriangle,
  PanelLeftClose, PanelLeftOpen, PanelRightClose, PanelRightOpen, Gauge, Check, Play,
} from "lucide-react";
import { api, cleanTitle, Effort, Mode } from "../api";
import { Turn, useStore } from "../store";
import { useShallow } from "zustand/react/shallow";
import { Items } from "./AgentStream";
import { Markdown } from "./Markdown";
import { GitChip, RepoPrompt } from "../views/Git";
import { Attachment, AttachmentChip } from "./Attachments";
import { getCurrentWebview } from "@tauri-apps/api/webview";

const MODES: { id: Mode; label: string; icon: any; hint: string }[] = [
  { id: "agent", label: "Agent", icon: Bot, hint: "One tool-using agent that spawns sub-agents when it needs them" },
  { id: "swarm", label: "Swarm", icon: Network, hint: "An architect designs a team of agents, then a reviewer, fixer and synthesizer" },
  { id: "council", label: "Council", icon: Scale, hint: "Several models answer independently and a judge merges the best answer" },
];

const PERMS = {
  ask: { label: "Ask", icon: ShieldCheck, next: "auto" },
  auto: { label: "Auto", icon: ShieldAlert, next: "plan" },
  plan: { label: "Plan only", icon: Eye, next: "ask" },
} as const;

export const EFFORTS: { id: Effort; label: string; hint: string }[] = [
  { id: "low", label: "Low", hint: "Fastest. No reasoning, fewer steps, acts directly" },
  { id: "medium", label: "Medium", hint: "Balanced default" },
  { id: "high", label: "High", hint: "Explores and verifies before finishing, more steps" },
  { id: "xhigh", label: "XHigh", hint: "Deeper reasoning and an extra review round in Swarm" },
  { id: "max", label: "Max", hint: "Exhaustive. Slowest on CPU" },
];

function EffortPicker() {
  const { config, setConfig } = useStore(useShallow((s) => ({ config: s.config, setConfig: s.setConfig })));
  const [open, setOpen] = useState(false);
  const cur = EFFORTS.find((e) => e.id === (config?.effort ?? "medium")) ?? EFFORTS[1];
  const pick = async (id: Effort) => {
    setOpen(false);
    if (config && id !== config.effort) setConfig(await api.saveConfig({ ...config, effort: id }));
  };
  return (
    <div style={{ position: "relative" }}>
      <button className={`btn ghost sm effort-btn e-${cur.id}`} onClick={() => setOpen(!open)} title="How hard the agents think. Also passed to Claude Code">
        <Gauge size={13} /> {cur.label}
      </button>
      {open && (
        <>
          <div className="menu-backdrop" onClick={() => setOpen(false)} />
          <div className="menu up">
            <div className="pal-group">Effort</div>
            {EFFORTS.map((e) => (
              <div key={e.id} className={`menu-item${e.id === cur.id ? " on" : ""}`} onClick={() => pick(e.id)}>
                <span className={`effort-dots e-${e.id}`}><i /><i /><i /><i /><i /></span>
                <div className="grow"><div>{e.label}</div><div className="dim" style={{ fontSize: 11.5 }}>{e.hint}</div></div>
                {e.id === cur.id && <Check size={13} />}
              </div>
            ))}
          </div>
        </>
      )}
    </div>
  );
}

const SLASH = [
  { cmd: "/swarm", desc: "Run this message with a team of agents" },
  { cmd: "/council", desc: "Ask several models and merge their answers" },
  { cmd: "/plan", desc: "Analyze and plan without modifying files" },
  { cmd: "/skill", desc: "Use a specific skill: /skill name task" },
  { cmd: "/undo", desc: "Revert the files changed by the last turn" },
  { cmd: "/clear", desc: "Start a new session" },
];

const STARTERS = [
  { icon: Workflow, title: "Build a feature", text: "Analyze this project and add unit tests to modules without coverage", mode: "swarm" as Mode },
  { icon: Zap, title: "Debug", text: "Run the tests, find the root cause of the failures and fix them", mode: "agent" as Mode },
  { icon: Users, title: "Second opinion", text: "Review this repo's architecture and propose the 3 highest-impact improvements", mode: "council" as Mode },
  { icon: GraduationCap, title: "Create a skill", text: "Create a reusable skill that documents how to deploy this project", mode: "agent" as Mode },
];

// Abort the running turn and show feedback right away; the backend confirms with turn_end.
function stop() {
  const { turns, running } = useStore.getState();
  if (!running) return;
  api.cancel();
  const last = turns[turns.length - 1];
  if (last) useStore.setState({ turns: [...turns.slice(0, -1), { ...last, phase: "stopping…" }] });
}

function Hero({ onPick }: { onPick: (t: string, m: Mode) => void }) {
  const status = useStore((s) => s.status);
  const config = useStore((s) => s.config);
  const setView = useStore((s) => s.setView);
  const noModel = !config?.roles.main;
  const engine = config?.engine === "llamacpp" ? "llama.cpp on your GPU" : "Ollama";
  return (
    <div className="hero">
      <div className="hero-mark">cognix · local</div>
      <h1>What are we working on?</h1>
      <p>Everything runs on your machine with {engine}. Pick a working folder and describe the task; the agent reads, edits, runs and verifies.</p>
      {(!status?.online || noModel) && (
        <div className="banner" style={{ textAlign: "left" }}>
          <AlertTriangle size={16} color="var(--warn)" />
          <div className="grow">
            <b>{!status?.online ? "Ollama is not running" : "No models assigned yet"}</b>
            <div className="muted" style={{ fontSize: 12.5 }}>
              {!status?.online ? <>Start it with <code className="mono">ollama serve</code> or open the Ollama app.</> : "Install a recommended model team for your hardware."}
            </div>
          </div>
          <button className="btn sm primary" onClick={() => setView("models")}>Set up models</button>
        </div>
      )}
      <div className="starters">
        {STARTERS.map((s) => (
          <div key={s.title} className="starter" onClick={() => onPick(s.text, s.mode)}>
            <b><s.icon size={14} color="var(--muted)" /> {s.title}</b>
            <span>{s.text}</span>
          </div>
        ))}
      </div>
    </div>
  );
}

const TurnView = memo(function TurnView({ turn, index, last, onEdit }: { turn: Turn; index: number; last: boolean; onEdit: (t: Turn) => void }) {
  const root = turn.rootId ? turn.agents[turn.rootId] : undefined;
  const notify = useStore((s) => s.notify);
  const running = useStore((s) => s.running);
  const retry = useStore((s) => s.retry);
  const resume = useStore((s) => s.resume);
  const failed = turn.status === "err";
  const primary = Object.values(turn.agents).find((a) => a.primary);
  const finalText = primary?.items.filter((i) => i.k === "text").map((i: any) => i.text).join("\n") ?? "";
  const totalOut = Object.values(turn.agents).reduce((n, a) => n + (a.stats?.out ?? 0), 0);
  const secs = ((turn.ended ?? Date.now()) - turn.started) / 1000;

  const teach = async () => {
    const name = localStorage.getItem("cognix.teachDataset") || "my-examples";
    try {
      const d = await api.addExample(name, "", turn.user, finalText);
      notify(`Saved to dataset "${d.name}" (${d.examples} examples) — use it in Forge`);
    } catch (e) { notify(String(e), "err"); }
  };

  return (
    <div className="turn">
      <div className="user-msg">
        <Markdown text={turn.user} />
        {turn.images.map((src, i) => <img key={i} src={`data:image/png;base64,${src}`} />)}
        {turn.docs?.some((d) => d.kind !== "image") && (
          <div className="attach-row in-turn">{turn.docs.filter((d) => d.kind !== "image").map((d) => <AttachmentChip key={d.path} a={d as Attachment} />)}</div>
        )}
      </div>
      {turn.mode !== "agent" && <span className="chip violet mode-tag">{turn.mode === "swarm" ? "Swarm" : "Council"}</span>}
      <div className={`assistant${turn.status === "run" ? " live" : ""}`}>
        <div className="stream">
          <div className="meta-line">
            <b>{root?.name?.toLowerCase() ?? "cognix"}</b>
            {root?.model && root.model !== "multi-model" && <span>{root.model}</span>}
            {turn.status === "run" && <span className="shimmer">{turn.phase ?? "working…"}</span>}
            {turn.status !== "run" && totalOut > 0 && <span>· {totalOut.toLocaleString()} tok · {secs.toFixed(1)}s</span>}
          </div>
          {root ? <Items agent={root} turn={turn} /> : <div className="shimmer mono dim">loading model…</div>}
          {turn.error && turn.error !== "cancelled" && <div className="error-box">{turn.error}</div>}
          {turn.error === "cancelled" && <div className="dim">Stopped.</div>}
        </div>
      </div>
      {failed && (
        <div className="turn-actions pinned">
          {last && <button className="btn sm" disabled={running} onClick={resume} title="Pick up from where it stopped, keeping the work done so far"><Play size={13} /> Continue</button>}
          <button className={`btn ${last ? "ghost " : ""}sm`} disabled={running} onClick={() => retry(index)} title="Start this message over"><RefreshCw size={13} /> Retry</button>
          <button className="btn ghost sm" disabled={running} onClick={() => onEdit(turn)} title="Edit and resend"><Pencil size={13} /> Edit</button>
          {last && <UndoButton />}
        </div>
      )}
      {!failed && turn.status !== "run" && finalText && (
        <div className="turn-actions">
          <button className="btn ghost sm" onClick={() => { navigator.clipboard.writeText(finalText); notify("Copied"); }}><Copy size={13} /> Copy</button>
          <button className="btn ghost sm" onClick={teach} title="Save this question and answer as a training example"><GraduationCap size={13} /> Teach</button>
          {last && <UndoButton />}
        </div>
      )}
    </div>
  );
});

function UndoButton() {
  const { sessionId, notify } = useStore(useShallow((s) => ({ sessionId: s.sessionId, notify: s.notify })));
  const [depth, setDepth] = useState(0);
  useEffect(() => { api.undoDepth(sessionId).then(setDepth).catch(() => {}); }, [sessionId]);
  if (!depth) return null;
  return (
    <button className="btn ghost sm" onClick={async () => {
      try { const f = await api.undo(sessionId); notify(`Reverted ${f.length} files`); setDepth(depth - 1); }
      catch (e) { notify(String(e), "err"); }
    }}><RotateCcw size={13} /> Undo changes</button>
  );
}

function Composer({ preset }: { preset: { text: string; n: number } }) {
  const { running, mode, setMode, send, config, setConfig, sessionId, notify, newSession } = useStore(useShallow((s) => ({ running: s.running, mode: s.mode, setMode: s.setMode, send: s.send, config: s.config, setConfig: s.setConfig, sessionId: s.sessionId, notify: s.notify, newSession: s.newSession })));
  const [text, setText] = useState("");
  const [atts, setAtts] = useState<Attachment[]>([]);
  const [dropping, setDropping] = useState(false);
  const [sel, setSel] = useState(0);
  const ta = useRef<HTMLTextAreaElement>(null);

  useEffect(() => { if (preset.n) { setText(preset.text); ta.current?.focus(); } }, [preset]);
  useEffect(() => {
    const el = ta.current;
    if (el) { el.style.height = "auto"; el.style.height = Math.min(el.scrollHeight, 260) + "px"; }
  }, [text]);

  // Preload the model and prompt prefix as soon as the user starts typing (Agent mode). On CPU this
  // turns minutes of prompt reading after Enter into a cache hit. At most once a minute.
  const warmed = useRef(0);
  useEffect(() => {
    if (!text || running || mode !== "agent" || !config?.roles.main || Date.now() - warmed.current < 60_000) return;
    warmed.current = Date.now();
    api.warmUp(sessionId).catch(() => {});
  }, [text.length > 0, running, mode, sessionId]);

  const slash = text.startsWith("/") && !text.includes(" ") ? SLASH.filter((s) => s.cmd.startsWith(text)) : [];

  const addPaths = async (paths: string[]) => {
    if (!paths.length) return;
    const placeholders: Attachment[] = paths.map((p) => ({ name: p.split("/").pop() ?? p, path: p, kind: "binary", label: "", mime: "", size: 0, chars: 0, preview: "", image_b64: null, error: null, loading: true }));
    setAtts((xs) => [...xs, ...placeholders]);
    try {
      const info = await api.inspectFiles(paths);
      setAtts((xs) => xs.map((x) => info.find((d) => d.path === x.path && x.loading) ?? x));
    } catch (e) { notify(String(e), "err"); setAtts((xs) => xs.filter((x) => !x.loading)); }
  };

  // Files dropped anywhere on the window (Tauri gives real paths, so nothing is copied).
  useEffect(() => {
    const un = getCurrentWebview().onDragDropEvent((e) => {
      const p = e.payload;
      if (p.type === "enter" || p.type === "over") setDropping(true);
      else if (p.type === "leave") setDropping(false);
      else if (p.type === "drop") { setDropping(false); addPaths(p.paths); }
    });
    return () => { un.then((f) => f()); };
  }, []);

  const pickFiles = async () => {
    const r = await open({ multiple: true, title: "Attach files" });
    if (r) addPaths(Array.isArray(r) ? r : [r]);
  };

  const submit = async () => {
    let t = text.trim();
    if (!t && atts.length) t = "Take a look at the attached files.";
    if (!t || running || atts.some((a) => a.loading)) return;
    let m: Mode = mode;
    const [cmd, ...rest] = t.split(" ");
    const arg = rest.join(" ").trim();
    if (cmd === "/clear") { newSession(); setText(""); return; }
    if (cmd === "/undo") {
      setText("");
      try { const f = await api.undo(sessionId); notify(`Reverted ${f.length} files`); } catch (e) { notify(String(e), "err"); }
      return;
    }
    if (cmd === "/swarm" && arg) { m = "swarm"; t = arg; }
    if (cmd === "/council" && arg) { m = "council"; t = arg; }
    if (cmd === "/plan" && arg && config) {
      const prev = config.permission_mode;
      setConfig(await api.saveConfig({ ...config, permission_mode: "plan" }));
      t = arg;
      // Restore the previous permission mode once this turn finishes.
      const unsub = useStore.subscribe((s, p) => {
        if (p.running && !s.running) { unsub(); api.saveConfig({ ...s.config!, permission_mode: prev }).then(setConfig); }
      });
    }
    if (cmd === "/skill" && arg) {
      const [name, ...task] = arg.split(" ");
      t = `Load the skill "${name}" with use_skill and follow it for: ${task.join(" ") || "the current task"}`;
    }
    const images = atts.filter((a) => a.kind === "image" && a.image_b64).map((a) => a.image_b64!);
    const docs = atts.filter((a) => !a.loading);
    setText(""); setAtts([]);
    await send(t, images, m, docs);
  };

  const onKey = (e: React.KeyboardEvent) => {
    if (slash.length) {
      if (e.key === "ArrowDown") { e.preventDefault(); setSel((sel + 1) % slash.length); return; }
      if (e.key === "ArrowUp") { e.preventDefault(); setSel((sel - 1 + slash.length) % slash.length); return; }
      if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) { e.preventDefault(); setText(slash[sel].cmd + " "); return; }
    }
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); submit(); }
  };

  // Pasted files have no path on disk: upload them, then treat them like any other attachment.
  const addFiles = (files: FileList | null) => {
    if (!files) return;
    for (const f of Array.from(files)) {
      const r = new FileReader();
      r.onload = async () => {
        try { const d = await api.uploadFile(f.name || "pasted", String(r.result).split(",")[1] ?? ""); setAtts((xs) => [...xs, d]); }
        catch (e) { notify(String(e), "err"); }
      };
      r.readAsDataURL(f);
    }
  };

  const perm = PERMS[(config?.permission_mode ?? "ask") as keyof typeof PERMS];
  const cyclePerm = async () => config && setConfig(await api.saveConfig({ ...config, permission_mode: perm.next as any }));

  return (
    <div className="composer-wrap">
      <div className="composer">
        {slash.length > 0 && (
          <div className="slash">
            {slash.map((s, i) => (
              <div key={s.cmd} className={`slash-item${i === sel ? " on" : ""}`} onMouseDown={(e) => { e.preventDefault(); setText(s.cmd + " "); }}>
                <code>{s.cmd}</code><span className="muted">{s.desc}</span>
              </div>
            ))}
          </div>
        )}
        {dropping && <div className="drop-zone"><Paperclip size={16} /> Drop files to attach: documents, spreadsheets, PDFs, code, images…</div>}
        {atts.length > 0 && (
          <div className="attach-row">
            {atts.map((a, i) => <AttachmentChip key={a.path + i} a={a} onRemove={() => setAtts(atts.filter((_, j) => j !== i))} />)}
          </div>
        )}
        <textarea
          ref={ta}
          value={text}
          placeholder={mode === "swarm" ? "Describe a big goal; the architect will assemble the team…" : mode === "council" ? "Ask the model council a hard question…" : "Ask for anything: code, debugging, research…  ( / for commands )"}
          onChange={(e) => { setText(e.target.value); setSel(0); }}
          onKeyDown={onKey}
          onPaste={(e) => { if (e.clipboardData.files.length) { e.preventDefault(); addFiles(e.clipboardData.files); } }}
          rows={1}
          autoFocus
        />
        <div className="composer-bar">
          <div className="seg">
            {MODES.map((m) => (
              <button key={m.id} className={mode === m.id ? "on" : ""} onClick={() => setMode(m.id)} title={m.hint}>
                <m.icon size={13} /> {m.label}
              </button>
            ))}
          </div>
          <EffortPicker />
          <button className="btn ghost sm" onClick={cyclePerm} title="Permissions for writing files and running commands">
            <perm.icon size={13} /> {perm.label}
          </button>
          <button className="btn ghost sm icon" onClick={pickFiles} title="Attach files: any document, spreadsheet, PDF, code or image (or drop / paste them)"><Paperclip size={14} /></button>
          <div className="grow" />
          {config?.rag_auto.length ? <span className="chip cyan" title="Knowledge collections attached automatically"><Paperclip size={11} /> {config.rag_auto.length} KB</span> : null}
          {running ? (
            <button className="send stop" onClick={stop} title="Stop (Esc)"><Square size={12} fill="currentColor" /></button>
          ) : (
            <button className="send" onClick={submit} disabled={(!text.trim() && !atts.length) || atts.some((a) => a.loading)}><ArrowUp size={16} strokeWidth={2.25} /></button>
          )}
        </div>
      </div>
      <div className="hint"><kbd>Enter</kbd> send · <kbd>Shift</kbd>+<kbd>Enter</kbd> new line · <kbd>Esc</kbd> stop · <kbd>/</kbd> commands · <kbd>⌘K</kbd> palette</div>
    </div>
  );
}

export function Chat() {
  const { turns, config, setConfig, notify, title, panels, togglePanel } = useStore(useShallow((s) => ({ turns: s.turns, config: s.config, setConfig: s.setConfig, notify: s.notify, title: s.title, panels: s.panels, togglePanel: s.togglePanel })));
  const [preset, setPreset] = useState({ text: "", n: 0 });
  const onEdit = useCallback((x: Turn) => { useStore.getState().setMode(x.mode); setPreset({ text: x.user, n: Date.now() }); }, []);
  const scroller = useRef<HTMLDivElement>(null);
  const stick = useRef(true);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => { if (e.key === "Escape") stop(); };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  useEffect(() => {
    const el = scroller.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  });

  const pickWorkspace = async () => {
    const dir = await open({ directory: true, title: "Choose working folder" });
    if (typeof dir === "string") { setConfig(await api.setWorkspace(dir)); notify(`Working folder: ${dir}`); }
  };

  return (
    <div className="main">
      <div className="topbar">
        <button className="btn ghost sm icon" onClick={() => togglePanel("sessions")} title={`${panels.sessions ? "Hide" : "Show"} sessions (⌘B)`}>
          {panels.sessions ? <PanelLeftClose size={15} /> : <PanelLeftOpen size={15} />}
        </button>
        <button className="ws-btn" onClick={pickWorkspace} title={config?.workspace ? `Working folder: ${config.workspace}` : "Choose working folder"}>
          <FolderOpen size={14} style={{ flex: "none" }} />
          <span>{config?.workspace ? config.workspace.split("/").filter(Boolean).pop() : "Choose working folder…"}</span>
        </button>
        <div className="grow muted" style={{ fontSize: 13, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{turns.length ? cleanTitle(title) : ""}</div>
        <GitChip />
        {config?.roles.main && <span className="chip"><Bot size={11} /> {config.roles.main}</span>}
        <button className="btn ghost sm icon" onClick={() => togglePanel("inspector")} title={`${panels.inspector ? "Hide" : "Show"} inspector (⌘⇧B)`}>
          {panels.inspector ? <PanelRightClose size={15} /> : <PanelRightOpen size={15} />}
        </button>
      </div>
      <RepoPrompt />
      <div className="scroll" ref={scroller} onScroll={(e) => {
        const el = e.currentTarget;
        stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
      }}>
        {turns.length === 0 ? (
          <Hero onPick={(t, m) => { useStore.getState().setMode(m); setPreset({ text: t, n: Date.now() }); }} />
        ) : (
          <div className="thread">
            {turns.map((t, i) => (
              <TurnView key={t.id + i} turn={t} index={i} last={i === turns.length - 1}
                onEdit={onEdit} />
            ))}
          </div>
        )}
      </div>
      <Composer preset={preset} />
    </div>
  );
}
