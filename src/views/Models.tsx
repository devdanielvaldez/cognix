import { useEffect, useMemo, useState } from "react";
import { Brain, Check, Cpu, Download, Eye, HardDrive, Loader2, RefreshCw, AlertTriangle, Zap, Trash2, Wand2, Wrench } from "lucide-react";
import { api, Catalog, Combo, fmtBytes, Roles } from "../api";
import { useStore } from "../store";
import { useShallow } from "zustand/react/shallow";

const ROLES: { key: keyof Roles; label: string; desc: string }[] = [
  { key: "main", label: "Main", desc: "Default tool-using agent" },
  { key: "coder", label: "Coder", desc: "Writes and edits code" },
  { key: "reasoner", label: "Reasoner", desc: "Deep analysis and debugging" },
  { key: "planner", label: "Architect", desc: "Designs Swarm plans" },
  { key: "judge", label: "Judge / Reviewer", desc: "Verifies and merges answers" },
  { key: "fast", label: "Fast", desc: "Simple lookups and summaries" },
  { key: "vision", label: "Vision", desc: "Used when images are attached" },
  { key: "embed", label: "Embeddings", desc: "Knowledge base (RAG)" },
];

export function Models() {
  const { status, refreshStatus, config, setConfig, pulls, notify } = useStore(useShallow((s) => ({ status: s.status, refreshStatus: s.refreshStatus, config: s.config, setConfig: s.setConfig, pulls: s.pulls, notify: s.notify })));
  const [cat, setCat] = useState<Catalog | null>(null);
  const [custom, setCustom] = useState("");
  const [busyCombo, setBusyCombo] = useState<string | null>(null);
  const [caps, setCaps] = useState<Record<string, string[]>>({});

  useEffect(() => { api.catalog().then(setCat); refreshStatus(); }, []);
  const installed = useMemo(() => new Set((status?.models ?? []).map((m) => m.name)), [status]);
  const has = (n: string) => installed.has(n) || installed.has(`${n}:latest`);

  useEffect(() => {
    for (const m of status?.models ?? []) if (!caps[m.name]) api.caps(m.name).then((c) => setCaps((x) => ({ ...x, [m.name]: c })));
  }, [status]);

  const pull = async (name: string) => {
    try { await api.pull(name); notify(`${name} installed`); }
    catch (e) { notify(`Failed to pull ${name}: ${e}`, "err"); throw e; }
    finally { refreshStatus(); }
  };

  const applyCombo = async (c: Combo) => {
    setBusyCombo(c.id);
    try {
      const needed = [...new Set(Object.values(c.roles))].filter((m) => m && !has(m)) as string[];
      for (const m of needed) await pull(m);
      if (config) {
        const roles = { ...config.roles, ...c.roles } as Roles;
        if (!c.roles.planner) roles.planner = roles.reasoner;
        if (!c.roles.judge) roles.judge = roles.reasoner;
        setConfig(await api.saveConfig({ ...config, roles }));
      }
      notify(`Team "${c.name}" ready`);
    } catch { /* already notified */ } finally { setBusyCombo(null); }
  };

  const setRole = async (key: keyof Roles, value: string) => {
    if (!config) return;
    setConfig(await api.saveConfig({ ...config, roles: { ...config.roles, [key]: value } }));
  };

  const hw = cat?.hardware;
  const chatModels = (status?.models ?? []).filter((m) => !(caps[m.name] ?? []).includes("embedding") || (caps[m.name] ?? []).includes("completion"));
  const embedModels = (status?.models ?? []).filter((m) => (caps[m.name] ?? []).includes("embedding") || /embed|bge|minilm/.test(m.name));

  return (
    <div className="page">
      <div className="page-inner">
        <div className="page-head">
          <div className="grow">
            <h1>Models</h1>
            <p>Build a team of local models: each role can use a different model and Cognix combines them.</p>
          </div>
          <button className="btn" onClick={() => refreshStatus()}><RefreshCw size={14} /> Refresh</button>
        </div>

        {!status?.online && (
          <div className="banner">
            <AlertTriangle size={16} color="var(--warn)" />
            <div><b>Ollama is not responding at {status?.url}</b><div className="muted">Start it with <code className="mono">ollama serve</code>. You can change the URL in Settings.</div></div>
          </div>
        )}

        {hw && (
          <div className="grid c4" style={{ marginBottom: 22 }}>
            <div className="card"><div className="label"><HardDrive size={12} /> Memory</div><h3 style={{ fontSize: 22 }}>{hw.ram_gb} GB</h3><div className="muted" style={{ fontSize: 12 }}>Each model must fit on its own; they load one at a time</div></div>
            <div className="card"><div className="label"><Cpu size={12} /> Processor</div><h3>{hw.cpu || hw.arch}</h3><div className="muted" style={{ fontSize: 12 }}>{hw.cores} cores · {hw.arch}</div></div>
            <div className="card"><div className="label"><Zap size={12} /> Acceleration</div><h3>{hw.accel}</h3></div>
            <div className="card"><div className="label">Ollama</div><h3>{status?.online ? `v${status.version}` : "offline"}</h3><div className="muted" style={{ fontSize: 12 }}>{status?.models.length ?? 0} models · {status?.running.length ?? 0} loaded</div></div>
          </div>
        )}

        {hw && hw.os === "macos" && hw.arch !== "aarch64" && (
          <div className="banner info">
            <Cpu size={18} color="var(--info)" />
            <div className="muted" style={{ fontSize: 13 }}>
              <b style={{ color: "var(--text)" }}>Intel Mac detected:</b> Ollama runs on the CPU. Use 3–8B models (<b>Lite</b> or <b>Balanced</b> team) for usable speed. 20B+ models work, but slowly.
            </div>
          </div>
        )}

        <div className="section-title" style={{ marginTop: 8 }}><Wand2 size={12} /> Recommended teams</div>
        <div className="grid c4" style={{ marginBottom: 26 }}>
          {cat?.combos.combos.map((c) => {
            const rec = cat.combos.recommended === c.id;
            const fits = (hw?.ram_gb ?? 0) >= c.min_ram;
            return (
              <div key={c.id} className={`card${rec ? " glow" : ""}`} style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                <div className="row"><h3 className="grow">{c.name}</h3>{rec && <span className="chip green">For you</span>}</div>
                <div className="muted" style={{ fontSize: 12.5 }}>{c.description}</div>
                <div className="row wrap" style={{ gap: 5 }}>
                  {[...new Set(Object.values(c.roles))].map((m) => <span key={m} className={`chip${has(m!) ? " green" : ""}`}>{has(m!) && <Check size={10} />}{m}</span>)}
                </div>
                <div className="grow" />
                <button className={`btn sm${rec ? " primary" : ""}`} disabled={!!busyCombo || !status?.online} onClick={() => applyCombo(c)}>
                  {busyCombo === c.id ? <><Loader2 size={13} className="spin" /> Installing…</> : fits ? "Install & apply" : "Apply (may be slow)"}
                </button>
              </div>
            );
          })}
        </div>

        <div className="row" style={{ marginBottom: 10 }}>
          <div className="section-title grow" style={{ margin: 0 }}>Team roles</div>
          <button className="btn sm" onClick={async () => { setConfig(await api.autoAssign()); notify("Roles assigned automatically"); }}><Wand2 size={13} /> Auto-assign</button>
        </div>
        <div className="grid c4" style={{ marginBottom: 26 }}>
          {ROLES.map((r) => (
            <div key={r.key} className="role-card">
              <div className="label">{r.label}</div>
              <select className="select" value={config?.roles[r.key] ?? ""} onChange={(e) => setRole(r.key, e.target.value)}>
                <option value="">{r.key === "main" ? "— choose —" : "= Main"}</option>
                {(r.key === "embed" ? embedModels : chatModels).map((m) => <option key={m.name} value={m.name}>{m.name}</option>)}
              </select>
              <div className="dim" style={{ fontSize: 11.5, marginTop: 6 }}>{r.desc}</div>
            </div>
          ))}
        </div>

        <div className="grid c2">
          <div className="card">
            <h3>Installed</h3>
            <div className="list">
              {(status?.models ?? []).map((m) => {
                const all = caps[m.name] ?? [];
                // Embedding-only models sometimes inherit tools/thinking from their template.
                const c = all.includes("completion") ? all : all.filter((x) => x === "embedding" || x === "vision");
                const running = status?.running.some((r) => r.name === m.name);
                return (
                  <div key={m.name} className="list-row">
                    <div className="grow">
                      <div className="row" style={{ gap: 7 }}>
                        <b className="mono" style={{ fontSize: 12.5 }}>{m.name}</b>
                        {running && <span className="chip green">in memory</span>}
                      </div>
                      <div className="row" style={{ gap: 5, marginTop: 4 }}>
                        <span className="dim" style={{ fontSize: 12 }}>{fmtBytes(m.size)} · {m.details?.parameter_size} · {m.details?.quantization_level}</span>
                        {c.includes("tools") && <span className="chip cyan"><Wrench size={10} /> tools</span>}
                        {c.includes("thinking") && <span className="chip violet"><Brain size={10} /> thinking</span>}
                        {c.includes("vision") && <span className="chip amber"><Eye size={10} /> vision</span>}
                        {c.includes("embedding") && <span className="chip">embed</span>}
                      </div>
                    </div>
                    <button className="btn ghost sm icon" title="Delete" onClick={async () => { await api.deleteModel(m.name); refreshStatus(); }}><Trash2 size={13} /></button>
                  </div>
                );
              })}
              {!status?.models.length && <div className="empty">No models yet. Install a recommended team.</div>}
            </div>
            <div className="row" style={{ marginTop: 14 }}>
              <input className="input mono" placeholder="Any model from ollama.com, e.g. qwen3:14b" value={custom} onChange={(e) => setCustom(e.target.value)} />
              <button className="btn" disabled={!custom.trim()} onClick={() => { pull(custom.trim()).catch(() => {}); setCustom(""); }}><Download size={14} /> Pull</button>
            </div>
          </div>

          <div className="card">
            <h3>Curated catalog</h3>
            <div className="muted" style={{ fontSize: 12.5, marginBottom: 6 }}>The best Ollama models for agents. Green ones fit in your memory.</div>
            <div className="list" style={{ maxHeight: 620, overflowY: "auto" }}>
              {cat?.entries.map((e) => {
                const p = pulls[e.name];
                const pulling = p && p.status !== "success" && !p.status.startsWith("error");
                const fits = (hw?.ram_gb ?? 0) >= e.min_ram_gb;
                return (
                  <div key={e.name} className="list-row" style={{ alignItems: "flex-start" }}>
                    <div className="grow">
                      <div className="row" style={{ gap: 6 }}>
                        <b style={{ fontSize: 13 }}>{e.label}</b>
                        <span className={`chip ${fits ? "green" : "rose"}`}>{+e.size_gb.toFixed(1)} GB</span>
                        {e.roles.slice(0, 2).map((r) => <span key={r} className="chip">{r}</span>)}
                      </div>
                      <div className="muted" style={{ fontSize: 12, margin: "3px 0" }}>{e.note}</div>
                      <span className="mono dim">{e.name}</span>
                      {pulling && (
                        <div style={{ marginTop: 6 }}>
                          <div className={`progress${p.total ? "" : " indet"}`}><i style={{ width: p.total ? `${(p.completed / p.total) * 100}%` : "30%" }} /></div>
                          <div className="dim" style={{ fontSize: 11, marginTop: 3 }}>{p.status} {p.total ? `· ${fmtBytes(p.completed)} / ${fmtBytes(p.total)}` : ""}</div>
                        </div>
                      )}
                    </div>
                    {has(e.name) ? <span className="chip green"><Check size={11} /> installed</span> : (
                      <button className="btn sm" disabled={pulling || !status?.online} onClick={() => pull(e.name).catch(() => {})}>
                        {pulling ? <Loader2 size={13} className="spin" /> : <Download size={13} />}
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
