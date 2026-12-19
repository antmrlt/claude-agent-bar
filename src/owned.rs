//! Agents lancés depuis la barre (« Nouvel agent… ») et demandes d'autorisation
//! auxquelles on répond dans la popup.
//!
//! Un agent de la barre n'a pas d'autre fenêtre : chaque message part dans un
//! `claude -p` lancé par la popup. Quand Claude veut utiliser un outil qui
//! demande une autorisation, le hook `PermissionRequest` écrit une demande dans
//! `agent-status/requests/`, attend la réponse que la popup y dépose, puis la
//! rend à Claude Code.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::status::{self, Agent, State};

/// Posée sur les `claude -p` des agents de la barre : leurs hooks savent
/// qu'une demande d'autorisation peut attendre une réponse dans la popup.
pub const OWNED_ENV: &str = "CLAUDE_AGENT_BAR_OWNED";

/// Identifiant aléatoire au format UUID v4 (exigé par `claude --session-id`).
pub fn new_uuid() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut bytes = [0u8; 16];
    for (i, chunk) in bytes.chunks_mut(8).enumerate() {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(nanos);
        h.write_usize(i);
        h.write_u32(std::process::id());
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

fn marker(id: &str) -> PathBuf {
    status::status_dir().join(format!("{}.owned", status::sanitize(id)))
}

/// L'agent a-t-il été lancé depuis la barre ? (Sinon la popup reste en lecture seule.)
pub fn is_owned(id: &str) -> bool {
    !id.is_empty() && marker(id).is_file()
}

fn last_folder_file() -> PathBuf {
    status::claude_dir().join("agent-bar-last-folder.txt")
}

pub fn last_folder() -> Option<String> {
    let s = fs::read_to_string(last_folder_file()).ok()?;
    let s = s.trim().to_string();
    Path::new(&s).is_dir().then_some(s)
}

fn chat_marker(id: &str) -> PathBuf {
    status::status_dir().join(format!("{}.chat", status::sanitize(id)))
}

/// Agent de discussion : un assistant sans outils de code ni projet.
pub fn is_chat(id: &str) -> bool {
    !id.is_empty() && chat_marker(id).is_file()
}

/// Dossier neutre des discussions : pas de `CLAUDE.md` de projet, et leurs
/// transcripts ne se mêlent pas à ceux d'un projet.
pub fn chat_dir() -> PathBuf {
    status::claude_dir().join("agent-bar-chat")
}

/// Crée un agent de la barre dans `cwd`. Il apparaît aussitôt dans la barre,
/// « en attente » de son premier message.
pub fn create(cwd: &str) -> Agent {
    let project = Path::new(cwd.trim_end_matches(['\\', '/']))
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| "agent".to_string());
    let agent = create_with_id(new_uuid(), cwd, project, "Nouvel agent : écris-lui");
    let _ = fs::write(last_folder_file(), cwd);
    agent
}

/// Crée un agent de discussion (« Nouvelle discussion… »).
pub fn create_chat() -> Agent {
    let dir = chat_dir();
    let _ = fs::create_dir_all(&dir);
    let id = new_uuid();
    // Marqueur posé avant le fichier d'état : la popup sait tout de suite
    // qu'il faut lancer Claude en mode discussion.
    let _ = fs::create_dir_all(status::status_dir());
    let _ = fs::write(chat_marker(&id), "");
    create_with_id(id, &dir.to_string_lossy(), "Discussion".to_string(), "Pose-lui une question")
}

fn create_with_id(id: String, cwd: &str, project: String, detail: &str) -> Agent {
    let now = status::now();
    let agent = Agent {
        id: id.clone(),
        project,
        cwd: cwd.to_string(),
        state: State::Wait,
        detail: detail.to_string(),
        since: now,
        started: now,
        updated: now,
        transcript_path: String::new(),
        last_response: String::new(),
        window: 0,
    };
    let _ = fs::create_dir_all(status::status_dir());
    let _ = fs::write(marker(&id), cwd);
    status::write(&agent);
    agent
}

// ---------------------------------------------------------------------------
// Demandes d'autorisation
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PermRequest {
    pub id: String,
    pub session_id: String,
    pub tool: String,
    pub detail: String,
}

fn requests_dir() -> PathBuf {
    status::status_dir().join("requests")
}

fn request_file(req: &PermRequest) -> PathBuf {
    requests_dir().join(format!("{}.{}.json", status::sanitize(&req.session_id), status::sanitize(&req.id)))
}

fn answer_file(request_id: &str) -> PathBuf {
    requests_dir().join(format!("{}.answer", status::sanitize(request_id)))
}

/// Détail lisible de l'entrée d'un outil (commande complète, fichier…).
pub fn tool_detail(input: &Value) -> String {
    let s = |k: &str| input.get(k).and_then(Value::as_str).filter(|v| !v.trim().is_empty());
    let raw = s("command")
        .or_else(|| s("file_path"))
        .or_else(|| s("notebook_path"))
        .or_else(|| s("url"))
        .or_else(|| s("pattern"))
        .or_else(|| s("query"))
        .or_else(|| s("description"))
        .map(str::to_string)
        .unwrap_or_else(|| if input.is_null() { String::new() } else { input.to_string() });
    let raw = raw.trim();
    if raw.chars().count() > 400 {
        let mut out: String = raw.chars().take(400).collect();
        out.push('…');
        out
    } else {
        raw.to_string()
    }
}

pub fn write_request(req: &PermRequest) {
    let _ = fs::create_dir_all(requests_dir());
    let v = json!({ "id": req.id, "session_id": req.session_id, "tool": req.tool, "detail": req.detail });
    let _ = fs::write(request_file(req), v.to_string());
}

/// Plus ancienne demande en attente pour cette session (Claude peut en
/// envoyer plusieurs à la fois quand il lance des outils en parallèle).
pub fn read_request(session_id: &str) -> Option<PermRequest> {
    let prefix = format!("{}.", status::sanitize(session_id));
    let mut best: Option<(std::time::SystemTime, PermRequest)> = None;
    for entry in fs::read_dir(requests_dir()).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(&prefix) || !name.ends_with(".json") {
            continue;
        }
        let Ok(text) = fs::read_to_string(entry.path()) else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let req = PermRequest { id: s("id"), session_id: s("session_id"), tool: s("tool"), detail: s("detail") };
        if req.id.is_empty() || req.session_id != session_id {
            continue;
        }
        let t = entry.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().map_or(true, |(bt, _)| t < *bt) {
            best = Some((t, req));
        }
    }
    best.map(|(_, r)| r)
}

/// La demande est-elle toujours là ? (La popup peut l'avoir retirée.)
pub fn request_exists(req: &PermRequest) -> bool {
    request_file(req).is_file()
}

/// Réponse de la popup.
pub fn answer(req: &PermRequest, allow: bool) {
    let _ = fs::create_dir_all(requests_dir());
    let _ = fs::write(answer_file(&req.id), if allow { "allow" } else { "deny" });
}

/// Réponse déposée pour cette demande : `Some(true)` = autorisé.
pub fn take_answer(req: &PermRequest) -> Option<bool> {
    let path = answer_file(&req.id);
    let text = fs::read_to_string(&path).ok()?;
    let _ = fs::remove_file(&path);
    Some(text.trim() == "allow")
}

/// Retire une demande et sa réponse éventuelle.
pub fn clear_request(req: &PermRequest) {
    let _ = fs::remove_file(answer_file(&req.id));
    let _ = fs::remove_file(request_file(req));
}

/// Retire toutes les demandes d'une session (prompt arrêté).
pub fn clear_requests(session_id: &str) {
    while let Some(req) = read_request(session_id) {
        clear_request(&req);
    }
}

// ---------------------------------------------------------------------------
// Choix du dossier
// ---------------------------------------------------------------------------

/// Boîte de dialogue Windows « Choisir un dossier ». `None` si annulée.
pub unsafe fn pick_folder(owner: windows::Win32::Foundation::HWND) -> Option<String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::*;

    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    let opts = dlg.GetOptions().ok()?;
    dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST).ok()?;
    let _ = dlg.SetTitle(&HSTRING::from("Dossier de travail du nouvel agent"));
    if let Some(dir) = last_folder() {
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(dir), None) {
            let _ = dlg.SetFolder(&item);
        }
    }
    dlg.Show(owner).ok()?;
    let item = dlg.GetResult().ok()?;
    let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let path = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as *const std::ffi::c_void));
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_is_v4_and_unique() {
        let a = new_uuid();
        let b = new_uuid();
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "4");
        assert!(matches!(&a[19..20], "8" | "9" | "a" | "b"));
        assert_eq!(a.matches('-').count(), 4);
    }

    #[test]
    fn requests_round_trip() {
        let dir = std::env::temp_dir().join(format!("agent-bar-req-{}", std::process::id()));
        let _ = fs::create_dir_all(dir.join("requests"));
        // Fonctions bas niveau seulement : pas de variable d'environnement partagée.
        let req = PermRequest { id: "r1".into(), session_id: "s1".into(), tool: "Bash".into(), detail: "ls".into() };
        let path = dir.join("requests").join("s1.r1.json");
        let v = json!({ "id": req.id, "session_id": req.session_id, "tool": req.tool, "detail": req.detail });
        fs::write(&path, v.to_string()).unwrap();
        assert!(path.is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn describes_tool_input() {
        assert_eq!(tool_detail(&json!({"command": "cargo test", "description": "x"})), "cargo test");
        assert_eq!(tool_detail(&json!({"file_path": "C:/a/b.rs"})), "C:/a/b.rs");
    }
}
