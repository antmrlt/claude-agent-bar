//! `install` / `uninstall` : copie l'exe dans un dossier fixe, branche les
//! hooks dans `~/.claude/settings.json` et ajoute le démarrage avec Windows.

use crate::status;
use serde_json::{json, Value};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::HSTRING;
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK,
};

const EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Notification",
    "Stop",
    "SessionEnd",
    "PermissionRequest",
];
const TOOL_EVENTS: &[&str] = &["PreToolUse", "PostToolUse", "PermissionRequest"];
const MARK: &str = "claude-agent-bar";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "ClaudeAgentBar";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn message(text: &str, error: bool) {
    let icon = if error { MB_ICONERROR } else { MB_ICONINFORMATION };
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            &HSTRING::from("Claude Agent Bar"),
            MB_OK | icon,
        );
    }
}

fn install_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(status::claude_dir)
        .join("Programs")
        .join(MARK)
}

fn settings_path() -> PathBuf {
    status::claude_dir().join("settings.json")
}

fn load_settings(path: &Path) -> Result<Value, String> {
    if !path.exists() {
        return Ok(json!({}));
    }
    let text = fs::read_to_string(path).map_err(|e| format!("Lecture de {} impossible : {e}", path.display()))?;
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&text).map_err(|e| format!("{} n'est pas un JSON valide : {e}", path.display()))
}

fn save_settings(path: &Path, root: &Value) -> Result<(), String> {
    if path.exists() {
        let backup = path.with_extension("json.agent-bar.bak");
        fs::copy(path, &backup).map_err(|e| format!("Sauvegarde impossible : {e}"))?;
    }
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let text = serde_json::to_string_pretty(root).map_err(|e| e.to_string())? + "\n";
    fs::write(path, text).map_err(|e| format!("Écriture de {} impossible : {e}", path.display()))
}

fn is_ours(entry: &Value) -> bool {
    entry.to_string().contains(MARK)
}

/// Retire nos entrées de chaque événement ; si `command` est donné, remet la nôtre.
fn set_hooks(root: &mut Value, command: Option<&str>) -> Result<(), String> {
    let obj = root.as_object_mut().ok_or("settings.json ne contient pas un objet JSON")?;
    let hooks = obj.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks.as_object_mut().ok_or("« hooks » n'est pas un objet dans settings.json")?;
    for event in EVENTS {
        let list = hooks.entry(*event).or_insert_with(|| json!([]));
        let list = list
            .as_array_mut()
            .ok_or_else(|| format!("« hooks.{event} » n'est pas une liste"))?;
        list.retain(|e| !is_ours(e));
        if let Some(cmd) = command {
            // Une demande d'autorisation attend la réponse dans la popup.
            let timeout = if *event == "PermissionRequest" { 600 } else { 5 };
            let mut entry = json!({
                "hooks": [{ "type": "command", "command": cmd, "timeout": timeout }]
            });
            if TOOL_EVENTS.contains(event) {
                entry["matcher"] = json!("*");
            }
            list.push(entry);
        }
    }
    hooks.retain(|_, v| v.as_array().map_or(true, |a| !a.is_empty()));
    Ok(())
}

/// Status line : la nôtre recopie le quota du forfait pour la barre. On ne
/// remplace jamais une status line qui n'est pas la nôtre. Renvoie vrai si
/// la nôtre est en place après l'appel.
fn set_status_line(root: &mut Value, command: Option<&str>) -> bool {
    let Some(obj) = root.as_object_mut() else { return false };
    // La nôtre : notre exe appelé avec `statusline`, rien d'autre.
    let ours = obj.get("statusLine").map_or(true, |sl| {
        sl.get("command").and_then(Value::as_str).is_some_and(|c| c.contains(MARK) && c.trim_end().ends_with("statusline"))
    });
    if !ours {
        return false;
    }
    match command {
        Some(cmd) => {
            obj.insert("statusLine".into(), json!({ "type": "command", "command": cmd, "padding": 0 }));
            true
        }
        None => {
            obj.remove("statusLine");
            false
        }
    }
}

/// L'exe installé s'il existe, sinon celui qui tourne.
pub fn installed_exe() -> PathBuf {
    let target = install_dir().join(format!("{MARK}.exe"));
    if target.is_file() {
        target
    } else {
        std::env::current_exe().unwrap_or(target)
    }
}

/// Nos hooks sont-ils présents dans `~/.claude/settings.json` ?
pub fn hooks_installed() -> bool {
    load_settings(&settings_path())
        .ok()
        .and_then(|root| root.get("hooks").map(|h| h.to_string().contains(MARK)))
        .unwrap_or(false)
}

/// Ajoute ou retire nos hooks, sans message.
pub fn set_hooks_enabled(on: bool) -> Result<(), String> {
    let path = settings_path();
    let mut root = load_settings(&path)?;
    let exe = installed_exe().to_string_lossy().replace('\\', "/");
    let command = format!("\"{exe}\" hook");
    set_hooks(&mut root, on.then_some(command.as_str()))?;
    let status_line = format!("\"{exe}\" statusline");
    set_status_line(&mut root, on.then_some(status_line.as_str()));
    save_settings(&path, &root)
}

fn reg(args: &[&str]) -> bool {
    Command::new("reg")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn install() {
    match try_install() {
        Ok(text) => message(&text, false),
        Err(text) => message(&text, true),
    }
}

fn try_install() -> Result<String, String> {
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = install_dir();
    let target = dir.join(format!("{MARK}.exe"));
    let same = fs::canonicalize(&current).ok() == fs::canonicalize(&target).ok();
    if !same {
        fs::create_dir_all(&dir).map_err(|e| format!("Création de {} impossible : {e}", dir.display()))?;
        fs::copy(&current, &target).map_err(|e| {
            format!("Copie vers {} impossible : {e}\nSi la barre tourne déjà, quitte-la (clic droit › Quitter) puis relance l'installation.", target.display())
        })?;
    }

    // Barres obliques : la commande marche aussi bien sous Git Bash que sous cmd.
    let exe = target.to_string_lossy().replace('\\', "/");
    let command = format!("\"{exe}\" hook");
    let path = settings_path();
    let mut root = load_settings(&path)?;
    set_hooks(&mut root, Some(&command))?;
    let quota_on = set_status_line(&mut root, Some(&format!("\"{exe}\" statusline")));
    save_settings(&path, &root)?;

    let run = format!("\"{}\"", target.display());
    let autostart = reg(&["add", RUN_KEY, "/v", RUN_VALUE, "/t", "REG_SZ", "/d", &run, "/f"]);

    let _ = Command::new(&target).spawn();

    Ok(format!(
        "Installé dans {}\n\nHooks ajoutés à {} (copie de l'ancien fichier en .agent-bar.bak).\n{}\n{}\n\nLes sessions Claude Code déjà ouvertes doivent être relancées pour être suivies.",
        dir.display(),
        path.display(),
        if autostart { "Démarrage avec Windows activé." } else { "Le démarrage avec Windows n'a pas pu être activé." },
        if quota_on {
            "Status line installée : elle donne le quota du forfait à la barre."
        } else {
            "Tu as déjà ta propre status line : le quota du forfait ne sera pas affiché."
        }
    ))
}

pub fn uninstall() {
    let result = (|| -> Result<String, String> {
        let path = settings_path();
        if path.exists() {
            let mut root = load_settings(&path)?;
            set_hooks(&mut root, None)?;
            set_status_line(&mut root, None);
            save_settings(&path, &root)?;
        }
        reg(&["delete", RUN_KEY, "/v", RUN_VALUE, "/f"]);
        Ok(format!(
            "Hooks retirés de {} et démarrage avec Windows désactivé.\n\nTu peux supprimer le dossier {} une fois la barre fermée.",
            path.display(),
            install_dir().display()
        ))
    })();
    match result {
        Ok(text) => message(&text, false),
        Err(text) => message(&text, true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hooks_are_added_once_and_removed() {
        let mut root = json!({
            "model": "opus",
            "hooks": { "Stop": [{ "hooks": [{ "type": "command", "command": "echo autre" }] }] }
        });
        set_hooks(&mut root, Some("\"C:/x/claude-agent-bar.exe\" hook")).unwrap();
        set_hooks(&mut root, Some("\"C:/x/claude-agent-bar.exe\" hook")).unwrap();
        assert_eq!(root["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(root["hooks"]["PreToolUse"][0]["matcher"], "*");
        // La status line : posée si absente, jamais celle de quelqu'un d'autre.
        assert!(set_status_line(&mut root, Some("\"x/claude-agent-bar.exe\" statusline")));
        assert!(root["statusLine"]["command"].as_str().unwrap().contains("statusline"));
        let mut other = json!({ "statusLine": { "type": "command", "command": "ccline" } });
        assert!(!set_status_line(&mut other, Some("\"x/claude-agent-bar.exe\" statusline")));
        assert_eq!(other["statusLine"]["command"], "ccline");
        set_status_line(&mut other, None);
        assert_eq!(other["statusLine"]["command"], "ccline");
        set_status_line(&mut root, None);
        assert!(root.get("statusLine").is_none());
        assert!(root["hooks"]["SessionStart"][0].get("matcher").is_none());

        set_hooks(&mut root, None).unwrap();
        assert_eq!(root["hooks"]["Stop"].as_array().unwrap().len(), 1);
        assert!(root["hooks"].get("PreToolUse").is_none());
        assert_eq!(root["model"], "opus");
    }
}
