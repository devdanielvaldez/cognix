import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { AlertTriangle, Anvil, BookOpen, Boxes, CheckCircle2, Database, MessageSquare, Plus, Settings as Cog, Trash2, XCircle } from "lucide-react";
import { api, HEvent } from "./api";
import { useStore, View } from "./store";
import { Chat } from "./components/Chat";
import { Inspector } from "./components/Inspector";
import { Models } from "./views/Models";
import { Skills } from "./views/Skills";
import { Knowledge } from "./views/Knowledge";
import { Forge } from "./views/Forge";
import { Settings } from "./views/Settings";

const NAV: { id: View; icon: any; label: string }[] = [
  { id: "chat", icon: MessageSquare, label: "Chat" },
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

function Sessions() {
  const { sessions, sessionId, openSession, newSession, refreshSessions, running } = useStore();
  return (
    <aside className="sidebar">
      <button className="btn primary wide" onClick={newSession} disabled={running}><Plus size={14} /> New session</button>
      <div className="side-title">Recent</div>
      <div className="session-list">
        {sessions.map((s) => (
          <div key={s.id} className={`session${s.id === sessionId ? " on" : ""}`} onClick={() => openSession(s.id)}>
            <MessageSquare size={13} style={{ flex: "none" }} />
            <span>{s.title || "Untitled"}</span>
            <Trash2 size={12} className="x" onClick={async (e) => { e.stopPropagation(); await api.deleteSession(s.id); refreshSessions(); if (s.id === sessionId) newSession(); }} />
          </div>
        ))}
        {!sessions.length && <div className="dim" style={{ fontSize: 12, padding: 8 }}>Your conversations are saved here.</div>}
      </div>
    </aside>
  );
}

export default function App() {
  const { view, setView, running, status, toast, setConfig, refreshStatus, refreshSessions, handle } = useStore();

  useEffect(() => {
    // First run: assign model roles automatically once models are installed.
    Promise.all([api.getConfig(), api.status().catch(() => null)]).then(async ([c, st]) => {
      if (!c.roles.main && st?.models.length) c = await api.autoAssign();
      setConfig(c);
    });
    refreshStatus();
    refreshSessions();
    const un = listen<HEvent>("cognix", (e) => handle(e.payload));
    const t = setInterval(refreshStatus, 15000);
    return () => { un.then((f) => f()); clearInterval(t); };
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
          <div className={`status-dot${status?.online ? " on" : ""}`} title={status?.online ? `Ollama ${status.version}` : "Ollama offline"} style={{ marginTop: 10 }} />
        </nav>
        {view === "chat" ? (
          <div className="chat-shell">
            <Sessions />
            <Chat />
            <Inspector />
          </div>
        ) : view === "models" ? <Models /> : view === "skills" ? <Skills /> : view === "knowledge" ? <Knowledge /> : view === "forge" ? <Forge /> : <Settings />}
      </div>
      <Approvals />
      {toast && (
        <div className={`toast ${toast.kind}`}>
          {toast.kind === "ok" ? <CheckCircle2 size={14} color="var(--ok)" /> : <XCircle size={14} color="var(--err)" />}
          {toast.text}
        </div>
      )}
    </div>
  );
}
