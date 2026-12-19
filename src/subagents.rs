//! Sous-agents rattachés à une session :
//! - Claude (outil Agent) : `<transcript sans .jsonl>/subagents/agent-*.meta.json`,
//!   écrits par Claude Code lui-même ;
//! - Gemini (`agy -p` lancé depuis Bash ou PowerShell) : fichiers `*.gemini`
//!   écrits par le hook dans le dossier d'état.

use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::status::{self, Agent, State};
use crate::transcript;

/// Un sous-agent fini reste visible ce temps-là, pour qu'on voie qu'il a fini.
pub const SHOW_DONE_SECS: u64 = 30;
/// Sans écriture dans son transcript depuis ce temps, un sous-agent est mort.
const CLAUDE_STALE_SECS: u64 = 10 * 60;
/// Un Gemini qui tourne depuis plus longtemps est considéré comme perdu.
const GEMINI_STALE_SECS: u64 = 60 * 60;
const GEMINI_EXT: &str = "gemini";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Claude,
    Gemini,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Sub {
    pub id: String,
    /// `session_id` de la session parente.
    pub parent: String,
    pub kind: Kind,
    /// Type d'agent (« Explore », « Agent ») ou « Gemini ».
    pub name: String,
    /// Ce qu'on lui a demandé (description de l'appel).
    pub detail: String,
    pub started: u64,
    /// 0 tant qu'il tourne.
    pub ended: u64,
    /// Son propre transcript `.jsonl` (vide pour Gemini, qui n'en a pas).
    pub transcript: String,
}

impl Sub {
    pub fn state(&self) -> State {
        if self.ended == 0 {
            State::Work
        } else {
            State::Done
        }
    }

    /// Agent à montrer dans la popup quand on clique sur ce sous-agent :
    /// sa propre conversation, en lecture seule. `None` s'il n'a pas de
    /// transcript (Gemini) : la popup montre alors la session parente.
    pub fn as_agent(&self, parent: &Agent) -> Option<Agent> {
        if self.transcript.is_empty() {
            return None;
        }
        Some(Agent {
            id: self.id.clone(),
            project: parent.project.clone(),
            cwd: parent.cwd.clone(),
            state: self.state(),
            // Sert de titre à la popup (« Explore · projet »).
            detail: self.name.clone(),
            since: if self.ended == 0 { self.started } else { self.ended },
            started: self.started,
            updated: self.ended.max(self.started),
            transcript_path: self.transcript.clone(),
            last_response: String::new(),
            window: parent.window,
        })
    }
}

/// Tous les sous-agents à afficher, dans l'ordre de lancement.
pub fn collect(agents: &[Agent], now: u64) -> Vec<Sub> {
    let mut out = Vec::new();
    for a in agents {
        out.extend(claude_subs(a, now));
    }
    out.extend(gemini_subs(agents, now));
    out.retain(|s| s.ended == 0 || now.saturating_sub(s.ended) <= SHOW_DONE_SECS);
    out.sort_by(|a, b| a.started.cmp(&b.started).then_with(|| a.id.cmp(&b.id)));
    out
}

// ---------------------------------------------------------------------------
// Claude
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Meta {
    agent_type: String,
    description: String,
    finished: bool,
    background: bool,
}

thread_local! {
    /// Chemin du `.meta.json` → ((date de modification, taille), contenu lu).
    static META_CACHE: RefCell<HashMap<PathBuf, (Stamp, Meta)>> = Default::default();
}

type Stamp = (SystemTime, u64);

fn stamp(p: &Path) -> Option<Stamp> {
    let m = fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Le `.meta.json` et sa date d'écriture (s), ou rien s'il est absent ou
/// pas encore lisible (on réessaiera au prochain passage).
fn read_meta(path: &Path) -> Option<(Meta, u64)> {
    let st = stamp(path)?;
    if let Some(meta) = META_CACHE.with(|c| c.borrow().get(path).filter(|e| e.0 == st).map(|e| e.1.clone())) {
        return Some((meta, secs(st.0)));
    }
    let v = serde_json::from_str::<Value>(&fs::read_to_string(path).ok()?).ok()?;
    let meta = parse_meta(&v);
    META_CACHE.with(|c| c.borrow_mut().insert(path.to_path_buf(), (st, meta.clone())));
    Some((meta, secs(st.0)))
}

fn parse_meta(v: &Value) -> Meta {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Meta {
        agent_type: s("agentType"),
        description: s("description"),
        finished: v.get("finished").and_then(Value::as_bool) == Some(true),
        background: s("requestShape") == "background",
    }
}

/// « general-purpose » → « Agent », « Explore » reste « Explore ».
fn pretty_type(t: &str) -> String {
    match t {
        "" | "general-purpose" | "claude" => "Agent".to_string(),
        "fork" => "Fork".to_string(),
        other => {
            let mut c = other.chars();
            match c.next() {
                Some(f) => f.to_uppercase().chain(c).collect(),
                None => String::new(),
            }
        }
    }
}

fn subagents_dir(agent: &Agent) -> Option<PathBuf> {
    let t = transcript::find_transcript(agent)?;
    Some(t.with_extension("").join("subagents"))
}

fn claude_subs(agent: &Agent, now: u64) -> Vec<Sub> {
    let mut out = Vec::new();
    let Some(dir) = subagents_dir(agent) else { return out };
    let Ok(entries) = fs::read_dir(&dir) else { return out };
    let parent_busy = matches!(agent.state, State::Work | State::Wait);
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        let Some(stem) = name.strip_suffix(".jsonl") else { continue };
        let Ok(md) = entry.metadata() else { continue };
        let Ok(modified) = md.modified() else { continue };
        let last = secs(modified);
        // Vieux transcript : fini depuis longtemps ou mort, inutile de lire la suite.
        if now.saturating_sub(last) > CLAUDE_STALE_SECS {
            continue;
        }
        let (meta, meta_time) = read_meta(&dir.join(format!("{stem}.meta.json"))).unwrap_or_default();
        // Interrompu avec sa session (un sous-agent au premier plan ne survit
        // pas à la fin du tour de son parent).
        let killed = !meta.finished && !parent_busy && !meta.background;
        let ended = if meta.finished || killed { last.max(meta_time).max(1) } else { 0 };
        out.push(Sub {
            id: format!("{}/{}", agent.id, stem),
            parent: agent.id.clone(),
            kind: Kind::Claude,
            name: pretty_type(&meta.agent_type),
            detail: meta.description,
            started: md.created().map(secs).unwrap_or(last),
            ended,
            transcript: path.to_string_lossy().into_owned(),
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Gemini
// ---------------------------------------------------------------------------

/// Vrai si la commande lance Gemini en mode non interactif (`agy -p …`).
/// `agy` doit être la commande d'un segment (`;`, `&&`, `|`, saut de ligne),
/// pas un simple mot dans un `echo` ou une chaîne.
pub fn is_gemini_command(cmd: &str) -> bool {
    let is_agy = |t: &str| {
        let base = t.rsplit(['/', '\\']).next().unwrap_or(t).to_ascii_lowercase();
        base == "agy" || base == "agy.exe"
    };
    cmd.split(|c: char| matches!(c, ';' | '|' | '&' | '\n' | '('))
        .any(|segment| {
            let mut tokens = segment
                .split(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | '`'))
                .filter(|t| !t.is_empty());
            tokens.next().is_some_and(is_agy) && tokens.any(|t| matches!(t, "-p" | "--prompt" | "--print"))
        })
}

fn gemini_file(session: &str, tool_use_id: &str) -> PathBuf {
    status::status_dir().join(format!("{}.{}.{GEMINI_EXT}", status::sanitize(session), status::sanitize(tool_use_id)))
}

/// Appelé par le hook sur `PreToolUse` / `PostToolUse` d'un outil shell.
pub fn on_tool_hook(v: &Value, session: &str, event: &str) {
    let tool = v.get("tool_name").and_then(Value::as_str).unwrap_or("");
    if !matches!(tool, "Bash" | "PowerShell") {
        return;
    }
    let input = v.get("tool_input");
    let cmd = input.and_then(|i| i.get("command")).and_then(Value::as_str).unwrap_or("");
    if !is_gemini_command(cmd) {
        return;
    }
    let now = status::now();
    let fallback = format!("gemini{now}_{}", std::process::id());
    let tool_use_id = v.get("tool_use_id").and_then(Value::as_str).unwrap_or(&fallback);
    let path = gemini_file(session, tool_use_id);
    match event {
        "PreToolUse" => {
            let description = input.and_then(|i| i.get("description")).and_then(Value::as_str).unwrap_or("");
            let background = input.and_then(|i| i.get("run_in_background")).and_then(Value::as_bool) == Some(true);
            let obj = json!({
                "parent": session,
                "detail": description,
                "started": now,
                "background": background,
                "ended": 0,
            });
            let _ = fs::create_dir_all(status::status_dir());
            write_atomic(&path, &obj.to_string());
        }
        "PostToolUse" => {
            let Some(mut obj) = fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
                return;
            };
            // En arrière-plan, la commande rend la main tout de suite :
            // c'est la fin du processus `agy` qui dira quand il a fini.
            if obj.get("background").and_then(Value::as_bool) == Some(true) {
                return;
            }
            obj["ended"] = json!(now);
            write_atomic(&path, &obj.to_string());
        }
        _ => {}
    }
}

/// Fichier temporaire puis renommage : la barre ne lit jamais un JSON coupé.
fn write_atomic(path: &Path, text: &str) {
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    if fs::write(&tmp, text).is_ok() && fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
        let _ = fs::write(path, text);
    }
}

/// Supprime les fichiers Gemini d'une session qui se ferme.
pub fn remove_for(session: &str) {
    let prefix = format!("{}.", status::sanitize(session));
    let Ok(entries) = fs::read_dir(status::status_dir()) else { return };
    for e in entries.flatten() {
        let p = e.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with(&prefix) && p.extension().and_then(|x| x.to_str()) == Some(GEMINI_EXT) {
            let _ = fs::remove_file(&p);
        }
    }
}

fn gemini_subs(agents: &[Agent], now: u64) -> Vec<Sub> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(status::status_dir()) else { return out };
    let mut agy_running: Option<bool> = None;
    for e in entries.flatten() {
        let path = e.path();
        if path.extension().and_then(|x| x.to_str()) != Some(GEMINI_EXT) {
            continue;
        }
        let Some(mut v) = fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
            let _ = fs::remove_file(&path);
            continue;
        };
        let parent = v.get("parent").and_then(Value::as_str).unwrap_or("").to_string();
        let parent_waits = agents.iter().any(|a| a.id == parent && a.state == State::Wait);
        let started = v.get("started").and_then(Value::as_u64).unwrap_or(0);
        let mut ended = v.get("ended").and_then(Value::as_u64).unwrap_or(0);
        if !agents.iter().any(|a| a.id == parent) || (ended > 0 && now.saturating_sub(ended) > SHOW_DONE_SECS) {
            let _ = fs::remove_file(&path);
            continue;
        }
        if ended == 0 {
            // Plus aucun `agy` en vie (fini en arrière-plan, ou interrompu),
            // ou lancé il y a trop longtemps : on le marque fini.
            // Pendant une demande de permission, `agy` n'est pas encore lancé.
            let young = now.saturating_sub(started) < 5 || parent_waits;
            let alive = young || *agy_running.get_or_insert_with(|| process_running("agy.exe"));
            if !alive || now.saturating_sub(started) > GEMINI_STALE_SECS {
                ended = now;
                v["ended"] = json!(now);
                write_atomic(&path, &v.to_string());
            }
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
        out.push(Sub {
            id: stem,
            parent,
            kind: Kind::Gemini,
            name: "Gemini".to_string(),
            detail: v.get("detail").and_then(Value::as_str).unwrap_or("").to_string(),
            started,
            ended,
            transcript: String::new(),
        });
    }
    out
}

/// Un processus de ce nom tourne-t-il ? (Win32 ToolHelp.)
fn process_running(exe: &str) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return true };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        let mut ok = Process32FirstW(snap, &mut entry).is_ok();
        while ok {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(exe) {
                found = true;
                break;
            }
            ok = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_gemini_commands() {
        assert!(is_gemini_command("agy -p \"hello\" --mode plan"));
        assert!(is_gemini_command("cd x && agy -p \"$(cat p.txt)\" --output-format json > r.json"));
        assert!(is_gemini_command("& 'C:\\Users\\a\\AppData\\Local\\agy\\bin\\agy.exe' --prompt hi"));
        assert!(!is_gemini_command("agy login"));
        assert!(!is_gemini_command("which agy"));
        assert!(!is_gemini_command("cargo test -p agy-core"));
        assert!(!is_gemini_command("echo \"agy -p hi\""));
        assert!(!is_gemini_command("echo agy && cargo test -p x"));
        assert!(is_gemini_command("S=/tmp/x; agy -p \"$(cat $S/p.txt)\" --mode plan > $S/r.json; python -c x"));
    }

    #[test]
    fn reads_subagent_meta() {
        let v: Value = serde_json::from_str(
            r#"{"agentType":"general-purpose","description":"Research X","requestShape":"background","finished":true}"#,
        )
        .unwrap();
        let m = parse_meta(&v);
        assert_eq!((m.agent_type.as_str(), m.description.as_str(), m.finished, m.background), ("general-purpose", "Research X", true, true));
        assert_eq!(pretty_type(&m.agent_type), "Agent");
        assert_eq!(pretty_type("Explore"), "Explore");
        assert_eq!(pretty_type("ui-trend-scout"), "Ui-trend-scout");
    }
}
