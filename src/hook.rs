//! `claude-agent-bar hook` : appelé par Claude Code à chaque événement.
//! Lit le JSON de l'événement sur l'entrée standard et met à jour le fichier
//! d'état de la session. N'écrit rien sur la sortie standard : pour certains
//! événements, Claude Code ajouterait ce texte à la conversation.

use crate::owned::{self, PermRequest};
use crate::status::{self, Agent, State};
use serde_json::Value;
use std::io::Read;

/// Variable posée par la barre sur les `claude -p` qu'elle lance depuis la popup.
/// Ces exécutions reprennent une session déjà suivie : leur fin ne doit pas
/// retirer l'agent de la barre, ni leur début le remettre « au repos ».
pub const HEADLESS_ENV: &str = "CLAUDE_AGENT_BAR_HEADLESS";

pub fn run() {
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        return;
    }
    if let Ok(v) = serde_json::from_str::<Value>(&input) {
        handle(&v, std::env::var_os(HEADLESS_ENV).is_some());
    }
}

fn handle(v: &Value, headless: bool) {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
    let id = status::sanitize(s("session_id"));
    if id.is_empty() {
        return;
    }
    let event = s("hook_event_name");
    if event == "PermissionRequest" {
        // Seuls les agents de la barre attendent une réponse dans la popup :
        // ailleurs, Claude Code pose la question dans sa propre fenêtre.
        if std::env::var_os(owned::OWNED_ENV).is_some() {
            ask_in_popup(v, &id);
        }
        return;
    }
    if event == "SessionEnd" {
        if !headless {
            status::remove(&id);
            crate::subagents::remove_for(&id);
        }
        return;
    }

    let existing = status::read(&id);
    let keep = || match &existing {
        Some(a) => (a.state, a.detail.clone()),
        None => (State::Idle, String::new()),
    };

    let (state, detail) = match event {
        // Après une compaction, la session continue : on garde l'état.
        "SessionStart" if s("source") == "compact" && existing.is_some() => keep(),
        "SessionStart" if headless && existing.is_some() => keep(),
        "SessionStart" => (State::Idle, "Session ouverte".to_string()),
        "UserPromptSubmit" => (State::Work, "Réfléchit…".to_string()),
        "PreToolUse" | "PostToolUse" => (State::Work, describe_tool(v)),
        "Notification" => {
            let msg = s("message");
            // « Claude attend ta saisie » arrive après la fin d'une tâche :
            // ce n'est pas une demande, l'état « a fini » reste le bon.
            let idle = s("notification_type") == "idle_prompt"
                || msg.to_lowercase().contains("waiting for your input");
            if idle {
                match &existing {
                    Some(a) => (a.state, a.detail.clone()),
                    None => (State::Done, "Terminé".to_string()),
                }
            } else {
                (State::Wait, shorten(msg, 80))
            }
        }
        "Stop" => (State::Done, "Terminé".to_string()),
        e if e.contains("Failure") || e.contains("Error") => (State::Error, describe_tool(v)),
        _ => keep(),
    };

    let now = status::now();
    // Fenêtre de la session, cherchée une fois puis gardée tant qu'elle existe.
    // Les agents lancés depuis la barre n'en ont pas : leur fenêtre, c'est la popup.
    let window = match &existing {
        Some(a) if crate::host::is_alive(a.window) => a.window,
        _ if headless || std::env::var_os(owned::OWNED_ENV).is_some() => 0,
        _ => crate::host::find_for_current_process(),
    };
    let cwd = s("cwd").to_string();
    let transcript_path = s("transcript_path").to_string();
    let last_msg = s("last_assistant_message").to_string();
    let agent = Agent {
        project: existing
            .as_ref()
            .map(|a| a.project.clone())
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| project_name(&cwd)),
        cwd: if cwd.is_empty() {
            existing.as_ref().map(|a| a.cwd.clone()).unwrap_or_default()
        } else {
            cwd
        },
        transcript_path: if transcript_path.is_empty() {
            existing.as_ref().map(|a| a.transcript_path.clone()).unwrap_or_default()
        } else {
            transcript_path
        },
        last_response: if !last_msg.is_empty() {
            last_msg
        } else {
            existing.as_ref().map(|a| a.last_response.clone()).unwrap_or_default()
        },
        since: match &existing {
            Some(a) if a.state == state => a.since,
            _ => now,
        },
        started: existing.as_ref().map(|a| a.started).unwrap_or(now),
        updated: now,
        id,
        state,
        detail,
        window,
    };
    status::write(&agent);
    // Après le fichier de la session : la barre jette les sous-agents orphelins.
    if event == "PreToolUse" || event == "PostToolUse" {
        crate::subagents::on_tool_hook(v, &agent.id, event);
    }
}

fn set_state(id: &str, state: State, detail: &str) {
    if let Some(mut a) = status::read(id) {
        let now = status::now();
        if a.state != state {
            a.since = now;
        }
        a.state = state;
        a.detail = detail.to_string();
        a.updated = now;
        status::write(&a);
    }
}

/// Dépose la demande d'autorisation pour la popup, attend la réponse, puis la
/// rend à Claude Code sur la sortie standard.
fn ask_in_popup(v: &Value, id: &str) {
    let tool = v.get("tool_name").and_then(Value::as_str).unwrap_or("outil").to_string();
    let input = v.get("tool_input").cloned().unwrap_or(Value::Null);
    let req = PermRequest {
        id: owned::new_uuid(),
        session_id: id.to_string(),
        tool: tool.clone(),
        detail: owned::tool_detail(&input),
    };
    owned::write_request(&req);
    set_state(id, State::Wait, &format!("Autorisation : {tool}"));

    let start = std::time::Instant::now();
    let decision = loop {
        if let Some(allow) = owned::take_answer(&req) {
            break Some(allow);
        }
        // Agent retiré de la barre, ou demande retirée (prompt arrêté).
        if status::read(id).is_none() || !owned::request_exists(&req) {
            break Some(false);
        }
        // Le hook a 600 s ; on rend la main un peu avant.
        if start.elapsed() > std::time::Duration::from_secs(570) {
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    owned::clear_request(&req);
    set_state(id, State::Work, &tool);

    let out = match decision {
        Some(true) => serde_json::json!({
            "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": { "behavior": "allow" } }
        }),
        Some(false) => serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": "PermissionRequest",
                "decision": { "behavior": "deny", "message": "Refusé depuis la barre." }
            }
        }),
        None => return,
    };
    use std::io::Write;
    let mut stdout = std::io::stdout();
    let _ = writeln!(stdout, "{out}");
    let _ = stdout.flush();
}

pub(crate) fn project_name(cwd: &str) -> String {
    let name = basename(cwd);
    if name.is_empty() {
        "session".to_string()
    } else {
        name
    }
}

fn basename(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .find(|p| !p.is_empty())
        .unwrap_or("")
        .to_string()
}

/// « Edit users.ts », « Bash npm test », « Grep TODO »…
fn describe_tool(v: &Value) -> String {
    let name = v.get("tool_name").and_then(Value::as_str).unwrap_or("");
    let short = name.rsplit("__").next().unwrap_or(name);
    let input = v.get("tool_input");
    let field = |k: &str| input.and_then(|i| i.get(k)).and_then(Value::as_str);

    let target = if let Some(p) = field("file_path").or(field("notebook_path")).or(field("path")) {
        basename(p)
    } else if let Some(c) = field("command") {
        c.lines().next().unwrap_or("").to_string()
    } else if let Some(p) = field("pattern") {
        p.to_string()
    } else if let Some(u) = field("url") {
        u.split("://").nth(1).unwrap_or(u).split('/').next().unwrap_or(u).to_string()
    } else if let Some(d) = field("description") {
        d.to_string()
    } else {
        String::new()
    };

    let text = match (short.is_empty(), target.is_empty()) {
        (true, _) => target,
        (false, true) => short.to_string(),
        (false, false) => format!("{short} {target}"),
    };
    shorten(&text, 80)
}

fn shorten(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn describes_tools() {
        let v = json!({"tool_name": "Edit", "tool_input": {"file_path": "C:\\code\\api\\routes\\users.ts"}});
        assert_eq!(describe_tool(&v), "Edit users.ts");
        let v = json!({"tool_name": "Bash", "tool_input": {"command": "npm test\necho ok"}});
        assert_eq!(describe_tool(&v), "Bash npm test");
        let v = json!({"tool_name": "mcp__github__create_issue", "tool_input": {}});
        assert_eq!(describe_tool(&v), "create_issue");
        let v = json!({"tool_name": "WebFetch", "tool_input": {"url": "https://example.com/a/b"}});
        assert_eq!(describe_tool(&v), "WebFetch example.com");
    }

    #[test]
    fn names_projects() {
        assert_eq!(project_name("C:/Users/x/Projets/api-backend/"), "api-backend");
        assert_eq!(project_name("C:\\code\\site"), "site");
        assert_eq!(project_name(""), "session");
    }

    #[test]
    fn shortens() {
        assert_eq!(shorten("abcdef", 4), "abc…");
        assert_eq!(shorten("abc", 4), "abc");
    }

    #[test]
    fn headless_runs_keep_the_agent() {
        // Seul test qui touche au dossier d'état : on le redirige vers un dossier temporaire.
        let dir = std::env::temp_dir().join(format!("agent-bar-hook-{}", std::process::id()));
        std::env::set_var("CLAUDE_AGENT_BAR_DIR", &dir);
        let ev = |name: &str| serde_json::json!({"session_id": "s1", "hook_event_name": name, "cwd": "C:/p/app"});

        handle(&ev("UserPromptSubmit"), false);
        assert_eq!(status::read("s1").map(|a| a.state), Some(State::Work));

        // Le `claude -p` lancé par la popup démarre puis se termine : l'agent reste.
        handle(&ev("SessionStart"), true);
        assert_eq!(status::read("s1").map(|a| a.state), Some(State::Work));
        handle(&ev("Stop"), true);
        handle(&ev("SessionEnd"), true);
        assert_eq!(status::read("s1").map(|a| a.state), Some(State::Done));

        // La vraie fin de session le retire toujours.
        handle(&ev("SessionEnd"), false);
        assert!(status::read("s1").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
