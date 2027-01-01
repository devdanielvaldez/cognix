import { useEffect, useRef, useState } from "react";
import {
  Brain, Check, ChevronDown, ChevronRight, FileCode2, FilePen, FolderTree, Globe, ListTodo, Loader2,
  Search, Wrench, Terminal, Users, BookOpen, Wand2, X, Database, Bookmark, ListTree, CornerDownRight, Cloud,
} from "lucide-react";
import { fmtSecs, roleHue } from "../api";
import { Agent, Item, Turn } from "../store";
import { Markdown } from "./Markdown";
import { LiveStatus } from "./Live";

const TOOL_ICON: Record<string, any> = {
  read_file: FileCode2, write_file: FilePen, edit_file: FilePen, list_dir: FolderTree, glob: Search, grep: Search,
  bash: Terminal, web_fetch: Globe, todo_write: ListTodo, spawn_agent: Users, use_skill: BookOpen,
  search_skills: BookOpen, create_skill: Wand2, rag_search: Database, remember: Bookmark, claude_code: Cloud,
};

function argSummary(name: string, a: any): string {
  if (!a || typeof a !== "object") return "";
  switch (name) {
    case "bash": return a.command ?? "";
    case "read_file": case "write_file": case "edit_file": case "list_dir": return a.path ?? ".";
    case "glob": return a.pattern ?? "";
    case "grep": return `/${a.pattern ?? ""}/ ${a.path ?? ""}`;
    case "web_fetch": return a.url ?? "";
    case "spawn_agent": return `${a.name ?? "agent"} — ${a.role ?? ""}`;
    case "use_skill": return a.name ?? "";
    case "rag_search": case "search_skills": return a.query ?? "";
    case "create_skill": return a.name ?? "";
    case "remember": return a.fact ?? "";
    case "claude_code": return `${a.allow_edits === false ? "(read-only) " : ""}${a.task ?? ""}`;
    case "todo_write": return `${a.todos?.length ?? 0} tasks`;
    default: return JSON.stringify(a);
  }
}

export function Diff({ text }: { text: string }) {
  return (
    <pre className="diff">
      {text.split("\n").map((l, i) => (
        <span key={i} className={l.startsWith("+") && !l.startsWith("+++") ? "add" : l.startsWith("-") && !l.startsWith("---") ? "del" : l.startsWith("@@") ? "hunk" : ""}>
          {l || " "}{"\n"}
        </span>
      ))}
    </pre>
  );
}

function ToolCard({ item, turn }: { item: Extract<Item, { k: "tool" }>; turn: Turn }) {
  const child = (item as any).child as string | undefined;
  const [open, setOpen] = useState(item.status === "err");
  const Icon = TOOL_ICON[item.name] ?? Wrench;
  if (child && turn.agents[child]) return <SubAgent agent={turn.agents[child]} turn={turn} />;
  return (
    <div className={`tool ${item.status}`}>
      <div className="tool-head" onClick={() => setOpen(!open)}>
        <span className="tool-icon">
          {item.status === "run" ? <Loader2 size={12} className="spin" /> : <Icon size={12} />}
        </span>
        <span className="tool-name">{item.name}</span>
        <span className="tool-arg">{argSummary(item.name, item.args)}</span>
        {item.diff && <span className="chip green">diff</span>}
        {item.status === "err" && <span className="chip rose">error</span>}
        {open ? <ChevronDown size={14} className="dim" /> : <ChevronRight size={14} className="dim" />}
      </div>
      {open && (
        <div className="tool-body">
          {item.diff ? <Diff text={item.diff} /> : null}
          {item.output && !item.diff && <pre>{item.output}</pre>}
          {!item.output && <pre className="dim">{JSON.stringify(item.args, null, 2)}</pre>}
        </div>
      )}
    </div>
  );
}

const SHOW_KEY = "cognix.showReasoning";
const readShow = () => { try { return localStorage.getItem(SHOW_KEY) !== "0"; } catch { return true; } };

function Thinking({ text, live }: { text: string; live: boolean }) {
  // Visible by default; hiding one block also becomes the default for new ones.
  const [open, setOpen] = useState(readShow);
  const body = useRef<HTMLDivElement>(null);
  useEffect(() => { if (live && open && body.current) body.current.scrollTop = body.current.scrollHeight; }, [text, live, open]);
  const toggle = () => {
    setOpen(!open);
    try { localStorage.setItem(SHOW_KEY, open ? "0" : "1"); } catch { /* storage unavailable */ }
  };
  return (
    <div className={`think${open ? " open" : ""}`}>
      <button className="think-head" onClick={toggle} title={open ? "Hide reasoning" : "Show reasoning"}>
        {open ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
        <Brain size={13} />
        <span className={live ? "shimmer" : ""}>{live ? "Thinking…" : "Reasoning"}</span>
        <span className="dim">· {Math.round(text.length / 4)} tokens</span>
        <span className="think-toggle">{open ? "hide" : "show"}</span>
      </button>
      {/* Re-parsing Markdown on every token gets slower as reasoning grows; plain text until it ends. */}
      {open && <div className="think-body selectable" ref={body}>{live ? <div className="md caret" style={{ whiteSpace: "pre-wrap" }}>{text}</div> : <Markdown text={text} />}</div>}
    </div>
  );
}

function PlanCard({ item, turn }: { item: Extract<Item, { k: "plan" }>; turn: Turn }) {
  return (
    <div className="plan">
      <div className="row">
        <ListTree size={14} color="var(--muted)" />
        <b style={{ fontSize: 12.5 }}>Plan</b>
        <span className="chip">{item.steps.length} steps</span>
      </div>
      <div className="plan-steps">
        {item.steps.map((s, i) => {
          const st = turn.steps[s.id] ?? "pending";
          return (
            <div key={s.id} className={`plan-step ${st}`}>
              <span className="step-num">{st === "done" ? <Check size={12} /> : st === "running" ? <Loader2 size={12} className="spin" /> : i + 1}</span>
              <div className="grow">
                <div className="row" style={{ gap: 7 }}>
                  <b style={{ fontSize: 13 }}>{s.title}</b>
                  {s.agent_name.toLowerCase() !== s.title.replace(/\s+/g, "").toLowerCase() && <span className="chip" style={{ color: `hsl(${roleHue(s.role)} 35% 68%)` }}>{s.agent_name}</span>}
                  <span className="chip">{s.model_role}</span>
                </div>
                <div className="muted" style={{ fontSize: 12, marginTop: 3 }}>{s.role}{s.depends_on.length ? ` · after ${s.depends_on.join(", ")}` : ""}</div>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function Items({ agent, turn }: { agent: Agent; turn: Turn }) {
  const live = agent.status === "run";
  return (
    <>
      {agent.items.map((it, i) => {
        const last = i === agent.items.length - 1;
        switch (it.k) {
          case "text": return <Markdown key={i} text={it.text} live={live && last} />;
          case "think": return <Thinking key={i} text={it.text} live={live && last} />;
          case "tool": return <ToolCard key={it.id} item={it} turn={turn} />;
          case "plan": return <PlanCard key={i} item={it} turn={turn} />;
          case "phase": return <div key={i} className="phase">{it.detail}</div>;
          case "agent": {
            const a = turn.agents[it.id];
            if (!a) return null;
            return a.primary ? <PrimaryChild key={it.id} agent={a} turn={turn} /> : <SubAgent key={it.id} agent={a} turn={turn} />;
          }
        }
      })}
      {live && <LiveStatus agent={agent} />}
    </>
  );
}

function PrimaryChild({ agent, turn }: { agent: Agent; turn: Turn }) {
  return (
    <div className="stream" style={{ marginTop: 6 }}>
      <div className="meta-line"><CornerDownRight size={11} /> <b>{agent.name.toLowerCase()}</b> {agent.model}</div>
      <Items agent={agent} turn={turn} />
    </div>
  );
}

export function SubAgent({ agent, turn }: { agent: Agent; turn: Turn }) {
  const [open, setOpen] = useState(true);
  const h = roleHue(agent.role || agent.name);
  const secs = ((agent.ended ?? Date.now()) - agent.started) / 1000;
  return (
    <div className={`subagent ${agent.status}`} style={{ ["--h" as any]: h }}>
      <div className="sub-head" onClick={() => setOpen(!open)}>
        <span className="sub-orb" />
        <div className="grow">
          <div className="row" style={{ gap: 8 }}>
            <span className="sub-name">{agent.name}</span>
            <span className="chip">{agent.model}</span>
            {agent.status === "ok" && <Check size={13} color="var(--ok)" />}
            {agent.status === "err" && <X size={13} color="var(--err)" />}
          </div>
          <div className="sub-role">{agent.role}</div>
        </div>
        <span className="dim mono">{agent.stats ? `${agent.stats.tps.toFixed(0)} t/s · ` : ""}{fmtSecs(secs)}</span>
        {open ? <ChevronDown size={15} className="dim" /> : <ChevronRight size={15} className="dim" />}
      </div>
      {open && (
        <div className="sub-body">
          {agent.task && agent.items.length === 0 && <div className="sub-task">{agent.task}</div>}
          <Items agent={agent} turn={turn} />
          {agent.status === "err" && agent.summary && <div className="error-box">{agent.summary}</div>}
        </div>
      )}
    </div>
  );
}
