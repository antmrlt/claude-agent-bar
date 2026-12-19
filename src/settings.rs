//! Préférences : `~/.claude/agent-bar-settings.json`. La fenêtre de réglages
//! l'écrit, la barre le relit dès qu'il change (vérifié à chaque passage).

use serde_json::{json, Map, Value};
use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use crate::octo::{self, Animal, Rgb};
use crate::status;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Auto,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Compact,
    Normal,
}

/// Forme du quota du forfait dans la barre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuotaStyle {
    Off,
    /// Une case « 42 % » au bout de la barre.
    Text,
    /// Une jauge ronde en pixels, à côté des agents.
    Ring,
    /// Une mascotte à part qui se remplit du bas vers le haut.
    Fill,
}

/// Fenêtre de quota suivie.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuotaWindow {
    FiveHour,
    SevenDay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Left,
    Center,
    Right,
}

/// Avatars de la barre : la pieuvre pour tous, ou un animal par projet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Avatars {
    Octo,
    PerProject,
}

/// Préférences d'un projet, repéré par le nom de son dossier.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Project {
    pub key: String,
    /// Vide : le nom du dossier.
    pub name: String,
    /// `None` : l'animal attribué d'office.
    pub animal: Option<Animal>,
    /// `None` : la couleur d'origine de l'animal.
    pub color: Option<Rgb>,
    /// Notifications et ouverture automatique coupées pour ce projet.
    pub muted: bool,
}

impl Project {
    fn is_default(&self) -> bool {
        self.name.is_empty() && self.animal.is_none() && self.color.is_none() && !self.muted
    }
}

/// « Ne pas déranger » jusqu'à ce qu'on le désactive.
pub const DND_FOREVER: u64 = u64::MAX;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub theme: Theme,
    pub size: Size,
    pub position: Position,
    pub animations: bool,
    /// Nom et état à côté de l'avatar (sinon l'avatar seul).
    pub show_text: bool,
    /// L'avatar prend la couleur de son état plutôt que celle du projet.
    pub color_by_state: bool,
    pub quota_style: QuotaStyle,
    pub quota_window: QuotaWindow,
    /// 0 = tous.
    pub max_agents: u32,
    /// Minutes avant de retirer un agent qui a fini ; 0 = jamais.
    pub remove_done_after: u32,
    pub hide_idle: bool,
    /// Minutes sans signal avant d'afficher « Sans nouvelles ».
    pub stale_after: u32,
    pub avatars: Avatars,
    /// Projets personnalisés (nom, animal, couleur).
    pub projects: Vec<Project>,
    pub notify_wait: bool,
    pub notify_done: bool,
    pub notify_sound: bool,
    pub popup_on_hover: bool,
    /// Ouvre la popup d'un agent dès qu'il attend une réponse.
    pub popup_on_wait: bool,
    /// « Ne pas déranger » jusqu'à cette heure (secondes Unix) ; 0 = désactivé.
    pub dnd_until: u64,
    /// Heures calmes, `début × 100 + fin` en heures locales (2208 : 22 h – 8 h) ; 0 = aucune.
    pub quiet_hours: u32,
    /// Vide : détection automatique.
    pub claude_exe: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: Theme::Auto,
            size: Size::Compact,
            position: Position::Center,
            animations: true,
            show_text: true,
            color_by_state: false,
            quota_style: QuotaStyle::Off,
            quota_window: QuotaWindow::FiveHour,
            max_agents: 0,
            remove_done_after: 0,
            hide_idle: false,
            stale_after: 15,
            avatars: Avatars::Octo,
            projects: Vec::new(),
            notify_wait: false,
            notify_done: false,
            notify_sound: true,
            popup_on_hover: false,
            popup_on_wait: false,
            dnd_until: 0,
            quiet_hours: 0,
            claude_exe: String::new(),
        }
    }
}

pub fn path() -> PathBuf {
    match std::env::var_os("CLAUDE_AGENT_BAR_SETTINGS") {
        Some(p) => PathBuf::from(p),
        None => status::claude_dir().join("agent-bar-settings.json"),
    }
}

pub fn modified() -> Option<SystemTime> {
    fs::metadata(path()).and_then(|m| m.modified()).ok()
}

pub fn load() -> Settings {
    fs::read_to_string(path())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|v| Settings::from_json(&v))
        .unwrap_or_default()
}

impl Settings {
    pub fn from_json(v: &Value) -> Settings {
        let d = Settings::default();
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
        let b = |k: &str, def: bool| v.get(k).and_then(Value::as_bool).unwrap_or(def);
        let n = |k: &str, def: u32| v.get(k).and_then(Value::as_u64).map(|x| x.min(100_000) as u32).unwrap_or(def);
        let mut projects: Vec<Project> = Vec::new();
        // Ancien format : { "renames": { "dossier": "nom" } }.
        if let Some(o) = v.get("renames").and_then(Value::as_object) {
            for (k, n) in o {
                if let Some(n) = n.as_str() {
                    projects.push(Project { key: k.clone(), name: n.trim().to_string(), ..Default::default() });
                }
            }
        }
        if let Some(o) = v.get("projects").and_then(Value::as_object) {
            for (k, p) in o {
                let f = |key: &str| p.get(key).and_then(Value::as_str).unwrap_or("");
                projects.retain(|q| &q.key != k);
                projects.push(Project {
                    key: k.clone(),
                    name: f("name").trim().to_string(),
                    animal: Animal::from_id(f("animal")),
                    color: octo::parse_hex(f("color")),
                    muted: p.get("muted").and_then(Value::as_bool) == Some(true),
                });
            }
        }
        projects.retain(|p| !p.key.is_empty() && !p.is_default());
        Settings {
            theme: match s("theme") {
                "dark" => Theme::Dark,
                "light" => Theme::Light,
                _ => Theme::Auto,
            },
            size: if s("size") == "normal" { Size::Normal } else { Size::Compact },
            position: match s("position") {
                "left" => Position::Left,
                "right" => Position::Right,
                _ => Position::Center,
            },
            animations: b("animations", d.animations),
            show_text: b("show_text", d.show_text),
            color_by_state: b("color_by_state", d.color_by_state),
            quota_style: match s("quota_style") {
                "text" => QuotaStyle::Text,
                "ring" => QuotaStyle::Ring,
                "fill" => QuotaStyle::Fill,
                _ => QuotaStyle::Off,
            },
            quota_window: match s("quota_window") {
                "seven_day" => QuotaWindow::SevenDay,
                _ => QuotaWindow::FiveHour,
            },
            max_agents: n("max_agents", d.max_agents),
            remove_done_after: n("remove_done_after_min", d.remove_done_after),
            hide_idle: b("hide_idle", d.hide_idle),
            stale_after: n("stale_after_min", d.stale_after).max(1),
            avatars: if s("avatars") == "per_project" { Avatars::PerProject } else { Avatars::Octo },
            projects,
            notify_wait: b("notify_wait", d.notify_wait),
            notify_done: b("notify_done", d.notify_done),
            notify_sound: b("notify_sound", d.notify_sound),
            popup_on_hover: s("popup_open") == "hover",
            popup_on_wait: b("popup_on_wait", d.popup_on_wait),
            dnd_until: v.get("dnd_until").and_then(Value::as_u64).unwrap_or(0),
            quiet_hours: parse_quiet(s("quiet_hours")),
            claude_exe: s("claude_exe").to_string(),
        }
    }

    pub fn to_json(&self) -> Value {
        let projects: Map<String, Value> = self
            .projects
            .iter()
            .map(|p| {
                let mut o = Map::new();
                if !p.name.is_empty() {
                    o.insert("name".into(), json!(p.name));
                }
                if let Some(a) = p.animal {
                    o.insert("animal".into(), json!(a.id()));
                }
                if let Some(c) = p.color {
                    o.insert("color".into(), json!(octo::to_hex(c)));
                }
                if p.muted {
                    o.insert("muted".into(), json!(true));
                }
                (p.key.clone(), Value::Object(o))
            })
            .collect();
        json!({
            "theme": match self.theme { Theme::Auto => "auto", Theme::Dark => "dark", Theme::Light => "light" },
            "size": match self.size { Size::Compact => "compact", Size::Normal => "normal" },
            "position": match self.position { Position::Left => "left", Position::Center => "center", Position::Right => "right" },
            "animations": self.animations,
            "show_text": self.show_text,
            "color_by_state": self.color_by_state,
            "quota_style": match self.quota_style {
                QuotaStyle::Off => "off",
                QuotaStyle::Text => "text",
                QuotaStyle::Ring => "ring",
                QuotaStyle::Fill => "fill",
            },
            "quota_window": match self.quota_window { QuotaWindow::FiveHour => "five_hour", QuotaWindow::SevenDay => "seven_day" },
            "max_agents": self.max_agents,
            "remove_done_after_min": self.remove_done_after,
            "hide_idle": self.hide_idle,
            "stale_after_min": self.stale_after,
            "avatars": match self.avatars { Avatars::Octo => "octo", Avatars::PerProject => "per_project" },
            "projects": projects,
            "notify_wait": self.notify_wait,
            "notify_done": self.notify_done,
            "notify_sound": self.notify_sound,
            "popup_open": if self.popup_on_hover { "hover" } else { "click" },
            "popup_on_wait": self.popup_on_wait,
            "dnd_until": self.dnd_until,
            "quiet_hours": if self.quiet_hours == 0 { "off".to_string() } else { format!("{}-{}", self.quiet_hours / 100, self.quiet_hours % 100) },
            "claude_exe": self.claude_exe,
        })
    }

    /// Écrit le fichier d'un coup (fichier temporaire puis renommage).
    pub fn save(&self) -> std::io::Result<()> {
        let p = path();
        if let Some(dir) = p.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&tmp, serde_json::to_string_pretty(&self.to_json()).unwrap_or_default() + "\n")?;
        for _ in 0..5 {
            if fs::rename(&tmp, &p).is_ok() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let r = fs::copy(&tmp, &p).map(|_| ());
        let _ = fs::remove_file(&tmp);
        r
    }

    /// Nom affiché pour un projet.
    pub fn display_name<'a>(&'a self, project: &'a str) -> &'a str {
        match self.project(project) {
            Some(p) if !p.name.is_empty() => &p.name,
            _ => project,
        }
    }

    pub fn project(&self, key: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.key == key)
    }

    /// Modifie les préférences d'un projet ; un projet revenu aux valeurs
    /// d'office n'est plus enregistré.
    pub fn edit_project(&mut self, key: &str, f: impl FnOnce(&mut Project)) {
        let mut p = self.project(key).cloned().unwrap_or(Project { key: key.to_string(), ..Default::default() });
        f(&mut p);
        p.name = p.name.trim().to_string();
        if p.name == key {
            p.name.clear();
        }
        match self.projects.iter().position(|q| q.key == key) {
            Some(i) if p.is_default() => {
                self.projects.remove(i);
            }
            Some(i) => self.projects[i] = p,
            None if !p.is_default() => self.projects.push(p),
            None => {}
        }
    }

    pub fn set_rename(&mut self, project: &str, name: &str) {
        self.edit_project(project, |p| p.name = name.to_string());
    }

    /// Animal choisi pour le projet, ou celui attribué d'office.
    pub fn project_animal(&self, project: &str) -> Animal {
        self.project(project).and_then(|p| p.animal).unwrap_or_else(|| Animal::for_project(project))
    }

    /// Animal et couleur de l'avatar d'un projet dans la barre.
    pub fn look(&self, project: &str) -> (Animal, Rgb) {
        let animal = match self.avatars {
            Avatars::Octo => Animal::Octo,
            Avatars::PerProject => self.project_animal(project),
        };
        let color = self.project(project).and_then(|p| p.color).unwrap_or(animal.color());
        (animal, color)
    }

    /// « Ne pas déranger » en cours (activé à la main ou heures calmes) ?
    pub fn dnd_active(&self, now: u64) -> bool {
        self.dnd_until > now || in_quiet_hours(self.quiet_hours, local_minutes())
    }

    /// Faut-il taire ce projet maintenant (pas de notification ni d'ouverture auto) ?
    pub fn silenced(&self, project: &str, now: u64) -> bool {
        self.project(project).is_some_and(|p| p.muted) || self.dnd_active(now)
    }

    pub fn is_muted(&self, project: &str) -> bool {
        self.project(project).is_some_and(|p| p.muted)
    }

    /// Thème clair ? `Auto` suit la couleur de la barre des tâches.
    pub fn light(&self) -> bool {
        match self.theme {
            Theme::Dark => false,
            Theme::Light => true,
            Theme::Auto => taskbar_is_light(),
        }
    }
}

/// « 22-8 » → 2208 ; « off », vide ou invalide → 0.
fn parse_quiet(s: &str) -> u32 {
    let Some((a, b)) = s.split_once('-') else { return 0 };
    match (a.trim().parse::<u32>(), b.trim().parse::<u32>()) {
        (Ok(a), Ok(b)) if a < 24 && b < 24 && a != b => a * 100 + b,
        _ => 0,
    }
}

/// `minutes` (depuis minuit) tombe-t-il dans la plage `début × 100 + fin` ?
/// La plage peut passer minuit (22 h – 8 h).
pub fn in_quiet_hours(code: u32, minutes: u32) -> bool {
    let (start, end) = (code / 100 * 60, code % 100 * 60);
    if code == 0 || start == end {
        false
    } else if start < end {
        (start..end).contains(&minutes)
    } else {
        minutes >= start || minutes < end
    }
}

/// Minutes écoulées depuis minuit, heure locale.
pub fn local_minutes() -> u32 {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    t.wHour as u32 * 60 + t.wMinute as u32
}

/// Secondes jusqu'à la prochaine fois qu'il sera `hour` h pile, heure locale.
pub fn secs_until_local_hour(hour: u32) -> u64 {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let now = t.wHour as i64 * 3600 + t.wMinute as i64 * 60 + t.wSecond as i64;
    let d = (hour as i64 * 3600 - now).rem_euclid(86_400);
    if d == 0 { 86_400 } else { d as u64 }
}

pub fn taskbar_is_light() -> bool {
    use windows::core::w;
    use windows::Win32::System::Registry::*;
    let mut data: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut std::ffi::c_void),
            Some(&mut size),
        )
    };
    status.is_ok() && data != 0
}

/// Lancement avec Windows : valeur `ClaudeAgentBar` de la clé Run de l'utilisateur.
pub mod autostart {
    use windows::core::w;
    use windows::Win32::System::Registry::*;

    const KEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    const VALUE: windows::core::PCWSTR = w!("ClaudeAgentBar");

    pub fn enabled() -> bool {
        let mut size = 0u32;
        unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, VALUE, RRF_RT_REG_SZ, None, None, Some(&mut size)) }.is_ok()
    }

    pub fn set(on: bool, exe: &std::path::Path) -> bool {
        unsafe {
            let mut key = HKEY::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, KEY, 0, KEY_SET_VALUE, &mut key).is_err() {
                return false;
            }
            let ok = if on {
                let data: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain(Some(0)).collect();
                let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
                RegSetValueExW(key, VALUE, 0, REG_SZ, Some(bytes)).is_ok()
            } else {
                let r = RegDeleteValueW(key, VALUE);
                r.is_ok() || r == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND
            };
            let _ = RegCloseKey(key);
            ok
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_tolerates_bad_values() {
        let mut s = Settings::default();
        s.theme = Theme::Light;
        s.size = Size::Normal;
        s.position = Position::Right;
        s.max_agents = 6;
        s.popup_on_hover = true;
        s.popup_on_wait = true;
        s.dnd_until = DND_FOREVER;
        s.quiet_hours = 2208;
        s.edit_project("bruyant", |p| p.muted = true);
        s.set_rename("api-backend", "API");
        s.avatars = Avatars::PerProject;
        s.edit_project("site", |p| {
            p.animal = Some(Animal::Fox);
            p.color = Some((0x4C, 0x8D, 0xF6));
        });
        assert_eq!(Settings::from_json(&s.to_json()), s);

        let odd = json!({ "theme": "violet", "max_agents": "six", "stale_after_min": 0, "renames": { "x": "  " } });
        let r = Settings::from_json(&odd);
        assert_eq!(r.theme, Theme::Auto);
        assert_eq!(r.max_agents, 0);
        assert_eq!(r.stale_after, 1);
        assert!(r.projects.is_empty());

        let old = json!({ "renames": { "api-backend": "API" } });
        assert_eq!(Settings::from_json(&old).display_name("api-backend"), "API");
    }

    #[test]
    fn quiet_hours_wrap_around_midnight() {
        assert!(in_quiet_hours(2208, 23 * 60));
        assert!(in_quiet_hours(2208, 7 * 60 + 59));
        assert!(!in_quiet_hours(2208, 8 * 60));
        assert!(!in_quiet_hours(2208, 12 * 60));
        assert!(in_quiet_hours(1317, 14 * 60));
        assert!(!in_quiet_hours(1317, 17 * 60));
        assert!(!in_quiet_hours(0, 0));
        assert_eq!(parse_quiet("22-8"), 2208);
        assert_eq!(parse_quiet("off"), 0);
        assert_eq!(parse_quiet("8-8"), 0);
        assert_eq!(parse_quiet("25-3"), 0);
    }

    #[test]
    fn muting_a_project_silences_it_only() {
        let mut s = Settings::default();
        s.edit_project("bruyant", |p| p.muted = true);
        assert!(s.silenced("bruyant", 0));
        assert!(!s.silenced("calme", 0));
        s.dnd_until = 100;
        assert!(s.silenced("calme", 50));
        assert!(!s.silenced("calme", 150));
        s.edit_project("bruyant", |p| p.muted = false);
        assert!(s.projects.is_empty());
    }

    #[test]
    fn renames() {
        let mut s = Settings::default();
        s.set_rename("site-vitrine", "Site");
        assert_eq!(s.display_name("site-vitrine"), "Site");
        assert_eq!(s.display_name("autre"), "autre");
        s.set_rename("site-vitrine", "");
        assert_eq!(s.display_name("site-vitrine"), "site-vitrine");
        assert!(s.projects.is_empty());
    }

    #[test]
    fn looks_keep_the_octopus_by_default() {
        let mut s = Settings::default();
        assert_eq!(s.look("api"), (Animal::Octo, Animal::Octo.color()));
        s.edit_project("api", |p| p.animal = Some(Animal::Cat));
        assert_eq!(s.look("api").0, Animal::Octo);
        s.avatars = Avatars::PerProject;
        assert_eq!(s.look("api"), (Animal::Cat, Animal::Cat.color()));
        s.edit_project("api", |p| p.color = Some((1, 2, 3)));
        assert_eq!(s.look("api"), (Animal::Cat, (1, 2, 3)));
        assert_eq!(s.look("autre").0, Animal::for_project("autre"));
    }
}
