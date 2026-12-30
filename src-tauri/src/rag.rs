//! Local knowledge base: chunk files, embed them with an Ollama embedding model,
//! and answer queries with hybrid retrieval (cosine + BM25, fused with RRF).

use crate::config::home;
use crate::events::{Emitter, Event};
use crate::ollama::Ollama;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const TEXT_EXT: &[&str] = &[
    "md", "mdx", "txt", "rst", "org", "rs", "ts", "tsx", "js", "jsx", "mjs", "py", "go", "java", "kt", "swift", "c",
    "h", "cpp", "hpp", "cs", "rb", "php", "lua", "sh", "zsh", "sql", "toml", "yaml", "yml", "json", "html", "css",
    "scss", "vue", "svelte", "csv", "tex", "ex", "exs", "scala", "dart", "zig",
];
const CHUNK_CHARS: usize = 1400;
const OVERLAP_LINES: usize = 4;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Chunk {
    pub source: String,
    pub line: usize,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Meta {
    pub name: String,
    pub embed_model: String,
    pub dim: usize,
    pub sources: Vec<String>,
    pub created: String,
    pub chunks: Vec<Chunk>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CollectionInfo {
    pub name: String,
    pub embed_model: String,
    pub sources: Vec<String>,
    pub chunks: usize,
    pub files: usize,
    pub created: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Hit {
    pub collection: String,
    pub source: String,
    pub line: usize,
    pub text: String,
    pub score: f32,
}

struct Loaded {
    meta: Meta,
    vectors: Vec<f32>,
}

#[derive(Default)]
pub struct RagStore {
    cache: Mutex<HashMap<String, Arc<Loaded>>>,
}

fn dir() -> PathBuf {
    let d = home().join("rag");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn tokenize(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| w.len() > 1)
        .map(String::from)
        .collect()
}

pub fn chunk_text(source: &str, text: &str) -> Vec<Chunk> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = vec![];
    let mut start = 0;
    while start < lines.len() {
        let mut end = start;
        let mut size = 0;
        while end < lines.len() && (size < CHUNK_CHARS || end == start) {
            size += lines[end].len() + 1;
            end += 1;
        }
        let body = lines[start..end].join("\n");
        if body.trim().len() > 20 {
            out.push(Chunk { source: source.into(), line: start + 1, text: body });
        }
        if end >= lines.len() {
            break;
        }
        start = end.saturating_sub(OVERLAP_LINES).max(start + 1);
    }
    out
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let (mut dot, mut na, mut nb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    dot / (na.sqrt() * nb.sqrt() + 1e-8)
}

impl RagStore {
    pub fn list(&self) -> Vec<CollectionInfo> {
        let mut out = vec![];
        for e in std::fs::read_dir(dir()).into_iter().flatten().flatten() {
            if let Ok(m) = std::fs::read_to_string(e.path().join("meta.json")) {
                if let Ok(meta) = serde_json::from_str::<Meta>(&m) {
                    let files: std::collections::HashSet<_> = meta.chunks.iter().map(|c| &c.source).collect();
                    out.push(CollectionInfo {
                        name: meta.name.clone(),
                        embed_model: meta.embed_model.clone(),
                        sources: meta.sources.clone(),
                        chunks: meta.chunks.len(),
                        files: files.len(),
                        created: meta.created.clone(),
                    });
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub fn delete(&self, name: &str) -> Result<()> {
        self.cache.lock().unwrap().remove(name);
        std::fs::remove_dir_all(dir().join(crate::skills::slug(name)))?;
        Ok(())
    }

    fn load(&self, name: &str) -> Result<Arc<Loaded>> {
        if let Some(l) = self.cache.lock().unwrap().get(name) {
            return Ok(l.clone());
        }
        let d = dir().join(crate::skills::slug(name));
        let meta: Meta = serde_json::from_str(&std::fs::read_to_string(d.join("meta.json"))?)?;
        let bytes = std::fs::read(d.join("vectors.bin"))?;
        let vectors = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        let l = Arc::new(Loaded { meta, vectors });
        self.cache.lock().unwrap().insert(name.to_string(), l.clone());
        Ok(l)
    }

    pub fn chunks(&self, name: &str) -> Result<Vec<Chunk>> {
        Ok(self.load(name)?.meta.chunks.clone())
    }

    /// Index (or extend) a collection from files/folders.
    pub async fn index(&self, ollama: &Ollama, emit: &Emitter, name: &str, paths: &[String], embed_model: &str) -> Result<CollectionInfo> {
        if embed_model.is_empty() {
            bail!("No embedding model configured. Pull one (e.g. `qwen3-embedding:0.6b` or `nomic-embed-text`) and set it in Models.");
        }
        let mut files = vec![];
        for p in paths {
            let p = Path::new(p);
            if p.is_file() {
                files.push(p.to_path_buf());
            } else {
                for e in ignore::WalkBuilder::new(p).build().flatten() {
                    let ep = e.path();
                    let ok = ep.is_file()
                        && ep.extension().and_then(|x| x.to_str()).map_or(false, |x| TEXT_EXT.contains(&x.to_lowercase().as_str()))
                        && e.metadata().map_or(false, |m| m.len() < 2_000_000);
                    if ok {
                        files.push(ep.to_path_buf());
                    }
                }
            }
        }
        let mut chunks = vec![];
        for f in &files {
            if let Ok(t) = std::fs::read_to_string(f) {
                chunks.extend(chunk_text(&f.to_string_lossy(), &t));
            }
        }
        if chunks.is_empty() {
            bail!("No indexable text files found");
        }

        // Extend an existing collection if it uses the same embedding model.
        let (mut meta, mut vectors) = match self.load(name) {
            Ok(l) if l.meta.embed_model == embed_model => (l.meta.clone(), l.vectors.clone()),
            _ => (
                Meta {
                    name: name.into(),
                    embed_model: embed_model.into(),
                    dim: 0,
                    sources: vec![],
                    created: chrono::Local::now().to_rfc3339(),
                    chunks: vec![],
                },
                vec![],
            ),
        };
        let reindexed: std::collections::HashSet<String> = chunks.iter().map(|c| c.source.clone()).collect();
        if !meta.chunks.is_empty() && meta.chunks.iter().any(|c| reindexed.contains(&c.source)) {
            // Drop stale chunks for files being re-indexed.
            let dim = meta.dim;
            let mut keep_chunks = vec![];
            let mut keep_vecs = vec![];
            for (i, c) in meta.chunks.iter().enumerate() {
                if !reindexed.contains(&c.source) {
                    keep_chunks.push(c.clone());
                    keep_vecs.extend_from_slice(&vectors[i * dim..(i + 1) * dim]);
                }
            }
            meta.chunks = keep_chunks;
            vectors = keep_vecs;
        }

        let total = chunks.len();
        for (bi, batch) in chunks.chunks(24).enumerate() {
            let inputs: Vec<String> = batch.iter().map(|c| format!("{}\n{}", short(&c.source), c.text)).collect();
            let embs = ollama.embed(embed_model, &inputs).await?;
            for (c, v) in batch.iter().zip(embs) {
                meta.dim = v.len();
                vectors.extend(v);
                meta.chunks.push(c.clone());
            }
            emit(Event::RagProgress {
                collection: name.into(),
                done: ((bi + 1) * 24).min(total),
                total,
                current: short(&batch[0].source),
                finished: false,
            });
        }
        for p in paths {
            if !meta.sources.contains(p) {
                meta.sources.push(p.clone());
            }
        }
        let d = dir().join(crate::skills::slug(name));
        std::fs::create_dir_all(&d)?;
        std::fs::write(d.join("meta.json"), serde_json::to_string(&meta)?)?;
        let bytes: Vec<u8> = vectors.iter().flat_map(|f| f.to_le_bytes()).collect();
        std::fs::write(d.join("vectors.bin"), bytes)?;
        self.cache.lock().unwrap().remove(name);
        emit(Event::RagProgress { collection: name.into(), done: total, total, current: String::new(), finished: true });
        Ok(self.list().into_iter().find(|c| c.name == name).unwrap())
    }

    pub async fn search(&self, ollama: &Ollama, name: &str, query: &str, k: usize) -> Result<Vec<Hit>> {
        let l = self.load(name)?;
        let n = l.meta.chunks.len();
        if n == 0 {
            return Ok(vec![]);
        }
        let q = ollama.embed(&l.meta.embed_model, &[query.to_string()]).await?.remove(0);
        let dim = l.meta.dim;
        let mut dense: Vec<(usize, f32)> =
            (0..n).map(|i| (i, cosine(&q, &l.vectors[i * dim..(i + 1) * dim]))).collect();
        dense.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());

        // BM25 over chunk text.
        let qt = tokenize(query);
        let docs: Vec<Vec<String>> = l.meta.chunks.iter().map(|c| tokenize(&c.text)).collect();
        let avg = docs.iter().map(Vec::len).sum::<usize>() as f32 / n as f32;
        let mut sparse: Vec<(usize, f32)> = (0..n)
            .map(|i| {
                let d = &docs[i];
                let mut s = 0.0;
                for t in &qt {
                    let tf = d.iter().filter(|w| *w == t).count() as f32;
                    if tf == 0.0 {
                        continue;
                    }
                    let df = docs.iter().filter(|dd| dd.contains(t)).count() as f32;
                    let idf = ((n as f32 - df + 0.5) / (df + 0.5) + 1.0).ln();
                    s += idf * tf * 2.2 / (tf + 1.2 * (0.25 + 0.75 * d.len() as f32 / avg));
                }
                (i, s)
            })
            .filter(|(_, s)| *s > 0.0)
            .collect();
        sparse.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());

        let mut fused: HashMap<usize, f32> = HashMap::new();
        for (rank, (i, _)) in dense.iter().take(k * 4).enumerate() {
            *fused.entry(*i).or_default() += 1.0 / (60.0 + rank as f32);
        }
        for (rank, (i, _)) in sparse.iter().take(k * 4).enumerate() {
            *fused.entry(*i).or_default() += 1.0 / (60.0 + rank as f32);
        }
        let mut ranked: Vec<(usize, f32)> = fused.into_iter().collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
        Ok(ranked
            .into_iter()
            .take(k)
            .map(|(i, s)| {
                let c = &l.meta.chunks[i];
                Hit { collection: name.into(), source: c.source.clone(), line: c.line, text: c.text.clone(), score: s * 30.0 }
            })
            .collect())
    }

    pub async fn search_many(&self, ollama: &Ollama, names: &[String], query: &str, k: usize) -> Result<Vec<Hit>> {
        let mut all = vec![];
        for n in names {
            all.extend(self.search(ollama, n, query, k).await?);
        }
        all.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap());
        all.truncate(k);
        Ok(all)
    }
}

fn short(p: &str) -> String {
    let parts: Vec<&str> = p.rsplit('/').take(3).collect();
    parts.into_iter().rev().collect::<Vec<_>>().join("/")
}

pub fn format_hits(hits: &[Hit]) -> String {
    hits.iter()
        .map(|h| format!("[{}:{} · {}]\n{}", h.source, h.line, h.collection, h.text))
        .collect::<Vec<_>>()
        .join("\n\n---\n\n")
}
