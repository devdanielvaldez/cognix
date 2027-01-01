import { Activity, CheckCircle2, Circle, CircleDot, Gauge, Network } from "lucide-react";
import { fmtSecs, roleHue } from "../api";
import { Agent, Turn, useStore } from "../store";
import { OllamaStream, useEngine } from "./Live";
import { ClaudeUsage } from "./ClaudeUsage";

/** Live graph of every agent in the current turn, laid out as a tree. */
function Constellation({ turn }: { turn: Turn }) {
  const agents = turn.order.map((id) => turn.agents[id]).filter(Boolean);
  const W = 284;
  const levels: Agent[][] = [];
  const depth = (a: Agent): number => (a.parentId && turn.agents[a.parentId] ? depth(turn.agents[a.parentId]) + 1 : 0);
  for (const a of agents) (levels[depth(a)] ??= []).push(a);
  const rowH = 60;
  const H = Math.max(140, levels.length * rowH + 30);
  const pos: Record<string, { x: number; y: number }> = {};
  levels.forEach((row, li) => row.forEach((a, i) => { pos[a.id] = { x: (W / (row.length + 1)) * (i + 1), y: 36 + li * rowH }; }));

  return (
    <div className="constellation">
      <svg viewBox={`0 0 ${W} ${H}`} height={H}>
        {agents.map((a) => {
          const p = a.parentId && pos[a.parentId];
          const c = pos[a.id];
          if (!p || !c) return null;
          const my = (p.y + c.y) / 2;
          return <path key={"e" + a.id} className={`edge${a.status === "run" ? " live" : ""}`} d={`M${p.x},${p.y} C${p.x},${my} ${c.x},${my} ${c.x},${c.y}`} />;
        })}
        {agents.map((a) => {
          const c = pos[a.id];
          const h = roleHue(a.role || a.name);
          const r = a.parentId ? 6 : 8;
          const color = a.status === "err" ? "#e2664c" : a.status === "run" ? "#f0a53a" : `hsl(${h} 30% 62%)`;
          return (
            <g key={a.id}>
              <rect x={c.x - r} y={c.y - r} width={r * 2} height={r * 2} rx={2}
                fill={a.status === "run" ? "none" : color} stroke={color} strokeWidth={1.5} className={a.status === "run" ? "shimmer" : ""} />
              <text className="node-label" x={c.x} y={a.parentId ? c.y + r + 14 : c.y - r - 7} textAnchor="middle">{a.name.length > 16 ? a.name.slice(0, 15) + "…" : a.name}</text>
            </g>
          );
        })}
      </svg>
    </div>
  );
}

export function Inspector() {
  const turns = useStore((s) => s.turns);
  const claudeOn = useStore((s) => !!s.config?.claude_code);
  const engine = useEngine();
  const turn = turns[turns.length - 1];
  const agents = turn ? Object.values(turn.agents) : [];
  const out = agents.reduce((n, a) => n + (a.stats?.out ?? 0), 0);
  const live = agents.filter((a) => a.stats && a.stats.tps > 0);
  const tps = live.length ? live.reduce((n, a) => n + a.stats!.tps, 0) / live.length : 0;
  const models = new Set(agents.map((a) => a.model).filter((m) => m && m !== "multi-model"));
  const secs = turn ? ((turn.ended ?? Date.now()) - turn.started) / 1000 : 0;

  return (
    <aside className="inspector">
      <div>
        <div className="section-title"><Network size={11} /> Agents</div>
        {turn && agents.length ? <Constellation turn={turn} /> : (
          <div className="constellation empty" style={{ padding: 28, fontSize: 12.5 }}>Agents will appear here while they work.</div>
        )}
      </div>

      <div>
        <div className="section-title"><Activity size={11} /> {engine.name} stream</div>
        <OllamaStream turn={turn} />
      </div>

      <div>
        <div className="section-title"><Gauge size={11} /> Telemetry</div>
        <div className="stats">
          <div className="stat"><b>{tps ? tps.toFixed(1) : "—"}</b><span>tokens / s</span></div>
          <div className="stat"><b>{out ? out.toLocaleString() : "—"}</b><span>tokens generated</span></div>
          <div className="stat"><b>{agents.length || "—"}</b><span>agents</span></div>
          <div className="stat"><b>{turn ? fmtSecs(secs) : "—"}</b><span>duration</span></div>
        </div>
      </div>

      {claudeOn && (
        <div>
          <div className="section-title">Claude usage</div>
          <ClaudeUsage compact />
        </div>
      )}

      {models.size > 0 && (
        <div>
          <div className="section-title">Models in play</div>
          <div className="row wrap" style={{ gap: 6 }}>{[...models].map((m) => <span key={m} className="chip">{m}</span>)}</div>
        </div>
      )}

      {turn?.todos?.length ? (
        <div>
          <div className="section-title">Tasks</div>
          {turn.todos.map((t, i) => (
            <div key={i} className={`todo ${t.status}`}>
              {t.status === "done" ? <CheckCircle2 size={13} color="var(--ok)" /> : t.status === "in_progress" ? <CircleDot size={13} color="var(--accent)" /> : <Circle size={13} color="var(--dim)" />}
              <span>{t.content}</span>
            </div>
          ))}
        </div>
      ) : null}

      {agents.length > 1 && (
        <div>
          <div className="section-title">Team</div>
          {turn!.order.map((id) => {
            const a = turn!.agents[id];
            return (
              <div key={id} className="agent-row">
                <span className="dot" style={{ background: a.status === "err" ? "var(--err)" : a.status === "run" ? "var(--accent)" : `hsl(${roleHue(a.role || a.name)} 30% 62%)` }} />
                <span className="grow" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{a.name}</span>
                <span className="dim mono" style={{ fontSize: 10.5 }}>{a.status === "run" ? "active" : a.stats ? `${a.stats.out} tok` : ""}</span>
              </div>
            );
          })}
        </div>
      )}
    </aside>
  );
}
