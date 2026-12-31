import { useEffect, useState } from "react";
import { ArrowDown, ArrowRight, ArrowUp, Loader2, Pencil, Play, Plus, Save, Trash2, Wand2, X } from "lucide-react";
import { api, Flow, FlowStep } from "../api";
import { useStore } from "../store";
import { useShallow } from "zustand/react/shallow";

export const STEP_INFO: Record<FlowStep["kind"], { label: string; hint: string }> = {
  branch: { label: "Branch", hint: "On a protected branch, switch to a new work branch" },
  stage: { label: "Stage", hint: "Stage every change (git add -A)" },
  check: { label: "Check", hint: "Run a command; stop the flow if it fails" },
  commit: { label: "Commit", hint: "Commit staged changes" },
  pull: { label: "Pull", hint: "Bring in remote changes" },
  push: { label: "Push", hint: "Push the branch (never forced)" },
  pr: { label: "Pull request", hint: "Open a GitHub PR with the GitHub CLI" },
};

const DEFAULT_STEP: Omit<FlowStep, "kind"> = {
  pattern: "cognix/{date}-{slug}", protected: ["main", "master"], command: "", ai: true, rebase: true, base: "main", draft: true, allow_protected: false,
};

export function triggerLabel(f: Flow) {
  switch (f.trigger.kind) {
    case "after_turn": return "After each agent turn";
    case "interval": return `Every ${f.trigger.minutes} min`;
    case "on_change": return `When changes idle ${Math.round(f.trigger.idle_secs / 60) || 1} min`;
    default: return "Manual";
  }
}

function StepFields({ s, set }: { s: FlowStep; set: (p: Partial<FlowStep>) => void }) {
  switch (s.kind) {
    case "branch":
      return (
        <>
          <input className="input mono" value={s.pattern} onChange={(e) => set({ pattern: e.target.value })} title="Use {date} and {slug}" />
          <input className="input mono" style={{ width: 150 }} value={s.protected.join(", ")} onChange={(e) => set({ protected: e.target.value.split(",").map((x) => x.trim()).filter(Boolean) })} title="Protected branches" />
        </>
      );
    case "check":
      return <input className="input mono" placeholder="npm test" value={s.command} onChange={(e) => set({ command: e.target.value })} />;
    case "commit":
      return <label className="row check"><input type="checkbox" checked={s.ai} onChange={(e) => set({ ai: e.target.checked })} /> AI-written message</label>;
    case "pull":
      return <label className="row check"><input type="checkbox" checked={s.rebase} onChange={(e) => set({ rebase: e.target.checked })} /> Rebase</label>;
    case "push":
      return <label className="row check"><input type="checkbox" checked={s.allow_protected} onChange={(e) => set({ allow_protected: e.target.checked })} /> Allow pushing to protected branches</label>;
    case "pr":
      return (
        <>
          <input className="input mono" style={{ width: 120 }} value={s.base} onChange={(e) => set({ base: e.target.value })} title="Base branch" />
          <label className="row check"><input type="checkbox" checked={s.draft} onChange={(e) => set({ draft: e.target.checked })} /> Draft</label>
          <label className="row check"><input type="checkbox" checked={s.ai} onChange={(e) => set({ ai: e.target.checked })} /> AI description</label>
        </>
      );
    default:
      return <span className="dim" style={{ fontSize: 12 }}>{STEP_INFO[s.kind].hint}</span>;
  }
}

function Editor({ flow, onSave, onCancel }: { flow: Flow; onSave: (f: Flow) => void; onCancel: () => void }) {
  const [f, setF] = useState<Flow>(flow);
  const setStep = (i: number, p: Partial<FlowStep>) => setF({ ...f, steps: f.steps.map((s, j) => (j === i ? { ...s, ...p } : s)) });
  const move = (i: number, d: number) => {
    const steps = [...f.steps];
    [steps[i], steps[i + d]] = [steps[i + d], steps[i]];
    setF({ ...f, steps });
  };
  return (
    <div className="card flow-editor">
      <div className="row">
        <input className="input" style={{ fontWeight: 600, fontSize: 14 }} value={f.name} onChange={(e) => setF({ ...f, name: e.target.value })} />
        <button className="btn ghost sm icon" onClick={onCancel}><X size={14} /></button>
      </div>
      <input className="input" style={{ marginTop: 8 }} placeholder="What this flow is for" value={f.description} onChange={(e) => setF({ ...f, description: e.target.value })} />

      <div className="section-title" style={{ marginTop: 16 }}>When</div>
      <div className="row wrap">
        <select className="select" style={{ width: 260 }} value={f.trigger.kind} onChange={(e) => setF({ ...f, trigger: { ...f.trigger, kind: e.target.value as Flow["trigger"]["kind"] } })}>
          <option value="manual">Manually</option>
          <option value="after_turn">After each agent turn that changes files</option>
          <option value="interval">On an interval</option>
          <option value="on_change">When changes stop moving</option>
        </select>
        {f.trigger.kind === "interval" && <><input className="input" type="number" min={1} style={{ width: 80 }} value={f.trigger.minutes} onChange={(e) => setF({ ...f, trigger: { ...f.trigger, minutes: Math.max(1, +e.target.value) } })} /><span className="dim">minutes</span></>}
        {f.trigger.kind === "on_change" && <><input className="input" type="number" min={1} style={{ width: 80 }} value={Math.round(f.trigger.idle_secs / 60)} onChange={(e) => setF({ ...f, trigger: { ...f.trigger, idle_secs: Math.max(1, +e.target.value) * 60 } })} /><span className="dim">minutes idle</span></>}
      </div>
      {f.trigger.kind !== "manual" && <p className="dim" style={{ fontSize: 12, margin: "6px 0 0" }}>Runs only while Autopilot is on.</p>}

      <div className="section-title" style={{ marginTop: 16 }}>Steps</div>
      <div className="flow-steps-edit">
        {f.steps.map((s, i) => (
          <div key={i} className="step-row">
            <span className="step-num">{i + 1}</span>
            <select className="select" style={{ width: 140 }} value={s.kind} onChange={(e) => setStep(i, { kind: e.target.value as FlowStep["kind"] })}>
              {Object.entries(STEP_INFO).map(([k, v]) => <option key={k} value={k}>{v.label}</option>)}
            </select>
            <div className="row grow wrap"><StepFields s={s} set={(p) => setStep(i, p)} /></div>
            <button className="btn ghost sm icon" disabled={i === 0} onClick={() => move(i, -1)}><ArrowUp size={13} /></button>
            <button className="btn ghost sm icon" disabled={i === f.steps.length - 1} onClick={() => move(i, 1)}><ArrowDown size={13} /></button>
            <button className="btn ghost sm icon" onClick={() => setF({ ...f, steps: f.steps.filter((_, j) => j !== i) })}><Trash2 size={13} /></button>
          </div>
        ))}
        {!f.steps.length && <div className="dim" style={{ padding: "8px 0" }}>No steps yet.</div>}
      </div>
      <div className="row wrap" style={{ gap: 5, marginTop: 8 }}>
        {Object.entries(STEP_INFO).map(([k, v]) => (
          <button key={k} className="btn sm" title={v.hint} onClick={() => setF({ ...f, steps: [...f.steps, { ...DEFAULT_STEP, kind: k as FlowStep["kind"] }] })}><Plus size={12} /> {v.label}</button>
        ))}
      </div>
      <div className="row" style={{ marginTop: 16, justifyContent: "flex-end" }}>
        <button className="btn" onClick={onCancel}>Cancel</button>
        <button className="btn primary" disabled={!f.name.trim() || !f.steps.length} onClick={() => onSave(f)}><Save size={14} /> Save flow</button>
      </div>
    </div>
  );
}

export function GitFlows({ autopilot }: { autopilot: boolean }) {
  const { notify, gitLog } = useStore(useShallow((s) => ({ notify: s.notify, gitLog: s.gitLog })));
  const [flows, setFlows] = useState<Flow[]>([]);
  const [presets, setPresets] = useState<Flow[]>([]);
  const [editing, setEditing] = useState<Flow | null>(null);
  const [idea, setIdea] = useState("");
  const [drafting, setDrafting] = useState(false);

  useEffect(() => { api.gitFlows().then(setFlows); api.gitPresets().then(setPresets); }, []);
  const persist = async (next: Flow[]) => {
    setFlows(next);
    try { await api.gitSaveFlows(next); } catch (e) { notify(String(e), "err"); }
  };

  // Last outcome per flow, from the activity log.
  const lastRun = (name: string) => [...gitLog].reverse().find((e) => e.flow === name && e.step === "flow" && e.status !== "start");
  const running = (name: string) => {
    const starts = gitLog.filter((e) => e.flow === name && e.step === "flow");
    return starts.length > 0 && starts[starts.length - 1].status === "start";
  };

  const draft = async () => {
    setDrafting(true);
    try { setEditing(await api.gitDraftFlow(idea)); setIdea(""); } catch (e) { notify(String(e), "err"); } finally { setDrafting(false); }
  };

  const missingPresets = presets.filter((p) => !flows.some((f) => f.id === p.id));

  return (
    <div>
      <div className="card" style={{ marginBottom: 14 }}>
        <div className="row">
          <Wand2 size={15} color="var(--accent)" />
          <input className="input" style={{ border: 0, background: "none" }} placeholder='Describe a flow, e.g. "every 30 minutes commit my work on a branch, run npm test, push and open a draft PR"'
            value={idea} onChange={(e) => setIdea(e.target.value)} onKeyDown={(e) => e.key === "Enter" && idea.trim() && draft()} />
          <button className="btn primary sm" disabled={!idea.trim() || drafting} onClick={draft}>{drafting ? <Loader2 size={13} className="spin" /> : <Wand2 size={13} />} Build flow</button>
          <button className="btn sm" onClick={() => setEditing({ id: `f${Date.now().toString(36)}`, name: "New flow", description: "", enabled: false, trigger: { kind: "manual", minutes: 30, idle_secs: 300 }, steps: [] })}><Plus size={13} /> Blank</button>
        </div>
      </div>

      {editing && (
        <Editor flow={editing} onCancel={() => setEditing(null)} onSave={(f) => {
          persist(flows.some((x) => x.id === f.id) ? flows.map((x) => (x.id === f.id ? f : x)) : [...flows, f]);
          setEditing(null);
          notify(`Flow "${f.name}" saved`);
        }} />
      )}

      {!autopilot && flows.some((f) => f.enabled && f.trigger.kind !== "manual") && (
        <div className="banner info"><span className="muted" style={{ fontSize: 12.5 }}>Some enabled flows run automatically, but <b style={{ color: "var(--text)" }}>Autopilot is off</b>. Turn it on at the top to let them run.</span></div>
      )}

      <div className="flow-list">
        {flows.map((f) => {
          const last = lastRun(f.name);
          const busy = running(f.name);
          return (
            <div key={f.id} className={`card flow${f.enabled ? " on" : ""}`}>
              <div className="row">
                <div className={`switch${f.enabled ? " on" : ""}`} title={f.enabled ? "Enabled" : "Disabled"} onClick={() => persist(flows.map((x) => (x.id === f.id ? { ...x, enabled: !x.enabled } : x)))} />
                <h3 className="grow" style={{ margin: 0 }}>{f.name}</h3>
                <span className="chip">{triggerLabel(f)}</span>
                <button className="btn sm" disabled={busy} onClick={async () => { try { await api.gitRunFlow(f.id); } catch (e) { notify(String(e), "err"); } }}>{busy ? <Loader2 size={13} className="spin" /> : <Play size={13} />} Run</button>
                <button className="btn ghost sm icon" onClick={() => setEditing(f)}><Pencil size={13} /></button>
                <button className="btn ghost sm icon" onClick={() => persist(flows.filter((x) => x.id !== f.id))}><Trash2 size={13} /></button>
              </div>
              {f.description && <p className="muted" style={{ fontSize: 12.5, margin: "6px 0 0" }}>{f.description}</p>}
              <div className="flow-steps">
                {f.steps.map((s, i) => (
                  <span key={i} className="row" style={{ gap: 4 }}>
                    {i > 0 && <ArrowRight size={11} className="dim" />}
                    <span className="chip" title={s.kind === "check" ? s.command : STEP_INFO[s.kind]?.hint}>{STEP_INFO[s.kind]?.label ?? s.kind}{s.kind === "check" && s.command ? `: ${s.command}` : ""}</span>
                  </span>
                ))}
              </div>
              {last && (
                <div className={`flow-last ${last.status}`}>
                  Last run {new Date(last.at).toLocaleTimeString()} · {last.status === "done" ? "completed" : last.status === "err" ? last.detail || "failed" : last.detail || last.status}
                </div>
              )}
            </div>
          );
        })}
        {!flows.length && <div className="empty">No flows yet. Describe one above or add a preset.</div>}
      </div>

      {missingPresets.length > 0 && (
        <>
          <div className="section-title" style={{ marginTop: 20 }}>Presets</div>
          <div className="grid c3">
            {missingPresets.map((p) => (
              <div key={p.id} className="card">
                <h3>{p.name}</h3>
                <p className="muted" style={{ fontSize: 12, margin: "4px 0 10px" }}>{p.description}</p>
                <button className="btn sm" onClick={() => persist([...flows, p])}><Plus size={13} /> Add</button>
              </div>
            ))}
          </div>
        </>
      )}
    </div>
  );
}
