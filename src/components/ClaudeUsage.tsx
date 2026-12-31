import { useEffect, useState } from "react";
import { ChevronDown, ChevronRight, Loader2, RefreshCw } from "lucide-react";
import { api, ClaudeUsage as Usage } from "../api";

const REFRESH_MS = 5 * 60_000;

// One fetch shared by every widget on screen, refreshed every few minutes.
let cache: { at: number; data: Usage } | null = null;
let inflight: Promise<Usage> | null = null;
function fetchUsage(force = false): Promise<Usage> {
  if (!force && cache && Date.now() - cache.at < REFRESH_MS) return Promise.resolve(cache.data);
  inflight ??= api.claudeUsage().then((data) => { cache = { at: Date.now(), data }; return data; }).finally(() => { inflight = null; });
  return inflight;
}

function level(pct: number) {
  return pct >= 90 ? "crit" : pct >= 70 ? "warn" : "ok";
}

/** Claude plan limits (session / week) from Claude Code's local /usage report. */
export function ClaudeUsage({ compact = false }: { compact?: boolean }) {
  const [u, setU] = useState<Usage | null>(cache?.data ?? null);
  const [busy, setBusy] = useState(false);
  const [open, setOpen] = useState(false);

  const load = (force = false) => {
    setBusy(true);
    fetchUsage(force).then(setU).catch(() => {}).finally(() => setBusy(false));
  };
  useEffect(() => {
    load();
    const t = setInterval(() => load(true), REFRESH_MS);
    return () => clearInterval(t);
  }, []);

  if (!u) return compact ? null : <div className="dim" style={{ fontSize: 12 }}><Loader2 size={12} className="spin" /> Reading Claude usage…</div>;
  if (u.error && !u.logged_in) return compact ? null : <div className="dim" style={{ fontSize: 12 }}>Claude Code: {u.error}</div>;
  if (!u.logged_in) return compact ? null : <div className="dim" style={{ fontSize: 12 }}>Claude Code is not signed in. Run <code className="mono">claude</code> once to log in.</div>;

  return (
    <div className="claude-usage">
      <div className="row" style={{ gap: 6 }}>
        <span className="chip amber" style={{ textTransform: "capitalize" }}>{u.plan || u.auth_method}</span>
        {!compact && <span className="dim grow" style={{ fontSize: 12 }}>{u.email}</span>}
        {compact && <span className="grow" />}
        <button className="btn ghost sm icon" title="Refresh" onClick={() => load(true)} disabled={busy}>{busy ? <Loader2 size={12} className="spin" /> : <RefreshCw size={12} />}</button>
      </div>
      {u.limits.map((l) => (
        <div key={l.label} className={`meter ${level(l.used_pct)}`}>
          <div className="row" style={{ gap: 6 }}>
            <span className="grow">{l.label}</span>
            <b>{l.used_pct}%</b>
          </div>
          <div className="meter-bar"><i style={{ width: `${Math.min(100, l.used_pct)}%` }} /></div>
          {l.resets && <div className="dim meter-reset">{100 - l.used_pct}% left · resets {l.resets.replace(/\s*\(.*\)$/, "")}</div>}
        </div>
      ))}
      {!u.limits.length && <div className="dim" style={{ fontSize: 12 }}>No plan limits reported (API-key billing has no session limits).</div>}
      {!compact && u.details && (
        <>
          <button className="btn ghost sm" style={{ marginTop: 8 }} onClick={() => setOpen(!open)}>{open ? <ChevronDown size={13} /> : <ChevronRight size={13} />} What's using it</button>
          {open && <pre className="console" style={{ marginTop: 6, maxHeight: 260 }}>{u.details}</pre>}
        </>
      )}
    </div>
  );
}
