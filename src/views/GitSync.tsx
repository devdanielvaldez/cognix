import { useEffect, useState } from "react";
import { ArrowDown, Check, ChevronDown, ChevronRight, Clock, FileText, Loader2, Radar, RefreshCw, Trash2, X } from "lucide-react";
import { api, WatchCfg, WatchProject, WatchUpdate } from "../api";
import { useStore } from "../store";
import { useShallow } from "zustand/react/shallow";
import { Markdown } from "../components/Markdown";

function ago(iso: string | null) {
  if (!iso) return "never";
  const s = Math.max(0, (Date.now() - Date.parse(iso)) / 1000);
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return new Date(iso).toLocaleDateString();
}

function UpdateCard({ u, first }: { u: WatchUpdate; first: boolean }) {
  const [open, setOpen] = useState(first);
  return (
    <div className={`card update${u.pulled ? "" : " pending"}`}>
      <div className="row" style={{ cursor: "pointer" }} onClick={() => setOpen(!open)}>
        {open ? <ChevronDown size={14} className="dim" /> : <ChevronRight size={14} className="dim" />}
        <b className="grow">{u.commits.length} new commit{u.commits.length === 1 ? "" : "s"} on <span className="mono">{u.upstream}</span></b>
        <span className="mono dim">{u.from} → {u.to}</span>
        {u.pulled ? <span className="chip green"><Check size={10} /> pulled</span> : <span className="chip amber" title={u.note}>not pulled</span>}
        <span className="dim" style={{ fontSize: 11.5 }}>{new Date(u.at).toLocaleString()}</span>
      </div>
      {open && (
        <div style={{ marginTop: 10 }}>
          {!u.pulled && u.note && <div className="update-note">Not pulled: {u.note}</div>}
          {u.summary && <Markdown text={u.summary} />}
          <div className="section-title" style={{ marginTop: 12 }}>Commits</div>
          {u.commits.map((c) => (
            <div key={c.short} className="row" style={{ gap: 8, fontSize: 12.5, padding: "2px 0" }}>
              <span className="mono" style={{ color: "var(--accent)" }}>{c.short}</span>
              <span className="grow">{c.subject}</span>
              <span className="dim" style={{ fontSize: 11.5 }}>{c.author} · {c.when}</span>
            </div>
          ))}
          {u.stat && <pre className="console" style={{ marginTop: 10, maxHeight: 180 }}>{u.stat.trim()}</pre>}
        </div>
      )}
    </div>
  );
}

/** Per-project remote watch: monitor the upstream, document incoming changes, and pull them when safe. */
export function GitSync({ behind, upstream }: { behind: number; upstream: string | null }) {
  const { notify, watchTick } = useStore(useShallow((s) => ({ notify: s.notify, watchTick: s.watchTick })));
  const [proj, setProj] = useState<WatchProject | null>(null);
  const [updates, setUpdates] = useState<WatchUpdate[]>([]);
  const [others, setOthers] = useState<WatchProject[]>([]);
  const [busy, setBusy] = useState<"" | "check" | "pull">("");
  const [err, setErr] = useState("");

  const load = () => {
    api.watchGet().then(([p, u]) => { setProj(p); setUpdates(u); setErr(""); }).catch((e) => setErr(String(e)));
    api.watchProjects().then(setOthers).catch(() => {});
  };
  useEffect(load, [watchTick]);

  const save = async (p: Partial<WatchCfg>) => {
    if (!proj) return;
    try { setProj(await api.watchSet({ ...proj.cfg, ...p })); } catch (e) { notify(String(e), "err"); }
  };
  const now = async (pull: boolean) => {
    setBusy(pull ? "pull" : "check");
    try {
      const u = await api.watchNow(pull);
      if (!u) notify("Up to date with the remote");
    } catch (e) { notify(String(e), "err"); } finally { setBusy(""); load(); }
  };

  if (err) return <div className="empty">{err}</div>;
  if (!proj) return <div className="empty"><Loader2 size={16} className="spin" /></div>;
  const c = proj.cfg;
  const others2 = others.filter((o) => o.root !== proj.root);

  return (
    <div>
      <div className={`card watch${c.enabled ? " on" : ""}`}>
        <div className="row">
          <Radar size={17} color={c.enabled ? "var(--accent)" : "var(--muted)"} />
          <div className="grow">
            <h3 style={{ margin: 0 }}>Watch this project for remote updates</h3>
            <div className="muted" style={{ fontSize: 12.5 }}>
              Checks <span className="mono">{upstream ?? "the upstream branch"}</span> in the background, documents what teammates pushed, then pulls it when it's safe.
            </div>
          </div>
          <div className={`switch${c.enabled ? " on" : ""}`} onClick={() => save({ enabled: !c.enabled })} />
        </div>

        {!upstream && <div className="update-note" style={{ marginTop: 12 }}>This branch has no upstream yet. Push it once (or connect a remote) so there is something to watch.</div>}

        <div className="watch-grid">
          <div className="field">
            <label className="label">Check every</label>
            <div className="row"><input className="input" type="number" min={1} style={{ width: 80 }} value={c.interval_min} onChange={(e) => save({ interval_min: Math.max(1, +e.target.value) })} /><span className="dim">minutes</span></div>
          </div>
          <div className="field">
            <label className="label">Sync</label>
            <label className="row check"><input type="checkbox" checked={c.auto_pull} onChange={(e) => save({ auto_pull: e.target.checked })} /> Pull automatically</label>
            <select className="select" style={{ marginTop: 6 }} value={c.pull_mode} onChange={(e) => save({ pull_mode: e.target.value as WatchCfg["pull_mode"] })}>
              <option value="ff">Fast-forward only (safest)</option>
              <option value="rebase">Rebase my commits on top (autostash)</option>
            </select>
          </div>
          <div className="field">
            <label className="label">Document</label>
            <label className="row check"><input type="checkbox" checked={c.document} onChange={(e) => save({ document: e.target.checked })} /> AI summary of each update</label>
            <input className="input mono" style={{ marginTop: 6 }} placeholder="App only" value={c.doc_file} onChange={(e) => setProj({ ...proj, cfg: { ...c, doc_file: e.target.value } })} onBlur={() => save({ doc_file: c.doc_file })} title="Markdown file in the project, kept out of git" />
          </div>
        </div>

        <div className="row watch-status">
          <Clock size={13} className="dim" />
          <span className="dim">Last check {ago(proj.last_check)}</span>
          {behind > 0 && <span className="chip amber"><ArrowDown size={10} /> {behind} incoming</span>}
          {proj.last_error && <span className="chip rose" title={proj.last_error}><X size={10} /> {proj.last_error.slice(0, 60)}</span>}
          <div className="grow" />
          <button className="btn sm" disabled={!!busy || !upstream} onClick={() => now(false)}>{busy === "check" ? <Loader2 size={13} className="spin" /> : <RefreshCw size={13} />} Check now</button>
          <button className="btn sm primary" disabled={!!busy || !upstream || behind === 0} onClick={() => now(true)}>{busy === "pull" ? <Loader2 size={13} className="spin" /> : <ArrowDown size={13} />} Document & pull</button>
        </div>
      </div>

      <div className="row" style={{ margin: "20px 0 10px" }}>
        <span className="section-title grow" style={{ margin: 0 }}><FileText size={11} /> Update log{c.doc_file && c.document ? <span className="dim" style={{ textTransform: "none", letterSpacing: 0 }}> · also in {c.doc_file}</span> : null}</span>
        {updates.length > 0 && <button className="btn ghost sm" onClick={async () => { await api.watchClear(); load(); }}><Trash2 size={12} /> Clear</button>}
      </div>
      <div className="flow-list">
        {updates.map((u, i) => <UpdateCard key={u.id} u={u} first={i === 0} />)}
        {!updates.length && <div className="empty">No updates documented yet. When someone pushes to <span className="mono">{upstream ?? "the remote"}</span>, the changes are summarized here before they're pulled.</div>}
      </div>

      {others2.length > 0 && (
        <>
          <div className="section-title" style={{ marginTop: 24 }}><Radar size={11} /> Other watched projects</div>
          <div className="card" style={{ padding: 6 }}>
            {others2.map((o) => (
              <div key={o.root} className="list-row" style={{ padding: "7px 8px" }}>
                <div className="grow">
                  <b>{o.name}</b> <span className="mono dim">{o.root}</span>
                  <div className="dim" style={{ fontSize: 11.5 }}>Every {o.cfg.interval_min} min · last check {ago(o.last_check)}{o.incoming ? ` · ${o.incoming} not pulled` : ""}{o.last_error ? ` · ${o.last_error}` : ""}</div>
                </div>
                <button className="btn ghost sm" onClick={async () => { await api.watchDisable(o.root); load(); }}>Stop watching</button>
              </div>
            ))}
          </div>
        </>
      )}
    </div>
  );
}
