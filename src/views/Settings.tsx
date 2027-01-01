import { useEffect, useState } from "react";
import { Save } from "lucide-react";
import { api, Config } from "../api";
import { useStore } from "../store";
import { useShallow } from "zustand/react/shallow";
import { ClaudeUsage } from "../components/ClaudeUsage";

function Num({ label, hint, value, onChange, step = 1 }: { label: string; hint: string; value: number; onChange: (n: number) => void; step?: number }) {
  return (
    <div className="field">
      <label className="label">{label}</label>
      <input className="input" type="number" step={step} value={value} onChange={(e) => onChange(+e.target.value)} />
      <div className="dim" style={{ fontSize: 11.5, marginTop: 4 }}>{hint}</div>
    </div>
  );
}

function Toggle({ label, hint, on, set }: { label: string; hint: string; on: boolean; set: (b: boolean) => void }) {
  return (
    <div className="row" style={{ marginBottom: 16, alignItems: "flex-start" }}>
      <div className={`switch${on ? " on" : ""}`} onClick={() => set(!on)} style={{ marginTop: 2 }} />
      <div><div style={{ fontWeight: 500 }}>{label}</div><div className="dim" style={{ fontSize: 12 }}>{hint}</div></div>
    </div>
  );
}

export function Settings() {
  const { config, setConfig, status, notify, refreshStatus } = useStore(useShallow((s) => ({ config: s.config, setConfig: s.setConfig, status: s.status, notify: s.notify, refreshStatus: s.refreshStatus })));
  const [c, setC] = useState<Config | null>(config);
  const [claude, setClaude] = useState<string | null | undefined>(undefined);
  const [autostart, setAutostart] = useState(false);
  useEffect(() => { api.autostartGet().then(setAutostart).catch(() => {}); }, []);
  useEffect(() => setC(config), [config]);
  useEffect(() => { api.claudeStatus().then(setClaude).catch(() => setClaude(null)); }, [config?.claude_path]);
  const [gpu, setGpu] = useState<{ binary: string | null; device: string | null } | undefined>(undefined);
  useEffect(() => { api.gpuEngineStatus(config?.llamacpp_path ?? "").then(setGpu).catch(() => setGpu({ binary: null, device: null })); }, [config?.llamacpp_path]);
  if (!c) return null;
  const up = (p: Partial<Config>) => setC({ ...c, ...p });
  const models = (status?.models ?? []).map((m) => m.name).filter((n) => !/embed|bge/.test(n));

  return (
    <div className="page">
      <div className="page-inner" style={{ maxWidth: 900 }}>
        <div className="page-head">
          <div className="grow"><h1>Settings</h1><p>Saved to <code className="mono">~/.cognix/config.json</code>.</p></div>
          <button className="btn primary" onClick={async () => { setConfig(await api.saveConfig(c)); refreshStatus(); notify("Settings saved"); }}><Save size={14} /> Save</button>
        </div>

        <div className="grid c2" style={{ alignItems: "start" }}>
          <div className="card">
            <h3 style={{ marginBottom: 14 }}>Ollama</h3>
            <div className="field"><label className="label">Server URL</label><input className="input mono" value={c.ollama_url} onChange={(e) => up({ ollama_url: e.target.value })} /></div>
            <Num label="Context window (num_ctx)" hint="More context = more memory. 8k–16k works well with 16 GB." value={c.num_ctx} onChange={(n) => up({ num_ctx: n })} step={1024} />
            <Num label="Temperature" hint="0.2–0.5 for code; higher for ideas." value={c.temperature} onChange={(n) => up({ temperature: n })} step={0.1} />
            <div className="field"><label className="label">keep_alive</label><input className="input mono" value={c.keep_alive} onChange={(e) => up({ keep_alive: e.target.value })} /><div className="dim" style={{ fontSize: 11.5, marginTop: 4 }}>How long a model stays loaded after use.</div></div>
            <Toggle label="Show reasoning" hint="Enables thinking mode on models that support it." on={c.show_thinking} set={(b) => up({ show_thinking: b })} />
          </div>

          <div className="card">
            <div className="row" style={{ marginBottom: 6 }}>
              <h3 className="grow" style={{ margin: 0 }}>Engine</h3>
              <span className={`chip ${gpu?.device ? "green" : "rose"}`}>{gpu === undefined ? "checking…" : gpu.device ?? (gpu.binary ? "no GPU found" : "llama-server not found")}</span>
            </div>
            <p className="muted" style={{ fontSize: 12.5, marginTop: 0 }}>
              Both engines run on this Mac. <b>GPU (llama.cpp)</b> runs chat on the graphics card through a local <code className="mono">llama-server</code> (Vulkan) that Cognix starts and stops, using the models Ollama downloaded. Ollama still handles downloads, embeddings and images.
            </p>
            <div className="field">
              <label className="label">Run chat on</label>
              <select className="select" value={c.engine} onChange={(e) => up({ engine: e.target.value as Config["engine"] })}>
                <option value="ollama">Ollama</option>
                <option value="llamacpp">GPU (llama.cpp)</option>
              </select>
            </div>
            <div className="row">
              <div className="field grow"><label className="label">llama-server path</label><input className="input mono" placeholder={gpu?.binary ?? "auto"} value={c.llamacpp_path} onChange={(e) => up({ llamacpp_path: e.target.value })} /></div>
              <div className="field" style={{ width: 110 }}><label className="label">Port</label><input className="input" type="number" value={c.llamacpp_port} onChange={(e) => up({ llamacpp_port: Math.max(1024, +e.target.value) })} /></div>
            </div>
            <div className="dim" style={{ fontSize: 11.5 }}>One model is kept on the GPU at a time; switching models reloads it. Models must fit in video memory (about 4B parameters for 4 GB). Log: <code className="mono">~/.cognix/llama-server.log</code></div>
          </div>

          <div className="card">
            <h3 style={{ marginBottom: 14 }}>Agents</h3>
            <div className="field">
              <label className="label">Permissions</label>
              <select className="select" value={c.permission_mode} onChange={(e) => up({ permission_mode: e.target.value as any })}>
                <option value="ask">Ask before writing or running</option>
                <option value="auto">Automatic (still asks for dangerous actions or outside the workspace)</option>
                <option value="plan">Plan only (read-only)</option>
              </select>
            </div>
            <Num label="Max steps per agent" hint="Tool iterations before forcing an answer, at Medium effort. Low uses half, High 1.5×, XHigh 2×, Max 2.5×." value={c.max_steps} onChange={(n) => up({ max_steps: n })} />
            <Num label="Sub-agent depth" hint="How many levels of agents spawning agents." value={c.max_depth} onChange={(n) => up({ max_depth: n })} />
            <Num label="Parallel agents" hint="Keep 1 on low RAM: Ollama swaps models between agents. Raise OLLAMA_NUM_PARALLEL for more." value={c.max_parallel} onChange={(n) => up({ max_parallel: Math.max(1, n) })} />
            <Toggle label="Automatic verification in Swarm" hint="A reviewer inspects the work and a fixer corrects it (up to 2 rounds)." on={c.verify} set={(b) => up({ verify: b })} />
          </div>

          <div className="card">
            <h3>Model council</h3>
            <p className="muted" style={{ fontSize: 12.5, marginTop: 2 }}>Models that deliberate in Council mode. Empty = main, coder and reasoner. With a single model, three personas are used.</p>
            {models.map((m) => (
              <label key={m} className="row" style={{ padding: "5px 0", cursor: "pointer" }}>
                <input type="checkbox" checked={c.council_models.includes(m)} onChange={(e) => up({ council_models: e.target.checked ? [...c.council_models, m] : c.council_models.filter((x) => x !== m) })} />
                <span className="mono">{m}</span>
              </label>
            ))}
          </div>

          <div className="card">
            <h3 style={{ marginBottom: 6 }}>Background</h3>
            <p className="muted" style={{ fontSize: 12.5, marginTop: 0 }}>Cognix lives in the menu bar, so Autopilot, Sync and running tasks keep working with the window closed. You get a system notification when something needs you.</p>
            <Toggle label="Keep running when the window is closed" hint="Close hides the window; quit from the menu bar icon or with ⌘Q." on={c.background} set={(b) => up({ background: b })} />
            <Toggle label="Start at login" hint="Opens quietly in the menu bar when you log in." on={autostart} set={async (b) => { try { setAutostart(await api.autostartSet(b)); } catch (e) { notify(String(e), "err"); } }} />
          </div>

          <div className="card">
            <div className="row" style={{ marginBottom: 6 }}>
              <h3 className="grow" style={{ margin: 0 }}>Claude Code escalation</h3>
              <span className={`chip ${claude ? "green" : "rose"}`}>{claude === undefined ? "checking…" : claude ?? "not found"}</span>
            </div>
            <p className="muted" style={{ fontSize: 12.5, marginTop: 0 }}>
              Agents can hand a task they are stuck on to the <code className="mono">claude</code> CLI. It runs in the cloud: the task and the files it reads leave your machine and use your Claude plan or API credits. Each call appears in the chat as a <code className="mono">claude_code</code> tool and follows the permission mode. Cognix undo does not cover its edits.
            </p>
            <div style={{ margin: "4px 0 16px" }}><ClaudeUsage /></div>
            <Toggle label="Allow escalation to Claude Code" hint="The local agent decides when to use it, e.g. after repeated failures." on={c.claude_code} set={(b) => up({ claude_code: b })} />
            <div className="field">
              <label className="label">Let Claude Code plan</label>
              <select className="select" value={c.claude_route} disabled={!c.claude_code} onChange={(e) => up({ claude_route: e.target.value as Config["claude_route"] })}>
                <option value="auto">Heavy tasks (Swarm, High effort or above, long or implementation requests)</option>
                <option value="always">Every turn</option>
                <option value="off">Never (local planning; Claude only when an agent escalates)</option>
              </select>
              <div className="dim" style={{ fontSize: 11.5, marginTop: 4 }}>Claude Code reads the repo (read-only) and writes a step-by-step plan; the local models build each step. A step that fails twice locally is handed to Claude Code. Turns with images and Council stay fully local.</div>
            </div>
            <div className="field"><label className="label">CLI path</label><input className="input mono" value={c.claude_path} onChange={(e) => up({ claude_path: e.target.value })} /></div>
            <div className="row">
              <div className="field grow"><label className="label">Model (optional)</label><input className="input mono" placeholder="default" value={c.claude_model} onChange={(e) => up({ claude_model: e.target.value })} /></div>
              <div className="field" style={{ width: 130 }}><label className="label">Budget per call (USD)</label><input className="input" type="number" step={0.5} value={c.claude_budget_usd} onChange={(e) => up({ claude_budget_usd: Math.max(0, +e.target.value) })} /></div>
            </div>
            <div className="dim" style={{ fontSize: 11.5 }}>Budget 0 = no limit. The budget limit only applies to API-key billing.</div>
          </div>

          <div className="card">
            <h3>Project memory</h3>
            <p className="muted" style={{ fontSize: 12.5 }}>
              Agents read <code className="mono">COGNIX.md</code>, <code className="mono">CLAUDE.md</code> and <code className="mono">AGENTS.md</code> from the workspace, plus <code className="mono">~/.cognix/COGNIX.md</code> as global memory. The <code className="mono">remember</code> tool adds durable facts.
            </p>
            <p className="muted" style={{ fontSize: 12.5 }}>Own skills: <code className="mono">~/.cognix/skills</code> · Agents: <code className="mono">~/.cognix/agents</code> · Sessions: <code className="mono">~/.cognix/sessions</code></p>
          </div>
        </div>
      </div>
    </div>
  );
}
