import { useEffect, useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { AlertTriangle, Check, ChevronDown, ChevronRight, FolderOpen, GitBranch, Github, KeyRound, Link2, Loader2, ShieldAlert, X } from "lucide-react";
import { api, RepoInfo, SetupReq } from "../api";
import { useStore } from "../store";
import { useShallow } from "zustand/react/shallow";

const STACK_LABEL: Record<string, string> = {
  node: "Node.js", rust: "Rust", python: "Python", go: "Go", java: "Java", dotnet: ".NET", swift: "Swift", flutter: "Flutter",
};

/** Live progress of the latest "Repository setup" run. */
function SetupProgress({ since }: { since: number }) {
  const log = useStore((s) => s.gitLog);
  const entries = log.filter((e) => e.flow === "Repository setup" && Date.parse(e.at) >= since - 1000);
  const steps = new Map<string, { status: string; detail: string }>();
  for (const e of entries) if (e.step !== "flow") steps.set(e.step, { status: e.status, detail: e.detail });
  if (!steps.size) return null;
  return (
    <div className="setup-progress">
      {[...steps].map(([step, s]) => (
        <div key={step} className={`setup-step ${s.status}`}>
          {s.status === "running" ? <Loader2 size={13} className="spin" /> : s.status === "err" ? <X size={13} /> : <Check size={13} />}
          <b>{step}</b>
          <span>{s.detail}</span>
        </div>
      ))}
    </div>
  );
}

/**
 * Guided repository setup. `mode = "init"` for folders without git, `"connect"` to add a remote
 * (and push) to an existing repository.
 */
export function GitSetup({ info, mode, onDone, onCancel }: { info: RepoInfo; mode: "init" | "connect"; onDone: () => void; onCancel?: () => void }) {
  const { config, setConfig, notify } = useStore(useShallow((s) => ({ config: s.config, setConfig: s.setConfig, notify: s.notify })));
  const init = mode === "init";
  const [req, setReq] = useState<SetupReq>({
    init, branch: "main", gitignore: init, stacks: info.stacks, extra_ignore: [],
    user_name: "", user_email: "", initial_commit: init, message: "Initial commit",
    remote: info.gh_user ? "github" : "none", url: "", gh_name: info.folder, gh_private: true, gh_description: "", push: true,
  });
  const [preview, setPreview] = useState("");
  const [showPreview, setShowPreview] = useState(false);
  const [busy, setBusy] = useState(false);
  const [since, setSince] = useState(0);
  const up = (p: Partial<SetupReq>) => setReq({ ...req, ...p });
  const needIdentity = !info.user_name || !info.user_email;

  useEffect(() => { api.gitGitignore(req.stacks).then(setPreview).catch(() => {}); }, [req.stacks.join(",")]);

  // Secrets the templates don't cover; offer to ignore them explicitly.
  const uncovered = useMemo(
    () => info.sensitive.filter((p) => { const n = p.split("/").pop()!.toLowerCase(); return !(n === ".env" || n.startsWith(".env.") || n.endsWith(".pem") || n.endsWith(".key")); }),
    [info.sensitive],
  );
  useEffect(() => { up({ extra_ignore: uncovered }); }, [uncovered.join(",")]);

  const pickFolder = async () => {
    const dir = await open({ directory: true, title: "Choose project folder" });
    if (typeof dir === "string") { setConfig(await api.setWorkspace(dir)); onDone(); }
  };

  if (info.is_home) {
    return (
      <div className="card setup">
        <div className="row"><AlertTriangle size={18} color="var(--warn)" /><h3 className="grow" style={{ margin: 0 }}>Your home folder is the working folder</h3></div>
        <p className="muted">Cognix won't create a repository here: it would track every file you own. Choose the project folder you want to work on.</p>
        <button className="btn primary" onClick={pickFolder}><FolderOpen size={14} /> Choose project folder</button>
      </div>
    );
  }

  const run = async () => {
    setBusy(true);
    setSince(Date.now());
    try {
      await api.gitSetup({ ...req, user_name: needIdentity ? req.user_name : "", user_email: needIdentity ? req.user_email : "" });
      notify(init ? "Repository ready" : "Remote connected");
      onDone();
    } catch (e) { notify(String(e), "err"); } finally { setBusy(false); }
  };

  const remoteOk = req.remote === "none" || (req.remote === "url" ? !!req.url.trim() : !!req.gh_name.trim());
  const identityOk = !needIdentity || !req.initial_commit || (req.user_name.trim() && req.user_email.trim());

  return (
    <div className="card setup">
      <div className="row" style={{ marginBottom: 4 }}>
        <GitBranch size={18} color="var(--accent)" />
        <h3 className="grow" style={{ margin: 0, fontSize: 15 }}>{init ? `"${info.folder}" isn't a git repository yet` : "Connect a remote"}</h3>
        {onCancel && <button className="btn ghost sm" onClick={onCancel}>Cancel</button>}
      </div>
      <p className="muted" style={{ marginTop: 4 }}>
        {init
          ? `Set it up in one step: Cognix found ${info.file_count.toLocaleString()} files${info.stacks.length ? ` in a ${info.stacks.map((s) => STACK_LABEL[s] ?? s).join(" + ")} project` : ""}.`
          : "This repository has no remote, so nothing is backed up and flows can't push or open pull requests."}
      </p>

      {init && (info.sensitive.length > 0 || info.large.length > 0) && (
        <div className="banner" style={{ marginTop: 12 }}>
          <ShieldAlert size={16} color="var(--warn)" />
          <div className="grow">
            {info.sensitive.length > 0 && (
              <>
                <b>Possible secrets found</b>
                <div className="muted" style={{ fontSize: 12.5 }}>These will be kept out of the first commit by <code className="mono">.gitignore</code>:</div>
                <div className="row wrap" style={{ gap: 5, margin: "6px 0 8px" }}>{info.sensitive.map((p) => <span key={p} className="chip rose"><KeyRound size={10} /> {p}</span>)}</div>
              </>
            )}
            {info.large.length > 0 && (
              <>
                <b>Large files (over 50 MB)</b>
                <div className="muted" style={{ fontSize: 12.5 }}>GitHub rejects files over 100 MB. Consider ignoring them or using Git LFS: {info.large.join(", ")}</div>
              </>
            )}
          </div>
        </div>
      )}

      <div className="setup-grid">
        {init && (
          <section>
            <div className="section-title">Repository</div>
            <div className="field"><label className="label">Default branch</label><input className="input mono" value={req.branch} onChange={(e) => up({ branch: e.target.value })} /></div>
            <label className="row check"><input type="checkbox" checked={req.gitignore} onChange={(e) => up({ gitignore: e.target.checked })} /> {info.has_gitignore ? "Add missing rules to .gitignore" : "Create a .gitignore"}</label>
            {req.gitignore && (
              <>
                <div className="row wrap" style={{ gap: 5, margin: "8px 0" }}>
                  {Object.keys(STACK_LABEL).map((s) => (
                    <button key={s} className={`chip toggle${req.stacks.includes(s) ? " amber" : ""}`}
                      onClick={() => up({ stacks: req.stacks.includes(s) ? req.stacks.filter((x) => x !== s) : [...req.stacks, s] })}>
                      {STACK_LABEL[s]}
                    </button>
                  ))}
                </div>
                <button className="btn ghost sm" onClick={() => setShowPreview(!showPreview)}>{showPreview ? <ChevronDown size={13} /> : <ChevronRight size={13} />} Preview</button>
                {showPreview && <pre className="console" style={{ maxHeight: 200 }}>{preview}{req.extra_ignore.length ? `\n# Detected secrets\n${req.extra_ignore.map((p) => "/" + p).join("\n")}` : ""}</pre>}
              </>
            )}
            <label className="row check" style={{ marginTop: 10 }}><input type="checkbox" checked={req.initial_commit} onChange={(e) => up({ initial_commit: e.target.checked })} /> Make the first commit</label>
            {req.initial_commit && <input className="input" style={{ marginTop: 6 }} value={req.message} onChange={(e) => up({ message: e.target.value })} />}
          </section>
        )}

        {init && needIdentity && (
          <section>
            <div className="section-title">Your identity</div>
            <p className="dim" style={{ fontSize: 12, marginTop: 0 }}>Git has no author configured on this machine. It is saved for this repository only.</p>
            <div className="field"><label className="label">Name</label><input className="input" value={req.user_name} onChange={(e) => up({ user_name: e.target.value })} /></div>
            <div className="field"><label className="label">Email</label><input className="input" value={req.user_email} onChange={(e) => up({ user_email: e.target.value })} /></div>
          </section>
        )}

        <section>
          <div className="section-title">Remote</div>
          <div className="seg" style={{ marginBottom: 10 }}>
            <button className={req.remote === "github" ? "on" : ""} disabled={!info.gh_user} onClick={() => up({ remote: "github" })} title={info.gh_user ? "" : "Install the GitHub CLI and run `gh auth login`"}><Github size={13} /> New on GitHub</button>
            <button className={req.remote === "url" ? "on" : ""} onClick={() => up({ remote: "url" })}><Link2 size={13} /> Existing URL</button>
            {init && <button className={req.remote === "none" ? "on" : ""} onClick={() => up({ remote: "none" })}>Later</button>}
          </div>
          {req.remote === "github" && (
            <>
              <div className="field">
                <label className="label">Repository name {info.gh_user && <span className="dim">· github.com/{info.gh_user}/</span>}</label>
                <input className="input mono" value={req.gh_name} onChange={(e) => up({ gh_name: e.target.value })} />
              </div>
              <div className="field"><label className="label">Description (optional)</label><input className="input" value={req.gh_description} onChange={(e) => up({ gh_description: e.target.value })} /></div>
              <div className="seg" style={{ marginBottom: 10 }}>
                <button className={req.gh_private ? "on" : ""} onClick={() => up({ gh_private: true })}>Private</button>
                <button className={!req.gh_private ? "on" : ""} onClick={() => up({ gh_private: false })}>Public</button>
              </div>
            </>
          )}
          {req.remote === "url" && (
            <div className="field"><label className="label">Remote URL (origin)</label><input className="input mono" placeholder="git@github.com:you/project.git" value={req.url} onChange={(e) => up({ url: e.target.value })} /></div>
          )}
          {req.remote !== "none" && <label className="row check"><input type="checkbox" checked={req.push} onChange={(e) => up({ push: e.target.checked })} /> Push after connecting</label>}
          {!info.gh && req.remote !== "url" && <p className="dim" style={{ fontSize: 12 }}>To create repositories from here, install the <a href="https://cli.github.com" target="_blank" rel="noreferrer">GitHub CLI</a> and run <code className="mono">gh auth login</code>.</p>}
          {info.gh && !info.gh_user && <p className="dim" style={{ fontSize: 12 }}>GitHub CLI found but not signed in: run <code className="mono">gh auth login</code>.</p>}
        </section>
      </div>

      <div className="row" style={{ marginTop: 16 }}>
        <button className="btn primary" disabled={busy || !remoteOk || !identityOk || (init && !req.branch.trim())} onClick={run}>
          {busy ? <Loader2 size={14} className="spin" /> : <GitBranch size={14} />} {init ? "Set up repository" : "Connect"}
        </button>
        {!identityOk && <span className="dim" style={{ fontSize: 12 }}>Add your name and email to commit.</span>}
        {init && config?.workspace && <span className="dim mono grow" style={{ textAlign: "right", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{config.workspace}</span>}
      </div>
      {since > 0 && <SetupProgress since={since} />}
    </div>
  );
}
