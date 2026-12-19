//! Fichiers d'état : un JSON par session dans `~/.claude/agent-status/`.
//! Le mode hook les écrit, la barre les lit.

use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Un fichier qui n'a pas bougé depuis 12 h est une session morte : on le supprime.
const DELETE_AFTER_SECS: u64 = 12 * 3600;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Work,
    Wait,
    Done,
    Idle,
    Error,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Work => "work",
            State::Wait => "wait",
            State::Done => "done",
            State::Idle => "idle",
            State::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<State> {
        Some(match s {
            "work" => State::Work,
            "wait" => State::Wait,
            "done" => State::Done,
            "idle" => State::Idle,
            "error" => State::Error,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub id: String,
    pub project: String,
    pub cwd: String,
    pub state: State,
    pub detail: String,
    /// Début de l'état actuel (secondes Unix).
    pub since: u64,
    /// Premier signal de la session : fixe l'ordre dans la barre.
    pub started: u64,
    /// Dernier signal reçu.
    pub updated: u64,
    /// Chemin du fichier `.jsonl` de la conversation, si fourni par les hooks.
    pub transcript_path: String,
    /// Dernière réponse de l'assistant (fallback si le transcript est absent).
    pub last_response: String,
    /// Fenêtre qui héberge la session (terminal, IDE…), en `HWND` ; 0 si inconnue.
    pub window: u64,
}

impl Agent {
    pub fn from_json(v: &Value) -> Option<Agent> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
        let id = s("session_id");
        if id.is_empty() {
            return None;
        }
        Some(Agent {
            id,
            project: s("project"),
            cwd: s("cwd"),
            state: State::parse(&s("state"))?,
            detail: s("detail"),
            since: n("since"),
            started: n("started"),
            updated: n("updated"),
            transcript_path: s("transcript_path"),
            last_response: s("last_response"),
            window: n("window"),
        })
    }

    pub fn to_json(&self) -> Value {
        let mut obj = json!({
            "session_id": self.id,
            "project": self.project,
            "cwd": self.cwd,
            "state": self.state.as_str(),
            "detail": self.detail,
            "since": self.since,
            "started": self.started,
            "updated": self.updated,
        });
        if !self.transcript_path.is_empty() {
            obj["transcript_path"] = json!(self.transcript_path);
        }
        if !self.last_response.is_empty() {
            obj["last_response"] = json!(self.last_response);
        }
        if self.window != 0 {
            obj["window"] = json!(self.window);
        }
        obj
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn claude_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".claude")
}

/// `CLAUDE_AGENT_BAR_DIR` permet de tester sans toucher au vrai dossier.
pub fn status_dir() -> PathBuf {
    match std::env::var_os("CLAUDE_AGENT_BAR_DIR") {
        Some(d) => PathBuf::from(d),
        None => claude_dir().join("agent-status"),
    }
}

/// Garde seulement des caractères sûrs pour un nom de fichier.
pub fn sanitize(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(80)
        .collect()
}

pub fn file_for(id: &str) -> PathBuf {
    status_dir().join(format!("{}.json", sanitize(id)))
}

pub fn read(id: &str) -> Option<Agent> {
    let text = fs::read_to_string(file_for(id)).ok()?;
    Agent::from_json(&serde_json::from_str(&text).ok()?)
}

/// Écrit dans un fichier temporaire puis le renomme, pour que la barre
/// ne lise jamais un fichier à moitié écrit.
pub fn write(agent: &Agent) {
    let dir = status_dir();
    let _ = fs::create_dir_all(&dir);
    let path = file_for(&agent.id);
    let tmp = dir.join(format!("{}.{}.tmp", sanitize(&agent.id), std::process::id()));
    let text = agent.to_json().to_string();
    if fs::write(&tmp, &text).is_err() {
        return;
    }
    for _ in 0..5 {
        if fs::rename(&tmp, &path).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = fs::remove_file(&tmp);
    let _ = fs::write(&path, text);
}

pub fn remove(id: &str) {
    let _ = fs::remove_file(file_for(id));
}

pub fn remove_done() {
    for a in load_all() {
        if a.state == State::Done {
            remove(&a.id);
        }
    }
}

/// Toutes les sessions connues, dans leur ordre d'arrivée.
pub fn load_all() -> Vec<Agent> {
    let now = now();
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(status_dir()) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(agent) = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| Agent::from_json(&v))
        else {
            continue;
        };
        if now.saturating_sub(agent.updated) > DELETE_AFTER_SECS {
            let _ = fs::remove_file(&path);
            continue;
        }
        out.push(agent);
    }
    out.sort_by(|a, b| a.started.cmp(&b.started).then_with(|| a.id.cmp(&b.id)));
    out
}
