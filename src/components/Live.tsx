import { useEffect, useRef, useState } from "react";
import { Loader2 } from "lucide-react";
import { Agent, Turn, useStore } from "../store";

/** Re-render every `ms` while `on` is true (for elapsed-time counters). */
export function useNow(on: boolean, ms = 1000) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (!on) return;
    const t = setInterval(() => setNow(Date.now()), ms);
    return () => clearInterval(t);
  }, [on, ms]);
  return now;
}

export function fmtDur(secs: number) {
  const s = Math.max(0, Math.round(secs));
  return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, "0")}s`;
}

const LOAD_GUESS = 15; // seconds to load a mid-size model from disk on CPU

/** The engine chat runs on, as shown to the user. */
export function useEngine() {
  const gpu = useStore((s) => s.config?.engine === "llamacpp");
  return { gpu, name: gpu ? "GPU (llama.cpp)" : "Ollama" };
}

/** One-line description of what the engine is doing for an agent, with timing and an estimate. */
export function describe(a: Agent, now: number, rate: number | undefined, gpu: boolean): string | null {
  const l = a.live;
  if (!l) return null;
  const el = (now - l.since) / 1000;
  const est = `~${l.est.toLocaleString()} prompt tokens`;
  const left = (total: number) => (rate ? ` · about ${fmtDur(Math.max(total - el, 0))} left` : "");
  switch (l.stage) {
    case "loading":
      return `Loading ${l.model} ${gpu ? "onto the GPU" : "into memory"}, then reading ${est} · ${fmtDur(el)}${left(LOAD_GUESS + l.est / (rate ?? 1))}`;
    case "prompt":
      return `Reading ${est} · ${fmtDur(el)}${left(l.est / (rate ?? 1))}${rate || gpu ? "" : " · on CPU the first read can take minutes"}`;
    case "thinking":
    case "writing":
    case "data": {
      const gen = l.first ? (now - l.first) / 1000 : 0;
      const tps = gen > 1 ? ` · ${(l.tokens / gen).toFixed(1)} t/s` : "";
      const verb = l.stage === "thinking" ? "Thinking" : l.stage === "data" ? "Writing structured output" : "Writing";
      return `${verb} · ${l.tokens} tokens${tps} · ${fmtDur(el)}`;
    }
    default:
      return null;
  }
}

/** Shown under an agent's output while it waits on the engine, so a slow first token never looks frozen. */
export function LiveStatus({ agent }: { agent: Agent }) {
  const rate = useStore((s) => (agent.live ? s.promptRate[agent.live.model] : undefined));
  const { gpu } = useEngine();
  const now = useNow(!!agent.live);
  const text = describe(agent, now, rate, gpu);
  if (!text || agent.live?.stage === "thinking" || agent.live?.stage === "writing") return null;
  return (
    <div className="live-status">
      <Loader2 size={12} className="spin" />
      <span>{text}</span>
    </div>
  );
}

/** Inspector panel: the raw token stream coming out of the engine plus the current request's numbers. */
export function OllamaStream({ turn }: { turn?: Turn }) {
  const engine = useEngine();
  const raw = useStore((s) => s.raw);
  const rates = useStore((s) => s.promptRate);
  const box = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const agents = turn ? turn.order.map((id) => turn.agents[id]).filter(Boolean) : [];
  const active = [...agents].reverse().find((a) => a.live && a.status === "run");
  const recent = [...agents].reverse().find((a) => a.last);
  const now = useNow(!!active);

  useEffect(() => {
    if (box.current && stick.current) box.current.scrollTop = box.current.scrollHeight;
  }, [raw]);

  return (
    <div>
      <div className="kv stream-kv">
        <span>Now</span>
        <span>{active ? describe(active, now, rates[active.live!.model], engine.gpu) : turn?.status === "run" ? "Waiting…" : "Idle"}</span>
        {recent?.last && (
          <>
            <span>Last call</span>
            <span className="mono">
              load {recent.last.load.toFixed(1)}s · prompt {recent.last.promptTok.toLocaleString()} tok / {recent.last.promptSecs.toFixed(1)}s · {recent.last.tps.toFixed(1)} t/s
            </span>
          </>
        )}
      </div>
      <div className="raw-stream" ref={box} onScroll={(e) => {
        const el = e.currentTarget;
        stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 30;
      }}>
        {raw.length ? raw.map((c, i) => <span key={i} className={c.k}>{c.text}</span>) : <span className="info">The raw output from {engine.name} appears here.</span>}
      </div>
    </div>
  );
}
