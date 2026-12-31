//! Complete reading of large attachments: split into structural chunks, have the model take notes on
//! every chunk (map), then merge notes until they fit the context (reduce). Nothing is skipped; exact
//! text of any part stays one read_document(chunk=…) call away.

use crate::agent::{self, AgentSpec, Ctx};
use crate::docs;
use crate::events::Event;
use crate::ollama::Message;
use anyhow::{bail, Result};
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Notes per (path, mtime, chunk size, chunk index, request), so a retry doesn't re-read everything.
static NOTES: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

fn cache_get(k: &str) -> Option<String> {
    NOTES.lock().unwrap().as_ref().and_then(|m| m.get(k).cloned())
}

fn cache_put(k: String, v: String) {
    let mut g = NOTES.lock().unwrap();
    let m = g.get_or_insert_with(HashMap::new);
    if m.len() > 2000 {
        m.clear();
    }
    m.insert(k, v);
}

/// Characters per chunk: about half the context window in tokens, leaving room for the prompt and notes.
pub fn chunk_chars(num_ctx: u32) -> usize {
    ((num_ctx as usize) * 2).clamp(6_000, 60_000)
}

const MAP_SYSTEM: &str = "You are a meticulous reader taking notes on one part of a longer document for a colleague who will not see the original. \
Write compact bullet notes. Include EVERY specific fact in this part: numbers, amounts, dates, names, identifiers, definitions, requirements, \
conditions, decisions, and code, with exact values and wording for key statements; reproduce tables as Markdown tables. Prioritize what the \
task asks for, but never drop other specific facts. Do NOT copy generic, repeated or boilerplate text: describe it once in a few words \
(e.g. 'routine maintenance notes'). Keep document order and mention the page/section/sheet/slide headings you see. Do not add opinions or \
invent anything. If this part has no specific facts, write exactly: (no specific facts in this part). Write in the document's language.";

const MERGE_SYSTEM: &str = "Merge these notes (taken from consecutive parts of the same document) into one set of notes. Keep every fact, number, \
name, date, requirement, table and code snippet; remove only exact duplicates caused by overlapping parts. Keep the document order and the \
part/page labels. Do not summarize details away and do not add anything.";

struct Reader<'a> {
    ctx: &'a Arc<Ctx>,
    spec: AgentSpec,
    max_tokens: usize,
}

impl Reader<'_> {
    fn say(&self, text: impl Into<String>) {
        (self.ctx.emit)(Event::Token { agent_id: self.spec.id.clone(), text: text.into() });
    }

    /// Notes for one stretch of text. If the notes hit the length cap, the stretch is split in half and each
    /// half is read again, so the end of a dense part is never silently dropped.
    fn notes<'b>(&'b self, task: &'b str, head: &'b str, body: &'b str, depth: u8) -> futures_util::future::BoxFuture<'b, Result<String>> {
        Box::pin(async move {
            let user = format!("Task the notes are for:\n{task}\n\n{head}\n\n<part>\n{body}\n</part>");
            let (note, truncated) = self.ask_full(MAP_SYSTEM, user).await?;
            if !truncated || depth >= 3 || body.len() < 1500 {
                return Ok(note);
            }
            // Hitting the cap by looping over the same lines isn't density: keep the unique lines.
            let (deduped, looping) = dedupe(&note);
            if looping {
                return Ok(deduped);
            }
            self.say("\n\n_(dense part: notes hit the length limit, re-reading it in two halves)_\n");
            let mid = docs::chunk_ranges(body, body.len() / 2 + 200, 150);
            let mut out = vec![];
            for (k, (a, b)) in mid.iter().enumerate() {
                self.say(format!("\n— half {} —\n", k + 1));
                out.push(self.notes(task, head, &body[*a..*b], depth + 1).await?);
            }
            Ok(out.join("\n"))
        })
    }

    async fn ask_full(&self, system: &str, user: String) -> Result<(String, bool)> {
        if self.ctx.cancelled() {
            bail!("cancelled");
        }
        let caps = self.ctx.ollama.capabilities(&self.spec.model).await;
        let think = caps.iter().any(|c| c == "thinking").then(|| json!(false));
        // Note-taking needs attention, not deliberation (reasoning off), and a cap so a model that starts
        // copying the text can't run for many minutes; hitting the cap triggers a re-read in halves.
        let mut options = self.ctx.options(Some(0.1));
        options["num_predict"] = json!(self.max_tokens);
        // Small models tend to loop on repetitive text; discourage copying the same lines.
        options["repeat_penalty"] = json!(1.15);
        options["repeat_last_n"] = json!(256);
        let r = agent::stream_with(self.ctx, &self.spec, &[Message::system(system), Message::user(user)], None, think, options).await?;
        Ok((r.message.content.trim().to_string(), r.done_reason == "length"))
    }

    /// Merging notes: no length cap, since a cut-off merge would drop facts.
    async fn ask(&self, system: &str, user: String) -> Result<String> {
        if self.ctx.cancelled() {
            bail!("cancelled");
        }
        let caps = self.ctx.ollama.capabilities(&self.spec.model).await;
        let think = caps.iter().any(|c| c == "thinking").then(|| json!(false));
        let r = agent::stream_with(self.ctx, &self.spec, &[Message::system(system), Message::user(user)], None, think, self.ctx.options(Some(0.1))).await?;
        Ok(r.message.content.trim().to_string())
    }
}

/// Drop repeated lines; reports whether repetition was the bulk of the text (a degenerate loop).
fn dedupe(note: &str) -> (String, bool) {
    let mut seen = std::collections::HashSet::new();
    let lines: Vec<&str> = note.lines().filter(|l| !l.trim().is_empty()).collect();
    let kept: Vec<&str> = lines.iter().copied().filter(|l| seen.insert(l.trim().to_lowercase())).collect();
    let looping = lines.len() >= 8 && kept.len() * 2 < lines.len();
    (kept.join("\n"), looping)
}

/// Build the attachments block for a turn. Documents that fit are included in full; larger ones are read
/// chunk by chunk by a visible "Reader" agent and replaced by complete notes.
pub async fn attachments(ctx: &Arc<Ctx>, paths: &[String], request: &str, parent: &str) -> Result<String> {
    if paths.is_empty() {
        return Ok(String::new());
    }
    let budget = (ctx.config.num_ctx as usize).max(4096) * 2; // characters, ~half the window in tokens
    let size = chunk_chars(ctx.config.num_ctx);
    let ps = paths.to_vec();
    let docs: Vec<(String, Result<(String, String, String)>)> =
        tokio::task::spawn_blocking(move || ps.iter().map(|p| (p.clone(), docs::extract(Path::new(p)))).collect()).await?;
    let readable: Vec<usize> = docs.iter().enumerate().filter(|(_, (_, r))| r.as_ref().map(|(k, _, t)| k != "image" && !t.trim().is_empty()).unwrap_or(false)).map(|(i, _)| i).collect();
    let total: usize = readable.iter().map(|&i| docs[i].1.as_ref().unwrap().2.len()).sum();
    let share = budget / readable.len().max(1);

    let model = if ["high", "xhigh", "max"].contains(&ctx.config.effort.as_str()) { ctx.config.model_for("main") } else { ctx.config.model_for("fast") };
    let mut out = String::from("\n\n<attachments>\n");
    let mut reader: Option<Reader> = None;

    for (path, r) in &docs {
        let name = Path::new(path).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let (kind, label, text) = match r {
            Ok(x) => x.clone(),
            Err(e) => {
                out.push_str(&format!("<document name=\"{name}\" path=\"{path}\">(Could not read: {e})</document>\n"));
                continue;
            }
        };
        if kind == "image" {
            continue;
        }
        if text.trim().is_empty() {
            out.push_str(&format!("<document name=\"{name}\" type=\"{label}\" path=\"{path}\">(No readable text: this is a {kind} file.)</document>\n"));
            continue;
        }
        // Everything fits: give the model the real text.
        if total <= budget || text.len() <= share {
            out.push_str(&format!("<document name=\"{name}\" type=\"{label}\" path=\"{path}\">\n{text}\n</document>\n"));
            continue;
        }

        // Too big: read every chunk.
        let rd = reader.get_or_insert_with(|| {
            let spec = AgentSpec {
                id: format!("{parent}-reader"),
                name: "Reader".into(),
                role: "reads large attachments completely, part by part".into(),
                model: model.clone(),
                system_extra: String::new(),
                task: format!("Read {} large document(s) in full", readable.len()),
                tools: Some(vec![]),
                depth: 1,
                parent: Some(parent.to_string()),
                primary: false,
            };
            (ctx.emit)(Event::AgentStart {
                turn_id: ctx.turn_id.clone(),
                agent_id: spec.id.clone(),
                parent_id: spec.parent.clone(),
                name: spec.name.clone(),
                role: spec.role.clone(),
                model: spec.model.clone(),
                task: spec.task.clone(),
                primary: false,
            });
            // Notes are at most about a third of the part they describe.
            Reader { ctx, spec, max_tokens: (size / 4 / 3).clamp(300, 2500) }
        });
        let mtime = std::fs::metadata(path).and_then(|m| m.modified()).map(|t| format!("{t:?}")).unwrap_or_default();
        let ranges = docs::chunk_ranges(&text, size, 300);
        let n = ranges.len();
        rd.say(format!("\n**{name}** · {label} · {} characters → {n} parts\n", text.len()));
        let mut notes: Vec<String> = vec![];
        for (i, (a, b)) in ranges.iter().enumerate() {
            let chunk = &text[*a..*b];
            let hint = docs::chunk_hint(chunk);
            let tag = format!("Part {} of {n}{}", i + 1, if hint.is_empty() { String::new() } else { format!(" · {hint}") });
            let key = format!("{path}|{mtime}|{size}|{i}|{request}");
            rd.say(format!("\n\n### {tag}\n"));
            let note = match cache_get(&key) {
                Some(cached) => {
                    rd.say(&cached);
                    cached
                }
                None => {
                    let head = format!("Document: {name} ({label}). This is part {} of {n} (characters {a}–{b}).", i + 1);
                    let note = rd.notes(request, &head, chunk, 0).await?;
                    cache_put(key, note.clone());
                    note
                }
            };
            notes.push(format!("### {tag}\n{note}"));
        }

        // Merge notes until they fit this document's share of the context.
        let mut round = 0;
        while notes.iter().map(|s| s.len()).sum::<usize>() > share && notes.len() > 1 {
            round += 1;
            rd.say(format!("\n\n---\nNotes are still larger than the context; merging (pass {round})…\n"));
            let mut groups: Vec<Vec<String>> = vec![vec![]];
            for nt in notes {
                let cur: usize = groups.last().unwrap().iter().map(|s| s.len()).sum();
                if cur + nt.len() > size && !groups.last().unwrap().is_empty() {
                    groups.push(vec![]);
                }
                groups.last_mut().unwrap().push(nt);
            }
            if groups.iter().all(|g| g.len() == 1) {
                // Every note alone fills a window: merging can't shrink them further, so keep them all.
                notes = groups.into_iter().flatten().collect();
                break;
            }
            let mut merged = vec![];
            for g in groups {
                if g.len() == 1 {
                    merged.push(g.into_iter().next().unwrap());
                    continue;
                }
                rd.say("\n");
                merged.push(rd.ask(MERGE_SYSTEM, g.join("\n\n")).await?);
            }
            notes = merged;
        }

        out.push_str(&format!(
            "<document name=\"{name}\" type=\"{label}\" path=\"{path}\" parts=\"{n}\">\n\
             This document was too large for the context, so it was read completely in {n} parts and these are the notes from every part. \
             For the exact wording of a part, call read_document with path=\"{path}\" and chunk=<part number - 1>.\n\n{}\n</document>\n",
            notes.join("\n\n")
        ));
    }
    if let Some(rd) = reader {
        (ctx.emit)(Event::AgentEnd { agent_id: rd.spec.id.clone(), ok: true, summary: "Read every part of the attached documents".into() });
    }
    out.push_str("</attachments>");
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn dedupe_spots_loops_but_keeps_dense_notes() {
        let looped = "- a\n".to_string() + &"- the committee reviewed matters\n".repeat(20);
        let (kept, looping) = super::dedupe(&looped);
        assert!(looping && kept.lines().count() == 2);
        let dense: String = (0..20).map(|i| format!("- fact {i}: value {}\n", i * 7)).collect();
        let (kept, looping) = super::dedupe(&dense);
        assert!(!looping && kept.lines().count() == 20);
    }
}
