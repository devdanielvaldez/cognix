import { useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { Anvil, Check, Cpu, FileUp, Flame, Loader2, Package, FileText, X } from "lucide-react";
import { api, Backends, Collection, Dataset } from "../api";
import { useStore } from "../store";
import { useShallow } from "zustand/react/shallow";

const HF: Record<string, { label: string; id: string; base: string }[]> = {
  mlx: [
    { label: "Qwen3 4B (4-bit)", id: "mlx-community/Qwen3-4B-4bit", base: "qwen3:4b" },
    { label: "Qwen3 8B (4-bit)", id: "mlx-community/Qwen3-8B-4bit", base: "qwen3:8b" },
    { label: "Qwen2.5 Coder 7B (4-bit)", id: "mlx-community/Qwen2.5-Coder-7B-Instruct-4bit", base: "qwen2.5-coder:7b" },
    { label: "Llama 3.2 3B (4-bit)", id: "mlx-community/Llama-3.2-3B-Instruct-4bit", base: "llama3.2:3b" },
  ],
  unsloth: [
    { label: "Qwen3 4B", id: "unsloth/Qwen3-4B", base: "qwen3:4b" },
    { label: "Qwen3 8B", id: "unsloth/Qwen3-8B", base: "qwen3:8b" },
    { label: "Qwen2.5 Coder 7B", id: "unsloth/Qwen2.5-Coder-7B-Instruct", base: "qwen2.5-coder:7b" },
    { label: "Llama 3.1 8B", id: "unsloth/Meta-Llama-3.1-8B-Instruct", base: "llama3.1:8b" },
  ],
};

function Log({ job }: { job: string }) {
  const j = useStore((s) => s.forge[job]);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => { ref.current && (ref.current.scrollTop = ref.current.scrollHeight); }, [j?.lines.length]);
  if (!j) return null;
  return (
    <div className="console" ref={ref} style={{ marginTop: 14 }}>
      {j.lines.map((l, i) => <div key={i} className={l.startsWith("$") ? "cmd" : l.startsWith("✓") ? "ok" : l.startsWith("✗") ? "bad" : ""}>{l}</div>)}
      {!j.finished && <Loader2 size={12} className="spin" />}
    </div>
  );
}

export function Forge() {
  const { status, config, notify } = useStore(useShallow((s) => ({ status: s.status, config: s.config, notify: s.notify })));
  const [tab, setTab] = useState<"data" | "bake" | "train" | "import">("data");
  const [be, setBe] = useState<Backends | null>(null);
  const [ds, setDs] = useState<Dataset[]>([]);
  const [cols, setCols] = useState<Collection[]>([]);
  const [preview, setPreview] = useState<{ name: string; rows: any[] } | null>(null);
  const [job, setJob] = useState("");
  const [busy, setBusy] = useState(false);
  const models = (status?.models ?? []).map((m) => m.name).filter((n) => !/embed|bge/.test(n));

  const [syn, setSyn] = useState({ name: "", collection: "", model: "", system: "", maxChunks: 40, pairs: 3 });
  const [bake, setBake] = useState({ name: "", base: "", system: "", dataset: "", few_shot: 8, temperature: 0.5, num_ctx: 8192 });
  const [tr, setTr] = useState({ name: "", dataset: "", backend: "mlx", hf_model: "", ollama_base: "", iters: 600, learning_rate: 0.0001, rank: 16, system: "" });
  const [imp, setImp] = useState({ name: "", path: "", base: "", system: "" });

  const load = () => { api.datasets().then(setDs); api.ragList().then(setCols); };
  useEffect(() => {
    load();
    api.forgeDetect().then((b) => { setBe(b); setTr((t) => ({ ...t, backend: b.recommended === "export" ? "unsloth" : b.recommended })); });
  }, []);
  useEffect(() => { if (config) { setSyn((s) => ({ ...s, model: s.model || config.roles.main })); setBake((b) => ({ ...b, base: b.base || config.roles.main })); } }, [config]);

  const run = async (j: string, f: () => Promise<any>, ok: (r: any) => string) => {
    setJob(j); setBusy(true);
    try { notify(ok(await f())); load(); } catch (e) { notify(String(e), "err"); } finally { setBusy(false); }
  };

  const canTrain = tr.backend === "mlx" ? be?.mlx : be?.unsloth && be?.cuda;

  return (
    <div className="page">
      <div className="page-inner">
        <div className="page-head">
          <div className="grow">
            <h1>Forge</h1>
            <p>Train models on your own data: generate datasets from your documents, specialize models instantly, or run real LoRA fine-tuning and load the result into Ollama.</p>
          </div>
        </div>

        {be && (
          <div className={`banner${be.mlx || (be.unsloth && be.cuda) ? " info" : ""}`}>
            <Cpu size={18} color={be.mlx || be.cuda ? "var(--info)" : "var(--warn)"} />
            <div className="grow">
              <b>Training backend</b>
              <div className="muted" style={{ fontSize: 12.5 }}>{be.note}</div>
            </div>
            <div className="row">
              <span className={`chip ${be.python ? "green" : "rose"}`}>{be.python ? <Check size={10} /> : <X size={10} />} Python</span>
              <span className={`chip ${be.mlx ? "green" : ""}`}>MLX</span>
              <span className={`chip ${be.unsloth ? "green" : ""}`}>Unsloth</span>
              <span className={`chip ${be.cuda ? "green" : ""}`}>CUDA</span>
            </div>
          </div>
        )}

        <div className="tabs">
          <button className={tab === "data" ? "on" : ""} onClick={() => setTab("data")}><FileText size={13} /> 1 · Datasets</button>
          <button className={tab === "bake" ? "on" : ""} onClick={() => setTab("bake")}><Flame size={13} /> 2a · Specialize (instant)</button>
          <button className={tab === "train" ? "on" : ""} onClick={() => setTab("train")}><Anvil size={13} /> 2b · Fine-tuning LoRA</button>
          <button className={tab === "import" ? "on" : ""} onClick={() => setTab("import")}><FileUp size={13} /> Import GGUF</button>
        </div>

        {tab === "data" && (
          <div className="grid c2" style={{ alignItems: "start" }}>
            <div className="card">
              <h3>Synthesize from your knowledge</h3>
              <p className="muted" style={{ fontSize: 12.5, marginTop: 0 }}>A local model reads chunks from a collection and writes question/answer pairs grounded in them (self-instruct).</p>
              <div className="row">
                <div className="field grow"><label className="label">Dataset</label><input className="input" placeholder="support-v1" value={syn.name} onChange={(e) => setSyn({ ...syn, name: e.target.value })} /></div>
                <div className="field grow"><label className="label">Collection</label>
                  <select className="select" value={syn.collection} onChange={(e) => setSyn({ ...syn, collection: e.target.value })}><option value="">—</option>{cols.map((c) => <option key={c.name}>{c.name}</option>)}</select></div>
              </div>
              <div className="row">
                <div className="field grow"><label className="label">Generator model</label>
                  <select className="select" value={syn.model} onChange={(e) => setSyn({ ...syn, model: e.target.value })}>{models.map((m) => <option key={m}>{m}</option>)}</select></div>
                <div className="field" style={{ width: 110 }}><label className="label">Chunks</label><input className="input" type="number" value={syn.maxChunks} onChange={(e) => setSyn({ ...syn, maxChunks: +e.target.value })} /></div>
                <div className="field" style={{ width: 90 }}><label className="label">Pairs each</label><input className="input" type="number" value={syn.pairs} onChange={(e) => setSyn({ ...syn, pairs: +e.target.value })} /></div>
              </div>
              <div className="field"><label className="label">Final model system prompt (optional)</label><input className="input" placeholder="You are ACME's expert assistant…" value={syn.system} onChange={(e) => setSyn({ ...syn, system: e.target.value })} /></div>
              <button className="btn primary" disabled={busy || !syn.name || !syn.collection} onClick={() => run(`dataset:${syn.name}`, () => api.synthesize(syn), (d) => `Dataset "${d.name}": ${d.examples} examples`)}>
                {busy && job.startsWith("dataset") ? <Loader2 size={14} className="spin" /> : <FileText size={14} />} Generate dataset
              </button>
              {job.startsWith("dataset") && <Log job={job} />}
            </div>

            <div className="card">
              <div className="row"><h3 className="grow">Your datasets</h3>
                <button className="btn sm" onClick={async () => {
                  const p = await open({ filters: [{ name: "JSONL", extensions: ["jsonl", "json"] }] });
                  if (typeof p === "string") run("import", () => api.importJsonl(p.split("/").pop()!.replace(/\.\w+$/, ""), p), (d) => `Imported ${d.examples} examples`);
                }}><FileUp size={13} /> Import JSONL</button>
              </div>
              <p className="muted" style={{ fontSize: 12.5, marginTop: 4 }}>You can also click <b>Teach</b> under any chat answer to save it as an example.</p>
              <div className="list">
                {ds.map((d) => (
                  <div key={d.name} className="list-row" style={{ cursor: "pointer" }} onClick={async () => setPreview({ name: d.name, rows: await api.examples(d.name) })}>
                    <Package size={15} color="var(--muted)" />
                    <div className="grow"><b>{d.name}</b><div className="dim" style={{ fontSize: 12 }}>{d.source}</div></div>
                    <span className="chip violet">{d.examples} examples</span>
                  </div>
                ))}
                {!ds.length && <div className="empty">No datasets yet.</div>}
              </div>
              {preview && (
                <div className="console" style={{ marginTop: 12, maxHeight: 360 }}>
                  {preview.rows.slice(0, 12).map((r, i) => (
                    <div key={i} style={{ marginBottom: 10 }}>
                      {r.messages?.filter((m: any) => m.role !== "system").map((m: any, j: number) => (
                        <div key={j}><span className={m.role === "user" ? "cmd" : "ok"}>{m.role}:</span> {String(m.content).slice(0, 300)}</div>
                      ))}
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}

        {tab === "bake" && (
          <div className="card" style={{ maxWidth: 760 }}>
            <h3>Specialize a model (no training)</h3>
            <p className="muted" style={{ fontSize: 12.5, marginTop: 0 }}>Creates a new Ollama model with your persona, rules and few-shot examples taken from a dataset. Takes seconds and works on any machine, including your Intel Mac.</p>
            <div className="row">
              <div className="field grow"><label className="label">New model name</label><input className="input mono" placeholder="acme-assistant" value={bake.name} onChange={(e) => setBake({ ...bake, name: e.target.value })} /></div>
              <div className="field grow"><label className="label">Base model</label>
                <select className="select" value={bake.base} onChange={(e) => setBake({ ...bake, base: e.target.value })}>{models.map((m) => <option key={m}>{m}</option>)}</select></div>
            </div>
            <div className="field"><label className="label">System instructions / fixed knowledge</label><textarea className="textarea" style={{ minHeight: 160, fontFamily: "var(--sans)", fontSize: 13 }} placeholder="You are ACME's engineering assistant. You cite our internal guidelines…" value={bake.system} onChange={(e) => setBake({ ...bake, system: e.target.value })} /></div>
            <div className="row">
              <div className="field grow"><label className="label">Few-shot examples from</label>
                <select className="select" value={bake.dataset} onChange={(e) => setBake({ ...bake, dataset: e.target.value })}><option value="">— none —</option>{ds.map((d) => <option key={d.name}>{d.name}</option>)}</select></div>
              <div className="field" style={{ width: 110 }}><label className="label">No. of examples</label><input className="input" type="number" value={bake.few_shot} onChange={(e) => setBake({ ...bake, few_shot: +e.target.value })} /></div>
              <div className="field" style={{ width: 110 }}><label className="label">Temperature</label><input className="input" type="number" step="0.1" value={bake.temperature} onChange={(e) => setBake({ ...bake, temperature: +e.target.value })} /></div>
            </div>
            <button className="btn primary" disabled={busy || !bake.name || !bake.base} onClick={() => run(`bake:${bake.name}`, () => api.bake({ ...bake, dataset: bake.dataset || null }), (n) => `Model ${n} created — assign it in Models`)}>
              {busy ? <Loader2 size={14} className="spin" /> : <Flame size={14} />} Create model
            </button>
            {job.startsWith("bake") && <Log job={job} />}
          </div>
        )}

        {tab === "train" && (
          <div className="card" style={{ maxWidth: 860 }}>
            <h3>Fine-tuning LoRA</h3>
            <p className="muted" style={{ fontSize: 12.5, marginTop: 0 }}>Trains LoRA adapters on a Hugging Face model with your dataset, fuses them, and creates the model in Ollama with the right chat template. MLX on Apple Silicon, Unsloth on NVIDIA GPUs. No GPU? Export the bundle and train it on Colab.</p>
            <div className="row">
              <div className="field grow"><label className="label">Model name</label><input className="input mono" placeholder="my-lora-model" value={tr.name} onChange={(e) => setTr({ ...tr, name: e.target.value })} /></div>
              <div className="field grow"><label className="label">Dataset</label>
                <select className="select" value={tr.dataset} onChange={(e) => setTr({ ...tr, dataset: e.target.value })}><option value="">—</option>{ds.map((d) => <option key={d.name}>{d.name} ({d.examples})</option>)}</select></div>
              <div className="field" style={{ width: 150 }}><label className="label">Backend</label>
                <select className="select" value={tr.backend} onChange={(e) => setTr({ ...tr, backend: e.target.value, hf_model: "" })}><option value="mlx">MLX (Apple)</option><option value="unsloth">Unsloth (NVIDIA)</option></select></div>
            </div>
            <div className="field">
              <label className="label">Base model (Hugging Face)</label>
              <div className="row wrap" style={{ gap: 6, marginBottom: 8 }}>
                {HF[tr.backend].map((h) => <button key={h.id} className={`btn sm${tr.hf_model === h.id ? " primary" : ""}`} onClick={() => setTr({ ...tr, hf_model: h.id, ollama_base: h.base })}>{h.label}</button>)}
              </div>
              <input className="input mono" value={tr.hf_model} placeholder="org/model" onChange={(e) => setTr({ ...tr, hf_model: e.target.value })} />
            </div>
            <div className="row">
              <div className="field grow"><label className="label">Chat template from (Ollama)</label><input className="input mono" value={tr.ollama_base} placeholder="qwen3:4b" onChange={(e) => setTr({ ...tr, ollama_base: e.target.value })} /></div>
              <div className="field" style={{ width: 110 }}><label className="label">Iterations</label><input className="input" type="number" value={tr.iters} onChange={(e) => setTr({ ...tr, iters: +e.target.value })} /></div>
              <div className="field" style={{ width: 120 }}><label className="label">Learning rate</label><input className="input" type="number" step="0.00001" value={tr.learning_rate} onChange={(e) => setTr({ ...tr, learning_rate: +e.target.value })} /></div>
              <div className="field" style={{ width: 90 }}><label className="label">Rank</label><input className="input" type="number" value={tr.rank} onChange={(e) => setTr({ ...tr, rank: +e.target.value })} /></div>
            </div>
            <div className="field"><label className="label">Final model system prompt (optional)</label><input className="input" value={tr.system} onChange={(e) => setTr({ ...tr, system: e.target.value })} /></div>
            <div className="row">
              <button className="btn primary" disabled={busy || !canTrain || !tr.name || !tr.dataset || !tr.hf_model} onClick={() => run(`train:${tr.name}`, () => api.train(tr), (n) => `Model ${n} trained and imported`)}>
                {busy && job.startsWith("train") ? <Loader2 size={14} className="spin" /> : <Anvil size={14} />} Train here
              </button>
              <button className="btn" disabled={!tr.name || !tr.dataset || !tr.hf_model} onClick={() => run("export", () => api.exportBundle({ ...tr, backend: "unsloth" }), (p) => `Bundle ready at ${p}`)}>
                <Package size={14} /> Export bundle for Colab/GPU
              </button>
              {!canTrain && <span className="dim" style={{ fontSize: 12 }}>Backend not available on this machine.</span>}
            </div>
            {job.startsWith("train") && <Log job={job} />}
          </div>
        )}

        {tab === "import" && (
          <div className="card" style={{ maxWidth: 760 }}>
            <h3>Import trained model</h3>
            <p className="muted" style={{ fontSize: 12.5, marginTop: 0 }}>Bring a <code className="mono">.gguf</code> (for example, the one produced by the Colab bundle) or a safetensors folder and register it in Ollama.</p>
            <div className="row">
              <div className="field grow"><label className="label">Name</label><input className="input mono" value={imp.name} onChange={(e) => setImp({ ...imp, name: e.target.value })} /></div>
              <div className="field grow"><label className="label">Chat template from</label><input className="input mono" placeholder="qwen3:4b" value={imp.base} onChange={(e) => setImp({ ...imp, base: e.target.value })} /></div>
            </div>
            <div className="field"><label className="label">File</label>
              <div className="row"><input className="input mono" value={imp.path} onChange={(e) => setImp({ ...imp, path: e.target.value })} />
                <button className="btn" onClick={async () => { const p = await open({ filters: [{ name: "GGUF", extensions: ["gguf"] }] }); if (typeof p === "string") setImp({ ...imp, path: p }); }}>Choose</button></div></div>
            <div className="field"><label className="label">System prompt (optional)</label><input className="input" value={imp.system} onChange={(e) => setImp({ ...imp, system: e.target.value })} /></div>
            <button className="btn primary" disabled={busy || !imp.name || !imp.path} onClick={() => run(`import:${imp.name}`, () => api.importModel(imp.name, imp.path, imp.base, imp.system), (n) => `Model ${n} imported`)}>
              <FileUp size={14} /> Import to Ollama
            </button>
            {job.startsWith("import:") && <Log job={job} />}
          </div>
        )}
      </div>
    </div>
  );
}
