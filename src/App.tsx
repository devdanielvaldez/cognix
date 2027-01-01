import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { AlertTriangle, Anvil, BookOpen, Boxes, CheckCircle2, Database, Folder, FolderOpen, FolderPlus, GitBranch, MessageSquare, Search, Plus, Settings as Cog, Trash2, XCircle } from "lucide-react";
import { api, cleanTitle, HEvent } from "./api";
import { CommandPalette } from "./components/CommandPalette";
import { useStore, View } from "./store";
import { useShallow } from "zustand/react/shallow";
import { Chat } from "./components/Chat";
import { Inspector } from "./components/Inspector";
import { Models } from "./views/Models";
import { Skills } from "./views/Skills";
import { Knowledge } from "./views/Knowledge";
import { Forge } from "./views/Forge";
import { Settings } from "./views/Settings";
import { Git } from "./views/Git";

const NAV: { id: View; icon: any; label: string }[] = [
  { id: "chat", icon: MessageSquare, label: "Chat" },
  { id: "git", icon: GitBranch, label: "Git" },
  { id: "models", icon: Boxes, label: "Models" },
  { id: "skills", icon: BookOpen, label: "Skills & agents" },
  { id: "knowledge", icon: Database, label: "Knowledge (RAG)" },
  { id: "forge", icon: Anvil, label: "Forge · Fine-tuning" },
];

function Approvals() {
  const approvals = useStore((s) => s.approvals);
  const a = approvals[0];
  if (!a) return null;
  const decide = (d: "allow" | "deny" | "always") => {
    api.approve(a.id, d, a.tool);
    useStore.setState({ approvals: approvals.slice(1) });
  };
  const body = a.tool === "bash" ? a.args.command : a.tool === "claude_code" ? a.args.task : a.tool === "edit_file"
    ? `${a.args.path}\n\n- ${String(a.args.old_string).slice(0, 600)}\n+ ${String(a.args.new_string).slice(0, 600)}`
    : a.tool === "write_file" ? `${a.args.path}\n\n${String(a.args.content).slice(0, 1200)}` : JSON.stringify(a.args, null, 2);
  return (
    <div className="overlay">
      <div className="modal">
        <div className="row" style={{ marginBottom: 12 }}>
          <AlertTriangle size={18} color="var(--warn)" />
          <h3 className="grow" style={{ margin: 0 }}>Permission: <span className="mono">{a.tool}</span></h3>
          {approvals.length > 1 && <span className="chip">+{approvals.length - 1}</span>}
        </div>
        <p className="muted" style={{ marginTop: 0 }}>{a.reason}</p>
        <pre>{body}</pre>
        <div className="row" style={{ marginTop: 16, justifyContent: "flex-end" }}>
          <button className="btn danger" onClick={() => decide("deny")}>Deny</button>
          <button className="btn" onClick={() => decide("always")}>Always allow {a.tool}</button>
          <button className="btn primary" autoFocus onClick={() => decide("allow")}>Allow</button>
        </div>
      </div>
    </div>
  );
}

const folderName = (p: string) => p.split(/[\\/]/).filter(Boolean).pop() ?? p;

const parentDir = (p: string) => p.replace(/[\\/]+$/, "").replace(/[\\/][^\\/]*$/, "") || p;

/** New project: a folder name, where to create it, and whether to start a git repository. */
function NewProjectForm({ workspace, onBack }: { workspace: string | null; onBack: () => void }) {
  const { newSession, setConfig, notify } = useStore(useShallow((s) => ({ newSession: s.newSession, setConfig: s.setConfig, notify: s.notify })));
  const [name, setName] = useState("");
  const [parent, setParent] = useState(workspace ? parentDir(workspace) : "");
  const [git, setGit] = useState(true);
  const [busy, setBusy] = useState(false);
  const changeParent = async () => {
    const dir = await open({ directory: true, title: "Where to create the project", defaultPath: parent || undefined });
    if (typeof dir === "string") setParent(dir);
  };
  const create = async () => {
    if (!name.trim() || !parent || busy) return;
    setBusy(true);
    try {
      setConfig(await api.createProject(parent, name, git));
      notify(`Created ${name.trim()}`);
      newSession();
    } catch (e) { notify(String(e), "err"); }
    setBusy(false);
  };
  return (
    <form className="project-form" onSubmit={(e) => { e.preventDefault(); create(); }}>
      <label>Project name<input className="input" autoFocus value={name} onChange={(e) => setName(e.target.value)} placeholder="my-project" /></label>
      <label>Location
        <span className="row">
          <span className="mono dim grow path">{parent ? `${parent}/${name.trim() || "…"}` : "Choose a location"}</span>
          <button type="button" className="btn ghost sm" onClick={changeParent}>Change…</button>
        </span>
      </label>
      <label className="row check"><input type="checkbox" checked={git} onChange={(e) => setGit(e.target.checked)} /> Initialize a git repository</label>
      <div className="row" style={{ justifyContent: "flex-end", marginTop: 6 }}>
        <button type="button" className="btn ghost" onClick={onBack}>Back</button>
        <button type="submit" className="btn primary" disabled={!name.trim() || !parent || busy}>Create project</button>
      </div>
    </form>
  );
}

/** New session: same working folder, a recent one from other sessions, another folder, or a new project. */
function NewSessionDialog() {
  const { ask, workspace, sessions, newSession, setConfig, notify } = useStore(useShallow((s) => ({ ask: s.newSessionAsk, workspace: s.config?.workspace ?? null, sessions: s.sessions, newSession: s.newSession, setConfig: s.setConfig, notify: s.notify })));
  const [creating, setCreating] = useState(false);
  useEffect(() => { if (!ask) setCreating(false); }, [ask]);
  useEffect(() => {
    if (!ask) return;
    const onKey = (e: KeyboardEvent) => { if (e.key === "Escape") useStore.setState({ newSessionAsk: false }); };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [ask]);
  if (!ask) return null;
  const recent = [...new Set(sessions.map((s) => s.workspace).filter((w): w is string => !!w && w !== workspace))].slice(0, 4);
  const startIn = async (dir: string) => {
    try {
      if (dir !== workspace) { setConfig(await api.setWorkspace(dir)); notify(`Working folder: ${dir}`); }
      newSession();
    } catch (e) { notify(String(e), "err"); }
  };
  const pick = async () => {
    const dir = await open({ directory: true, title: "Choose working folder" });
    if (typeof dir === "string") startIn(dir);
  };
  return (
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && useStore.setState({ newSessionAsk: false })}>
      <div className="modal">
        <h3 style={{ margin: "0 0 4px" }}>{creating ? "New project" : "New session"}</h3>
        <p className="muted" style={{ marginTop: 0 }}>{creating ? "Creates the folder and starts the session in it." : "Which folder is this session for?"}</p>
        {creating ? <NewProjectForm workspace={workspace} onBack={() => setCreating(false)} /> : <div className="folder-choices">
          {workspace && (
            <button className="folder-choice on" autoFocus onClick={() => startIn(workspace)}>
              <Folder size={15} /><span className="grow"><b>{folderName(workspace)}</b><span className="mono dim">{workspace}</span></span><span className="chip">Same folder</span>
            </button>
          )}
          {recent.map((w) => (
            <button key={w} className="folder-choice" onClick={() => startIn(w)}>
              <Folder size={15} /><span className="grow"><b>{folderName(w)}</b><span className="mono dim">{w}</span></span>
            </button>
          ))}
          <button className="folder-choice" autoFocus={!workspace} onClick={pick}>
            <FolderOpen size={15} /><span className="grow"><b>Choose another folder…</b></span>
          </button>
          <button className="folder-choice" onClick={() => setCreating(true)}>
            <FolderPlus size={15} /><span className="grow"><b>New project…</b><span className="dim">Create an empty folder for it</span></span>
          </button>
        </div>}
      </div>
    </div>
  );
}

/** Today / Yesterday / This week / Older, from an ISO date. */
function dayBucket(iso: string) {
  const d = new Date(iso), now = new Date();
  const start = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const days = Math.round((start(now) - start(d)) / 86_400_000);
  return days <= 0 ? "Today" : days === 1 ? "Yesterday" : days < 7 ? "This week" : "Older";
}

function Sessions() {
  const { sessions, sessionId, openSession, newSession, askNewSession, refreshSessions, running } = useStore(useShallow((s) => ({ sessions: s.sessions, sessionId: s.sessionId, openSession: s.openSession, newSession: s.newSession, askNewSession: s.askNewSession, refreshSessions: s.refreshSessions, running: s.running })));
  const [q, setQ] = useState("");
  const list = sessions.filter((s) => cleanTitle(s.title).toLowerCase().includes(q.toLowerCase()));
  const groups: [string, typeof list][] = [];
  for (const s of list) {
    const b = dayBucket(s.updated);
    const g = groups.find(([k]) => k === b);
    if (g) g[1].push(s); else groups.push([b, [s]]);
  }
  return (
    <aside className="sidebar">
      <div className="side-head">
        <button className="new-session" onClick={askNewSession} disabled={running}><Plus size={14} /> New session <kbd>⌘N</kbd></button>
      </div>
      {sessions.length > 4 && (
        <label className="side-search"><Search size={13} /><input placeholder="Search sessions" value={q} onChange={(e) => setQ(e.target.value)} /></label>
      )}
      <div className="session-list">
        {groups.map(([label, items]) => (
          <div key={label}>
            <div className="side-title">{label}</div>
            {items.map((s) => (
              <div key={s.id} className={`session${s.id === sessionId ? " on" : ""}`} onClick={() => openSession(s.id)} title={cleanTitle(s.title, 200)}>
                <span>{cleanTitle(s.title) || "Untitled"}</span>
                <Trash2 size={12} className="x" onClick={async (e) => { e.stopPropagation(); await api.deleteSession(s.id); refreshSessions(); if (s.id === sessionId) newSession(); }} />
              </div>
            ))}
          </div>
        ))}
        {!sessions.length && <div className="side-empty"><MessageSquare size={16} /><span>Your conversations are saved here.</span></div>}
        {sessions.length > 0 && !list.length && <div className="side-empty"><span>No sessions match "{q}".</span></div>}
      </div>
    </aside>
  );
}

export default function App() {
  const gpu = useStore((s) => s.config?.engine === "llamacpp");
  const { view, setView, running, status, toast, setConfig, refreshStatus, refreshSessions, handle, panels } = useStore(useShallow((s) => ({ view: s.view, setView: s.setView, running: s.running, status: s.status, toast: s.toast, setConfig: s.setConfig, refreshStatus: s.refreshStatus, refreshSessions: s.refreshSessions, handle: s.handle, panels: s.panels })));

  useEffect(() => {
    // First run: assign model roles automatically once models are installed.
    Promise.all([api.getConfig(), api.status().catch(() => null)]).then(async ([c, st]) => {
      if (!c.roles.main && st?.models.length) c = await api.autoAssign();
      setConfig(c);
    });
    refreshStatus();
    refreshSessions();
    // ⌘B / Ctrl+B toggles the sessions list, ⌘⇧B / Ctrl+Shift+B the inspector.
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "b") {
        e.preventDefault();
        useStore.getState().togglePanel(e.shiftKey ? "inspector" : "sessions");
      }
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && e.key.toLowerCase() === "n") {
        e.preventDefault();
        useStore.getState().askNewSession();
      }
    };
    window.addEventListener("keydown", onKey);
    // Tokens can arrive hundreds per second: apply them once per frame instead of once per event.
    let queue: HEvent[] = [];
    let pending = false;
    const flush = () => { pending = false; const q = queue; queue = []; for (const ev of q) handle(ev); };
    const un = listen<HEvent>("cognix", (e) => {
      queue.push(e.payload);
      if (pending) return;
      pending = true;
      // Animation frames pause while the window is hidden (menu bar mode); keep processing with a timer then.
      if (document.hidden) setTimeout(flush, 100); else requestAnimationFrame(flush);
    });
    const t = setInterval(refreshStatus, 15000);
    return () => { un.then((f) => f()); clearInterval(t); window.removeEventListener("keydown", onKey); };
  }, []);

  return (
    <div className={running ? "running" : ""} style={{ height: "100%" }}>
      <div className="drag" data-tauri-drag-region />
      <div className="app">
        <nav className="rail">
          <div className="logo">C</div>
          {NAV.map((n) => (
            <button key={n.id} className={`rail-btn${view === n.id ? " on" : ""}`} onClick={() => setView(n.id)}>
              <n.icon size={17} strokeWidth={1.75} /><span className="tip">{n.label}</span>
            </button>
          ))}
          <div className="rail-spacer" />
          <button className={`rail-btn${view === "settings" ? " on" : ""}`} onClick={() => setView("settings")}>
            <Cog size={17} strokeWidth={1.75} /><span className="tip">Settings</span>
          </button>
          <div className={`status-dot${status?.online ? " on" : ""}`} title={(status?.online ? `Ollama ${status.version}` : "Ollama offline") + (gpu ? " · chat on the GPU (llama.cpp)" : "")} style={{ marginTop: 10 }} />
        </nav>
        {view === "chat" ? (
          <div className={`chat-shell${panels.sessions ? "" : " no-left"}${panels.inspector ? "" : " no-right"}`}>
            {panels.sessions && <Sessions />}
            <Chat />
            {panels.inspector && <Inspector />}
          </div>
        ) : view === "git" ? <Git /> : view === "models" ? <Models /> : view === "skills" ? <Skills /> : view === "knowledge" ? <Knowledge /> : view === "forge" ? <Forge /> : <Settings />}
      </div>
      <Approvals />
      <NewSessionDialog />
      <CommandPalette />
      {toast && (
        <div className={`toast ${toast.kind}`}>
          {toast.kind === "ok" ? <CheckCircle2 size={14} color="var(--ok)" /> : <XCircle size={14} color="var(--err)" />}
          {toast.text}
        </div>
      )}
    </div>
  );
}
