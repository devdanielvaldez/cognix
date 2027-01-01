import { useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  Anvil, BookOpen, Bot, Boxes, CornerDownLeft, Database, Eye, FolderOpen, GitBranch, MessageSquare, Network, PanelLeft,
  Gauge, PanelRight, Plus, Scale, Search, Settings, ShieldAlert, ShieldCheck, Square,
} from "lucide-react";
import { api, cleanTitle } from "../api";
import { useStore, View } from "../store";

type Cmd = { id: string; group: string; label: string; hint?: string; icon: any; run: () => void };

/** Subsequence match with a bonus for word starts; -1 when the query doesn't match. */
function score(q: string, text: string) {
  if (!q) return 0;
  const t = text.toLowerCase();
  if (t.includes(q)) return 100 - t.indexOf(q);
  let i = 0, s = 0;
  for (let j = 0; j < t.length && i < q.length; j++) {
    if (t[j] === q[i]) { s += j === 0 || t[j - 1] === " " ? 3 : 1; i++; }
  }
  return i === q.length ? s : -1;
}

export function CommandPalette() {
  const [show, setShow] = useState(false);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") { e.preventDefault(); setShow((v) => !v); }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  // The body subscribes to the store only while open, so streaming doesn't re-render a hidden palette.
  return show ? <Palette close={() => setShow(false)} /> : null;
}

function Palette({ close }: { close: () => void }) {
  const [q, setQ] = useState("");
  const [sel, setSel] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const st = useStore();
  const setShow = (_: boolean) => close();
  useEffect(() => { setTimeout(() => input.current?.focus(), 0); }, []);

  const cmds = useMemo<Cmd[]>(() => {
    const go = (v: View) => () => st.setView(v);
    const cfg = st.config;
    const setPerm = (p: "ask" | "auto" | "plan") => async () => cfg && st.setConfig(await api.saveConfig({ ...cfg, permission_mode: p }));
    const out: Cmd[] = [
      { id: "new", group: "Actions", label: "New session", hint: "⌘N", icon: Plus, run: st.askNewSession },
      { id: "folder", group: "Actions", label: "Choose working folder…", icon: FolderOpen, run: async () => {
        const dir = await open({ directory: true, title: "Choose working folder" });
        if (typeof dir === "string") st.setConfig(await api.setWorkspace(dir));
      } },
      { id: "p-sessions", group: "Actions", label: `${st.panels.sessions ? "Hide" : "Show"} sessions sidebar`, hint: "⌘B", icon: PanelLeft, run: () => st.togglePanel("sessions") },
      { id: "p-inspector", group: "Actions", label: `${st.panels.inspector ? "Hide" : "Show"} inspector`, hint: "⌘⇧B", icon: PanelRight, run: () => st.togglePanel("inspector") },
      { id: "autopilot", group: "Actions", label: `Turn Git Autopilot ${cfg?.git_autopilot ? "off" : "on"}`, icon: Bot, run: async () => cfg && st.setConfig(await api.saveConfig({ ...cfg, git_autopilot: !cfg.git_autopilot })) },
      { id: "m-agent", group: "Mode", label: "Mode: Agent", icon: Bot, run: () => { st.setMode("agent"); st.setView("chat"); } },
      { id: "m-swarm", group: "Mode", label: "Mode: Swarm", icon: Network, run: () => { st.setMode("swarm"); st.setView("chat"); } },
      { id: "m-council", group: "Mode", label: "Mode: Council", icon: Scale, run: () => { st.setMode("council"); st.setView("chat"); } },
      ...(["low", "medium", "high", "xhigh", "max"] as const).map((e) => ({
        id: "effort-" + e, group: "Mode", label: `Effort: ${e === "xhigh" ? "XHigh" : e[0].toUpperCase() + e.slice(1)}`, icon: Gauge,
        run: async () => cfg && st.setConfig(await api.saveConfig({ ...cfg, effort: e })),
      })),
      { id: "perm-ask", group: "Mode", label: "Permissions: Ask before acting", icon: ShieldCheck, run: setPerm("ask") },
      { id: "perm-auto", group: "Mode", label: "Permissions: Auto", icon: ShieldAlert, run: setPerm("auto") },
      { id: "perm-plan", group: "Mode", label: "Permissions: Plan only", icon: Eye, run: setPerm("plan") },
      { id: "v-chat", group: "Go to", label: "Chat", icon: MessageSquare, run: go("chat") },
      { id: "v-git", group: "Go to", label: "Git", icon: GitBranch, run: go("git") },
      { id: "v-models", group: "Go to", label: "Models", icon: Boxes, run: go("models") },
      { id: "v-skills", group: "Go to", label: "Skills & agents", icon: BookOpen, run: go("skills") },
      { id: "v-knowledge", group: "Go to", label: "Knowledge (RAG)", icon: Database, run: go("knowledge") },
      { id: "v-forge", group: "Go to", label: "Forge · Fine-tuning", icon: Anvil, run: go("forge") },
      { id: "v-settings", group: "Go to", label: "Settings", icon: Settings, run: go("settings") },
    ];
    if (st.running) out.unshift({ id: "stop", group: "Actions", label: "Stop the running task", hint: "Esc", icon: Square, run: () => api.cancel() });
    for (const s of st.sessions.slice(0, 40)) {
      out.push({ id: "s-" + s.id, group: "Sessions", label: cleanTitle(s.title) || "Untitled", icon: MessageSquare, run: () => st.openSession(s.id) });
    }
    return out;
  }, [st.config, st.panels, st.sessions, st.running]);

  const query = q.trim().toLowerCase();
  const results = cmds
    .map((c) => ({ c, s: score(query, `${c.label} ${c.group}`) }))
    .filter((x) => x.s >= 0)
    .sort((a, b) => (query ? b.s - a.s : 0))
    .map((x) => x.c)
    .filter((c) => query || c.group !== "Sessions" || cmds.filter((x) => x.group === "Sessions").indexOf(c) < 6)
    .slice(0, 40);

  useEffect(() => { setSel(0); }, [q]);
  useEffect(() => { list.current?.querySelector(".pal-item.on")?.scrollIntoView({ block: "nearest" }); }, [sel]);

  const exec = (c?: Cmd) => { if (!c) return; setShow(false); c.run(); };

  let lastGroup = "";
  return (
    <div className="overlay pal-overlay" onMouseDown={() => setShow(false)}>
      <div className="palette" onMouseDown={(e) => e.stopPropagation()}>
        <div className="pal-input">
          <Search size={15} />
          <input ref={input} value={q} placeholder="Type a command or search sessions…" onChange={(e) => setQ(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "ArrowDown") { e.preventDefault(); setSel((sel + 1) % Math.max(results.length, 1)); }
              else if (e.key === "ArrowUp") { e.preventDefault(); setSel((sel - 1 + results.length) % Math.max(results.length, 1)); }
              else if (e.key === "Enter") { e.preventDefault(); exec(results[sel]); }
              else if (e.key === "Escape") { e.preventDefault(); setShow(false); }
            }} />
          <kbd>esc</kbd>
        </div>
        <div className="pal-list" ref={list}>
          {results.map((c, i) => {
            const head = c.group !== lastGroup ? (lastGroup = c.group) : null;
            return (
              <div key={c.id}>
                {head && <div className="pal-group">{head}</div>}
                <div className={`pal-item${i === sel ? " on" : ""}`} onMouseEnter={() => setSel(i)} onClick={() => exec(c)}>
                  <c.icon size={14} />
                  <span className="grow">{c.label}</span>
                  {c.hint && <kbd>{c.hint}</kbd>}
                  {i === sel && <CornerDownLeft size={12} className="dim" />}
                </div>
              </div>
            );
          })}
          {!results.length && <div className="empty" style={{ padding: 24 }}>No matches</div>}
        </div>
      </div>
    </div>
  );
}
