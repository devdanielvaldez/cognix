import { useEffect, useMemo, useState } from "react";
import { BookOpen, Loader2, Plus, Save, Search, Trash2, Users, Wand2 } from "lucide-react";
import { AgentTemplate, api, Skill } from "../api";
import { useStore } from "../store";
import { Markdown } from "../components/Markdown";

const SOURCE: Record<string, { label: string; cls: string }> = {
  claude: { label: "Claude Code", cls: "violet" },
  plugin: { label: "Plugin", cls: "cyan" },
  cognix: { label: "Cognix", cls: "green" },
  project: { label: "Project", cls: "amber" },
};

function Creator({ onSaved }: { onSaved: () => void }) {
  const notify = useStore((s) => s.notify);
  const [idea, setIdea] = useState("");
  const [busy, setBusy] = useState(false);
  const [d, setD] = useState({ name: "", description: "", instructions: "" });
  const [scope, setScope] = useState("global");

  const draft = async () => {
    setBusy(true);
    try { setD(await api.draftSkill(idea)); } catch (e) { notify(String(e), "err"); } finally { setBusy(false); }
  };
  const save = async () => {
    try { const p = await api.createSkill(d.name, d.description, d.instructions, scope); notify(`Skill saved to ${p}`); onSaved(); }
    catch (e) { notify(String(e), "err"); }
  };

  return (
    <div className="card">
      <h3>New skill</h3>
      <p className="muted" style={{ fontSize: 12.5, marginTop: 0 }}>Describe the skill and a local model writes a Claude Code–compatible SKILL.md. Agents can also create skills on their own with the <code className="mono">create_skill</code> tool.</p>
      <div className="field">
        <textarea className="textarea" style={{ fontFamily: "var(--sans)", fontSize: 13.5 }} placeholder="E.g. review Rust PRs for unwraps, needless clones and errors without context" value={idea} onChange={(e) => setIdea(e.target.value)} />
      </div>
      <button className="btn primary" disabled={!idea.trim() || busy} onClick={draft}>{busy ? <Loader2 size={14} className="spin" /> : <Wand2 size={14} />} Draft with AI</button>
      {(d.name || d.instructions) && (
        <div style={{ marginTop: 18 }}>
          <div className="row">
            <div className="field grow"><label className="label">Name</label><input className="input mono" value={d.name} onChange={(e) => setD({ ...d, name: e.target.value })} /></div>
            <div className="field" style={{ width: 150 }}><label className="label">Scope</label>
              <select className="select" value={scope} onChange={(e) => setScope(e.target.value)}><option value="global">Global</option><option value="project">This project</option></select></div>
          </div>
          <div className="field"><label className="label">When to use it</label><input className="input" value={d.description} onChange={(e) => setD({ ...d, description: e.target.value })} /></div>
          <div className="field"><label className="label">Instructions (Markdown)</label><textarea className="textarea" style={{ minHeight: 260 }} value={d.instructions} onChange={(e) => setD({ ...d, instructions: e.target.value })} /></div>
          <button className="btn primary" disabled={!d.name} onClick={save}><Save size={14} /> Save skill</button>
        </div>
      )}
    </div>
  );
}

export function Skills() {
  const notify = useStore((s) => s.notify);
  const [tab, setTab] = useState<"skills" | "agents" | "new">("skills");
  const [skills, setSkills] = useState<Skill[]>([]);
  const [templates, setTemplates] = useState<AgentTemplate[]>([]);
  const [q, setQ] = useState("");
  const [src, setSrc] = useState("all");
  const [sel, setSel] = useState<string | null>(null);
  const [body, setBody] = useState("");

  const load = () => { api.skills().then(setSkills); api.templates().then(setTemplates); };
  useEffect(load, []);

  const list = useMemo(() => {
    const ql = q.toLowerCase();
    const items = tab === "agents" ? templates : skills;
    return items.filter((s) => (src === "all" || s.source === src) && (s.name.toLowerCase().includes(ql) || s.description.toLowerCase().includes(ql)));
  }, [skills, templates, q, src, tab]);

  const current = (tab === "agents" ? templates : skills).find((s) => s.path === sel);
  useEffect(() => {
    if (!current) return setBody("");
    if (tab === "agents") setBody((current as AgentTemplate).system);
    else api.readText(current.path).then((t) => setBody(t.replace(/^---[\s\S]*?---\n/, "")));
  }, [sel]);

  const counts = useMemo(() => skills.reduce<Record<string, number>>((m, s) => ({ ...m, [s.source]: (m[s.source] ?? 0) + 1 }), {}), [skills]);

  return (
    <div className="page">
      <div className="page-inner">
        <div className="page-head">
          <div className="grow">
            <h1>Skills & agents</h1>
            <p>Cognix reads your Claude Code skills (~/.claude/skills, plugins and the project's .claude/) plus its own. Agents see the ones relevant to each task.</p>
          </div>
          <div className="row">{Object.entries(counts).map(([k, n]) => <span key={k} className={`chip ${SOURCE[k]?.cls}`}>{SOURCE[k]?.label ?? k} · {n}</span>)}</div>
        </div>
        <div className="tabs">
          <button className={tab === "skills" ? "on" : ""} onClick={() => { setTab("skills"); setSel(null); }}><BookOpen size={13} /> Skills ({skills.length})</button>
          <button className={tab === "agents" ? "on" : ""} onClick={() => { setTab("agents"); setSel(null); }}><Users size={13} /> Agent templates ({templates.length})</button>
          <button className={tab === "new" ? "on" : ""} onClick={() => setTab("new")}><Plus size={13} /> Create</button>
        </div>

        {tab === "new" ? <Creator onSaved={() => { load(); setTab("skills"); }} /> : (
          <div className="split">
            <div className="card" style={{ padding: 10 }}>
              <div className="row" style={{ padding: 4, marginBottom: 6 }}>
                <Search size={14} className="dim" />
                <input className="input" style={{ border: 0, background: "none", padding: 4 }} placeholder="Search…" value={q} onChange={(e) => setQ(e.target.value)} />
                <select className="select" style={{ width: 120 }} value={src} onChange={(e) => setSrc(e.target.value)}>
                  <option value="all">All</option>
                  {Object.keys(SOURCE).map((k) => <option key={k} value={k}>{SOURCE[k].label}</option>)}
                </select>
              </div>
              {list.map((s) => (
                <div key={s.path} className={`skill-item${sel === s.path ? " on" : ""}`} onClick={() => setSel(s.path)}>
                  <b>{s.name}<span className={`chip ${SOURCE[s.source]?.cls}`} style={{ height: 18, fontSize: 10.5 }}>{SOURCE[s.source]?.label}</span></b>
                  <p>{s.description}</p>
                </div>
              ))}
              {!list.length && <div className="empty">Nothing here.</div>}
            </div>
            <div className="card">
              {current ? (
                <>
                  <div className="row" style={{ marginBottom: 6 }}>
                    <h3 className="grow" style={{ fontSize: 18 }}>{current.name}</h3>
                    {tab === "skills" && (current.source === "cognix" || current.path.includes("/.cognix/")) && (
                      <button className="btn sm danger" onClick={async () => { try { await api.deleteSkill(current.path); setSel(null); load(); } catch (e) { notify(String(e), "err"); } }}><Trash2 size={13} /> Delete</button>
                    )}
                  </div>
                  <p className="muted" style={{ marginTop: 0 }}>{current.description}</p>
                  <div className="mono dim" style={{ marginBottom: 14, wordBreak: "break-all" }}>{current.path}</div>
                  <Markdown text={body} />
                </>
              ) : <div className="empty">Select an item to see its contents.<br /><br />Use <code className="mono">/skill name task</code> in the chat to invoke one directly.</div>}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
