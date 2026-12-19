//! Lecture du transcript `.jsonl` de Claude Code : fil de conversation
//! complet, lu au fil de l'eau.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::status::{self, Agent};

/// Convertit un chemin de projet en nom de dossier `~/.claude/projects/<clé>`.
fn project_key(cwd: &str) -> String {
    cwd.trim_end_matches(['\\', '/'])
        .chars()
        .map(|c| match c {
            ':' | '\\' | '/' => '-',
            other => other,
        })
        .collect()
}

/// Trouve le fichier `.jsonl` correspondant à la session.
pub fn find_transcript(agent: &Agent) -> Option<PathBuf> {
    if !agent.transcript_path.is_empty() {
        let p = PathBuf::from(&agent.transcript_path);
        if p.is_file() {
            return Some(p);
        }
    }
    let id = status::sanitize(&agent.id);
    if id.is_empty() {
        return None;
    }
    let file_name = format!("{id}.jsonl");
    let projects_dir = status::claude_dir().join("projects");

    if !agent.cwd.is_empty() {
        let direct = projects_dir.join(project_key(&agent.cwd)).join(&file_name);
        if direct.is_file() {
            return Some(direct);
        }
    }

    let entries = fs::read_dir(&projects_dir).ok()?;
    for entry in entries.flatten() {
        let candidate = entry.path().join(&file_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Interruption (Échap) : Claude Code n'envoie aucun hook `Stop`, il écrit
// seulement « [Request interrupted by user…] » dans le transcript.
// ---------------------------------------------------------------------------

const INTERRUPT_MARK: &str = "[Request interrupted by user";
const INTERRUPT_TAIL: u64 = 64 * 1024;

thread_local! {
    /// Taille du fichier au dernier examen → horodatage de l'interruption
    /// finale (s), pour ne pas relire le fichier s'il n'a pas bougé.
    static INTERRUPT_CACHE: std::cell::RefCell<std::collections::HashMap<PathBuf, (u64, Option<u64>)>> =
        Default::default();
}

/// Vrai si le dernier message de la conversation est une interruption
/// survenue pendant l'état actuel (`agent.since`).
pub fn interrupted(agent: &Agent) -> bool {
    let Some(path) = find_transcript(agent) else { return false };
    let Ok(len) = fs::metadata(&path).map(|m| m.len()) else { return false };
    let cached = INTERRUPT_CACHE.with(|c| c.borrow().get(&path).filter(|e| e.0 == len).map(|e| e.1));
    let ts = match cached {
        Some(ts) => ts,
        None => {
            let ts = read_tail(&path, len).and_then(|t| last_interruption(&t));
            INTERRUPT_CACHE.with(|c| c.borrow_mut().insert(path, (len, ts)));
            ts
        }
    };
    ts.is_some_and(|t| t >= agent.since)
}

fn read_tail(path: &Path, len: u64) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let start = len.saturating_sub(INTERRUPT_TAIL);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    f.take(INTERRUPT_TAIL).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Si le dernier message utile (hors sous-agents et méta) est une interruption,
/// renvoie son horodatage en secondes Unix (0 s'il est absent ou illisible).
fn last_interruption(text: &str) -> Option<u64> {
    for line in text.lines().rev() {
        let line = line.trim();
        if !(line.contains("\"user\"") || line.contains("\"assistant\"")) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v.get("isSidechain").and_then(Value::as_bool) == Some(true)
            || v.get("isMeta").and_then(Value::as_bool) == Some(true)
        {
            continue;
        }
        let kind = v.get("type").and_then(Value::as_str);
        if kind != Some("user") && kind != Some("assistant") {
            continue;
        }
        if kind == Some("assistant") {
            return None;
        }
        let content = v.get("message").and_then(|m| m.get("content"));
        let is_mark = match content {
            Some(Value::String(s)) => s.trim_start().starts_with(INTERRUPT_MARK),
            Some(Value::Array(blocks)) => blocks.iter().any(|b| {
                b.get("type").and_then(Value::as_str) == Some("text")
                    && b.get("text").and_then(Value::as_str).is_some_and(|t| t.trim_start().starts_with(INTERRUPT_MARK))
            }),
            _ => false,
        };
        if !is_mark {
            return None;
        }
        return Some(v.get("timestamp").and_then(Value::as_str).and_then(parse_iso).unwrap_or(0));
    }
    None
}

/// `2026-12-19T10:11:12.345Z` → secondes Unix (UTC uniquement).
fn parse_iso(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hh, mm, ss) = (num(11..13)?, num(14..16)?, num(17..19)?);
    // Jours depuis 1970-01-01 (algorithme de Howard Hinnant).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    u64::try_from(days * 86400 + hh * 3600 + mm * 60 + ss).ok()
}

// ---------------------------------------------------------------------------
// Fil de conversation complet, lu au fil de l'eau.
// ---------------------------------------------------------------------------

/// Taille lue à la fin du transcript au premier chargement. Les résultats
/// d'outils prennent presque toute la place : il faut lire large pour
/// retrouver les premiers prompts d'une longue session.
const CHAT_INITIAL_TAIL: u64 = 64 * 1024 * 1024;
/// Nombre d'éléments gardés en mémoire (les plus anciens sont oubliés).
const CHAT_MAX_ITEMS: usize = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolStatus {
    Running,
    Ok,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ChatItem {
    /// Prompt envoyé par l'utilisateur.
    User(String),
    /// Texte de réponse de Claude (Markdown).
    Assistant(String),
    /// Bloc de réflexion (thinking).
    Thinking(String),
    /// Appel d'outil, avec un résumé court (« users.ts », « cargo test »…).
    Tool {
        id: String,
        name: String,
        summary: String,
        status: ToolStatus,
    },
    /// Message d'erreur local (jamais produit par le transcript).
    Error(String),
}

/// `<session>/subagents/agent-*.jsonl` : transcript d'un sous-agent Claude.
fn is_subagent_transcript(path: &Path) -> bool {
    path.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str()) == Some("subagents")
}

/// Lecture incrémentale d'un transcript `.jsonl` : seules les nouvelles lignes
/// sont lues à chaque appel de [`ChatLog::update`].
#[derive(Default)]
pub struct ChatLog {
    path: Option<PathBuf>,
    offset: u64,
    partial: Vec<u8>,
    pub items: Vec<ChatItem>,
    /// Incrémenté à chaque changement de `items`.
    pub version: u64,
    /// Transcript d'un sous-agent : toutes ses lignes sont « sidechain ».
    sidechain: bool,
}

impl ChatLog {
    pub fn new() -> Self {
        Self::default()
    }

    fn clear(&mut self) {
        self.offset = 0;
        self.partial.clear();
        self.items.clear();
    }

    /// Relit les nouvelles lignes de `path`. Renvoie `true` si `items` a changé.
    pub fn update(&mut self, path: Option<&Path>) -> bool {
        let mut changed = false;
        let Some(path) = path else {
            if self.path.take().is_some() {
                self.clear();
                self.version = self.version.wrapping_add(1);
                return true;
            }
            return false;
        };
        if self.path.as_deref() != Some(path) {
            self.clear();
            self.path = Some(path.to_path_buf());
            self.sidechain = is_subagent_transcript(path);
            changed = true;
        }
        let read = (|| -> Option<(u64, Vec<u8>, bool)> {
            let mut file = File::open(path).ok()?;
            let len = file.metadata().ok()?.len();
            if len < self.offset {
                // Fichier réécrit ou tronqué : on repart de zéro.
                self.clear();
                changed = true;
            }
            if len == self.offset {
                return None;
            }
            let mut start = self.offset;
            let mut skip_first = false;
            if start == 0 && len > CHAT_INITIAL_TAIL {
                start = len - CHAT_INITIAL_TAIL;
                skip_first = true;
            }
            file.seek(SeekFrom::Start(start)).ok()?;
            let mut buf = Vec::with_capacity((len - start) as usize);
            file.take(len - start).read_to_end(&mut buf).ok()?;
            Some((start + buf.len() as u64, buf, skip_first))
        })();

        if let Some((new_offset, buf, skip_first)) = read {
            self.offset = new_offset;
            let mut data = std::mem::take(&mut self.partial);
            data.extend_from_slice(&buf);
            let mut slice = &data[..];
            if skip_first {
                // Première ligne potentiellement coupée.
                slice = match slice.iter().position(|&b| b == b'\n') {
                    Some(i) => &slice[i + 1..],
                    None => &[],
                };
            }
            let (complete, rest) = match slice.iter().rposition(|&b| b == b'\n') {
                Some(i) => (&slice[..=i], &slice[i + 1..]),
                None => (&slice[..0], slice),
            };
            if rest.len() < 32 * 1024 * 1024 {
                self.partial = rest.to_vec();
            }
            let text = String::from_utf8_lossy(complete);
            if self.ingest(&text) {
                changed = true;
            }
        }
        if changed {
            self.version = self.version.wrapping_add(1);
        }
        changed
    }

    /// Ajoute des lignes JSONL complètes. Renvoie `true` si `items` a changé.
    pub fn ingest(&mut self, text: &str) -> bool {
        let mut changed = false;
        for line in text.lines() {
            if self.push_line(line) {
                changed = true;
            }
        }
        if self.items.len() > CHAT_MAX_ITEMS {
            let extra = self.items.len() - CHAT_MAX_ITEMS;
            self.items.drain(..extra);
        }
        changed
    }

    fn push_line(&mut self, line: &str) -> bool {
        let line = line.trim();
        if line.is_empty() || !(line.contains("\"user\"") || line.contains("\"assistant\"")) {
            return false;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return false;
        };
        if (!self.sidechain && v.get("isSidechain").and_then(Value::as_bool) == Some(true))
            || v.get("isMeta").and_then(Value::as_bool) == Some(true)
            || v.get("isCompactSummary").and_then(Value::as_bool) == Some(true)
        {
            return false;
        }
        let Some(content) = v.get("message").and_then(|m| m.get("content")) else {
            return false;
        };
        match v.get("type").and_then(Value::as_str) {
            Some("user") => self.push_user(content),
            Some("assistant") => self.push_assistant(content),
            _ => false,
        }
    }

    fn push_user(&mut self, content: &Value) -> bool {
        let mut changed = false;
        match content {
            Value::String(s) => {
                if let Some(t) = clean_user_text(s) {
                    self.items.push(ChatItem::User(t));
                    changed = true;
                }
            }
            Value::Array(blocks) => {
                let mut texts = Vec::new();
                for b in blocks {
                    match b.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(t) = b.get("text").and_then(Value::as_str).and_then(clean_user_text) {
                                texts.push(t);
                            }
                        }
                        Some("image") => texts.push("[image]".to_string()),
                        Some("tool_result") => {
                            let id = b.get("tool_use_id").and_then(Value::as_str).unwrap_or("");
                            let is_err = b.get("is_error").and_then(Value::as_bool) == Some(true);
                            let status = if is_err { ToolStatus::Error } else { ToolStatus::Ok };
                            for item in self.items.iter_mut().rev() {
                                if let ChatItem::Tool { id: tid, status: st, .. } = item {
                                    if tid == id {
                                        if *st != status {
                                            *st = status;
                                            changed = true;
                                        }
                                        break;
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if !texts.is_empty() {
                    self.items.push(ChatItem::User(texts.join("\n")));
                    changed = true;
                }
            }
            _ => {}
        }
        changed
    }

    fn push_assistant(&mut self, content: &Value) -> bool {
        let mut changed = false;
        let blocks: Vec<Value> = match content {
            Value::String(s) => vec![serde_json::json!({"type": "text", "text": s})],
            Value::Array(b) => b.clone(),
            _ => return false,
        };
        for b in &blocks {
            match b.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let t = b.get("text").and_then(Value::as_str).unwrap_or("").trim();
                    if !t.is_empty() && t != "(no content)" {
                        self.items.push(ChatItem::Assistant(t.to_string()));
                        changed = true;
                    }
                }
                Some("thinking") => {
                    let t = b.get("thinking").and_then(Value::as_str).unwrap_or("").trim();
                    if !t.is_empty() {
                        self.items.push(ChatItem::Thinking(t.to_string()));
                        changed = true;
                    }
                }
                Some("tool_use") => {
                    let name = b.get("name").and_then(Value::as_str).unwrap_or("Outil");
                    let input = b.get("input").cloned().unwrap_or(Value::Null);
                    self.items.push(ChatItem::Tool {
                        id: b.get("id").and_then(Value::as_str).unwrap_or("").to_string(),
                        name: short_tool_name(name),
                        summary: tool_summary(&input),
                        status: ToolStatus::Running,
                    });
                    changed = true;
                }
                _ => {}
            }
        }
        changed
    }
}

/// `mcp__serveur__outil` → `outil`.
fn short_tool_name(name: &str) -> String {
    match name.strip_prefix("mcp__") {
        Some(rest) => rest.rsplit("__").next().unwrap_or(rest).to_string(),
        None => name.to_string(),
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// Résumé court de l'entrée d'un outil, pour une seule ligne.
fn tool_summary(input: &Value) -> String {
    let s = |k: &str| input.get(k).and_then(Value::as_str).filter(|v| !v.trim().is_empty());
    let raw = if let Some(p) = s("file_path").or_else(|| s("notebook_path")).or_else(|| s("path")) {
        Path::new(p)
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| p.to_string())
    } else if let Some(c) = s("command") {
        c.lines().next().unwrap_or("").to_string()
    } else if let Some(v) = s("description")
        .or_else(|| s("pattern"))
        .or_else(|| s("query"))
        .or_else(|| s("url"))
        .or_else(|| s("skill"))
        .or_else(|| s("prompt"))
    {
        v.lines().next().unwrap_or("").to_string()
    } else if let Some(todos) = input.get("todos").and_then(Value::as_array) {
        format!("{} tâches", todos.len())
    } else {
        String::new()
    };
    truncate_chars(&raw, 120)
}

/// Retire les blocs `<tag>…</tag>`.
fn strip_tag_blocks(s: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(&open) {
        out.push_str(&rest[..i]);
        match rest[i..].find(&close) {
            Some(j) => rest = &rest[i + j + close.len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn between<'a>(s: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let i = s.find(open)? + open.len();
    let j = s[i..].find(close)?;
    Some(&s[i..i + j])
}

/// Nettoie un message utilisateur : retire les rappels système, transforme les
/// commandes slash en `/nom args`, ignore les sorties techniques.
fn clean_user_text(s: &str) -> Option<String> {
    let t = strip_tag_blocks(s, "system-reminder");
    if let Some(name) = between(&t, "<command-name>", "</command-name>") {
        let args = between(&t, "<command-args>", "</command-args>").unwrap_or("");
        let cmd = format!("{} {}", name.trim(), args.trim());
        return Some(cmd.trim().to_string()).filter(|c| !c.is_empty());
    }
    // Balises techniques en tête (`<artifact-view-context …>…</…>`,
    // `<local-command-stdout>`…) : on les retire et on garde le texte qui suit.
    let mut rest = t.trim();
    while let Some(after) = rest.strip_prefix('<') {
        let tag: String = after
            .chars()
            .take_while(|c| *c != '>' && *c != '/' && !c.is_whitespace())
            .collect();
        if !tag.contains('-') {
            break;
        }
        let Some(gt) = rest.find('>') else { return None };
        if rest[..gt].ends_with('/') {
            rest = rest[gt + 1..].trim_start();
            continue;
        }
        let close = format!("</{tag}>");
        match rest.find(&close) {
            Some(j) => rest = rest[j + close.len()..].trim_start(),
            // Balise jamais fermée : sortie technique, rien à montrer.
            None => return None,
        }
    }
    let trimmed = rest.trim();
    if trimmed.is_empty() || trimmed.starts_with("This session is being continued from a previous conversation") {
        return None;
    }
    Some(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_log_builds_conversation() {
        let jsonl = r#"{"type":"user","message":{"role":"user","content":"Corrige le bug<system-reminder>ignore</system-reminder>"}}
{"type":"user","isMeta":true,"message":{"role":"user","content":"Caveat"}}
{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Je regarde main.rs"}]}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"C:/x/src/main.rs"}}]}}
{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"sous-agent"}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"mcp__srv__run","input":{"command":"cargo test\nautre"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","is_error":true,"content":"boom"}]}}
{"type":"user","message":{"content":"<command-name>/clear</command-name><command-args></command-args>"}}
{"type":"user","message":{"content":"<local-command-stdout>x</local-command-stdout>"}}
{"type":"user","message":{"content":"<artifact-view-context artifact=\"a1\">\n{\"x\":1}\n</artifact-view-context>\n<artifact-content-authored-by-others/>\nok mais centré"}}
{"type":"user","isCompactSummary":true,"message":{"content":"This session is being continued from a previous conversation"}}
{"type":"assistant","message":{"content":[{"type":"text","text":"C'est corrigé."}]}}
"#;
        let mut log = ChatLog::new();
        assert!(log.ingest(jsonl));
        assert_eq!(
            log.items,
            vec![
                ChatItem::User("Corrige le bug".into()),
                ChatItem::Thinking("Je regarde main.rs".into()),
                ChatItem::Tool { id: "t1".into(), name: "Read".into(), summary: "main.rs".into(), status: ToolStatus::Ok },
                ChatItem::Tool { id: "t2".into(), name: "run".into(), summary: "cargo test".into(), status: ToolStatus::Error },
                ChatItem::User("/clear".into()),
                ChatItem::User("ok mais centré".into()),
                ChatItem::Assistant("C'est corrigé.".into()),
            ]
        );
    }

    #[test]
    fn chat_log_reads_file_incrementally() {
        let dir = std::env::temp_dir().join(format!("agent-bar-chat-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("s.jsonl");
        fs::write(&path, "{\"type\":\"user\",\"message\":{\"content\":\"Salut\"}}\n{\"type\":\"assis").unwrap();
        let mut log = ChatLog::new();
        assert!(log.update(Some(&path)));
        assert_eq!(log.items, vec![ChatItem::User("Salut".into())]);
        assert!(!log.update(Some(&path)));
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut f, b"tant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"Bonjour\"}]}}\n").unwrap();
        drop(f);
        assert!(log.update(Some(&path)));
        assert_eq!(log.items.len(), 2);
        assert_eq!(log.items[1], ChatItem::Assistant("Bonjour".into()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn chat_log_reads_subagent_transcript() {
        let dir = std::env::temp_dir().join(format!("agent-bar-sub-{}", std::process::id())).join("subagents");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("agent-a1.jsonl");
        fs::write(
            &path,
            "{\"type\":\"user\",\"isSidechain\":true,\"message\":{\"content\":\"Explore src\"}}\n\
             {\"type\":\"assistant\",\"isSidechain\":true,\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"Fini\"}]}}\n",
        )
        .unwrap();
        let mut log = ChatLog::new();
        assert!(log.update(Some(&path)));
        assert_eq!(log.items, vec![ChatItem::User("Explore src".into()), ChatItem::Assistant("Fini".into())]);
        let _ = fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn detects_final_interruption() {
        let tool = r#"{"type":"assistant","timestamp":"2026-12-19T10:00:00.000Z","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{}}]}}
{"type":"user","timestamp":"2026-12-19T10:00:05.000Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"no"}]}}
{"type":"user","timestamp":"2026-12-19T10:00:05.500Z","message":{"content":[{"type":"text","text":"[Request interrupted by user for tool use]"}]}}
{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"x"}]}}
"#;
        assert_eq!(last_interruption(tool), parse_iso("2026-12-19T10:00:05Z"));
        let plain = "{\"type\":\"user\",\"message\":{\"content\":\"[Request interrupted by user]\"}}\n";
        assert_eq!(last_interruption(plain), Some(0));
        let resumed = format!("{plain}{{\"type\":\"user\",\"message\":{{\"content\":\"continue\"}}}}\n");
        assert_eq!(last_interruption(&resumed), None);
        let answered = format!("{plain}{{\"type\":\"assistant\",\"message\":{{\"content\":\"ok\"}}}}\n");
        assert_eq!(last_interruption(&answered), None);
    }

    #[test]
    fn parses_iso_timestamps() {
        assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso("2026-12-19T10:11:12.345Z"), Some(1_797_675_072));
        assert_eq!(parse_iso("nope"), None);
    }

    #[test]
    fn encodes_project_key() {
        assert_eq!(
            project_key(r"C:\Users\antoi\Documents\Projets\claude-agent-bar"),
            "C--Users-antoi-Documents-Projets-claude-agent-bar"
        );
        assert_eq!(project_key("C:/code/app/"), "C--code-app");
    }
}
