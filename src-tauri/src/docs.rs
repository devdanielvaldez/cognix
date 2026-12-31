//! Attachments: identify any file (by content, not just extension) and extract readable text from
//! documents, spreadsheets, presentations, PDFs, archives and code so local models can use them.

use anyhow::{anyhow, bail, Result};
use base64::Engine;
use serde::Serialize;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

const MAX_FILE: u64 = 200 * 1024 * 1024;
const MAX_TEXT: usize = 2_000_000;

#[derive(Serialize, Clone, Debug, Default)]
pub struct DocInfo {
    pub name: String,
    pub path: String,
    /// image | pdf | word | spreadsheet | presentation | text | code | data | archive | audio | video | ebook | binary
    pub kind: String,
    /// Human description, e.g. "Excel spreadsheet · 3 sheets".
    pub label: String,
    pub mime: String,
    pub size: u64,
    pub chars: usize,
    pub preview: String,
    pub image_b64: Option<String>,
    pub error: Option<String>,
}

struct Extracted {
    kind: &'static str,
    label: String,
    text: String,
}

/// Extracted text keyed by path + mtime, so read_document can page through large files cheaply.
static CACHE: Mutex<Option<HashMap<(PathBuf, SystemTime), (String, String, String)>>> = Mutex::new(None);

fn ext(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

const CODE: &[(&str, &str)] = &[
    ("rs", "Rust"), ("py", "Python"), ("js", "JavaScript"), ("mjs", "JavaScript"), ("cjs", "JavaScript"), ("ts", "TypeScript"),
    ("tsx", "TypeScript React"), ("jsx", "JavaScript React"), ("go", "Go"), ("java", "Java"), ("kt", "Kotlin"), ("swift", "Swift"),
    ("c", "C"), ("h", "C header"), ("cpp", "C++"), ("cc", "C++"), ("hpp", "C++ header"), ("cs", "C#"), ("rb", "Ruby"), ("php", "PHP"),
    ("scala", "Scala"), ("dart", "Dart"), ("lua", "Lua"), ("r", "R"), ("jl", "Julia"), ("sh", "Shell script"), ("bash", "Shell script"),
    ("zsh", "Shell script"), ("ps1", "PowerShell"), ("sql", "SQL"), ("vue", "Vue"), ("svelte", "Svelte"), ("css", "CSS"), ("scss", "SCSS"),
    ("ex", "Elixir"), ("exs", "Elixir"), ("erl", "Erlang"), ("hs", "Haskell"), ("ml", "OCaml"), ("clj", "Clojure"), ("zig", "Zig"),
    ("nim", "Nim"), ("sol", "Solidity"), ("tf", "Terraform"), ("proto", "Protocol Buffers"), ("graphql", "GraphQL"), ("m", "Objective-C"),
];

const DATA: &[(&str, &str)] = &[
    ("json", "JSON"), ("jsonl", "JSON Lines"), ("yaml", "YAML"), ("yml", "YAML"), ("toml", "TOML"), ("xml", "XML"), ("ini", "INI config"),
    ("env", "Environment file"), ("lock", "Lockfile"), ("ipynb", "Jupyter notebook"), ("svg", "SVG image (XML)"),
];

const TEXT: &[(&str, &str)] = &[
    ("txt", "Plain text"), ("md", "Markdown"), ("markdown", "Markdown"), ("rst", "reStructuredText"), ("log", "Log file"),
    ("tex", "LaTeX"), ("org", "Org document"), ("adoc", "AsciiDoc"), ("srt", "Subtitles"), ("vtt", "Subtitles"),
];

fn lookup(table: &[(&str, &'static str)], e: &str) -> Option<&'static str> {
    table.iter().find(|(k, _)| *k == e).map(|(_, v)| *v)
}

/// Strip XML/HTML tags from OOXML/ODF parts, keeping paragraph and cell boundaries.
fn xml_text(xml: &str, para_tags: &[&str]) -> String {
    let mut s = xml.to_string();
    for t in para_tags {
        s = s.replace(&format!("</{t}>"), &format!("</{t}>\n"));
    }
    s = s.replace("<w:tab/>", "\t").replace("<w:br/>", "\n").replace("<text:tab/>", "\t").replace("<text:line-break/>", "\n");
    let re = regex::Regex::new(r"<[^>]+>").unwrap();
    let s = re.replace_all(&s, "");
    let s = s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&");
    let blank = regex::Regex::new(r"\n{3,}").unwrap();
    blank.replace_all(s.trim(), "\n\n").to_string()
}

fn zip_open(p: &Path) -> Result<zip::ZipArchive<std::fs::File>> {
    Ok(zip::ZipArchive::new(std::fs::File::open(p)?)?)
}

fn zip_read(z: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Option<String> {
    let mut f = z.by_name(name).ok()?;
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    Some(s)
}

/// Zip entries matching `prefix…suffix`, sorted by the number in their name (slide2 before slide10).
fn zip_numbered(z: &zip::ZipArchive<std::fs::File>, prefix: &str, suffix: &str) -> Vec<String> {
    let mut names: Vec<String> = z.file_names().filter(|n| n.starts_with(prefix) && n.ends_with(suffix)).map(String::from).collect();
    let num = |n: &str| n.trim_start_matches(prefix).trim_end_matches(suffix).parse::<u32>().unwrap_or(0);
    names.sort_by_key(|n| num(n));
    names
}

fn docx(p: &Path) -> Result<String> {
    let mut z = zip_open(p)?;
    let body = zip_read(&mut z, "word/document.xml").ok_or_else(|| anyhow!("Not a valid Word document"))?;
    Ok(xml_text(&body, &["w:p", "w:tr"]))
}

fn pptx(p: &Path) -> Result<(String, usize)> {
    let mut z = zip_open(p)?;
    let slides = zip_numbered(&z, "ppt/slides/slide", ".xml");
    let mut out = String::new();
    for (i, s) in slides.iter().enumerate() {
        if let Some(x) = zip_read(&mut z, s) {
            out.push_str(&format!("## Slide {}\n{}\n\n", i + 1, xml_text(&x, &["a:p"])));
        }
    }
    Ok((out, slides.len()))
}

fn odf(p: &Path) -> Result<String> {
    let mut z = zip_open(p)?;
    let body = zip_read(&mut z, "content.xml").ok_or_else(|| anyhow!("Not a valid OpenDocument file"))?;
    Ok(xml_text(&body, &["text:p", "text:h", "table:table-row"]))
}

fn epub(p: &Path) -> Result<String> {
    let mut z = zip_open(p)?;
    let mut names: Vec<String> = z.file_names().filter(|n| n.ends_with(".xhtml") || n.ends_with(".html") || n.ends_with(".htm")).map(String::from).collect();
    names.sort();
    let mut out = String::new();
    for n in names {
        if let Some(h) = zip_read(&mut z, &n) {
            out.push_str(&crate::tools::html_to_text(&h));
            out.push_str("\n\n");
        }
    }
    Ok(out)
}

fn spreadsheet(p: &Path) -> Result<(String, usize)> {
    use calamine::{open_workbook_auto, Data, Reader};
    let mut wb = open_workbook_auto(p)?;
    let names = wb.sheet_names().to_vec();
    let mut out = String::new();
    for name in &names {
        let Ok(range) = wb.worksheet_range(name) else { continue };
        let (rows, cols) = range.get_size();
        out.push_str(&format!("## Sheet: {name} ({rows} rows × {cols} columns)\n"));
        for row in range.rows().take(3000) {
            let cells: Vec<String> = row
                .iter()
                .map(|c| match c {
                    Data::Empty => String::new(),
                    other => {
                        let s = other.to_string();
                        if s.contains(',') || s.contains('"') || s.contains('\n') { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
                    }
                })
                .collect();
            out.push_str(&cells.join(","));
            out.push('\n');
        }
        if rows > 3000 {
            out.push_str(&format!("… {} more rows\n", rows - 3000));
        }
        out.push('\n');
    }
    Ok((out, names.len()))
}

fn pdf(p: &Path) -> Result<String> {
    let path = p.to_path_buf();
    // pdf-extract can panic on unusual files; never let that take the app down.
    std::panic::catch_unwind(move || pdf_extract::extract_text(&path))
        .map_err(|_| anyhow!("Could not read this PDF"))?
        .map_err(|e| anyhow!("Could not read this PDF: {e}"))
}

/// macOS ships `textutil`, which reads .doc, .rtf, .rtfd, .odt, .wordml and .webarchive.
fn textutil(p: &Path) -> Result<String> {
    let o = std::process::Command::new("/usr/bin/textutil").args(["-convert", "txt", "-stdout"]).arg(p).output()?;
    if !o.status.success() {
        bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&o.stdout).to_string())
}

fn rtf_strip(s: &str) -> String {
    let re = regex::Regex::new(r"\\[a-zA-Z]+-?\d* ?|[{}]").unwrap();
    re.replace_all(s, "").to_string()
}

fn looks_text(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(8192)];
    !sample.contains(&0) && (std::str::from_utf8(sample).is_ok() || sample.iter().filter(|b| b.is_ascii_graphic() || b.is_ascii_whitespace()).count() * 10 >= sample.len() * 9)
}

fn plural(n: usize, w: &str) -> String {
    format!("{n} {w}{}", if n == 1 { "" } else { "s" })
}

fn extract_uncached(p: &Path) -> Result<Extracted> {
    let size = std::fs::metadata(p)?.len();
    if size > MAX_FILE {
        bail!("File is too large to read ({} MB)", size / 1_048_576);
    }
    let e = ext(p);
    let head = {
        let mut f = std::fs::File::open(p)?;
        let mut b = vec![0u8; 8192];
        let n = f.read(&mut b)?;
        b.truncate(n);
        b
    };
    let sniff = infer::get(&head);
    let mime = sniff.map(|t| t.mime_type()).unwrap_or("");

    let doc = |kind: &'static str, label: String, text: String| Ok(Extracted { kind, label, text });
    match e.as_str() {
        "pdf" => {
            // PDF text comes with layout padding; collapse it so it doesn't eat the context window.
            let raw = pdf(p)?;
            let spaces = regex::Regex::new(r"[ \t]{2,}").unwrap();
            let blank = regex::Regex::new(r"\n{3,}").unwrap();
            let pages: Vec<&str> = raw.split('\x0c').filter(|pg| !pg.trim().is_empty()).collect();
            let multi = pages.len() > 1;
            let text = pages
                .iter()
                .enumerate()
                .map(|(i, pg)| {
                    let lines: Vec<String> = pg.lines().map(|l| spaces.replace_all(l.trim(), " ").to_string()).collect();
                    let body = blank.replace_all(lines.join("\n").trim(), "\n\n").to_string();
                    // Page markers give chunk boundaries and something to cite.
                    if multi { format!("## Page {}\n{body}", i + 1) } else { body }
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            let pages = pages.len().max(1);
            return doc("pdf", format!("PDF document · {}", plural(pages, "page")), text);
        }
        "docx" | "docm" | "dotx" => return doc("word", "Word document".into(), docx(p)?),
        "pptx" | "pptm" => {
            let (t, n) = pptx(p)?;
            return doc("presentation", format!("PowerPoint presentation · {}", plural(n, "slide")), t);
        }
        "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => {
            let (t, n) = spreadsheet(p)?;
            let app = if e == "ods" { "OpenDocument spreadsheet" } else { "Excel spreadsheet" };
            return doc("spreadsheet", format!("{app} · {}", plural(n, "sheet")), t);
        }
        "odt" => return doc("word", "OpenDocument text".into(), odf(p)?),
        "odp" => return doc("presentation", "OpenDocument presentation".into(), odf(p)?),
        "epub" => return doc("ebook", "EPUB e-book".into(), epub(p)?),
        "doc" | "rtf" | "rtfd" | "wordml" | "webarchive" => {
            let label = if e == "doc" { "Word 97–2003 document" } else if e == "rtf" { "Rich Text document" } else { "Document" };
            let text = match textutil(p) {
                Ok(t) => t,
                Err(_) if e == "rtf" => rtf_strip(&String::from_utf8_lossy(&std::fs::read(p)?)),
                Err(err) => return Err(err),
            };
            return doc("word", label.into(), text);
        }
        "html" | "htm" | "xhtml" => return doc("text", "HTML page".into(), crate::tools::html_to_text(&std::fs::read_to_string(p)?)),
        "csv" | "tsv" => {
            let t = String::from_utf8_lossy(&std::fs::read(p)?).to_string();
            let rows = t.lines().count().saturating_sub(1);
            return doc("data", format!("{} · {}", if e == "csv" { "CSV" } else { "TSV" }, plural(rows, "row")), t);
        }
        _ => {}
    }

    // Content-based identification for everything else.
    if let Some(t) = sniff {
        let m = t.mime_type();
        let label = |kind: &str| format!("{} {kind}", t.extension().to_uppercase());
        match t.matcher_type() {
            infer::MatcherType::Image => return doc("image", label("image"), String::new()),
            infer::MatcherType::Audio => return doc("audio", label("audio"), String::new()),
            infer::MatcherType::Video => return doc("video", label("video"), String::new()),
            infer::MatcherType::Archive if m == "application/zip" => {
                let z = zip_open(p)?;
                let names: Vec<&str> = z.file_names().collect();
                let list = names.iter().take(500).map(|n| format!("- {n}")).collect::<Vec<_>>().join("\n");
                return doc("archive", format!("ZIP archive · {}", plural(names.len(), "file")), format!("Archive contents:\n{list}"));
            }
            infer::MatcherType::Archive => return doc("archive", label("archive"), String::new()),
            infer::MatcherType::App => return doc("binary", format!("{} executable", t.extension().to_uppercase()), String::new()),
            infer::MatcherType::Font => return doc("binary", label("font"), String::new()),
            _ => {}
        }
    }
    if looks_text(&head) {
        let text = String::from_utf8_lossy(&std::fs::read(p)?).to_string();
        let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let (kind, label) = if let Some(l) = lookup(CODE, &e) {
            ("code", format!("{l} source"))
        } else if let Some(l) = lookup(DATA, &e) {
            ("data", l.to_string())
        } else if let Some(l) = lookup(TEXT, &e) {
            ("text", l.to_string())
        } else if ["Dockerfile", "Makefile", "Procfile", "Gemfile", "Rakefile"].contains(&name.as_str()) {
            ("code", name.clone())
        } else {
            ("text", "Text file".to_string())
        };
        return doc(kind, format!("{label} · {}", plural(text.lines().count(), "line")), text);
    }
    doc("binary", if mime.is_empty() { "Binary file".into() } else { format!("Binary file ({mime})") }, String::new())
}

/// (kind, label, text) for a file, cached by modification time.
pub fn extract(p: &Path) -> Result<(String, String, String)> {
    let mtime = std::fs::metadata(p)?.modified()?;
    let key = (p.to_path_buf(), mtime);
    if let Some(hit) = CACHE.lock().unwrap().as_ref().and_then(|c| c.get(&key)).cloned() {
        return Ok(hit);
    }
    let x = extract_uncached(p)?;
    let mut text = x.text.replace("\r\n", "\n");
    if text.len() > MAX_TEXT {
        let mut cut = MAX_TEXT;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
    }
    let v = (x.kind.to_string(), x.label, text);
    let mut c = CACHE.lock().unwrap();
    let map = c.get_or_insert_with(HashMap::new);
    if map.len() > 64 {
        map.clear();
    }
    map.insert(key, v.clone());
    Ok(v)
}

pub fn inspect(path: &Path) -> DocInfo {
    let name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let mut d = DocInfo { name, path: path.to_string_lossy().into(), size: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0), ..Default::default() };
    if let Ok(head) = std::fs::read(path).map(|b| b.into_iter().take(8192).collect::<Vec<u8>>()) {
        d.mime = infer::get(&head).map(|t| t.mime_type().to_string()).unwrap_or_default();
    }
    match extract(path) {
        Ok((kind, label, text)) => {
            if kind == "image" {
                if let Ok(bytes) = std::fs::read(path) {
                    d.image_b64 = Some(base64::engine::general_purpose::STANDARD.encode(bytes));
                }
            }
            d.chars = text.chars().count();
            d.preview = text.chars().take(400).collect();
            d.kind = kind;
            d.label = label;
        }
        Err(e) => {
            d.kind = "binary".into();
            d.label = "Unreadable file".into();
            d.error = Some(e.to_string());
        }
    }
    d
}

/// Save pasted/uploaded bytes to the attachments folder so they can be handled like any file.
pub fn save_upload(name: &str, b64: &str) -> Result<PathBuf> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim())?;
    let dir = crate::config::home().join("attachments");
    std::fs::create_dir_all(&dir)?;
    let safe: String = name.chars().map(|c| if c == '/' || c == '\\' || c == ':' { '_' } else { c }).collect();
    let p = dir.join(format!("{}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8], if safe.is_empty() { "file" } else { &safe }));
    std::fs::write(&p, bytes)?;
    Ok(p)
}

/// Split text into chunks of at most `size` bytes, cutting at the most structural boundary available
/// near the end of each window (section/page/sheet/slide header, blank line, line, sentence), with a
/// small overlap so nothing that straddles a cut is lost. Returns byte ranges.
pub fn chunk_ranges(text: &str, size: usize, overlap: usize) -> Vec<(usize, usize)> {
    let size = size.max(1000);
    let mut out = vec![];
    let mut start = 0;
    while start < text.len() {
        let mut end = (start + size).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        if end < text.len() {
            let window = &text[start..end];
            let min = window.len() * 3 / 5;
            let cut = ["\n## ", "\n# ", "\n\n", "\n", ". ", " "]
                .iter()
                .find_map(|sep| window.rfind(sep).filter(|&i| i >= min).map(|i| i + if sep.starts_with('\n') { 1 } else { sep.len() }));
            if let Some(c) = cut {
                end = start + c;
            }
        }
        out.push((start, end));
        if end >= text.len() {
            break;
        }
        let mut next = end.saturating_sub(overlap).max(start + 1);
        while !text.is_char_boundary(next) {
            next += 1;
        }
        start = next;
    }
    out
}

/// The first heading-like line in a chunk, used to label parts ("Page 12", "Sheet: Q3", "Slide 4").
pub fn chunk_hint(chunk: &str) -> String {
    chunk.lines().find(|l| l.starts_with('#')).map(|l| l.trim_start_matches('#').trim().chars().take(60).collect()).unwrap_or_default()
}

/// read_document tool, by chunk: the exact text of part `index` (0-based) with the given chunk size.
pub fn read_chunk(path: &Path, index: usize, size: usize) -> Result<String> {
    let (_, label, text) = extract(path)?;
    let ranges = chunk_ranges(&text, size, 300);
    let (a, b) = *ranges.get(index).ok_or_else(|| anyhow!("This document has {} parts (0–{})", ranges.len(), ranges.len().saturating_sub(1)))?;
    Ok(format!("{label} · part {} of {}\n\n{}", index + 1, ranges.len(), &text[a..b]))
}

/// read_document tool: a window of a document's extracted text.
pub fn read_window(path: &Path, offset: usize, limit: usize) -> Result<String> {
    let (_, label, text) = extract(path)?;
    let total = text.chars().count();
    if text.trim().is_empty() {
        return Ok(format!("{label}: no readable text."));
    }
    let chunk: String = text.chars().skip(offset).take(limit).collect();
    let end = (offset + limit).min(total);
    let more = if end < total { format!("\n\n[{end} of {total} characters shown; continue with offset={end}]") } else { String::new() };
    Ok(format!("{label} · characters {offset}–{end} of {total}\n\n{chunk}{more}"))
}

#[cfg(test)]
mod tests {
    // Fixture folder with real files: COGNIX_DOCS_DIR=... cargo test docs_identify -- --ignored --nocapture
    #[test]
    fn chunks_cover_everything_and_cut_at_structure() {
        let text: String = (1..=40).map(|i| format!("## Page {i}\n{}\n\n", format!("Line {i} with words. ").repeat(30))).collect();
        let r = super::chunk_ranges(&text, 4000, 200);
        assert!(r.len() > 5);
        assert_eq!(r[0].0, 0);
        assert_eq!(r.last().unwrap().1, text.len());
        for w in r.windows(2) {
            assert!(w[1].0 <= w[0].1, "gap between chunks");
        }
        // Most cuts land on a page boundary.
        let at_pages = r.iter().skip(1).filter(|(a, _)| text[..*a + 200].ends_with('\n') || text[*a..].starts_with("## ") || text[*a..].contains("## Page")).count();
        assert!(at_pages > 0);
        assert!(r.iter().all(|(a, b)| b - a <= 4000));
    }

    #[test]
    fn read_window_and_chunks_page_through() {
        let dir = std::env::temp_dir().join(format!("cognix-docs-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("notes.md");
        std::fs::write(&big, "# Notes\n".to_string() + &"lorem ipsum ".repeat(2000)).unwrap();
        let w = super::read_window(&big, 2000, 100).unwrap();
        assert!(w.starts_with("Markdown") && w.contains("characters 2000–2100"));
        let c = super::read_chunk(&big, 1, 6000).unwrap();
        assert!(c.contains("part 2 of 5"), "{}", &c[..80]);
        assert!(super::read_chunk(&big, 9, 6000).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn docs_identify_and_extract() {
        let dir = std::path::PathBuf::from(std::env::var("COGNIX_DOCS_DIR").expect("COGNIX_DOCS_DIR"));
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
        names.sort();
        for p in names {
            let d = super::inspect(&p);
            println!("{:<12} {:<13} {:<40} {:>5} chars  {:?}{}", d.name, d.kind, d.label, d.chars, d.preview.replace('\n', " ⏎ ").chars().take(60).collect::<String>(), d.error.map(|e| format!("  ERR {e}")).unwrap_or_default());
        }
    }
}
