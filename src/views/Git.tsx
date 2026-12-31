import { useCallback, useEffect, useMemo, useState } from "react";
import {
  ArrowDown, ArrowUp, Bot, Check, CircleDot, GitBranch, GitCommitHorizontal, History, Link2, ListChecks, Loader2, Minus,
  Plus, Radar, RefreshCw, Wand2, Workflow, X,
} from "lucide-react";
import { api, GitBranch as Branch, GitCommit, GitFile, GitStatus, RepoInfo } from "../api";
import { useStore } from "../store";
import { useShallow } from "zustand/react/shallow";
import { Diff } from "../components/AgentStream";
import { GitSetup } from "./GitSetup";
import { GitFlows } from "./GitFlows";
import { GitSync } from "./GitSync";

const LETTER: Record<string, { label: string; cls: string }> = {
  M: { label: "M", cls: "mod" }, A: { label: "A", cls: "add" }, D: { label: "D", cls: "del" }, R: { label: "R", cls: "ren" },
  C: { label: "C", cls: "ren" }, U: { label: "!", cls: "del" }, "?": { label: "U", cls: "add" }, T: { label: "T", cls: "mod" },
};

// Repository status is shared: every chip, banner and view reads one poller instead of each running git.
const gitShared = { st: null as GitStatus | null, subs: new Set<(s: GitStatus | null) => void>(), timer: 0, every: 0, inflight: false, workspace: "" };

function gitRefresh() {
  if (gitShared.inflight) return;
  gitShared.inflight = true;
  api.gitStatus().then((s) => s, () => null).then((s) => {
    gitShared.inflight = false;
    gitShared.st = s;
    gitShared.subs.forEach((f) => f(s));
  });
}

/** Repository status for the current workspace. The fastest interval any mounted user asks for wins. */
export function useGitStatus(every = 8000) {
  const workspace = useStore((s) => s.config?.workspace ?? "");
  const logLen = useStore((s) => s.gitLog.length);
  const [st, setSt] = useState<GitStatus | null>(gitShared.st);
  useEffect(() => {
    gitShared.subs.add(setSt);
    if (!gitShared.timer || every < gitShared.every) {
      clearInterval(gitShared.timer);
      gitShared.every = every;
      gitShared.timer = window.setInterval(() => { if (!document.hidden) gitRefresh(); }, every);
    }
    return () => {
      gitShared.subs.delete(setSt);
      if (!gitShared.subs.size) { clearInterval(gitShared.timer); gitShared.timer = 0; gitShared.every = 0; }
    };
  }, [every]);
  useEffect(() => {
    if (workspace !== gitShared.workspace) { gitShared.workspace = workspace; gitShared.st = null; }
    gitRefresh();
  }, [workspace, logLen]);
  const refresh = useCallback(() => gitRefresh(), []);
  return { st, refresh };
}

/** Compact repo indicator for the chat top bar; offers setup when the folder has no repository. */
export function GitChip() {
  const { st } = useGitStatus(10000);
  const setView = useStore((s) => s.setView);
  const autopilot = useStore((s) => s.config?.git_autopilot);
  if (!st) return null;
  if (!st.repo) {
    return <button className="chip git-chip warn" onClick={() => setView("git")} title="This folder has no git repository"><GitBranch size={11} /> No repository · set up</button>;
  }
  const n = st.files.length;
  return (
    <button className="chip git-chip" onClick={() => setView("git")} title={`${st.branch}${n ? ` · ${n} changed files` : " · clean"}${autopilot ? " · autopilot on" : ""}`}>
      <GitBranch size={11} /> {st.branch}
      {n > 0 && <span className="git-dirty">●{n}</span>}
      {st.ahead > 0 && <span>↑{st.ahead}</span>}
      {st.behind > 0 && <span>↓{st.behind}</span>}
      {autopilot && <Bot size={11} color="var(--accent)" />}
    </button>
  );
}

function FileRow({ f, staged, active, onOpen, onToggle }: { f: GitFile; staged: boolean; active: boolean; onOpen: () => void; onToggle: () => void }) {
  const code = f.conflict ? "U" : staged ? f.x : f.untracked ? "?" : f.y;
  const l = LETTER[code] ?? { label: code, cls: "mod" };
  const name = f.path.split("/").pop();
  const dir = f.path.slice(0, f.path.length - (name?.length ?? 0));
  return (
    <div className={`git-file${active ? " on" : ""}`} onClick={onOpen}>
      <span className={`git-letter ${l.cls}`}>{l.label}</span>
      <span className="git-path"><b>{name}</b> <span className="dim">{dir}</span></span>
      <button className="btn ghost sm icon" title={staged ? "Unstage" : "Stage"} onClick={(e) => { e.stopPropagation(); onToggle(); }}>
        {staged ? <Minus size={13} /> : <Plus size={13} />}
      </button>
    </div>
  );
}

function Changes({ st, refresh }: { st: GitStatus; refresh: () => void }) {
  const notify = useStore((s) => s.notify);
  const [sel, setSel] = useState<{ path: string; staged: boolean; untracked: boolean } | null>(null);
  const [diff, setDiff] = useState("");
  const [subject, setSubject] = useState("");
  const [body, setBody] = useState("");
  const [genBusy, setGenBusy] = useState(false);
  const [commitBusy, setCommitBusy] = useState(false);
  const staged = st.files.filter((f) => f.staged);
  const unstaged = st.files.filter((f) => f.unstaged);

  useEffect(() => {
    if (!sel) { setDiff(""); return; }
    api.gitDiff(sel.path, sel.staged, sel.untracked).then(setDiff).catch((e) => setDiff(String(e)));
  }, [sel, st]);

  const act = async (f: () => Promise<unknown>) => { try { await f(); } catch (e) { notify(String(e), "err"); } refresh(); };

  const generate = async () => {
    setGenBusy(true);
    try { const [s, b] = await api.gitCommitMessage(); setSubject(s); setBody(b); } catch (e) { notify(String(e), "err"); } finally { setGenBusy(false); }
  };

  const commit = async () => {
    setCommitBusy(true);
    try {
      if (!staged.length) await api.gitStage([]);
      const h = await api.gitCommit(subject, body);
      notify(`Committed ${h}`);
      setSubject(""); setBody(""); setSel(null);
    } catch (e) { notify(String(e), "err"); } finally { setCommitBusy(false); refresh(); }
  };

  return (
    <div className="split">
      <div className="card git-side">
        <div className="git-group">
          <div className="row"><span className="section-title grow" style={{ margin: 0 }}>Staged · {staged.length}</span>
            {staged.length > 0 && <button className="btn ghost sm" onClick={() => act(() => api.gitUnstage([]))}>Unstage all</button>}</div>
          {staged.map((f) => <FileRow key={"s" + f.path} f={f} staged active={sel?.path === f.path && sel.staged} onOpen={() => setSel({ path: f.path, staged: true, untracked: false })} onToggle={() => act(() => api.gitUnstage([f.path]))} />)}
        </div>
        <div className="git-group">
          <div className="row"><span className="section-title grow" style={{ margin: 0 }}>Changes · {unstaged.length}</span>
            {unstaged.length > 0 && <button className="btn ghost sm" onClick={() => act(() => api.gitStage([]))}>Stage all</button>}</div>
          {unstaged.map((f) => <FileRow key={"u" + f.path} f={f} staged={false} active={sel?.path === f.path && !sel.staged} onOpen={() => setSel({ path: f.path, staged: false, untracked: f.untracked })} onToggle={() => act(() => api.gitStage([f.path]))} />)}
          {!st.files.length && <div className="empty" style={{ padding: 20 }}><Check size={16} /><br />Working tree clean</div>}
        </div>
        <div className="commit-box">
          <div className="row">
            <input className="input" placeholder="Commit message" value={subject} onChange={(e) => setSubject(e.target.value)} onKeyDown={(e) => e.key === "Enter" && (e.metaKey || e.ctrlKey) && subject && commit()} />
            <button className="btn sm icon" title="Write it with the local model" disabled={genBusy || !st.files.length} onClick={generate}>{genBusy ? <Loader2 size={13} className="spin" /> : <Wand2 size={13} />}</button>
          </div>
          <textarea className="textarea" style={{ minHeight: 54, marginTop: 6, fontFamily: "var(--sans)" }} placeholder="Details (optional)" value={body} onChange={(e) => setBody(e.target.value)} />
          <button className="btn primary wide" style={{ marginTop: 6 }} disabled={!subject.trim() || !st.files.length || commitBusy} onClick={commit}>
            {commitBusy ? <Loader2 size={14} className="spin" /> : <GitCommitHorizontal size={14} />} {staged.length ? `Commit ${staged.length} staged` : "Commit all changes"}
          </button>
        </div>
      </div>
      <div className="card git-diff">
        {sel ? (<><div className="mono dim" style={{ marginBottom: 8 }}>{sel.path}{sel.staged ? " · staged" : ""}</div><Diff text={diff || "(no textual changes)"} /></>)
          : <div className="empty">Select a file to see its changes.</div>}
      </div>
    </div>
  );
}

function HistoryTab({ st }: { st: GitStatus }) {
  const [commits, setCommits] = useState<GitCommit[]>([]);
  const [sel, setSel] = useState<string | null>(null);
  const [text, setText] = useState("");
  useEffect(() => { api.gitLog(200).then(setCommits).catch(() => setCommits([])); }, [st.branch, st.ahead, st.behind]);
  useEffect(() => { if (sel) api.gitShow(sel).then(setText).catch((e) => setText(String(e))); }, [sel]);
  return (
    <div className="split">
      <div className="card git-side" style={{ padding: 6 }}>
        {commits.map((c) => (
          <div key={c.hash} className={`git-commit${sel === c.hash ? " on" : ""}`} onClick={() => setSel(c.hash)}>
            <div className="row" style={{ gap: 6 }}>
              <span className="mono" style={{ color: "var(--accent)" }}>{c.short}</span>
              <b className="grow" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", fontWeight: 500 }}>{c.subject}</b>
            </div>
            <div className="row wrap" style={{ gap: 4, marginTop: 3 }}>
              {c.refs.map((r) => <span key={r} className={`chip${r.startsWith("HEAD") ? " amber" : r.includes("/") ? " cyan" : ""}`} style={{ height: 16, fontSize: 10 }}>{r.replace("HEAD -> ", "")}</span>)}
              <span className="dim" style={{ fontSize: 11 }}>{c.author} · {c.when}</span>
            </div>
          </div>
        ))}
        {!commits.length && <div className="empty">No commits yet.</div>}
      </div>
      <div className="card git-diff">{sel ? <Diff text={text} /> : <div className="empty">Select a commit to see what changed.</div>}</div>
    </div>
  );
}

function Activity() {
  const log = useStore((s) => s.gitLog);
  const runs = useMemo(() => {
    const m = new Map<string, typeof log>();
    for (const e of log) m.set(e.run_id, [...(m.get(e.run_id) ?? []), e]);
    return [...m.values()].reverse();
  }, [log]);
  if (!runs.length) return <div className="empty">Flow runs and repository setup appear here, including everything Autopilot does.</div>;
  return (
    <div className="flow-list">
      {runs.map((r) => {
        const start = r.find((e) => e.status === "start");
        const end = [...r].reverse().find((e) => e.step === "flow" && e.status !== "start");
        const steps = new Map<string, (typeof r)[number]>();
        for (const e of r) if (e.step !== "flow") steps.set(e.step, e);
        return (
          <div key={r[0].run_id} className="card">
            <div className="row">
              {end ? end.status === "done" ? <Check size={14} color="var(--ok)" /> : <X size={14} color="var(--err)" /> : <Loader2 size={14} className="spin" />}
              <b className="grow">{r[0].flow}</b>
              <span className="dim" style={{ fontSize: 11.5 }}>{start?.detail ? `${start.detail} · ` : ""}{new Date(r[0].at).toLocaleString()}</span>
            </div>
            <div className="activity-steps">
              {[...steps.values()].map((e) => (
                <div key={e.step} className={`setup-step ${e.status}`}>
                  {e.status === "running" ? <Loader2 size={12} className="spin" /> : e.status === "err" ? <X size={12} /> : e.status === "skip" ? <Minus size={12} /> : <Check size={12} />}
                  <b>{e.step}</b><span>{e.detail}</span>
                </div>
              ))}
              {end?.status === "err" && end.detail && !steps.size && <div className="setup-step err"><X size={12} /><span>{end.detail}</span></div>}
              {end?.status === "skip" && <div className="setup-step skip"><Minus size={12} /><span>{end.detail}</span></div>}
            </div>
          </div>
        );
      })}
    </div>
  );
}

function BranchPicker({ st, refresh }: { st: GitStatus; refresh: () => void }) {
  const notify = useStore((s) => s.notify);
  const [open, setOpen] = useState(false);
  const [branches, setBranches] = useState<Branch[]>([]);
  const [name, setName] = useState("");
  useEffect(() => { if (open) api.gitBranches().then(setBranches).catch(() => {}); }, [open]);
  const go = async (b: string, create: boolean) => {
    try { await api.gitCheckout(b, create); notify(`On ${b}`); setOpen(false); setName(""); } catch (e) { notify(String(e), "err"); }
    refresh();
  };
  return (
    <div style={{ position: "relative" }}>
      <button className="btn sm" onClick={() => setOpen(!open)}><GitBranch size={13} /> {st.detached ? "detached HEAD" : st.branch || "(no branch)"}</button>
      {open && (
        <div className="menu">
          {branches.map((b) => (
            <div key={b.name} className={`menu-item${b.current ? " on" : ""}`} onClick={() => !b.current && go(b.name, false)}>
              {b.current ? <CircleDot size={12} color="var(--accent)" /> : <GitBranch size={12} />}<span className="grow">{b.name}</span>{b.upstream && <span className="dim mono">{b.upstream}</span>}
            </div>
          ))}
          <div className="row" style={{ padding: 6, borderTop: "1px solid var(--line)" }}>
            <input className="input mono" placeholder="new-branch" value={name} onChange={(e) => setName(e.target.value)} onKeyDown={(e) => e.key === "Enter" && name.trim() && go(name.trim(), true)} />
            <button className="btn sm" disabled={!name.trim()} onClick={() => go(name.trim(), true)}><Plus size={12} /> Create</button>
          </div>
        </div>
      )}
    </div>
  );
}

export function Git() {
  const { config, setConfig, notify } = useStore(useShallow((s) => ({ config: s.config, setConfig: s.setConfig, notify: s.notify })));
  const { st, refresh } = useGitStatus(5000);
  const [info, setInfo] = useState<RepoInfo | null>(null);
  const [tab, setTab] = useState<"changes" | "history" | "sync" | "flows" | "activity">("changes");
  const [connect, setConnect] = useState(false);
  const [sync, setSync] = useState<"" | "pull" | "push">("");
  const loadInfo = () => api.gitRepoInfo().then(setInfo).catch(() => setInfo(null));
  useEffect(() => { loadInfo(); }, [config?.workspace, st?.repo]);

  const autopilot = !!config?.git_autopilot;
  const toggleAutopilot = async () => {
    if (!config) return;
    setConfig(await api.saveConfig({ ...config, git_autopilot: !autopilot }));
    notify(autopilot ? "Autopilot off" : "Autopilot on: enabled flows now run on their own");
  };

  const doSync = async (kind: "pull" | "push") => {
    setSync(kind);
    try { await (kind === "pull" ? api.gitPull(true) : api.gitPush()); notify(kind === "pull" ? "Pulled" : "Pushed"); } catch (e) { notify(String(e), "err"); }
    finally { setSync(""); refresh(); }
  };

  const ready = info && st;
  const noRepo = info && !info.repo;

  return (
    <div className="page">
      <div className="page-inner">
        <div className="page-head">
          <div className="grow">
            <h1>Git</h1>
            <p>{st?.repo ? <span className="mono">{st.root}</span> : "See changes, commit with AI-written messages, and automate how git works with flows."}</p>
          </div>
          <div className={`autopilot${autopilot ? " on" : ""}`} onClick={toggleAutopilot} title="Run enabled flows automatically in this project">
            <Bot size={15} />
            <div><b>Autopilot</b><span>{autopilot ? "On" : "Off"}</span></div>
            <div className={`switch${autopilot ? " on" : ""}`} />
          </div>
        </div>

        {!ready && <div className="empty"><Loader2 size={16} className="spin" /></div>}

        {info && !info.git_installed && (
          <div className="banner"><GitBranch size={16} color="var(--warn)" /><div><b>Git is not installed</b><div className="muted">Install it from <a href="https://git-scm.com/downloads" target="_blank" rel="noreferrer">git-scm.com</a> (on macOS: <code className="mono">xcode-select --install</code>).</div></div></div>
        )}

        {noRepo && info.git_installed && <GitSetup info={info} mode="init" onDone={() => { loadInfo(); refresh(); }} />}

        {ready && st.repo && info.repo && (
          <>
            {info.inside_parent && (
              <div className="banner info"><Link2 size={15} color="var(--info)" /><span className="muted" style={{ fontSize: 12.5 }}>This folder is part of a larger repository at <code className="mono">{info.root}</code>. Commits and flows apply to that repository.</span></div>
            )}
            {st.busy && (
              <div className="banner"><GitBranch size={15} color="var(--warn)" /><span className="muted" style={{ fontSize: 12.5 }}>A <b style={{ color: "var(--text)" }}>{st.busy}</b> is in progress. Resolve it in your terminal; flows pause until it's done.</span></div>
            )}
            {!info.remotes.length && !connect && (
              <div className="banner info">
                <Link2 size={15} color="var(--info)" />
                <div className="grow"><b>No remote</b><div className="muted" style={{ fontSize: 12.5 }}>Your work isn't backed up anywhere, and flows can't push or open pull requests.</div></div>
                <button className="btn sm primary" onClick={() => setConnect(true)}>Connect remote</button>
              </div>
            )}
            {connect && <div style={{ marginBottom: 16 }}><GitSetup info={info} mode="connect" onCancel={() => setConnect(false)} onDone={() => { setConnect(false); loadInfo(); refresh(); }} /></div>}

            <div className="git-bar">
              <BranchPicker st={st} refresh={refresh} />
              {st.upstream ? <span className="dim mono">{st.upstream}</span> : info.remotes.length ? <span className="dim" style={{ fontSize: 12 }}>not pushed yet</span> : null}
              {info.remotes[0] && <span className="dim mono" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", maxWidth: 320 }}>{info.remotes[0].url}</span>}
              <div className="grow" />
              <button className="btn sm" disabled={!!sync || !st.upstream} onClick={() => doSync("pull")}>{sync === "pull" ? <Loader2 size={13} className="spin" /> : <ArrowDown size={13} />} Pull{st.behind ? ` ${st.behind}` : ""}</button>
              <button className="btn sm" disabled={!!sync || !info.remotes.length} onClick={() => doSync("push")}>{sync === "push" ? <Loader2 size={13} className="spin" /> : <ArrowUp size={13} />} Push{st.ahead ? ` ${st.ahead}` : ""}</button>
              <button className="btn ghost sm icon" onClick={() => { refresh(); loadInfo(); }} title="Refresh"><RefreshCw size={13} /></button>
            </div>

            <div className="tabs">
              <button className={tab === "changes" ? "on" : ""} onClick={() => setTab("changes")}><ListChecks size={13} /> Changes{st.files.length ? ` (${st.files.length})` : ""}</button>
              <button className={tab === "history" ? "on" : ""} onClick={() => setTab("history")}><History size={13} /> History</button>
              <button className={tab === "sync" ? "on" : ""} onClick={() => setTab("sync")}><Radar size={13} /> Sync{st.behind ? ` (${st.behind})` : ""}</button>
              <button className={tab === "flows" ? "on" : ""} onClick={() => setTab("flows")}><Workflow size={13} /> Flows</button>
              <button className={tab === "activity" ? "on" : ""} onClick={() => setTab("activity")}><Bot size={13} /> Activity</button>
            </div>
            {tab === "changes" && <Changes st={st} refresh={refresh} />}
            {tab === "history" && <HistoryTab st={st} />}
            {tab === "sync" && <GitSync behind={st.behind} upstream={st.upstream} />}
            {tab === "flows" && <GitFlows autopilot={autopilot} />}
            {tab === "activity" && <Activity />}
          </>
        )}
      </div>
    </div>
  );
}

/** Shown under the chat top bar when the working folder has no repository. Dismissed per folder. */
export function RepoPrompt() {
  const { st } = useGitStatus(10000);
  const workspace = useStore((s) => s.config?.workspace ?? "");
  const setView = useStore((s) => s.setView);
  const key = `cognix.repoPromptDismissed:${workspace}`;
  const [dismissed, setDismissed] = useState(false);
  useEffect(() => { try { setDismissed(localStorage.getItem(key) === "1"); } catch { setDismissed(false); } }, [key]);
  if (!st || st.repo || dismissed || !workspace) return null;
  return (
    <div className="repo-prompt">
      <GitBranch size={14} color="var(--accent)" />
      <span className="grow"><b>This project isn't a git repository.</b> <span className="muted">Set one up so changes are versioned, undoable and can run on Autopilot.</span></span>
      <button className="btn sm primary" onClick={() => setView("git")}>Set up git</button>
      <button className="btn ghost sm" onClick={() => { setDismissed(true); try { localStorage.setItem(key, "1"); } catch { /* storage unavailable */ } }}>Not now</button>
    </div>
  );
}
