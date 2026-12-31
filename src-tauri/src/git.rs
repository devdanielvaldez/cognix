//! Git operations for the Git view and the autopilot, run through the `git` CLI in the workspace.

use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

/// GUI apps on macOS get a minimal PATH, so also look in the usual install locations.
pub fn which(name: &str) -> Option<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|v| std::env::split_paths(&v).collect()).unwrap_or_default();
    dirs.extend([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin"), home.join(".local/bin")]);
    dirs.into_iter().map(|d| d.join(name)).find(|c| c.is_file())
}

pub struct Out {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Out {
    /// stdout on success, otherwise an error carrying git's own message.
    pub fn check(self) -> Result<String> {
        if self.ok {
            Ok(self.stdout)
        } else {
            let msg = if self.stderr.trim().is_empty() { self.stdout } else { self.stderr };
            Err(anyhow!("{}", msg.trim()))
        }
    }
}

/// Run a program in `ws` without a TTY (so credential prompts fail fast instead of hanging).
pub async fn exec(ws: &Path, program: &str, args: &[&str], secs: u64) -> Result<Out> {
    let bin = which(program).ok_or_else(|| anyhow!("'{program}' not found on this system"))?;
    let child = tokio::process::Command::new(bin)
        .args(args)
        .current_dir(ws)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let o = tokio::time::timeout(Duration::from_secs(secs), child)
        .await
        .map_err(|_| anyhow!("{program} {} timed out after {secs}s", args.first().unwrap_or(&"")))??;
    Ok(Out {
        ok: o.status.success(),
        stdout: String::from_utf8_lossy(&o.stdout).to_string(),
        stderr: String::from_utf8_lossy(&o.stderr).to_string(),
    })
}

pub async fn git(ws: &Path, args: &[&str]) -> Result<String> {
    exec(ws, "git", args, 120).await?.check()
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct FileChange {
    pub path: String,
    pub orig: Option<String>,
    /// Index (staged) status letter, '.' when unchanged.
    pub x: String,
    /// Worktree status letter, '.' when unchanged.
    pub y: String,
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
    pub conflict: bool,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Status {
    pub repo: bool,
    pub root: String,
    pub branch: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub files: Vec<FileChange>,
    pub detached: bool,
    /// A merge, rebase or cherry-pick is in progress.
    pub busy: Option<String>,
}

impl Status {
    pub fn dirty(&self) -> bool {
        !self.files.is_empty()
    }
    pub fn has_staged(&self) -> bool {
        self.files.iter().any(|f| f.staged)
    }
    /// Cheap fingerprint of the working tree, used to detect "changes stopped moving".
    pub fn fingerprint(&self) -> String {
        self.files.iter().map(|f| format!("{}{}{}", f.x, f.y, f.path)).collect::<Vec<_>>().join("|")
    }
}

pub async fn status(ws: &Path) -> Result<Status> {
    let root = match exec(ws, "git", &["rev-parse", "--show-toplevel"], 20).await? {
        o if o.ok => o.stdout.trim().to_string(),
        _ => return Ok(Status::default()),
    };
    let raw = git(ws, &["status", "--porcelain=v2", "--branch", "-z"]).await?;
    let mut st = Status { repo: true, root: root.clone(), ..Default::default() };
    let mut recs = raw.split('\0').filter(|r| !r.is_empty());
    while let Some(r) = recs.next() {
        if let Some(h) = r.strip_prefix("# ") {
            let (k, v) = h.split_once(' ').unwrap_or((h, ""));
            match k {
                "branch.head" => {
                    st.detached = v == "(detached)";
                    st.branch = v.to_string();
                }
                "branch.upstream" => st.upstream = Some(v.to_string()),
                "branch.ab" => {
                    for p in v.split(' ') {
                        if let Some(n) = p.strip_prefix('+') {
                            st.ahead = n.parse().unwrap_or(0);
                        } else if let Some(n) = p.strip_prefix('-') {
                            st.behind = n.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let kind = r.chars().next().unwrap_or(' ');
        let f = match kind {
            '?' => FileChange { path: r[2..].into(), x: "?".into(), y: "?".into(), unstaged: true, untracked: true, ..Default::default() },
            '1' | '2' | 'u' => {
                let fields = if kind == '1' { 8 } else if kind == '2' { 9 } else { 10 };
                let parts: Vec<&str> = r.splitn(fields + 1, ' ').collect();
                let xy = parts.get(1).copied().unwrap_or("..");
                let path = parts.last().copied().unwrap_or("").to_string();
                let (x, y) = (xy[..1].to_string(), xy[1..2].to_string());
                FileChange {
                    orig: if kind == '2' { recs.next().map(String::from) } else { None },
                    staged: kind != 'u' && x != ".",
                    unstaged: kind == 'u' || y != ".",
                    conflict: kind == 'u',
                    path,
                    x,
                    y,
                    ..Default::default()
                }
            }
            _ => continue,
        };
        st.files.push(f);
    }
    let git_dir = PathBuf::from(git(ws, &["rev-parse", "--absolute-git-dir"]).await.unwrap_or_default().trim());
    st.busy = [("MERGE_HEAD", "merge"), ("rebase-merge", "rebase"), ("rebase-apply", "rebase"), ("CHERRY_PICK_HEAD", "cherry-pick")]
        .iter()
        .find(|(f, _)| git_dir.join(f).exists())
        .map(|(_, n)| n.to_string());
    Ok(st)
}

pub async fn diff(ws: &Path, path: &str, staged: bool, untracked: bool) -> Result<String> {
    if untracked {
        // `--no-index` exits 1 when files differ, which is the normal case here.
        let o = exec(ws, "git", &["diff", "--no-color", "--no-index", "--", "/dev/null", path], 30).await?;
        return Ok(o.stdout);
    }
    let mut args = vec!["diff", "--no-color"];
    if staged {
        args.push("--cached");
    }
    args.extend(["--", path]);
    git(ws, &args).await
}

#[derive(Serialize, Clone, Debug)]
pub struct Commit {
    pub hash: String,
    pub short: String,
    pub author: String,
    pub when: String,
    pub subject: String,
    pub refs: Vec<String>,
}

pub async fn log(ws: &Path, limit: usize) -> Result<Vec<Commit>> {
    let n = format!("-n{limit}");
    let out = match exec(ws, "git", &["log", &n, "--format=%H%x1f%h%x1f%an%x1f%ar%x1f%s%x1f%D%x1e"], 30).await? {
        o if o.ok => o.stdout,
        _ => return Ok(vec![]), // no commits yet
    };
    Ok(out
        .split('\x1e')
        .filter_map(|r| {
            let p: Vec<&str> = r.trim_start_matches('\n').split('\x1f').collect();
            (p.len() == 6).then(|| Commit {
                hash: p[0].into(),
                short: p[1].into(),
                author: p[2].into(),
                when: p[3].into(),
                subject: p[4].into(),
                refs: p[5].split(", ").filter(|s| !s.is_empty()).map(String::from).collect(),
            })
        })
        .collect())
}

pub async fn show(ws: &Path, hash: &str) -> Result<String> {
    git(ws, &["show", "--no-color", "--stat", "--patch", "--format=%H%n%an <%ae>%n%ad%n%n%B", hash]).await
}

#[derive(Serialize, Clone, Debug)]
pub struct Branch {
    pub name: String,
    pub current: bool,
    pub upstream: String,
}

pub async fn branches(ws: &Path) -> Result<Vec<Branch>> {
    let out = git(ws, &["branch", "--format=%(refname:short)%09%(HEAD)%09%(upstream:short)"]).await?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.split('\t').collect();
            (p.len() == 3).then(|| Branch { name: p[0].into(), current: p[1] == "*", upstream: p[2].into() })
        })
        .collect())
}

pub async fn stage(ws: &Path, paths: &[String]) -> Result<()> {
    if paths.is_empty() {
        git(ws, &["add", "-A"]).await?;
    } else {
        let mut a = vec!["add", "-A", "--"];
        a.extend(paths.iter().map(String::as_str));
        git(ws, &a).await?;
    }
    Ok(())
}

pub async fn unstage(ws: &Path, paths: &[String]) -> Result<()> {
    // `restore --staged` fails before the first commit; `rm --cached` covers that case.
    let has_head = exec(ws, "git", &["rev-parse", "--verify", "HEAD"], 10).await?.ok;
    let mut a: Vec<&str> = if has_head { vec!["restore", "--staged", "--"] } else { vec!["rm", "-r", "--cached", "-q", "--"] };
    if paths.is_empty() {
        a.push(".");
    } else {
        a.extend(paths.iter().map(String::as_str));
    }
    git(ws, &a).await?;
    Ok(())
}

pub async fn commit(ws: &Path, subject: &str, body: &str) -> Result<String> {
    if subject.trim().is_empty() {
        bail!("Commit message is empty");
    }
    let mut a = vec!["commit", "-m", subject.trim()];
    if !body.trim().is_empty() {
        a.extend(["-m", body.trim()]);
    }
    git(ws, &a).await?;
    Ok(git(ws, &["rev-parse", "--short", "HEAD"]).await?.trim().to_string())
}

pub async fn push(ws: &Path) -> Result<String> {
    let st = status(ws).await?;
    let o = if st.upstream.is_some() {
        exec(ws, "git", &["push"], 180).await?
    } else {
        exec(ws, "git", &["push", "-u", "origin", "HEAD"], 180).await?
    };
    // git prints push progress on stderr even on success.
    if o.ok { Ok(o.stderr.trim().to_string()) } else { o.check() }
}

pub async fn pull(ws: &Path, rebase: bool) -> Result<String> {
    let args: &[&str] = if rebase { &["pull", "--rebase", "--autostash"] } else { &["pull", "--ff-only"] };
    let o = exec(ws, "git", args, 180).await?;
    if o.ok { Ok(format!("{}{}", o.stdout, o.stderr).trim().to_string()) } else { o.check() }
}

pub async fn checkout(ws: &Path, branch: &str, create: bool) -> Result<()> {
    if create {
        git(ws, &["switch", "-c", branch]).await?;
    } else {
        git(ws, &["switch", branch]).await?;
    }
    Ok(())
}

pub async fn init(ws: &Path) -> Result<()> {
    git(ws, &["init", "-b", "main"]).await?;
    Ok(())
}

/// What a commit message should describe: the staged diff, or everything when nothing is staged.
pub async fn change_summary(ws: &Path, max: usize) -> Result<String> {
    let st = status(ws).await?;
    let staged = st.has_staged();
    let stat = git(ws, &if staged { vec!["diff", "--cached", "--stat"] } else { vec!["diff", "--stat"] }).await.unwrap_or_default();
    let patch = git(ws, &if staged { vec!["diff", "--cached", "--no-color"] } else { vec!["diff", "--no-color"] }).await.unwrap_or_default();
    let untracked: Vec<&str> = if staged { vec![] } else { st.files.iter().filter(|f| f.untracked).map(|f| f.path.as_str()).collect() };
    let mut s = format!("{stat}\n");
    if !untracked.is_empty() {
        s.push_str(&format!("New files: {}\n\n", untracked.join(", ")));
    }
    let room = max.saturating_sub(s.len());
    s.push_str(&crate::agent::clip(&patch, room));
    Ok(s)
}

// ───────────────────────────── repository setup ─────────────────────────────

#[derive(Serialize, Clone, Debug)]
pub struct Remote {
    pub name: String,
    pub url: String,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct RepoInfo {
    pub git_installed: bool,
    pub repo: bool,
    /// The repository root, when the workspace is a subfolder of it.
    pub root: String,
    pub inside_parent: bool,
    pub is_home: bool,
    pub folder: String,
    pub has_commits: bool,
    pub remotes: Vec<Remote>,
    pub user_name: String,
    pub user_email: String,
    pub gh: bool,
    pub gh_user: String,
    /// Detected stacks, used to propose a .gitignore.
    pub stacks: Vec<String>,
    pub has_gitignore: bool,
    /// Files that look like secrets and would be committed as things stand.
    pub sensitive: Vec<String>,
    /// Files over 50 MB (GitHub rejects files over 100 MB).
    pub large: Vec<String>,
    pub file_count: usize,
}

const STACK_MARKERS: &[(&str, &[&str])] = &[
    ("node", &["package.json"]),
    ("rust", &["Cargo.toml"]),
    ("python", &["pyproject.toml", "requirements.txt", "setup.py", "Pipfile"]),
    ("go", &["go.mod"]),
    ("java", &["pom.xml", "build.gradle", "build.gradle.kts"]),
    ("dotnet", &["global.json", "Directory.Build.props"]),
    ("swift", &["Package.swift"]),
    ("flutter", &["pubspec.yaml"]),
];

fn gitignore_for(stack: &str) -> &'static str {
    match stack {
        "node" => "# Node\nnode_modules/\ndist/\nbuild/\n.next/\n.nuxt/\n.turbo/\ncoverage/\n*.log\nnpm-debug.log*\nyarn-error.log*\n.pnpm-store/\n",
        "rust" => "# Rust\ntarget/\n",
        "python" => "# Python\n__pycache__/\n*.py[cod]\n.venv/\nvenv/\n.pytest_cache/\n.mypy_cache/\n.ruff_cache/\n*.egg-info/\nbuild/\ndist/\n",
        "go" => "# Go\nbin/\n*.exe\n*.test\n*.out\nvendor/\n",
        "java" => "# Java\ntarget/\nbuild/\n.gradle/\n*.class\n*.jar\n",
        "dotnet" => "# .NET\nbin/\nobj/\n*.user\n",
        "swift" => "# Swift\n.build/\nDerivedData/\n*.xcuserstate\n",
        "flutter" => "# Flutter\n.dart_tool/\nbuild/\n.flutter-plugins*\n",
        _ => "",
    }
}

const COMMON_IGNORE: &str = "# OS / editors\n.DS_Store\nThumbs.db\n.idea/\n.vscode/*\n!.vscode/extensions.json\n*.swp\n\n# Secrets\n.env\n.env.*\n!.env.example\n*.pem\n*.key\n";

pub fn gitignore(stacks: &[String]) -> String {
    let mut s = String::new();
    for st in stacks {
        let t = gitignore_for(st);
        if !t.is_empty() {
            s.push_str(t);
            s.push('\n');
        }
    }
    s.push_str(COMMON_IGNORE);
    s
}

fn looks_sensitive(name: &str) -> bool {
    let n = name.to_lowercase();
    (n == ".env" || (n.starts_with(".env.") && !n.ends_with(".example") && !n.ends_with(".sample")))
        || n.ends_with(".pem")
        || n.ends_with(".key")
        || n.ends_with(".p12")
        || n.starts_with("id_rsa")
        || n.starts_with("id_ed25519")
        || n == "credentials.json"
        || n == "service-account.json"
        || n.ends_with(".keystore")
}

pub async fn repo_info(ws: &Path) -> Result<RepoInfo> {
    let mut info = RepoInfo {
        git_installed: which("git").is_some(),
        folder: ws.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
        is_home: dirs::home_dir().as_deref() == Some(ws),
        gh: which("gh").is_some(),
        has_gitignore: ws.join(".gitignore").exists(),
        ..Default::default()
    };
    if !info.git_installed {
        return Ok(info);
    }
    let st = status(ws).await?;
    info.repo = st.repo;
    if st.repo {
        info.root = st.root.clone();
        info.inside_parent = Path::new(&st.root) != ws && std::fs::canonicalize(ws).ok().as_deref() != Some(Path::new(&st.root));
        info.has_commits = exec(ws, "git", &["rev-parse", "--verify", "HEAD"], 10).await?.ok;
        let remotes = git(ws, &["remote", "-v"]).await.unwrap_or_default();
        for l in remotes.lines().filter(|l| l.ends_with("(fetch)")) {
            let p: Vec<&str> = l.split_whitespace().collect();
            if p.len() >= 2 {
                info.remotes.push(Remote { name: p[0].into(), url: p[1].into() });
            }
        }
    }
    info.user_name = git(ws, &["config", "user.name"]).await.unwrap_or_default().trim().into();
    info.user_email = git(ws, &["config", "user.email"]).await.unwrap_or_default().trim().into();
    if info.gh {
        if let Ok(o) = exec(ws, "gh", &["api", "user", "--jq", ".login"], 15).await {
            if o.ok {
                info.gh_user = o.stdout.trim().into();
            }
        }
    }
    info.stacks = STACK_MARKERS.iter().filter(|(_, files)| files.iter().any(|f| ws.join(f).exists())).map(|(s, _)| s.to_string()).collect();

    // Walk what a first commit would include. Skip the heavy dependency folders that .gitignore will cover.
    if !info.is_home {
        let skip = ["node_modules", "target", ".git", "dist", "build", ".venv", "venv", "__pycache__", ".next", "DerivedData", ".build"];
        let walker = ignore::WalkBuilder::new(ws)
            .hidden(false)
            .git_ignore(st.repo || info.has_gitignore)
            .require_git(false)
            .filter_entry(move |e| !skip.contains(&e.file_name().to_string_lossy().as_ref()))
            .build();
        for e in walker.flatten().take(50_000) {
            if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            info.file_count += 1;
            let rel = e.path().strip_prefix(ws).unwrap_or(e.path()).to_string_lossy().to_string();
            if looks_sensitive(&e.file_name().to_string_lossy()) && info.sensitive.len() < 30 {
                info.sensitive.push(rel.clone());
            }
            if e.metadata().map(|m| m.len() > 50 * 1024 * 1024).unwrap_or(false) && info.large.len() < 30 {
                info.large.push(rel);
            }
        }
    }
    Ok(info)
}

#[derive(serde::Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct SetupReq {
    pub init: bool,
    pub branch: String,
    pub gitignore: bool,
    pub stacks: Vec<String>,
    /// Extra paths to ignore (e.g. detected secrets the templates don't cover).
    pub extra_ignore: Vec<String>,
    pub user_name: String,
    pub user_email: String,
    pub initial_commit: bool,
    pub message: String,
    /// none | url | github
    pub remote: String,
    pub url: String,
    pub gh_name: String,
    pub gh_private: bool,
    pub gh_description: String,
    pub push: bool,
}

/// Initialize and connect a repository step by step, reporting each step through `log(step, status, detail)`.
pub async fn setup(ws: &Path, r: &SetupReq, log: impl Fn(&str, &str, String)) -> Result<()> {
    if dirs::home_dir().as_deref() == Some(ws) {
        bail!("Refusing to set up a repository in your home folder. Choose a project folder.");
    }
    macro_rules! step {
        ($name:expr, $body:expr) => {{
            log($name, "running", String::new());
            match $body {
                Ok(d) => log($name, "ok", d),
                Err(e) => {
                    let e: anyhow::Error = e;
                    log($name, "err", e.to_string());
                    return Err(e);
                }
            }
        }};
    }
    if r.init {
        let branch = if r.branch.trim().is_empty() { "main" } else { r.branch.trim() };
        step!("init", async { git(ws, &["init", "-b", branch]).await.map(|_| format!("Initialized on branch {branch}")) }.await);
    }
    if !r.user_name.trim().is_empty() {
        step!("identity", async {
            git(ws, &["config", "user.name", r.user_name.trim()]).await?;
            if !r.user_email.trim().is_empty() {
                git(ws, &["config", "user.email", r.user_email.trim()]).await?;
            }
            Ok(format!("{} <{}> (this repository)", r.user_name.trim(), r.user_email.trim()))
        }
        .await);
    }
    if r.gitignore || !r.extra_ignore.is_empty() {
        step!("gitignore", async {
            let p = ws.join(".gitignore");
            let existing = std::fs::read_to_string(&p).unwrap_or_default();
            let mut template = if r.gitignore { gitignore(&r.stacks) } else { String::new() };
            if !r.extra_ignore.is_empty() {
                template.push_str(&format!("\n# Detected secrets\n{}\n", r.extra_ignore.iter().map(|p| format!("/{p}")).collect::<Vec<_>>().join("\n")));
            }
            let add: Vec<&str> = template.lines().filter(|l| l.is_empty() || l.starts_with('#') || !existing.lines().any(|e| e.trim() == l.trim())).collect();
            let mut text = existing.clone();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&add.join("\n"));
            text.push('\n');
            std::fs::write(&p, text)?;
            Ok(if existing.is_empty() { "Created .gitignore".to_string() } else { "Updated .gitignore".to_string() })
        }
        .await);
    }
    if r.initial_commit {
        step!("commit", async {
            git(ws, &["add", "-A"]).await?;
            let msg = if r.message.trim().is_empty() { "Initial commit" } else { r.message.trim() };
            let has_staged = !exec(ws, "git", &["diff", "--cached", "--quiet"], 30).await?.ok;
            if !has_staged {
                return Ok("Nothing to commit".to_string());
            }
            commit(ws, msg, "").await.map(|h| format!("{h} {msg}"))
        }
        .await);
    }
    match r.remote.as_str() {
        "url" if !r.url.trim().is_empty() => {
            step!("remote", async {
                let has_origin = exec(ws, "git", &["remote", "get-url", "origin"], 10).await?.ok;
                git(ws, &["remote", if has_origin { "set-url" } else { "add" }, "origin", r.url.trim()]).await?;
                Ok(format!("origin → {}", r.url.trim()))
            }
            .await);
            if r.push {
                step!("push", async { push(ws).await.map(|_| "Pushed to origin".to_string()) }.await);
            }
        }
        "github" => {
            step!("github", async {
                let name = if r.gh_name.trim().is_empty() { ws.file_name().unwrap_or_default().to_string_lossy().to_string() } else { r.gh_name.trim().to_string() };
                let mut args = vec!["repo", "create", name.as_str(), if r.gh_private { "--private" } else { "--public" }, "--source=.", "--remote=origin"];
                if !r.gh_description.trim().is_empty() {
                    args.extend(["--description", r.gh_description.trim()]);
                }
                if r.push {
                    args.push("--push");
                }
                let out = exec(ws, "gh", &args, 180).await?.check()?;
                let url = out.lines().find(|l| l.starts_with("https://")).unwrap_or("").trim().to_string();
                Ok(if url.is_empty() { format!("Created {name} on GitHub") } else { format!("Created {url}") })
            }
            .await);
        }
        _ => {}
    }
    Ok(())
}
