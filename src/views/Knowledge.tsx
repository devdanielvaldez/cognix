import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { Database, FilePlus2, FolderPlus, Loader2, Paperclip, RefreshCw, Search, Trash2 } from "lucide-react";
import { api, Collection, Hit } from "../api";
import { useStore } from "../store";
import { useShallow } from "zustand/react/shallow";

export function Knowledge() {
  const { config, setConfig, status, rag, notify } = useStore(useShallow((s) => ({ config: s.config, setConfig: s.setConfig, status: s.status, rag: s.rag, notify: s.notify })));
  const [cols, setCols] = useState<Collection[]>([]);
  const [name, setName] = useState("");
  const [paths, setPaths] = useState<string[]>([]);
  const [embed, setEmbed] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [q, setQ] = useState("");
  const [target, setTarget] = useState("");
  const [hits, setHits] = useState<Hit[]>([]);
  const [searching, setSearching] = useState(false);

  const load = () => api.ragList().then((c) => { setCols(c); if (!target && c[0]) setTarget(c[0].name); });
  useEffect(() => { load(); }, []);
  useEffect(() => { if (config && !embed) setEmbed(config.roles.embed); }, [config]);

  const embedModels = (status?.models ?? []).filter((m) => /embed|bge|minilm|e5/.test(m.name));

  const pick = async (directory: boolean) => {
    const r = await open({ directory, multiple: true, title: directory ? "Folders to index" : "Files to index" });
    if (r) setPaths([...paths, ...(Array.isArray(r) ? r : [r])]);
  };

  const index = async (n: string, p: string[], model: string) => {
    setBusy(n);
    try { const c = await api.ragIndex(n, p, model); notify(`"${c.name}": ${c.files} files, ${c.chunks} chunks`); setName(""); setPaths([]); load(); }
    catch (e) { notify(String(e), "err"); } finally { setBusy(null); }
  };

  const toggleAuto = async (n: string) => {
    if (!config) return;
    const on = config.rag_auto.includes(n);
    setConfig(await api.saveConfig({ ...config, rag_auto: on ? config.rag_auto.filter((x) => x !== n) : [...config.rag_auto, n] }));
  };

  const search = async () => {
    setSearching(true);
    try { setHits(await api.ragSearch(target, q, 6)); } catch (e) { notify(String(e), "err"); } finally { setSearching(false); }
  };

  const prog = busy ? rag[busy] : null;

  return (
    <div className="page">
      <div className="page-inner">
        <div className="page-head">
          <div className="grow">
            <h1>Knowledge</h1>
            <p>Index documents and code into local collections. Search is hybrid (vectors + BM25 with RRF fusion), and agents query it with <code className="mono">rag_search</code> or receive it automatically.</p>
          </div>
        </div>

        {!config?.roles.embed && !embedModels.length && (
          <div className="banner">
            <Database size={18} color="var(--warn)" />
            <div className="grow"><b>You need an embedding model</b><div className="muted">Recommended: <code className="mono">qwen3-embedding:0.6b</code> (multilingual) or <code className="mono">bge-m3</code>.</div></div>
            <button className="btn sm primary" onClick={() => api.pull("qwen3-embedding:0.6b").then(() => { useStore.getState().refreshStatus(); notify("Embedding model installed"); })}>Install qwen3-embedding</button>
          </div>
        )}

        <div className="grid c2" style={{ alignItems: "start" }}>
          <div className="card">
            <h3>New collection</h3>
            <div className="field" style={{ marginTop: 12 }}><label className="label">Name</label><input className="input" placeholder="company-docs" value={name} onChange={(e) => setName(e.target.value)} /></div>
            <div className="field">
              <label className="label">Sources</label>
              <div className="row">
                <button className="btn sm" onClick={() => pick(true)}><FolderPlus size={13} /> Folders</button>
                <button className="btn sm" onClick={() => pick(false)}><FilePlus2 size={13} /> Files</button>
              </div>
              {paths.map((p) => <div key={p} className="mono dim" style={{ marginTop: 6, wordBreak: "break-all" }}>{p}</div>)}
            </div>
            <div className="field">
              <label className="label">Embedding model</label>
              <select className="select" value={embed} onChange={(e) => setEmbed(e.target.value)}>
                <option value="">— choose —</option>
                {embedModels.map((m) => <option key={m.name}>{m.name}</option>)}
                {embed && !embedModels.some((m) => m.name === embed) && <option>{embed}</option>}
              </select>
            </div>
            <button className="btn primary" disabled={!name || !paths.length || !embed || !!busy} onClick={() => index(name, paths, embed)}>
              {busy === name ? <Loader2 size={14} className="spin" /> : <Database size={14} />} Index
            </button>
            {prog && (
              <div style={{ marginTop: 14 }}>
                <div className="progress"><i style={{ width: `${(prog.done / Math.max(prog.total, 1)) * 100}%` }} /></div>
                <div className="dim" style={{ fontSize: 11.5, marginTop: 5 }}>{prog.done}/{prog.total} chunks · {prog.current}</div>
              </div>
            )}
            <p className="dim" style={{ fontSize: 12, marginBottom: 0 }}>Supports Markdown, text and 40+ programming languages; respects .gitignore. Re-indexing a collection updates changed files.</p>
          </div>

          <div className="card">
            <h3>Test search</h3>
            <div className="row" style={{ marginTop: 12 }}>
              <select className="select" style={{ width: 170 }} value={target} onChange={(e) => setTarget(e.target.value)}>
                {cols.map((c) => <option key={c.name}>{c.name}</option>)}
              </select>
              <input className="input" placeholder="What do you want to find?" value={q} onChange={(e) => setQ(e.target.value)} onKeyDown={(e) => e.key === "Enter" && search()} />
              <button className="btn" disabled={!q || !target} onClick={search}>{searching ? <Loader2 size={14} className="spin" /> : <Search size={14} />}</button>
            </div>
            <div style={{ marginTop: 12, maxHeight: 420, overflowY: "auto" }}>
              {hits.map((h, i) => (
                <div key={i} style={{ padding: "10px 0", borderBottom: "1px solid var(--line)" }}>
                  <div className="row"><span className="mono" style={{ color: "var(--info)", wordBreak: "break-all" }}>{h.source.split("/").slice(-3).join("/")}:{h.line}</span><span className="chip">{h.score.toFixed(2)}</span></div>
                  <div className="muted mono" style={{ whiteSpace: "pre-wrap", marginTop: 6, maxHeight: 130, overflow: "hidden" }}>{h.text}</div>
                </div>
              ))}
            </div>
          </div>
        </div>

        <div className="section-title" style={{ marginTop: 26 }}>Collections</div>
        <div className="grid c3">
          {cols.map((c) => {
            const auto = config?.rag_auto.includes(c.name);
            return (
              <div key={c.name} className={`card${auto ? " glow" : ""}`}>
                <div className="row"><Database size={16} color="var(--info)" /><h3 className="grow">{c.name}</h3></div>
                <div className="kv" style={{ margin: "10px 0" }}>
                  <span>Files</span><span>{c.files}</span>
                  <span>Chunks</span><span>{c.chunks}</span>
                  <span>Embeddings</span><span className="mono">{c.embed_model}</span>
                </div>
                <div className="row" style={{ marginBottom: 10 }}>
                  <div className={`switch${auto ? " on" : ""}`} onClick={() => toggleAuto(c.name)} />
                  <span style={{ fontSize: 12.5 }}><Paperclip size={11} /> Attach to chat automatically</span>
                </div>
                <div className="row">
                  <button className="btn sm" disabled={!!busy} onClick={() => index(c.name, c.sources, c.embed_model)}>{busy === c.name ? <Loader2 size={13} className="spin" /> : <RefreshCw size={13} />} Re-index</button>
                  <button className="btn sm ghost" onClick={async () => { await api.ragDelete(c.name); load(); }}><Trash2 size={13} /></button>
                </div>
              </div>
            );
          })}
          {!cols.length && <div className="empty">No collections yet.</div>}
        </div>
      </div>
    </div>
  );
}
