//! Fenêtre flottante « Warm Obsidian » (inspirée de Claude Desktop, Linear et
//! Windows 11) : coins arrondis et ombre natifs DWM, rendu Direct2D/DirectWrite
//! avec Markdown stylé, syntax highlighting léger, composer arrondi et
//! animation fluide à l'ouverture / fermeture.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use windows::core::{s, w, HSTRING, IUnknown, Interface, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::markdown::{self, Block, Span, SpanStyle};
use crate::octo;
use crate::status::{Agent, State};
use crate::owned::{self, PermRequest};
use crate::transcript::{self, ChatItem, ChatLog, ToolStatus};

// Dimensions en DIP (96 ppp).
const POPUP_W: f32 = 590.0;
const POPUP_H: f32 = 440.0;
const POPUP_GAP: f32 = 10.0;
const SCREEN_MARGIN: f32 = 10.0;

const HEADER_H: f32 = 46.0;
const PAD_X: f32 = 22.0;
const VIEW_PAD_Y: f32 = 10.0;
const COMPOSER_MIN_H: f32 = 42.0;
const COMPOSER_MAX_H: f32 = 82.0;
const COMPOSER_BOTTOM_PAD: f32 = 16.0;
const COMPOSER_TOP_GAP: f32 = 12.0;
const COMPOSER_PAD_X: f32 = 16.0;
const SEND_SIZE: f32 = 30.0;
const ICON_BTN: f32 = 28.0;
const OCTO_PX: f32 = 2.0;
const OCTO_W: f32 = 24.0;
const OCTO_H: f32 = 22.0;
const SCROLL_STEP: f32 = 48.0;
const FADE_H: f32 = 16.0;
const USER_TEXT_X: f32 = 18.0;
const USER_PAD_Y: f32 = 9.0;
const THINK_HEAD_H: f32 = 20.0;
const TOOL_H: f32 = 20.0;
const LIVE_H: f32 = 22.0;
const ITEM_GAP: f32 = 14.0;
const PERM_H: f32 = 86.0;
const READONLY_FOOTER_H: f32 = 38.0;
/// Consigne ajoutée aux agents de la barre : pas de fenêtre interactive, donc
/// les questions se posent en texte et la réponse arrive au message suivant.
/// Prompt système des agents « Discussion » (remplace celui de Claude Code).
const CHAT_PROMPT: &str = "Tu es Claude, un assistant de discussion. L'utilisateur te parle depuis une petite fenêtre posée dans la barre des tâches de Windows, un message à la fois. Ce n'est pas une session de code : tu n'as pas accès à ses fichiers ni à un terminal. Tu peux chercher sur le web quand une réponse dépend d'informations récentes. Réponds dans la langue de l'utilisateur, clairement et sans détour ; le Markdown simple (listes, gras, code) est affiché.";
/// Outils des agents « Discussion » : la recherche web, rien d'autre.
const CHAT_TOOLS: &str = "WebSearch,WebFetch";

const OWNED_PROMPT: &str = "Tu es lancé depuis Claude Agent Bar : l'utilisateur te parle depuis une petite fenêtre, un message à la fois, sans terminal. Si tu as besoin d'une précision ou d'un choix, pose la question en texte à la fin de ta réponse et arrête-toi : sa réponse arrivera dans le message suivant. Les autorisations d'outils lui sont demandées dans cette fenêtre.";

// Animation.
const TIMER_ANIM: usize = 2;
const ANIM_TICK_MS: u32 = 12;
const TIMER_LIVE: usize = 3;
const LIVE_TICK_MS: u32 = 90;
const SHOW_MS: f32 = 165.0;
const HIDE_MS: f32 = 110.0;
const SHOW_SLIDE_DIP: f32 = 11.0;
const HIDE_SLIDE_DIP: f32 = 8.0;

const ID_INPUT: usize = 102;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_PRINTCLIENT: u32 = 0x0318;
const EM_GETRECT: u32 = 0x00B2;
const EM_SETSEL: u32 = 0x00B1;
const EM_SETMARGINS: u32 = 0x00D3;
const EM_GETLINECOUNT: u32 = 0x00BA;
const EN_CHANGE: usize = 0x0300;
const WM_APP_PROMPT_DONE: u32 = WM_APP + 10;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const DWMWA_SYSTEMBACKDROP_TYPE_ATTR: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(38);
const DWMSBT_NONE_VAL: i32 = 1;

// `SetWindowCompositionAttribute` (utilisé par Windows Terminal / Quick Settings
// pour un vrai Acrylique teinté exactement comme la barre des tâches Windows 11).
const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_DISABLED: u32 = 0;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    /// Format `0xAABBGGRR`.
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;

unsafe fn set_acrylic_policy(hwnd: HWND, theme: TaskbarTheme) {
    let Ok(user32) = GetModuleHandleW(w!("user32.dll")) else { return };
    let Some(proc) = GetProcAddress(user32, s!("SetWindowCompositionAttribute")) else { return };
    let func: SetWindowCompositionAttributeFn = std::mem::transmute(proc);
    let mut policy = if theme.transparent {
        // Couleur calibrée sur la barre des tâches Windows 11 mesurée sur capture.
        let tint = if theme.light { 0xD2_F3_F3_F3 } else { 0xD6_20_1E_1E };
        AccentPolicy {
            accent_state: ACCENT_ENABLE_ACRYLICBLURBEHIND,
            accent_flags: 0,
            gradient_color: tint,
            animation_id: 0,
        }
    } else {
        AccentPolicy {
            accent_state: ACCENT_DISABLED,
            accent_flags: 0,
            gradient_color: 0,
            animation_id: 0,
        }
    };
    let mut data = WindowCompositionAttribData {
        attrib: WCA_ACCENT_POLICY,
        pv_data: &mut policy as *mut AccentPolicy as *mut c_void,
        cb_data: std::mem::size_of::<AccentPolicy>(),
    };
    let _ = func(hwnd, &mut data);
}

const fn gdi_rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

fn reg_read_dword(subkey: PCWSTR, value: PCWSTR) -> Option<u32> {
    let mut data: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    (status == ERROR_SUCCESS).then_some(data)
}

/// Reflète le thème et la transparence réels de la barre des tâches Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TaskbarTheme {
    light: bool,
    transparent: bool,
}

impl TaskbarTheme {
    fn current() -> Self {
        let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        // Le réglage « Thème » l'emporte ; « Auto » suit la barre des tâches.
        let light = crate::settings::load().light();
        let transparent = reg_read_dword(key, w!("EnableTransparency")).unwrap_or(1) != 0;
        TaskbarTheme { light, transparent }
    }
}

#[derive(Clone, Copy)]
struct Palette {
    bg: D2D1_COLOR_F,
    border_dwm: COLORREF,
    title: D2D1_COLOR_F,
    body: D2D1_COLOR_F,
    secondary: D2D1_COLOR_F,
    muted: D2D1_COLOR_F,
    hover_bg: D2D1_COLOR_F,
    rule: D2D1_COLOR_F,
    code_inline_bg: D2D1_COLOR_F,
    code_inline_border: D2D1_COLOR_F,
    code_inline_fg: D2D1_COLOR_F,
    code_box_bg: D2D1_COLOR_F,
    code_header_bg: D2D1_COLOR_F,
    code_box_border: D2D1_COLOR_F,
    code_fg: D2D1_COLOR_F,
    code_comment: D2D1_COLOR_F,
    code_string: D2D1_COLOR_F,
    code_keyword: D2D1_COLOR_F,
    code_func: D2D1_COLOR_F,
    link_fg: D2D1_COLOR_F,
    error_fg: D2D1_COLOR_F,
    composer_bg: D2D1_COLOR_F,
    composer_border: D2D1_COLOR_F,
    composer_focus: D2D1_COLOR_F,
    input_bg_gdi: COLORREF,
    input_fg_gdi: COLORREF,
    placeholder_gdi: COLORREF,
    scroll_rgba: (u8, u8, u8),
    send_arrow: D2D1_COLOR_F,
    send_disabled_bg: D2D1_COLOR_F,
    quote_bar: D2D1_COLOR_F,
    user_rule: D2D1_COLOR_F,
}

impl Palette {
    fn for_theme(t: TaskbarTheme) -> Self {
        if t.light {
            Palette {
                // `alpha = 0.0` laisse DWM dessiner le vrai Acrylique clair Windows 11
                // (identique à la barre des tâches blanche et floutée).
                bg: if t.transparent { rgba(0x00, 0x00, 0x00, 0.0) } else { rgba(0xF3, 0xF3, 0xF3, 1.0) },
                border_dwm: COLORREF(0xFFFF_FFFF), // DWMWA_COLOR_DEFAULT
                title: rgba(0x18, 0x18, 0x1B, 1.0),
                body: rgba(0x27, 0x27, 0x2A, 1.0),
                secondary: rgba(0x52, 0x52, 0x5B, 1.0),
                muted: rgba(0x71, 0x71, 0x7A, 1.0),
                hover_bg: rgba(0x00, 0x00, 0x00, 0.06),
                rule: rgba(0x00, 0x00, 0x00, 0.08),
                code_inline_bg: rgba(0x00, 0x00, 0x00, 0.06),
                code_inline_border: rgba(0x00, 0x00, 0x00, 0.09),
                code_inline_fg: rgba(0x9A, 0x4D, 0x2F, 1.0),
                code_box_bg: if t.transparent { rgba(0xFF, 0xFF, 0xFF, 0.55) } else { rgba(0xE9, 0xE9, 0xED, 1.0) },
                code_header_bg: rgba(0x00, 0x00, 0x00, 0.04),
                code_box_border: rgba(0x00, 0x00, 0x00, 0.09),
                code_fg: rgba(0x1F, 0x29, 0x37, 1.0),
                code_comment: rgba(0x6B, 0x72, 0x80, 1.0),
                code_string: rgba(0x2E, 0x7D, 0x32, 1.0),
                code_keyword: rgba(0x7C, 0x3A, 0xED, 1.0),
                code_func: rgba(0x1D, 0x4E, 0xD8, 1.0),
                link_fg: rgba(0x1D, 0x4E, 0xD8, 1.0),
                error_fg: rgba(0xC6, 0x28, 0x28, 1.0),
                composer_bg: rgba(0xFF, 0xFF, 0xFF, 1.0),
                composer_border: rgba(0x00, 0x00, 0x00, 0.13),
                composer_focus: rgba(0xD9, 0x77, 0x57, 0.78),
                input_bg_gdi: gdi_rgb(0xFF, 0xFF, 0xFF),
                input_fg_gdi: gdi_rgb(0x18, 0x18, 0x1B),
                placeholder_gdi: gdi_rgb(0x71, 0x71, 0x7A),
                scroll_rgba: (0x00, 0x00, 0x00),
                send_arrow: rgba(0xFF, 0xFF, 0xFF, 1.0),
                send_disabled_bg: rgba(0x00, 0x00, 0x00, 0.08),
                quote_bar: rgba(0xD9, 0x77, 0x57, 0.65),
                user_rule: rgba(0x00, 0x00, 0x00, 0.14),
            }
        } else {
            Palette {
                // `alpha = 0.0` laisse DWM dessiner le vrai Acrylique sombre Windows 11
                // (exactement la même teinte et opacité que la barre des tâches).
                bg: if t.transparent { rgba(0x00, 0x00, 0x00, 0.0) } else { rgba(0x20, 0x20, 0x20, 1.0) },
                border_dwm: COLORREF(0xFFFF_FFFF), // DWMWA_COLOR_DEFAULT
                title: rgba(0xF3, 0xF2, 0xEE, 1.0),
                body: rgba(0xD8, 0xD6, 0xD0, 1.0),
                secondary: rgba(0xA8, 0xA5, 0x9E, 1.0),
                muted: rgba(0x94, 0x90, 0x89, 1.0),
                hover_bg: rgba(0xFF, 0xFF, 0xFF, 0.08),
                rule: rgba(0xFF, 0xFF, 0xFF, 0.08),
                code_inline_bg: rgba(0xFF, 0xFF, 0xFF, 0.08),
                code_inline_border: rgba(0xFF, 0xFF, 0xFF, 0.10),
                code_inline_fg: rgba(0xEC, 0xD2, 0xBC, 1.0),
                code_box_bg: if t.transparent { rgba(0x00, 0x00, 0x00, 0.24) } else { rgba(0x28, 0x28, 0x2A, 1.0) },
                code_header_bg: rgba(0xFF, 0xFF, 0xFF, 0.05),
                code_box_border: rgba(0xFF, 0xFF, 0xFF, 0.09),
                code_fg: rgba(0xEA, 0xE8, 0xE3, 1.0),
                code_comment: rgba(0x94, 0x8F, 0x86, 1.0),
                code_string: rgba(0xA3, 0xC2, 0x9F, 1.0),
                code_keyword: rgba(0xC9, 0xA2, 0xDC, 1.0),
                code_func: rgba(0x8A, 0xB8, 0xF0, 1.0),
                link_fg: rgba(0x8A, 0xBC, 0xF5, 1.0),
                error_fg: rgba(0xF0, 0x8A, 0x80, 1.0),
                composer_bg: rgba(0x2A, 0x2A, 0x2C, 1.0),
                composer_border: rgba(0xFF, 0xFF, 0xFF, 0.11),
                composer_focus: rgba(0xD9, 0x77, 0x57, 0.65),
                input_bg_gdi: gdi_rgb(0x2A, 0x2A, 0x2C),
                input_fg_gdi: gdi_rgb(0xED, 0xEB, 0xE6),
                placeholder_gdi: gdi_rgb(0x96, 0x93, 0x8C),
                scroll_rgba: (0xFF, 0xFF, 0xFF),
                send_arrow: rgba(0x14, 0x14, 0x13, 1.0),
                send_disabled_bg: rgba(0xFF, 0xFF, 0xFF, 0.08),
                quote_bar: rgba(0xD9, 0x77, 0x57, 0.60),
                user_rule: rgba(0xFF, 0xFF, 0xFF, 0.16),
            }
        }
    }
}

fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

fn pt(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

fn identity_matrix() -> windows::Foundation::Numerics::Matrix3x2 {
    windows::Foundation::Numerics::Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: 0.0 }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

fn rounded(r: D2D_RECT_F, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }
}

fn pt_in(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn snap(v: f32, scale: f32) -> f32 {
    (v * scale).round() / scale
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn lo_word_signed(v: isize) -> i32 {
    (v & 0xFFFF) as u16 as i16 as i32
}

fn hi_word_signed(v: isize) -> i32 {
    ((v >> 16) & 0xFFFF) as u16 as i16 as i32
}

fn dip_px(v: f32, scale: f32) -> i32 {
    (v * scale).round() as i32
}

fn animations_enabled() -> bool {
    let mut anim = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut anim as *mut BOOL as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    anim.as_bool()
}

unsafe fn get_window_text(hwnd: HWND) -> String {
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let n = GetWindowTextW(hwnd, &mut buf);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

unsafe fn set_window_text(hwnd: HWND, text: &str) {
    let _ = SetWindowTextW(hwnd, &HSTRING::from(text));
}

/// L'exe `claude` choisi dans les réglages, sinon celui trouvé tout seul.
fn find_claude_exe() -> PathBuf {
    let chosen = crate::settings::load().claude_exe;
    if !chosen.is_empty() && std::path::Path::new(&chosen).is_file() {
        return PathBuf::from(chosen);
    }
    detected_claude_exe()
}

/// Ouverte et affichant cet agent ?
pub fn is_open_for(id: &str) -> bool {
    unsafe {
        with_popup(|p| {
            IsWindowVisible(p.hwnd).as_bool() && p.anim_mode != AnimMode::Hide && p.agent.as_ref().is_some_and(|a| a.id == id)
        })
        .unwrap_or(false)
    }
}

/// Détection automatique : `~/.local/bin/claude.exe`, sinon `claude` dans le PATH.
pub fn detected_claude_exe() -> PathBuf {
    if let Some(home) = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
    {
        let local = home.join(".local").join("bin").join("claude.exe");
        if local.is_file() {
            return local;
        }
    }
    PathBuf::from("claude")
}

/// Lance `claude -p` sans fenêtre : `--session-id` pour le premier message d'un
/// agent de la barre, `--resume` ensuite. Ses hooks savent qu'ils viennent de la
/// barre (voir `hook::HEADLESS_ENV` et `owned::OWNED_ENV`).
fn spawn_claude_prompt(session_id: &str, cwd: &str, new_session: bool) -> Result<std::process::Child, String> {
    let exe = find_claude_exe();
    let mut cmd = Command::new(&exe);
    if new_session {
        cmd.args(["-p", "--session-id", session_id]);
    } else {
        cmd.args(["-p", "--resume", session_id]);
    }
    if owned::is_chat(session_id) {
        cmd.args(["--tools", CHAT_TOOLS, "--allowedTools", CHAT_TOOLS])
            .args(["--strict-mcp-config", "--disable-slash-commands", "--system-prompt", CHAT_PROMPT]);
    } else {
        cmd.args(["--disallowedTools", "AskUserQuestion", "--append-system-prompt", OWNED_PROMPT]);
    }
    cmd.env(crate::hook::HEADLESS_ENV, "1")
        .env(owned::OWNED_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    if !cwd.is_empty() && Path::new(cwd).is_dir() {
        cmd.current_dir(cwd);
    }
    cmd.spawn()
        .map_err(|e| format!("Impossible de lancer Claude ({}) : {e}", exe.display()))
}

/// Envoie le prompt sur l'entrée standard et attend la fin (dans un thread).
fn finish_claude_prompt(mut child: std::process::Child, prompt: &str) -> Result<String, String> {
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(prompt.as_bytes())
            .map_err(|e| format!("Impossible d'envoyer le prompt : {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("Erreur en attendant Claude : {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        if !stdout.is_empty() {
            Ok(stdout)
        } else if !stderr.is_empty() {
            Ok(stderr)
        } else {
            Ok("(aucune réponse texte)".to_string())
        }
    } else {
        let msg = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("code de sortie {}", out.status)
        };
        Err(format!("Erreur : {msg}"))
    }
}

struct PromptResult {
    session_id: String,
    result: Result<String, String>,
}

/// Ce qui s'affiche en bas du fil quand l'agent est actif.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Live {
    None,
    Thinking,
    Tool(String),
    Waiting(String),
}

impl Live {
    fn animated(&self) -> bool {
        matches!(self, Live::Thinking | Live::Tool(_))
    }
}

/// Tout ce qui change le contenu affiché : si la signature change, on refait la mise en page.
type ViewSig = (u64, Option<(String, usize)>, Option<String>, String, Live, Option<PermRequest>, bool);

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

fn format_elapsed(secs: u64) -> String {
    if secs < 60 {
        format!("{secs} s")
    } else if secs < 3600 {
        format!("{} min {:02} s", secs / 60, secs % 60)
    } else {
        format!("{} h {:02} min", secs / 3600, (secs / 60) % 60)
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    None,
    Close,
    Send,
    Thumb,
    Allow,
    Deny,
    /// Pied de page d'une session en lecture seule : ouvre sa fenêtre.
    Footer,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AnimMode {
    None,
    Show,
    Hide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CodeKind {
    Comment,
    String,
    Keyword,
    Func,
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "let" | "mut" | "const" | "static" | "fn" | "pub" | "struct" | "enum" | "impl"
            | "trait" | "use" | "mod" | "if" | "else" | "match" | "for" | "in" | "while"
            | "loop" | "return" | "break" | "continue" | "async" | "await" | "true" | "false"
            | "None" | "Some" | "Ok" | "Err" | "self" | "Self" | "where" | "as" | "ref"
            | "function" | "var" | "export" | "import" | "from" | "class" | "new" | "def"
            | "null" | "undefined" | "try" | "catch"
    )
}

/// Coloration syntaxique légère et élégante pour les blocs de code.
fn code_tokens(code: &str) -> Vec<(DWRITE_TEXT_RANGE, CodeKind)> {
    let mut out = Vec::new();
    let mut line_start_u16 = 0u32;

    for line in code.split('\n') {
        let len_u16 = line.encode_utf16().count() as u32;
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") || trimmed.starts_with("# ") || trimmed.starts_with("-- ") || trimmed == "#" {
            let lead = line.len() - trimmed.len();
            let lead_u16 = line[..lead].encode_utf16().count() as u32;
            out.push((
                DWRITE_TEXT_RANGE {
                    startPosition: line_start_u16 + lead_u16,
                    length: len_u16.saturating_sub(lead_u16),
                },
                CodeKind::Comment,
            ));
            line_start_u16 += len_u16 + 1;
            continue;
        }

        let bytes = line.as_bytes();
        let mut pos = 0usize;
        while pos < bytes.len() {
            // Commentaire inline `//` (évite `://`).
            if bytes[pos] == b'/'
                && bytes.get(pos + 1) == Some(&b'/')
                && (pos == 0 || bytes[pos - 1] != b':')
            {
                let start_u16 = line[..pos].encode_utf16().count() as u32;
                out.push((
                    DWRITE_TEXT_RANGE {
                        startPosition: line_start_u16 + start_u16,
                        length: len_u16.saturating_sub(start_u16),
                    },
                    CodeKind::Comment,
                ));
                break;
            }
            // Chaîne `"..."`.
            if bytes[pos] == b'"' {
                let mut end = pos + 1;
                while end < bytes.len() {
                    if bytes[end] == b'\\' {
                        end += 2;
                        continue;
                    }
                    if bytes[end] == b'"' {
                        end += 1;
                        break;
                    }
                    end += 1;
                }
                let end = end.min(bytes.len());
                let s_u16 = line[..pos].encode_utf16().count() as u32;
                let l_u16 = line[pos..end].encode_utf16().count() as u32;
                out.push((
                    DWRITE_TEXT_RANGE { startPosition: line_start_u16 + s_u16, length: l_u16 },
                    CodeKind::String,
                ));
                pos = end;
                continue;
            }
            // Identifiant / mot-clé / appel de fonction.
            if bytes[pos].is_ascii_alphabetic() || bytes[pos] == b'_' {
                let start = pos;
                while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                    pos += 1;
                }
                let word = &line[start..pos];
                let kind = if is_keyword(word) {
                    Some(CodeKind::Keyword)
                } else if bytes.get(pos) == Some(&b'(') || bytes.get(pos) == Some(&b'!') {
                    Some(CodeKind::Func)
                } else {
                    None
                };
                if let Some(k) = kind {
                    let s_u16 = line[..start].encode_utf16().count() as u32;
                    let l_u16 = word.encode_utf16().count() as u32;
                    out.push((
                        DWRITE_TEXT_RANGE { startPosition: line_start_u16 + s_u16, length: l_u16 },
                        k,
                    ));
                }
                continue;
            }
            let ch = line[pos..].chars().next().unwrap();
            pos += ch.len_utf8();
        }
        line_start_u16 += len_u16 + 1;
    }
    out
}

/// Ressources liées au RenderTarget (recréées proprement sur D2DERR_RECREATE_TARGET).
struct TargetRes {
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    br_bold: ID2D1SolidColorBrush,
    br_code: ID2D1SolidColorBrush,
    br_link: ID2D1SolidColorBrush,
    br_comment: ID2D1SolidColorBrush,
    br_string: ID2D1SolidColorBrush,
    br_keyword: ID2D1SolidColorBrush,
    br_func: ID2D1SolidColorBrush,
}

impl TargetRes {
    unsafe fn new(d2d: &ID2D1Factory, dpi: u32, pal: &Palette) -> Option<Self> {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi as f32,
            dpiY: dpi as f32,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let rt = d2d.CreateDCRenderTarget(&props).ok()?;
        let mk = |c: D2D1_COLOR_F| rt.CreateSolidColorBrush(&c, None).ok();
        Some(TargetRes {
            brush: mk(rgba(0, 0, 0, 1.0))?,
            br_bold: mk(pal.title)?,
            br_code: mk(pal.code_inline_fg)?,
            br_link: mk(pal.link_fg)?,
            br_comment: mk(pal.code_comment)?,
            br_string: mk(pal.code_string)?,
            br_keyword: mk(pal.code_keyword)?,
            br_func: mk(pal.code_func)?,
            rt,
        })
    }
}

#[derive(Clone)]
struct RenderedBlock {
    y: f32,
    h: f32,
    kind: RenderedKind,
}

#[derive(Clone)]
enum RenderedKind {
    Heading {
        layout: IDWriteTextLayout,
        code_rects: Vec<D2D_RECT_F>,
    },
    Paragraph {
        layout: IDWriteTextLayout,
        code_rects: Vec<D2D_RECT_F>,
    },
    ListItem {
        marker: String,
        indent_x: f32,
        text_x: f32,
        layout: IDWriteTextLayout,
        code_rects: Vec<D2D_RECT_F>,
    },
    Quote {
        layout: IDWriteTextLayout,
        code_rects: Vec<D2D_RECT_F>,
    },
    CodeBlock {
        lang: String,
        layout: IDWriteTextLayout,
        box_h: f32,
    },
    Table {
        layout: IDWriteTextLayout,
        box_h: f32,
    },
    Rule,
    /// Prompt utilisateur, à gauche entre deux filets comme dans un terminal.
    User {
        layout: IDWriteTextLayout,
    },
    Thinking {
        layout: IDWriteTextLayout,
    },
    Tool {
        layout: IDWriteTextLayout,
        status: ToolStatus,
    },
    Error {
        layout: IDWriteTextLayout,
    },
}

/// Construit un `IDWriteTextLayout` en appliquant *tous* les styles, polices et
/// couleurs AVANT de calculer les métriques et rectangles de pastilles `code`.
unsafe fn build_rich_layout(
    dw: &IDWriteFactory,
    fmt: &IDWriteTextFormat,
    spans: &[Span],
    max_w: f32,
    base_size: f32,
    italic_base: bool,
    res: &TargetRes,
) -> Option<(IDWriteTextLayout, Vec<D2D_RECT_F>, f32)> {
    let mut text = String::new();
    let mut pos = 0u32;
    let mut ranges = Vec::new();
    for s in spans {
        if s.style == SpanStyle::Code && !s.text.is_empty() {
            // Ajoute une fine respiration visuelle autour et à l'intérieur des
            // pastilles `code` (sans modifier le texte copié).
            let outer = "\u{200A}";
            let inner = "\u{2009}";
            let o_len = outer.encode_utf16().count() as u32;
            text.push_str(outer);
            pos += o_len;

            let padded = format!("{inner}{}{inner}", s.text);
            let len = padded.encode_utf16().count() as u32;
            ranges.push((DWRITE_TEXT_RANGE { startPosition: pos, length: len }, s.style));
            text.push_str(&padded);
            pos += len;

            text.push_str(outer);
            pos += o_len;
        } else {
            let len = s.text.encode_utf16().count() as u32;
            if len > 0 {
                ranges.push((DWRITE_TEXT_RANGE { startPosition: pos, length: len }, s.style));
                text.push_str(&s.text);
                pos += len;
            }
        }
    }
    let w = wide(&text);
    let layout = dw.CreateTextLayout(&w, fmt, max_w.max(20.0), 100_000.0).ok()?;

    if italic_base && pos > 0 {
        let _ = layout.SetFontStyle(
            DWRITE_FONT_STYLE_ITALIC,
            DWRITE_TEXT_RANGE { startPosition: 0, length: pos },
        );
    }

    for (range, style) in &ranges {
        match style {
            SpanStyle::Bold => {
                let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, *range);
                if let Ok(unk) = res.br_bold.cast::<IUnknown>() {
                    let _ = layout.SetDrawingEffect(&unk, *range);
                }
            }
            SpanStyle::Italic => {
                let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, *range);
            }
            SpanStyle::BoldItalic => {
                let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, *range);
                let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, *range);
                if let Ok(unk) = res.br_bold.cast::<IUnknown>() {
                    let _ = layout.SetDrawingEffect(&unk, *range);
                }
            }
            SpanStyle::Code => {
                let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_NORMAL, *range);
                let _ = layout.SetFontFamilyName(w!("Consolas"), *range);
                let _ = layout.SetFontSize((base_size - 0.8).max(10.0), *range);
                if let Ok(unk) = res.br_code.cast::<IUnknown>() {
                    let _ = layout.SetDrawingEffect(&unk, *range);
                }
            }
            SpanStyle::Link => {
                let _ = layout.SetUnderline(true, *range);
                if let Ok(unk) = res.br_link.cast::<IUnknown>() {
                    let _ = layout.SetDrawingEffect(&unk, *range);
                }
            }
            SpanStyle::Normal => {}
        }
    }

    // Calcule les rectangles de fond des spans `code` APRÈS application des styles.
    let mut code_rects = Vec::new();
    for (range, style) in &ranges {
        if *style == SpanStyle::Code {
            let mut count = 0u32;
            let _ = layout.HitTestTextRange(range.startPosition, range.length, 0.0, 0.0, None, &mut count);
            if count > 0 {
                let mut metrics = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
                if layout
                    .HitTestTextRange(range.startPosition, range.length, 0.0, 0.0, Some(&mut metrics), &mut count)
                    .is_ok()
                {
                    for m in metrics.into_iter().take(count as usize) {
                        code_rects.push(rect(
                            m.left,
                            m.top - 1.0,
                            m.left + m.width,
                            m.top + m.height + 1.0,
                        ));
                    }
                }
            }
        }
    }

    let mut m = DWRITE_TEXT_METRICS::default();
    let h = if layout.GetMetrics(&mut m).is_ok() { m.height.ceil() } else { 0.0 };
    Some((layout, code_rects, h))
}

unsafe fn make_text_format(
    dw: &IDWriteFactory,
    family: PCWSTR,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
    wrap: bool,
    h_align: DWRITE_TEXT_ALIGNMENT,
    v_align: DWRITE_PARAGRAPH_ALIGNMENT,
    ellipsis: bool,
) -> windows::core::Result<IDWriteTextFormat> {
    let f = dw.CreateTextFormat(
        family,
        None,
        weight,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        size,
        w!("fr-fr"),
    )?;
    f.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP })?;
    f.SetTextAlignment(h_align)?;
    f.SetParagraphAlignment(v_align)?;
    if ellipsis {
        let sign = dw.CreateEllipsisTrimmingSign(&f)?;
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        f.SetTrimming(&trimming, &sign)?;
    }
    Ok(f)
}

unsafe fn make_gdi_ui_font(size_dip: f32, scale: f32) -> HFONT {
    CreateFontW(
        -((size_dip * scale).round() as i32),
        0,
        0,
        0,
        FW_NORMAL.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        ANTIALIASED_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
        w!("Segoe UI Variable Text"),
    )
}

struct PopupState {
    hwnd: HWND,
    input_edit: HWND,
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    fmt_title: IDWriteTextFormat,
    fmt_body: IDWriteTextFormat,
    fmt_h1: IDWriteTextFormat,
    fmt_h2: IDWriteTextFormat,
    fmt_h3: IDWriteTextFormat,
    fmt_code: IDWriteTextFormat,
    fmt_table: IDWriteTextFormat,
    fmt_lang: IDWriteTextFormat,
    fmt_quote: IDWriteTextFormat,
    fmt_tool: IDWriteTextFormat,
    res: Option<TargetRes>,
    mem_dc: HDC,
    dib: HBITMAP,
    surface_size: (i32, i32),
    br_input: HBRUSH,
    input_font: HFONT,
    /// Hauteur d'une ligne du champ de saisie, en pixels.
    input_line_px: i32,
    dpi: u32,
    theme: TaskbarTheme,
    pal: Palette,
    agent: Option<Agent>,
    /// Avatar (animal, couleur) et nom affiché du projet, lus à l'ouverture.
    look: (octo::Animal, octo::Rgb),
    title: String,
    chat: ChatLog,
    view_sig: ViewSig,
    view_version: u64,
    live: Live,
    live_timer: bool,
    live_y: f32,
    anim_t0: Instant,
    rendered: Vec<RenderedBlock>,
    layout_key: (u64, i32, u32),
    /// Mise en page déjà calculée de chaque élément, pour (largeur, dpi) donnés.
    item_cache: HashMap<ChatItem, (Vec<RenderedBlock>, f32)>,
    item_cache_key: (i32, u32),
    content_h: f32,
    scroll_y: f32,
    stick_bottom: bool,
    composer_h: f32,
    prompt_errors: HashMap<String, String>,
    /// Prompt envoyé depuis la popup, et le nombre de fois où ce texte figurait
    /// déjà dans le fil : on l'affiche tant que le transcript ne l'a pas repris.
    pending_prompts: HashMap<String, (String, usize)>,
    /// Agent lancé depuis la barre : on peut lui écrire. Sinon, lecture seule.
    owned: bool,
    /// Demande d'autorisation en attente (agents de la barre seulement).
    perm: Option<PermRequest>,
    answered: HashSet<String>,
    perm_y: f32,
    perm_allow: D2D_RECT_F,
    perm_deny: D2D_RECT_F,
    pending: HashSet<String>,
    /// PID du `claude -p` lancé pour chaque session, pour pouvoir l'arrêter.
    running: HashMap<String, u32>,
    cancelled: HashSet<String>,
    drafts: HashMap<String, String>,
    hover: HoverTarget,
    send_pressed: bool,
    dragging_thumb: bool,
    drag_start_y: f32,
    drag_start_scroll: f32,
    input_focused: bool,
    tracking_mouse: bool,
    // Animation state.
    anim_mode: AnimMode,
    anim_start: Instant,
    anim_x: i32,
    anim_start_y: i32,
    anim_target_y: i32,
    anim_base_y: i32,
}

thread_local! {
    static POPUP: RefCell<Option<PopupState>> = const { RefCell::new(None) };
    // Ressources et WNDPROC du champ `EDIT` accessibles même pendant un message
    // réentrant (WM_CTLCOLOREDIT / WM_ERASEBKGND / WM_PAINT / WM_SETFONT).
    static INPUT_BRUSH: Cell<isize> = const { Cell::new(0) };
    static INPUT_FONT: Cell<isize> = const { Cell::new(0) };
    static INPUT_FG: Cell<u32> = const { Cell::new(0) };
    static INPUT_BG: Cell<u32> = const { Cell::new(0) };
    static INPUT_PLACEHOLDER: Cell<u32> = const { Cell::new(0) };
    static ORIG_INPUT_PROC: Cell<isize> = const { Cell::new(0) };
}

fn input_brush() -> HBRUSH {
    HBRUSH(INPUT_BRUSH.with(Cell::get) as *mut c_void)
}

fn input_font() -> HFONT {
    HFONT(INPUT_FONT.with(Cell::get) as *mut c_void)
}

fn with_popup<R>(f: impl FnOnce(&mut PopupState) -> R) -> Option<R> {
    POPUP.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

impl PopupState {
    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    fn client_dip(&self) -> (f32, f32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let s = self.scale();
        (rc.right as f32 / s, rc.bottom as f32 / s)
    }

    fn footer_h(&self) -> f32 {
        if self.owned {
            COMPOSER_TOP_GAP + self.composer_h + COMPOSER_BOTTOM_PAD
        } else {
            READONLY_FOOTER_H
        }
    }

    fn close_rect(&self, cw: f32) -> D2D_RECT_F {
        let right = cw - 12.0;
        let top = (HEADER_H - ICON_BTN) / 2.0;
        rect(right - ICON_BTN, top, right, top + ICON_BTN)
    }

    fn viewport_rect(&self, cw: f32, ch: f32, _is_pending: bool) -> D2D_RECT_F {
        rect(PAD_X, HEADER_H + VIEW_PAD_Y, cw - PAD_X, ch - self.footer_h() - 6.0)
    }

    fn thumb_rect(&self, cw: f32, ch: f32, is_pending: bool) -> Option<D2D_RECT_F> {
        let vp = self.viewport_rect(cw, ch, is_pending);
        let view_h = (vp.bottom - vp.top).max(1.0);
        if self.content_h <= view_h + 0.5 {
            return None;
        }
        let track_h = view_h;
        let thumb_h = ((view_h / self.content_h) * track_h).clamp(26.0, track_h);
        let max_scroll = (self.content_h - view_h).max(1.0);
        let ratio = (self.scroll_y / max_scroll).clamp(0.0, 1.0);
        let y = vp.top + ratio * (track_h - thumb_h);
        let w = if self.hover == HoverTarget::Thumb || self.dragging_thumb { 5.5 } else { 3.5 };
        let right = cw - 6.0;
        Some(rect(right - w, y, right, y + thumb_h))
    }

    fn composer_rect(&self, cw: f32, ch: f32) -> D2D_RECT_F {
        let bottom = ch - COMPOSER_BOTTOM_PAD;
        rect(COMPOSER_PAD_X, bottom - self.composer_h, cw - COMPOSER_PAD_X, bottom)
    }

    fn send_rect(&self, cw: f32, ch: f32) -> D2D_RECT_F {
        let comp = self.composer_rect(cw, ch);
        let inset = 6.0;
        let right = comp.right - inset;
        let bottom = comp.bottom - inset;
        rect(right - SEND_SIZE, bottom - SEND_SIZE, right, bottom)
    }

    fn is_pending(&self) -> bool {
        self.agent.as_ref().is_some_and(|a| self.pending.contains(&a.id))
    }

    fn max_scroll(&self) -> f32 {
        let (cw, ch) = self.client_dip();
        let vp = self.viewport_rect(cw, ch, self.is_pending());
        let view_h = (vp.bottom - vp.top).max(1.0);
        (self.content_h - view_h).max(0.0)
    }

    /// Garde le fil collé en bas tant que l'utilisateur n'a pas remonté.
    fn clamp_scroll(&mut self) {
        let max_scroll = self.max_scroll();
        self.scroll_y = if self.stick_bottom { max_scroll } else { self.scroll_y.clamp(0.0, max_scroll) };
    }

    /// Défilement manuel : on se recolle en bas si l'utilisateur y revient.
    fn set_scroll(&mut self, y: f32) {
        let max_scroll = self.max_scroll();
        self.scroll_y = y.clamp(0.0, max_scroll);
        self.stick_bottom = self.scroll_y >= max_scroll - 2.0;
    }

    fn invalidate_layout(&mut self) {
        self.rendered.clear();
        self.item_cache.clear();
        self.layout_key = (u64::MAX, 0, 0);
    }

    unsafe fn sync_composer_height(&mut self) {
        let visible = self.input_lines().min(3);
        let line_dip = self.input_line_px as f32 / self.scale();
        let target_h = (COMPOSER_MIN_H + (visible - 1) as f32 * line_dip).min(COMPOSER_MAX_H);
        if (target_h - self.composer_h).abs() > 0.5 {
            self.composer_h = target_h;
            self.layout_children();
            self.clamp_scroll();
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    unsafe fn layout_children(&self) {
        let (cw, ch) = self.client_dip();
        let s = self.scale();
        let comp = self.composer_rect(cw, ch);
        let send = self.send_rect(cw, ch);
        let left = comp.left + 32.0;
        let right = send.left - 8.0;
        // Le champ fait exactement la hauteur des lignes visibles, centré
        // verticalement dans le cadre arrondi (le texte d'un EDIT est collé en haut).
        let visible = self.input_lines().min(3) as i32;
        let h_px = (self.input_line_px * visible).max(1);
        let center_px = ((comp.top + comp.bottom) / 2.0 * s).round() as i32;
        let _ = SetWindowPos(
            self.input_edit,
            HWND::default(),
            dip_px(left, s),
            center_px - h_px / 2,
            dip_px(right - left, s).max(20),
            h_px,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        // Lecture seule : pas de champ de saisie.
        let _ = ShowWindow(self.input_edit, if self.owned { SW_SHOWNA } else { SW_HIDE });
    }

    unsafe fn apply_input_font(&mut self) {
        if !self.input_font.is_invalid() {
            let _ = DeleteObject(self.input_font);
        }
        self.input_font = make_gdi_ui_font(12.5, self.scale());
        INPUT_FONT.with(|c| c.set(self.input_font.0 as isize));
        SendMessageW(self.input_edit, WM_SETFONT, WPARAM(self.input_font.0 as usize), LPARAM(1));
        SendMessageW(self.input_edit, EM_SETMARGINS, WPARAM(0x0003), LPARAM(0));
        // Hauteur réelle d'une ligne : le champ fait pile N lignes, centré dans le cadre.
        let dc = GetDC(self.input_edit);
        if !dc.is_invalid() {
            let old = SelectObject(dc, self.input_font);
            let mut tm = TEXTMETRICW::default();
            if GetTextMetricsW(dc, &mut tm).as_bool() && tm.tmHeight > 0 {
                self.input_line_px = tm.tmHeight;
            }
            SelectObject(dc, old);
            ReleaseDC(self.input_edit, dc);
        }
    }

    fn input_lines(&self) -> usize {
        unsafe { (SendMessageW(self.input_edit, EM_GETLINECOUNT, WPARAM(0), LPARAM(0)).0 as usize).max(1) }
    }

    fn set_dpi(&mut self, dpi: u32) {
        let dpi = dpi.max(96);
        if dpi == self.dpi {
            return;
        }
        self.dpi = dpi;
        if let Some(res) = &self.res {
            unsafe { res.rt.SetDpi(self.dpi as f32, self.dpi as f32) };
        }
        unsafe { self.apply_input_font() };
        self.invalidate_layout();
    }

    fn save_current_draft(&mut self) {
        if let Some(a) = &self.agent {
            let text = unsafe { get_window_text(self.input_edit) };
            if text.is_empty() {
                self.drafts.remove(&a.id);
            } else {
                self.drafts.insert(a.id.clone(), text);
            }
        }
    }

    fn compute_live(&self) -> Live {
        let Some(agent) = &self.agent else { return Live::None };
        if self.perm.is_some() {
            return Live::None;
        }
        let pending = self.pending.contains(&agent.id);
        if pending || agent.state == State::Work {
            return match self.chat.items.last() {
                Some(ChatItem::Tool { name, status: ToolStatus::Running, .. }) => Live::Tool(name.clone()),
                _ => Live::Thinking,
            };
        }
        if agent.state == State::Wait {
            return Live::Waiting(agent.detail.clone());
        }
        Live::None
    }

    fn view_signature(&self) -> ViewSig {
        let id = self.agent.as_ref().map(|a| a.id.as_str()).unwrap_or("");
        let fallback = match &self.agent {
            Some(a) if self.chat.items.is_empty() => a.last_response.clone(),
            _ => String::new(),
        };
        (
            self.chat.version,
            self.pending_prompts.get(id).cloned(),
            self.prompt_errors.get(id).cloned(),
            fallback,
            self.live.clone(),
            self.perm.clone(),
            self.owned,
        )
    }

    fn user_count(&self, text: &str) -> usize {
        self.chat
            .items
            .iter()
            .filter(|i| matches!(i, ChatItem::User(t) if t.trim() == text.trim()))
            .count()
    }

    /// Le fil tel qu'il s'affiche : transcript + prompt en cours d'envoi + erreur.
    fn view_items(&self) -> Vec<ChatItem> {
        let mut items = self.chat.items.clone();
        let id = self.agent.as_ref().map(|a| a.id.as_str()).unwrap_or("");
        if items.is_empty() {
            if let Some(a) = &self.agent {
                if !a.last_response.is_empty() {
                    items.push(ChatItem::Assistant(a.last_response.clone()));
                }
            }
        }
        if let Some((prompt, seen_before)) = self.pending_prompts.get(id) {
            if self.user_count(prompt) <= *seen_before {
                items.push(ChatItem::User(prompt.clone()));
            }
        }
        if let Some(err) = self.prompt_errors.get(id) {
            items.push(ChatItem::Error(err.clone()));
        }
        if items.is_empty() && self.live == Live::None {
            items.push(ChatItem::Assistant("_Aucun message dans cette session pour l'instant._".to_string()));
        }
        items
    }

    unsafe fn update_live_timer(&mut self) {
        let visible = IsWindowVisible(self.hwnd).as_bool() && self.anim_mode != AnimMode::Hide;
        let want = visible && self.live != Live::None;
        if want && !self.live_timer {
            let ms = if animations_enabled() && self.live.animated() { LIVE_TICK_MS } else { 1000 };
            SetTimer(self.hwnd, TIMER_LIVE, ms, None);
            self.live_timer = true;
        } else if !want && self.live_timer {
            let _ = KillTimer(self.hwnd, TIMER_LIVE);
            self.live_timer = false;
        }
    }

    unsafe fn ensure_target(&mut self) -> bool {
        if self.res.is_none() {
            self.res = TargetRes::new(&self.d2d, self.dpi, &self.pal);
            if self.res.is_some() {
                self.invalidate_layout();
            }
        }
        self.res.is_some()
    }

    unsafe fn apply_theme(&mut self, theme: TaskbarTheme) {
        self.theme = theme;
        self.pal = Palette::for_theme(theme);
        if !self.br_input.is_invalid() {
            let _ = DeleteObject(self.br_input);
        }
        self.br_input = CreateSolidBrush(self.pal.input_bg_gdi);
        INPUT_BRUSH.with(|c| c.set(self.br_input.0 as isize));
        INPUT_FG.with(|c| c.set(self.pal.input_fg_gdi.0));
        INPUT_BG.with(|c| c.set(self.pal.input_bg_gdi.0));
        INPUT_PLACEHOLDER.with(|c| c.set(self.pal.placeholder_gdi.0));
        self.res = None;
        self.invalidate_layout();
        apply_win11_style(self.hwnd, self.theme, self.pal.border_dwm);
    }

    unsafe fn ensure_chat_layout(&mut self, vp_w: f32) {
        let key = (self.view_version, vp_w.round() as i32, self.dpi);
        if self.layout_key == key {
            return;
        }
        if self.item_cache_key != (key.1, key.2) {
            self.item_cache.clear();
            self.item_cache_key = (key.1, key.2);
        }
        if self.res.is_none() {
            return;
        }
        let items = self.view_items();
        // Chaque message garde sa mise en page tant qu'il ne change pas : seuls
        // les nouveaux (ou l'outil qui vient de finir) sont recalculés.
        let mut old_cache = std::mem::take(&mut self.item_cache);
        let mut new_cache: HashMap<ChatItem, (Vec<RenderedBlock>, f32)> = HashMap::new();
        let mut out: Vec<RenderedBlock> = Vec::new();
        let mut y = 0.0f32;
        let mut prev_tool = false;
        for (idx, item) in items.iter().enumerate() {
            let is_tool = matches!(item, ChatItem::Tool { .. });
            if idx > 0 {
                y += if is_tool && prev_tool { 4.0 } else { ITEM_GAP };
            }
            prev_tool = is_tool;
            let entry = match new_cache.get(item) {
                Some(e) => e.clone(),
                None => {
                    let e = match old_cache.remove(item) {
                        Some(e) => e,
                        None => self.layout_item(item, vp_w),
                    };
                    new_cache.insert(item.clone(), e.clone());
                    e
                }
            };
            let (blocks, h) = entry;
            out.extend(blocks.into_iter().map(|mut b| {
                b.y += y;
                b
            }));
            y += h;
        }
        self.item_cache = new_cache;
        let gap = if items.is_empty() { 0.0 } else { ITEM_GAP };
        self.live_y = y + gap;
        self.perm_y = y + gap;
        if self.perm.is_some() {
            y += gap + PERM_H;
        } else if self.live != Live::None {
            y += gap + LIVE_H;
        }
        self.rendered = out;
        self.content_h = y + 4.0;
        self.layout_key = key;
    }

    /// Met en page un élément du fil à partir de `y = 0` ; renvoie ses blocs et sa hauteur.
    unsafe fn layout_item(&self, item: &ChatItem, vp_w: f32) -> (Vec<RenderedBlock>, f32) {
        let mut out = Vec::new();
        let Some(res) = self.res.as_ref() else { return (out, 0.0) };
        let h = match item {
            ChatItem::User(text) => {
                // Style terminal : chevron à gauche, filets au-dessus et en dessous.
                let spans = [Span { text: text.clone(), style: SpanStyle::Normal }];
                match build_rich_layout(&self.dw, &self.fmt_body, &spans, vp_w - USER_TEXT_X, 12.5, false, res) {
                    Some((layout, _, h)) => {
                        let bh = h + 2.0 * USER_PAD_Y;
                        out.push(RenderedBlock { y: 0.0, h: bh, kind: RenderedKind::User { layout } });
                        bh
                    }
                    None => 0.0,
                }
            }
            ChatItem::Assistant(text) => self.layout_markdown(res, text, vp_w, 0.0, &mut out),
            ChatItem::Thinking(text) => {
                let spans = [Span { text: truncate_chars(text, 900), style: SpanStyle::Normal }];
                match build_rich_layout(&self.dw, &self.fmt_quote, &spans, vp_w - 13.0, 12.0, true, res) {
                    Some((layout, _, h)) => {
                        let bh = THINK_HEAD_H + h + 2.0;
                        out.push(RenderedBlock { y: 0.0, h: bh, kind: RenderedKind::Thinking { layout } });
                        bh
                    }
                    None => 0.0,
                }
            }
            ChatItem::Tool { name, summary, status, .. } => {
                let mut spans = vec![Span { text: name.clone(), style: SpanStyle::Bold }];
                if !summary.is_empty() {
                    spans.push(Span { text: format!("  {summary}"), style: SpanStyle::Normal });
                }
                match build_rich_layout(&self.dw, &self.fmt_tool, &spans, vp_w - 16.0, 11.5, false, res) {
                    Some((layout, _, _)) => {
                        out.push(RenderedBlock { y: 0.0, h: TOOL_H, kind: RenderedKind::Tool { layout, status: *status } });
                        TOOL_H
                    }
                    None => 0.0,
                }
            }
            ChatItem::Error(text) => {
                let spans = [Span { text: text.clone(), style: SpanStyle::Normal }];
                match build_rich_layout(&self.dw, &self.fmt_body, &spans, vp_w, 12.5, false, res) {
                    Some((layout, _, h)) => {
                        out.push(RenderedBlock { y: 0.0, h, kind: RenderedKind::Error { layout } });
                        h
                    }
                    None => 0.0,
                }
            }
        };
        (out, h)
    }

    /// Met en page un texte Markdown à partir de `y` ; renvoie le `y` de fin.
    unsafe fn layout_markdown(&self, res: &TargetRes, text: &str, vp_w: f32, y0: f32, out: &mut Vec<RenderedBlock>) -> f32 {
        let blocks = markdown::parse(text);
        let mut y = y0;
        for (idx, block) in blocks.into_iter().enumerate() {
            if idx > 0 {
                y += match &block {
                    Block::Heading { level: 1 | 2, .. } => 16.0,
                    Block::Heading { .. } => 12.0,
                    Block::ListItem { .. } => 5.0,
                    Block::Rule => 14.0,
                    Block::CodeBlock { .. } | Block::Table { .. } => 12.0,
                    _ => 9.0,
                };
            }
            match block {
                Block::Heading { level, spans } => {
                    let (fmt, size, extra_bottom) = match level {
                        1 => (&self.fmt_h1, 15.5, 4.0),
                        2 => (&self.fmt_h2, 13.5, 3.0),
                        _ => (&self.fmt_h3, 12.5, 2.0),
                    };
                    if let Some((layout, code_rects, h)) =
                        build_rich_layout(&self.dw, fmt, &spans, vp_w, size, false, res)
                    {
                        out.push(RenderedBlock {
                            y,
                            h: h + extra_bottom,
                            kind: RenderedKind::Heading { layout, code_rects },
                        });
                        y += h + extra_bottom;
                    }
                }
                Block::Paragraph(spans) => {
                    if let Some((layout, code_rects, h)) =
                        build_rich_layout(&self.dw, &self.fmt_body, &spans, vp_w, 12.5, false, res)
                    {
                        out.push(RenderedBlock {
                            y,
                            h,
                            kind: RenderedKind::Paragraph { layout, code_rects },
                        });
                        y += h;
                    }
                }
                Block::ListItem { marker, indent, spans } => {
                    let indent_x = indent as f32 * 16.0;
                    let slot_w = if marker == "•" { 15.0 } else { 22.0 };
                    let text_x = indent_x + slot_w;
                    if let Some((layout, code_rects, h)) =
                        build_rich_layout(&self.dw, &self.fmt_body, &spans, vp_w - text_x, 12.5, false, res)
                    {
                        out.push(RenderedBlock {
                            y,
                            h,
                            kind: RenderedKind::ListItem {
                                marker,
                                indent_x,
                                text_x,
                                layout,
                                code_rects,
                            },
                        });
                        y += h;
                    }
                }
                Block::Quote(spans) => {
                    if let Some((layout, code_rects, h)) =
                        build_rich_layout(&self.dw, &self.fmt_quote, &spans, vp_w - 14.0, 12.0, true, res)
                    {
                        out.push(RenderedBlock {
                            y,
                            h: h + 4.0,
                            kind: RenderedKind::Quote { layout, code_rects },
                        });
                        y += h + 4.0;
                    }
                }
                Block::CodeBlock { lang, code } => {
                    let top_pad = if lang.is_empty() { 13.0 } else { 37.0 };
                    let inner_w = (vp_w - 28.0).max(40.0);
                    let w = wide(&code);
                    if let Ok(layout) = self.dw.CreateTextLayout(&w, &self.fmt_code, inner_w, 100_000.0) {
                        let _ = layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, 18.0, 14.0);
                        for (r, kind) in code_tokens(&code) {
                            let unk: Option<IUnknown> = match kind {
                                CodeKind::Comment => {
                                    let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, r);
                                    res.br_comment.cast().ok()
                                }
                                CodeKind::String => res.br_string.cast().ok(),
                                CodeKind::Keyword => res.br_keyword.cast().ok(),
                                CodeKind::Func => res.br_func.cast().ok(),
                            };
                            if let Some(u) = unk {
                                let _ = layout.SetDrawingEffect(&u, r);
                            }
                        }
                        let mut m = DWRITE_TEXT_METRICS::default();
                        let ch = if layout.GetMetrics(&mut m).is_ok() { m.height.ceil() } else { 16.0 };
                        let box_h = top_pad + ch + 12.0;
                        out.push(RenderedBlock {
                            y,
                            h: box_h,
                            kind: RenderedKind::CodeBlock { lang, layout, box_h },
                        });
                        y += box_h;
                    }
                }
                Block::Table { rows, has_header_sep } => {
                    let formatted = markdown::format_table(&rows, has_header_sep);
                    let w = wide(&formatted);
                    if let Ok(layout) =
                        self.dw.CreateTextLayout(&w, &self.fmt_table, (vp_w - 24.0).max(40.0), 100_000.0)
                    {
                        let mut m = DWRITE_TEXT_METRICS::default();
                        let ch = if layout.GetMetrics(&mut m).is_ok() { m.height.ceil() } else { 16.0 };
                        let box_h = ch + 20.0;
                        out.push(RenderedBlock {
                            y,
                            h: box_h,
                            kind: RenderedKind::Table { layout, box_h },
                        });
                        y += box_h;
                    }
                }
                Block::Rule => {
                    out.push(RenderedBlock { y, h: 10.0, kind: RenderedKind::Rule });
                    y += 10.0;
                }
            }
        }
        y
    }

    unsafe fn refresh_data(&mut self) {
        let Some(agent) = self.agent.clone() else { return };
        let path = transcript::find_transcript(&agent);
        self.chat.update(path.as_deref());
        let owned_now = owned::is_owned(&agent.id);
        if owned_now != self.owned {
            self.owned = owned_now;
            self.layout_children();
        }
        self.perm = if self.owned {
            owned::read_request(&agent.id).filter(|r| !self.answered.contains(&r.id))
        } else {
            None
        };
        self.live = self.compute_live();
        let sig = self.view_signature();
        if sig != self.view_sig {
            self.view_sig = sig;
            self.view_version = self.view_version.wrapping_add(1);
        }
        if self.ensure_target() {
            let (cw, ch) = self.client_dip();
            let vp = self.viewport_rect(cw, ch, self.is_pending());
            self.ensure_chat_layout(vp.right - vp.left);
        }
        self.clamp_scroll();
        self.update_live_timer();
        let _ = InvalidateRect(self.hwnd, None, false);
    }

    unsafe fn ensure_surface(&mut self, w: i32, h: i32) -> bool {
        if self.surface_size == (w, h) && !self.mem_dc.is_invalid() {
            return true;
        }
        self.free_surface();
        let mem_dc = CreateCompatibleDC(HDC::default());
        if mem_dc.is_invalid() {
            return false;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(mem_dc, &info, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0) else {
            let _ = DeleteDC(mem_dc);
            return false;
        };
        SelectObject(mem_dc, dib);
        self.mem_dc = mem_dc;
        self.dib = dib;
        self.surface_size = (w, h);
        true
    }

    unsafe fn free_surface(&mut self) {
        if !self.mem_dc.is_invalid() {
            let _ = DeleteDC(self.mem_dc);
            self.mem_dc = HDC::default();
        }
        if !self.dib.is_invalid() {
            let _ = DeleteObject(self.dib);
            self.dib = HBITMAP::default();
        }
        self.surface_size = (0, 0);
    }

    unsafe fn draw_scene(&mut self, pw: i32, ph: i32) -> bool {
        if !self.ensure_surface(pw, ph) || !self.ensure_target() {
            return false;
        }
        let s = self.scale();
        let (cw, ch) = (pw as f32 / s, ph as f32 / s);
        let is_pending = self.is_pending();
        let vp = self.viewport_rect(cw, ch, is_pending);
        self.ensure_chat_layout(vp.right - vp.left);
        self.clamp_scroll();
        let anim_on = animations_enabled();
        let t_anim = self.anim_t0.elapsed().as_secs_f32();

        let (rt, brush) = {
            let Some(res) = self.res.as_ref() else { return false };
            (res.rt.clone(), res.brush.clone())
        };
        if rt.BindDC(self.mem_dc, &RECT { left: 0, top: 0, right: pw, bottom: ph }).is_err() {
            return false;
        }

        let px = 1.0 / s;
        let pal = self.pal;

        rt.BeginDraw();
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        // Fond adapté au thème et à la transparence de la barre des tâches Windows.
        rt.Clear(Some(&pal.bg));

        // En-tête épuré : pieuvre, nom du projet, Fermer.
        let close_r = self.close_rect(cw);
        if let Some(agent) = &self.agent {
            let eff_state = if is_pending { State::Work } else { agent.state };

            // Avatar pieuvre.
            let ox = PAD_X;
            let oy = (HEADER_H - OCTO_H) / 2.0;
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            for (ry, row) in octo::rows(self.look.0, eff_state, false).iter().enumerate() {
                for (cx, &ch_b) in row.iter().enumerate() {
                    if let Some((r, g, b)) = octo::color(ch_b, self.look.1) {
                        brush.SetColor(&rgba(r, g, b, 1.0));
                        let x = ox + cx as f32 * OCTO_PX;
                        let y = oy + ry as f32 * OCTO_PX;
                        rt.FillRectangle(&rect(x, y, x + OCTO_PX, y + OCTO_PX), &brush);
                    }
                }
            }
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            let tx = ox + OCTO_W + 11.0;
            let max_title_w = (close_r.left - 12.0 - tx).max(40.0);
            if let Ok(tl) = self.dw.CreateTextLayout(&wide(&self.title), &self.fmt_title, max_title_w, HEADER_H) {
                brush.SetColor(&pal.title);
                rt.DrawTextLayout(pt(tx, 0.0), &tl, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            }
        }

        // Bouton Fermer (×).
        if self.hover == HoverTarget::Close {
            brush.SetColor(&pal.hover_bg);
            rt.FillRoundedRectangle(&rounded(close_r, 6.0), &brush);
        }
        brush.SetColor(&if self.hover == HoverTarget::Close { pal.title } else { pal.secondary });
        let cx_x = (close_r.left + close_r.right) / 2.0;
        let cy_x = (close_r.top + close_r.bottom) / 2.0;
        let d = 4.4;
        rt.DrawLine(pt(cx_x - d, cy_x - d), pt(cx_x + d, cy_x + d), &brush, 1.25, None);
        rt.DrawLine(pt(cx_x + d, cy_x - d), pt(cx_x - d, cy_x + d), &brush, 1.25, None);

        // Corps Markdown : clippé + fondu d'opacité doux en haut/bas (directement
        // dans le verre Acrylique, sans bande opaque parasite).
        let clip_r = rect(vp.left - 4.0, vp.top, vp.right + 4.0, vp.bottom);
        let view_h = (vp.bottom - vp.top).max(1.0);
        let max_scroll = (self.content_h - view_h).max(0.0);
        let fade_top = self.scroll_y > 0.5;
        let fade_bot = self.scroll_y < max_scroll - 0.5;
        let mut pushed_layer = false;
        if fade_top || fade_bot {
            let top_p = (FADE_H / view_h).clamp(0.01, 0.45);
            let bot_p = (1.0 - FADE_H / view_h).clamp(0.55, 0.99);
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: rgba(0, 0, 0, if fade_top { 0.0 } else { 1.0 }) },
                D2D1_GRADIENT_STOP { position: top_p, color: rgba(0, 0, 0, 1.0) },
                D2D1_GRADIENT_STOP { position: bot_p, color: rgba(0, 0, 0, 1.0) },
                D2D1_GRADIENT_STOP { position: 1.0, color: rgba(0, 0, 0, if fade_bot { 0.0 } else { 1.0 }) },
            ];
            if let Ok(sc) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: pt(0.0, vp.top),
                    endPoint: pt(0.0, vp.bottom),
                };
                if let Ok(gb) = rt.CreateLinearGradientBrush(&props, None, &sc) {
                    let mask: ID2D1Brush = gb.into();
                    let params = D2D1_LAYER_PARAMETERS {
                        contentBounds: clip_r,
                        geometricMask: std::mem::ManuallyDrop::new(None),
                        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                        maskTransform: identity_matrix(),
                        opacity: 1.0,
                        opacityBrush: std::mem::ManuallyDrop::new(Some(mask)),
                        layerOptions: D2D1_LAYER_OPTIONS_NONE,
                    };
                    rt.PushLayer(&params, None);
                    // Drop manuel des champs ManuallyDrop après PushLayer.
                    let _ = std::mem::ManuallyDrop::into_inner(params.opacityBrush);
                    pushed_layer = true;
                }
            }
        }
        if !pushed_layer {
            rt.PushAxisAlignedClip(&clip_r, D2D1_ANTIALIAS_MODE_ALIASED);
        }
        let base_y = vp.top - self.scroll_y;
        for blk in &self.rendered {
            let by = base_y + blk.y;
            if by + blk.h < vp.top - 8.0 || by > vp.bottom + 8.0 {
                continue;
            }
            match &blk.kind {
                RenderedKind::Heading { layout, code_rects } => {
                    for cr in code_rects {
                        let rr = rounded(rect(vp.left + cr.left, by + cr.top, vp.left + cr.right, by + cr.bottom), 4.0);
                        brush.SetColor(&pal.code_inline_bg);
                        rt.FillRoundedRectangle(&rr, &brush);
                        brush.SetColor(&pal.code_inline_border);
                        rt.DrawRoundedRectangle(&rr, &brush, px, None);
                    }
                    brush.SetColor(&pal.title);
                    rt.DrawTextLayout(pt(vp.left, by), layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
                RenderedKind::Paragraph { layout, code_rects } => {
                    for cr in code_rects {
                        let rr = rounded(rect(vp.left + cr.left, by + cr.top, vp.left + cr.right, by + cr.bottom), 4.0);
                        brush.SetColor(&pal.code_inline_bg);
                        rt.FillRoundedRectangle(&rr, &brush);
                        brush.SetColor(&pal.code_inline_border);
                        rt.DrawRoundedRectangle(&rr, &brush, px, None);
                    }
                    brush.SetColor(&pal.body);
                    rt.DrawTextLayout(pt(vp.left, by), layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
                RenderedKind::ListItem { marker, indent_x, text_x, layout, code_rects } => {
                    let tx = vp.left + text_x;
                    brush.SetColor(&pal.muted);
                    if marker == "•" {
                        rt.FillEllipse(
                            &D2D1_ELLIPSE { point: pt(vp.left + indent_x + 5.0, by + 9.0), radiusX: 2.0, radiusY: 2.0 },
                            &brush,
                        );
                    } else {
                        rt.DrawText(
                            &wide(marker),
                            &self.fmt_body,
                            &rect(vp.left + indent_x, by, tx - 3.0, by + 20.0),
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                    for cr in code_rects {
                        let rr = rounded(rect(tx + cr.left, by + cr.top, tx + cr.right, by + cr.bottom), 4.0);
                        brush.SetColor(&pal.code_inline_bg);
                        rt.FillRoundedRectangle(&rr, &brush);
                        brush.SetColor(&pal.code_inline_border);
                        rt.DrawRoundedRectangle(&rr, &brush, px, None);
                    }
                    brush.SetColor(&pal.body);
                    rt.DrawTextLayout(pt(tx, by), layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
                RenderedKind::Quote { layout, code_rects } => {
                    brush.SetColor(&pal.quote_bar);
                    rt.FillRoundedRectangle(&rounded(rect(vp.left + 1.0, by + 1.0, vp.left + 3.0, by + blk.h - 3.0), 1.0), &brush);
                    let tx = vp.left + 13.0;
                    for cr in code_rects {
                        let rr = rounded(rect(tx + cr.left, by + 2.0 + cr.top, tx + cr.right, by + 2.0 + cr.bottom), 4.0);
                        brush.SetColor(&pal.code_inline_bg);
                        rt.FillRoundedRectangle(&rr, &brush);
                        brush.SetColor(&pal.code_inline_border);
                        rt.DrawRoundedRectangle(&rr, &brush, px, None);
                    }
                    brush.SetColor(&pal.secondary);
                    rt.DrawTextLayout(pt(tx, by + 2.0), layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
                RenderedKind::CodeBlock { lang, layout, box_h } => {
                    let box_r = rect(vp.left, by, vp.right, by + box_h);
                    brush.SetColor(&pal.code_box_bg);
                    rt.FillRoundedRectangle(&rounded(box_r, 8.0), &brush);
                    if !lang.is_empty() {
                        rt.PushAxisAlignedClip(&rect(box_r.left, box_r.top, box_r.right, box_r.top + 25.0), D2D1_ANTIALIAS_MODE_ALIASED);
                        brush.SetColor(&pal.code_header_bg);
                        rt.FillRoundedRectangle(&rounded(box_r, 8.0), &brush);
                        rt.PopAxisAlignedClip();
                        let sep_y = snap(box_r.top + 25.0, s);
                        brush.SetColor(&pal.rule);
                        rt.FillRectangle(&rect(box_r.left + 1.0, sep_y, box_r.right - 1.0, sep_y + px), &brush);
                        brush.SetColor(&pal.muted);
                        rt.DrawText(
                            &wide(lang),
                            &self.fmt_lang,
                            &rect(box_r.left + 12.0, box_r.top, box_r.right - 12.0, box_r.top + 25.0),
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                    brush.SetColor(&pal.code_box_border);
                    rt.DrawRoundedRectangle(
                        &rounded(rect(box_r.left + px / 2.0, box_r.top + px / 2.0, box_r.right - px / 2.0, box_r.bottom - px / 2.0), 7.5),
                        &brush,
                        px,
                        None,
                    );
                    let top_pad = if lang.is_empty() { 13.0 } else { 37.0 };
                    brush.SetColor(&pal.code_fg);
                    rt.DrawTextLayout(pt(box_r.left + 14.0, box_r.top + top_pad), layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
                RenderedKind::Table { layout, box_h } => {
                    let box_r = rect(vp.left, by, vp.right, by + box_h);
                    brush.SetColor(&pal.code_box_bg);
                    rt.FillRoundedRectangle(&rounded(box_r, 8.0), &brush);
                    brush.SetColor(&pal.code_box_border);
                    rt.DrawRoundedRectangle(
                        &rounded(rect(box_r.left + px / 2.0, box_r.top + px / 2.0, box_r.right - px / 2.0, box_r.bottom - px / 2.0), 7.5),
                        &brush,
                        px,
                        None,
                    );
                    rt.PushAxisAlignedClip(&rect(box_r.left + 2.0, box_r.top + 2.0, box_r.right - 2.0, box_r.bottom - 2.0), D2D1_ANTIALIAS_MODE_ALIASED);
                    brush.SetColor(&pal.body);
                    rt.DrawTextLayout(pt(box_r.left + 12.0, box_r.top + 10.0), layout, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
                    rt.PopAxisAlignedClip();
                }
                RenderedKind::Rule => {
                    let ry = snap(by + 5.0, s);
                    brush.SetColor(&pal.rule);
                    rt.FillRectangle(&rect(vp.left, ry, vp.right, ry + px), &brush);
                }
                RenderedKind::User { layout } => {
                    brush.SetColor(&pal.user_rule);
                    let top = snap(by, s);
                    let bot = snap(by + blk.h, s) - px;
                    rt.FillRectangle(&rect(vp.left, top, vp.right, top + px), &brush);
                    rt.FillRectangle(&rect(vp.left, bot, vp.right, bot + px), &brush);
                    // Chevron `>` comme dans le champ de saisie.
                    let cx = vp.left + 5.0;
                    let cy = by + USER_PAD_Y + 9.0;
                    brush.SetColor(&rgba(0xD9, 0x77, 0x57, 1.0));
                    rt.DrawLine(pt(cx - 2.5, cy - 4.0), pt(cx + 2.0, cy), &brush, 1.5, None);
                    rt.DrawLine(pt(cx + 2.0, cy), pt(cx - 2.5, cy + 4.0), &brush, 1.5, None);
                    brush.SetColor(&pal.title);
                    rt.DrawTextLayout(pt(vp.left + USER_TEXT_X, by + USER_PAD_Y), layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
                RenderedKind::Thinking { layout } => {
                    brush.SetColor(&pal.muted);
                    rt.DrawText(
                        &wide("✻ Réflexion"),
                        &self.fmt_tool,
                        &rect(vp.left, by + 2.0, vp.right, by + THINK_HEAD_H),
                        &brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    brush.SetColor(&pal.rule);
                    rt.FillRoundedRectangle(
                        &rounded(rect(vp.left + 1.0, by + THINK_HEAD_H + 1.0, vp.left + 3.0, by + blk.h - 1.0), 1.0),
                        &brush,
                    );
                    brush.SetColor(&pal.muted);
                    rt.DrawTextLayout(pt(vp.left + 13.0, by + THINK_HEAD_H), layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
                RenderedKind::Tool { layout, status } => {
                    let (r, g, b) = match status {
                        ToolStatus::Running => (0xD9, 0x77, 0x57),
                        ToolStatus::Ok => (0x3D, 0xBE, 0x7A),
                        ToolStatus::Error => (0xE5, 0x48, 0x4D),
                    };
                    let a = if *status == ToolStatus::Running && anim_on {
                        0.35 + 0.65 * (0.5 + 0.5 * (t_anim * 5.0).sin())
                    } else {
                        1.0
                    };
                    brush.SetColor(&rgba(r, g, b, a));
                    rt.FillEllipse(
                        &D2D1_ELLIPSE { point: pt(vp.left + 4.0, by + TOOL_H / 2.0), radiusX: 3.0, radiusY: 3.0 },
                        &brush,
                    );
                    brush.SetColor(&pal.secondary);
                    rt.DrawTextLayout(pt(vp.left + 16.0, by + 2.0), layout, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
                }
                RenderedKind::Error { layout } => {
                    brush.SetColor(&pal.error_fg);
                    rt.DrawTextLayout(pt(vp.left, by), layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
            }
        }

        // Indicateur en direct : « Claude réfléchit… », outil en cours, ou attente.
        if self.live != Live::None {
            let ly = base_y + self.live_y;
            if ly < vp.bottom + 8.0 && ly + LIVE_H > vp.top - 8.0 {
                let label_r = rect(vp.left + 20.0, ly + (LIVE_H - 15.0) / 2.0, vp.right, ly + LIVE_H);
                match &self.live {
                    Live::Waiting(detail) => {
                        brush.SetColor(&rgba(0xF5, 0xA5, 0x24, 1.0));
                        let cy = ly + LIVE_H / 2.0;
                        rt.FillRoundedRectangle(&rounded(rect(vp.left + 2.0, cy - 5.0, vp.left + 5.0, cy + 5.0), 1.0), &brush);
                        rt.FillRoundedRectangle(&rounded(rect(vp.left + 8.0, cy - 5.0, vp.left + 11.0, cy + 5.0), 1.0), &brush);
                        let label = if detail.trim().is_empty() {
                            "En attente de ta réponse".to_string()
                        } else {
                            format!("En attente · {}", detail.trim())
                        };
                        brush.SetColor(&pal.secondary);
                        rt.DrawText(&wide(&label), &self.fmt_tool, &label_r, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                    }
                    live => {
                        const FRAMES: [&str; 10] = ["·", "✢", "✳", "✶", "✻", "✽", "✻", "✶", "✳", "✢"];
                        let frame = if anim_on { FRAMES[((t_anim * 9.0) as usize) % FRAMES.len()] } else { "✻" };
                        brush.SetColor(&rgba(0xD9, 0x77, 0x57, 1.0));
                        rt.DrawText(
                            &wide(frame),
                            &self.fmt_title,
                            &rect(vp.left, ly, vp.left + 18.0, ly + LIVE_H),
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                        let mut label = match live {
                            Live::Tool(name) => format!("Exécute {name}…"),
                            _ => "Claude réfléchit…".to_string(),
                        };
                        if let Some(agent) = &self.agent {
                            if agent.state == State::Work && agent.since > 0 {
                                let secs = unix_now().saturating_sub(agent.since);
                                label.push_str(&format!("  ({})", format_elapsed(secs)));
                            }
                        }
                        let mut c = pal.secondary;
                        if anim_on {
                            c.a *= 0.7 + 0.3 * (0.5 + 0.5 * (t_anim * 3.0).sin());
                        }
                        brush.SetColor(&c);
                        rt.DrawText(&wide(&label), &self.fmt_tool, &label_r, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                    }
                }
            }
        }
        // Carte « Claude demande l'autorisation » avec Autoriser / Refuser.
        if let Some(req) = self.perm.clone() {
            let top = base_y + self.perm_y;
            let card = rect(vp.left, top, vp.right, top + PERM_H);
            brush.SetColor(&pal.code_box_bg);
            rt.FillRoundedRectangle(&rounded(card, 9.0), &brush);
            brush.SetColor(&pal.composer_focus);
            rt.DrawRoundedRectangle(
                &rounded(rect(card.left + px / 2.0, card.top + px / 2.0, card.right - px / 2.0, card.bottom - px / 2.0), 8.5),
                &brush,
                px,
                None,
            );
            brush.SetColor(&pal.title);
            rt.DrawText(
                &wide(&format!("Claude demande l'autorisation d'utiliser {}", req.tool)),
                &self.fmt_tool,
                &rect(card.left + 14.0, top + 11.0, card.right - 14.0, top + 28.0),
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            brush.SetColor(&pal.code_inline_fg);
            rt.DrawText(
                &wide(&req.detail.replace(['\r', '\n'], " ")),
                &self.fmt_tool,
                &rect(card.left + 14.0, top + 31.0, card.right - 14.0, top + 47.0),
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            let by0 = top + PERM_H - 36.0;
            let allow = rect(card.right - 12.0 - 96.0, by0, card.right - 12.0, by0 + 26.0);
            let deny = rect(allow.left - 8.0 - 84.0, by0, allow.left - 8.0, by0 + 26.0);
            self.perm_allow = allow;
            self.perm_deny = deny;
            brush.SetColor(&if self.hover == HoverTarget::Allow { rgba(0xE2, 0x88, 0x68, 1.0) } else { rgba(0xD9, 0x77, 0x57, 1.0) });
            rt.FillRoundedRectangle(&rounded(allow, 7.0), &brush);
            brush.SetColor(&if self.hover == HoverTarget::Deny { pal.hover_bg } else { pal.composer_bg });
            rt.FillRoundedRectangle(&rounded(deny, 7.0), &brush);
            brush.SetColor(&pal.composer_border);
            rt.DrawRoundedRectangle(&rounded(deny, 7.0), &brush, px, None);
            for (r, label, color) in [(allow, "Autoriser", pal.send_arrow), (deny, "Refuser", pal.title)] {
                if let Ok(tl) = self.dw.CreateTextLayout(&wide(label), &self.fmt_tool, r.right - r.left, r.bottom - r.top) {
                    let _ = tl.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                    let _ = tl.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                    brush.SetColor(&color);
                    rt.DrawTextLayout(pt(r.left, r.top), &tl, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
            }
        }

        if pushed_layer {
            rt.PopLayer();
        } else {
            rt.PopAxisAlignedClip();
        }

        // Scrollbar fine.
        if let Some(thumb) = self.thumb_rect(cw, ch, is_pending) {
            let alpha = if self.dragging_thumb {
                0.44
            } else if self.hover == HoverTarget::Thumb {
                0.34
            } else {
                0.18
            };
            let (sr, sg, sb) = pal.scroll_rgba;
            brush.SetColor(&rgba(sr, sg, sb, alpha));
            let r = (thumb.right - thumb.left) / 2.0;
            rt.FillRoundedRectangle(&rounded(thumb, r), &brush);
        }

        if !self.owned {
            // Lecture seule : la session est ouverte dans une autre fenêtre.
            let waiting = self.agent.as_ref().is_some_and(|a| a.state == State::Wait);
            let link = self.host_window() != 0;
            let note = match (waiting, link) {
                (true, true) => "Claude attend ta réponse · Répondre dans sa fenêtre ↗",
                (true, false) => "Claude attend ta réponse : réponds dans la fenêtre de la session",
                (false, true) => "Lecture seule · Ouvrir la fenêtre de la session ↗",
                (false, false) => "Lecture seule : cette session est ouverte dans une autre fenêtre",
            };
            let fr = rect(PAD_X, ch - READONLY_FOOTER_H, cw - PAD_X, ch - 8.0);
            let sep_y = snap(fr.top, s);
            brush.SetColor(&pal.rule);
            rt.FillRectangle(&rect(PAD_X, sep_y, cw - PAD_X, sep_y + px), &brush);
            if let Ok(tl) = self.dw.CreateTextLayout(&wide(note), &self.fmt_tool, fr.right - fr.left, fr.bottom - fr.top) {
                let _ = tl.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = tl.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let hovered = self.hover == HoverTarget::Footer;
                if hovered {
                    let _ = tl.SetUnderline(true, DWRITE_TEXT_RANGE { startPosition: 0, length: note.encode_utf16().count() as u32 });
                }
                brush.SetColor(&match (waiting, hovered) {
                    (true, false) => rgba(0xF5, 0xA5, 0x24, 1.0),
                    (true, true) => rgba(0xFF, 0xC0, 0x55, 1.0),
                    (false, false) => pal.muted,
                    (false, true) => pal.title,
                });
                rt.DrawTextLayout(pt(fr.left, fr.top), &tl, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        } else {
        // Composer arrondi.
        let comp = self.composer_rect(cw, ch);
        brush.SetColor(&pal.composer_bg);
        rt.FillRoundedRectangle(&rounded(comp, 10.0), &brush);
        brush.SetColor(&if self.input_focused { pal.composer_focus } else { pal.composer_border });
        rt.DrawRoundedRectangle(
            &rounded(rect(comp.left + px / 2.0, comp.top + px / 2.0, comp.right - px / 2.0, comp.bottom - px / 2.0), 9.5),
            &brush,
            px,
            None,
        );

        // Chevron `>` dessiné en vectoriel Direct2D.
        let ch_x = comp.left + 15.0;
        let ch_y = (comp.top + comp.bottom) / 2.0;
        brush.SetColor(&if self.input_focused {
            rgba(0xD9, 0x77, 0x57, 1.0)
        } else {
            rgba(0xC2, 0x70, 0x55, 1.0)
        });
        rt.DrawLine(pt(ch_x - 2.5, ch_y - 4.5), pt(ch_x + 2.5, ch_y), &brush, 1.5, None);
        rt.DrawLine(pt(ch_x + 2.5, ch_y), pt(ch_x - 2.5, ch_y + 4.5), &brush, 1.5, None);

        // Bouton Envoyer carré arrondi avec flèche `↑`.
        let send = self.send_rect(cw, ch);
        let send_bg = if is_pending {
            let mut c = pal.send_disabled_bg;
            if self.hover == HoverTarget::Send {
                c.a = (c.a * 1.8).min(1.0);
            }
            c
        } else if self.send_pressed {
            rgba(0xC6, 0x65, 0x45, 1.0)
        } else if self.hover == HoverTarget::Send {
            rgba(0xE2, 0x88, 0x68, 1.0)
        } else {
            rgba(0xD9, 0x77, 0x57, 1.0)
        };
        brush.SetColor(&send_bg);
        rt.FillRoundedRectangle(&rounded(send, 7.0), &brush);

        let sx = (send.left + send.right) / 2.0;
        let sy = (send.top + send.bottom) / 2.0;
        if is_pending {
            // Bouton Arrêter : carré plein (Échap fait la même chose).
            brush.SetColor(&if self.hover == HoverTarget::Send { pal.title } else { pal.secondary });
            rt.FillRoundedRectangle(&rounded(rect(sx - 4.5, sy - 4.5, sx + 4.5, sy + 4.5), 1.5), &brush);
        } else {
            brush.SetColor(&pal.send_arrow);
            rt.DrawLine(pt(sx, sy + 5.0), pt(sx, sy - 5.0), &brush, 1.8, None);
            rt.DrawLine(pt(sx - 4.2, sy - 0.8), pt(sx, sy - 5.0), &brush, 1.8, None);
            rt.DrawLine(pt(sx + 4.2, sy - 0.8), pt(sx, sy - 5.0), &brush, 1.8, None);
        }

        }

        if let Err(e) = rt.EndDraw(None, None) {
            if e.code() == D2DERR_RECREATE_TARGET {
                self.res = None;
                self.invalidate_layout();
            }
            return false;
        }
        true
    }

    unsafe fn render(&mut self, hdc: HDC) {
        let mut rc = RECT::default();
        if GetClientRect(self.hwnd, &mut rc).is_err() {
            return;
        }
        let (pw, ph) = (rc.right.max(1), rc.bottom.max(1));
        if self.draw_scene(pw, ph) {
            let _ = BitBlt(hdc, 0, 0, pw, ph, self.mem_dc, 0, 0, SRCCOPY);
        }
    }

    fn compute_target_rect(&self, anchor_x: i32, bar_top: i32) -> (i32, i32, i32, i32) {
        let s = self.scale();
        let w = dip_px(POPUP_W, s);
        let h = dip_px(POPUP_H, s);
        let gap = dip_px(POPUP_GAP, s);
        let margin = dip_px(SCREEN_MARGIN, s);

        let mut x = anchor_x - w / 2;
        let mut y = bar_top - gap - h;

        let monitor = unsafe { MonitorFromPoint(POINT { x: anchor_x, y: bar_top }, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut mi) }.as_bool() {
            let work = mi.rcWork;
            x = x.clamp(work.left + margin, (work.right - margin - w).max(work.left + margin));
            y = y.clamp(work.top + margin, (work.bottom - margin - h).max(work.top + margin));
        }
        (x, y, w, h)
    }

    unsafe fn open_for(&mut self, agent: Agent, anchor_x: i32, bar_top: i32, dpi: u32) -> (HWND, HWND, i32, i32, i32, i32, bool) {
        let was_visible = IsWindowVisible(self.hwnd).as_bool() && self.anim_mode != AnimMode::Hide;
        let same_agent = self.agent.as_ref().is_some_and(|a| a.id == agent.id);
        let cur_theme = TaskbarTheme::current();
        if cur_theme != self.theme {
            self.apply_theme(cur_theme);
        }
        if !same_agent {
            self.save_current_draft();
            self.chat = ChatLog::new();
            self.invalidate_layout();
            self.scroll_y = 0.0;
            self.composer_h = COMPOSER_MIN_H;
            let draft = self.drafts.get(&agent.id).cloned().unwrap_or_default();
            set_window_text(self.input_edit, &draft);
            self.sync_composer_height();
        }
        self.set_dpi(dpi);
        let s = crate::settings::load();
        self.look = s.look(&agent.project);
        self.title = if agent.id.contains('/') {
            // Sous-agent Claude (id « session/agent-… ») : son type, puis le projet.
            format!("{} · {}", agent.detail, s.display_name(&agent.project))
        } else {
            s.display_name(&agent.project).to_string()
        };
        self.agent = Some(agent);
        self.stick_bottom = true;
        let (x, y, w, h) = self.compute_target_rect(anchor_x, bar_top);
        self.anim_x = x;
        self.anim_base_y = y;

        let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
        self.layout_children();
        self.refresh_data();

        let animate = !was_visible && animations_enabled();
        let start_y = if animate {
            let slide = dip_px(SHOW_SLIDE_DIP, self.scale());
            self.anim_start_y = y + slide;
            self.anim_target_y = y;
            self.anim_start = Instant::now();
            self.anim_mode = AnimMode::Show;
            self.anim_start_y
        } else {
            let _ = KillTimer(self.hwnd, TIMER_ANIM);
            self.anim_mode = AnimMode::None;
            y
        };
        (self.hwnd, self.input_edit, x, start_y, w, h, animate)
    }

    unsafe fn hide(&mut self) {
        if !IsWindowVisible(self.hwnd).as_bool() || self.anim_mode == AnimMode::Hide {
            return;
        }
        self.save_current_draft();
        self.hover = HoverTarget::None;
        self.send_pressed = false;
        self.dragging_thumb = false;
        let _ = KillTimer(self.hwnd, TIMER_LIVE);
        self.live_timer = false;

        if !animations_enabled() {
            let _ = KillTimer(self.hwnd, TIMER_ANIM);
            self.anim_mode = AnimMode::None;
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            return;
        }
        let mut wr = RECT::default();
        let _ = GetWindowRect(self.hwnd, &mut wr);
        self.anim_x = wr.left;
        self.anim_start_y = wr.top;
        self.anim_target_y = self.anim_base_y + dip_px(HIDE_SLIDE_DIP, self.scale());
        self.anim_start = Instant::now();
        self.anim_mode = AnimMode::Hide;
        SetTimer(self.hwnd, TIMER_ANIM, ANIM_TICK_MS, None);
    }

    unsafe fn tick_anim(&mut self) -> Option<HWND> {
        let elapsed = self.anim_start.elapsed().as_secs_f32() * 1000.0;
        match self.anim_mode {
            AnimMode::Show => {
                let t = (elapsed / SHOW_MS).clamp(0.0, 1.0);
                let ease = 1.0 - (1.0 - t).powi(3);
                let y = self.anim_start_y as f32 + (self.anim_target_y - self.anim_start_y) as f32 * ease;
                let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, self.anim_x, y.round() as i32, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                if t >= 1.0 {
                    let _ = KillTimer(self.hwnd, TIMER_ANIM);
                    self.anim_mode = AnimMode::None;
                    return Some(self.input_edit);
                }
            }
            AnimMode::Hide => {
                let t = (elapsed / HIDE_MS).clamp(0.0, 1.0);
                let ease = t * t;
                let y = self.anim_start_y as f32 + (self.anim_target_y - self.anim_start_y) as f32 * ease;
                let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, self.anim_x, y.round() as i32, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                if t >= 1.0 {
                    let _ = KillTimer(self.hwnd, TIMER_ANIM);
                    self.anim_mode = AnimMode::None;
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
            }
            AnimMode::None => {
                let _ = KillTimer(self.hwnd, TIMER_ANIM);
            }
        }
        None
    }

    unsafe fn submit_prompt(&mut self) {
        let Some(agent) = self.agent.clone() else { return };
        if self.pending.contains(&agent.id) {
            return;
        }
        let raw = get_window_text(self.input_edit);
        let prompt = raw.trim().to_string();
        if prompt.is_empty() {
            return;
        }

        if !self.owned {
            return;
        }
        let new_session = agent.transcript_path.is_empty() && transcript::find_transcript(&agent).is_none();
        let child = match spawn_claude_prompt(&agent.id, &agent.cwd, new_session) {
            Ok(c) => c,
            Err(e) => {
                self.prompt_errors.insert(agent.id.clone(), e);
                self.stick_bottom = true;
                self.refresh_data();
                return;
            }
        };
        self.running.insert(agent.id.clone(), child.id());
        self.pending.insert(agent.id.clone());
        let seen_before = self.user_count(&prompt);
        self.pending_prompts.insert(agent.id.clone(), (prompt.clone(), seen_before));
        self.prompt_errors.remove(&agent.id);
        self.stick_bottom = true;
        self.drafts.remove(&agent.id);
        set_window_text(self.input_edit, "");
        self.sync_composer_height();
        self.refresh_data();

        let hwnd_raw = self.hwnd.0 as usize;
        let session_id = agent.id.clone();
        std::thread::spawn(move || {
            let result = finish_claude_prompt(child, &prompt);
            let boxed = Box::new(PromptResult { session_id, result });
            let ptr = Box::into_raw(boxed);
            let target = HWND(hwnd_raw as *mut c_void);
            if PostMessageW(target, WM_APP_PROMPT_DONE, WPARAM(0), LPARAM(ptr as isize)).is_err() {
                drop(Box::from_raw(ptr));
            }
        });
    }

    /// Arrête le `claude -p` en cours pour l'agent affiché (et ses sous-processus).
    unsafe fn stop_prompt(&mut self) {
        let Some(id) = self.agent.as_ref().map(|a| a.id.clone()) else { return };
        let Some(&pid) = self.running.get(&id) else { return };
        if !self.cancelled.insert(id.clone()) {
            return;
        }
        owned::clear_requests(&id);
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        let _ = InvalidateRect(self.hwnd, None, false);
    }

    /// Échap : arrête le prompt en cours s'il y en a un, sinon ferme la popup.
    unsafe fn escape(&mut self) {
        if self.is_pending() {
            self.stop_prompt();
        } else {
            self.hide();
        }
    }

    /// Réponse à la demande d'autorisation affichée.
    unsafe fn answer_perm(&mut self, allow: bool) {
        if let Some(req) = self.perm.take() {
            owned::answer(&req, allow);
            self.answered.insert(req.id);
            self.stick_bottom = true;
            self.refresh_data();
        }
    }

    /// Fenêtre de la session affichée, si on la connaît et qu'elle existe encore.
    fn host_window(&self) -> u64 {
        self.agent.as_ref().map(|a| a.window).filter(|&w| crate::host::is_alive(w)).unwrap_or(0)
    }

    fn hit_test(&self, x: f32, y: f32) -> HoverTarget {
        let (cw, ch) = self.client_dip();
        let vp = self.viewport_rect(cw, ch, false);
        let in_view = y >= vp.top && y <= vp.bottom;
        if pt_in(self.close_rect(cw), x, y) {
            HoverTarget::Close
        } else if self.perm.is_some() && in_view && pt_in(self.perm_allow, x, y) {
            HoverTarget::Allow
        } else if self.perm.is_some() && in_view && pt_in(self.perm_deny, x, y) {
            HoverTarget::Deny
        } else if self.owned && pt_in(self.send_rect(cw, ch), x, y) {
            HoverTarget::Send
        } else if !self.owned && y >= ch - READONLY_FOOTER_H && self.host_window() != 0 {
            HoverTarget::Footer
        } else if self
            .thumb_rect(cw, ch, self.is_pending())
            .is_some_and(|t| pt_in(rect(t.left - 4.0, t.top, t.right + 4.0, t.bottom), x, y))
        {
            HoverTarget::Thumb
        } else {
            HoverTarget::None
        }
    }
}

unsafe fn call_orig(orig: isize, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let proc: WNDPROC = std::mem::transmute(orig);
    CallWindowProcW(proc, hwnd, msg, wparam, lparam)
}

/// Peint le champ `EDIT` via un tampon 32 bits en forçant `alpha = 255` sur
/// chaque pixel, afin que le texte reste parfaitement net et opaque même
/// lorsque DWM étend l'Acrylique sur toute la fenêtre.
unsafe fn paint_input_opaque(hwnd: HWND, dst_dc: HDC, orig: isize) {
    let mut rc = RECT::default();
    if GetClientRect(hwnd, &mut rc).is_err() {
        return;
    }
    let (w, h) = (rc.right.max(1), rc.bottom.max(1));
    let mem_dc = CreateCompatibleDC(dst_dc);
    if mem_dc.is_invalid() {
        return;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let Ok(dib) = CreateDIBSection(mem_dc, &info, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0) else {
        let _ = DeleteDC(mem_dc);
        return;
    };
    let old_bmp = SelectObject(mem_dc, dib);

    let br = input_brush();
    if !br.is_invalid() {
        FillRect(mem_dc, &rc, br);
    }
    let proc: WNDPROC = std::mem::transmute(orig);
    CallWindowProcW(proc, hwnd, WM_PRINTCLIENT, WPARAM(mem_dc.0 as usize), LPARAM(0x04 | 0x08));

    if GetWindowTextLengthW(hwnd) == 0 {
        let font = input_font();
        let old_f = SelectObject(mem_dc, font);
        SetBkMode(mem_dc, TRANSPARENT);
        SetTextColor(mem_dc, COLORREF(INPUT_PLACEHOLDER.with(Cell::get)));
        let mut trc = RECT::default();
        CallWindowProcW(proc, hwnd, EM_GETRECT, WPARAM(0), LPARAM(&mut trc as *mut RECT as isize));
        if trc.right <= trc.left {
            trc = rc;
        }
        let mut txt = wide("Répondre à l'agent…");
        DrawTextW(mem_dc, &mut txt, &mut trc, DT_LEFT | DT_TOP | DT_SINGLELINE);
        SelectObject(mem_dc, old_f);
    }

    if !bits.is_null() {
        let slice = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        for px in slice.chunks_exact_mut(4) {
            px[3] = 255;
        }
    }

    let _ = HideCaret(hwnd);
    let _ = BitBlt(dst_dc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
    let _ = ShowCaret(hwnd);

    SelectObject(mem_dc, old_bmp);
    let _ = DeleteObject(dib);
    let _ = DeleteDC(mem_dc);
}

extern "system" fn input_subclass(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let orig = ORIG_INPUT_PROC.with(Cell::get);
        match msg {
            WM_ERASEBKGND => {
                let hdc = HDC(wparam.0 as *mut c_void);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let br = input_brush();
                if !br.is_invalid() {
                    FillRect(hdc, &rc, br);
                }
                return LRESULT(1);
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                paint_input_opaque(hwnd, hdc, orig);
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_KEYDOWN => {
                if wparam.0 == VK_RETURN.0 as usize && GetKeyState(VK_SHIFT.0 as i32) >= 0 {
                    with_popup(|p| p.submit_prompt());
                    return LRESULT(0);
                }
                if wparam.0 == VK_ESCAPE.0 as usize {
                    with_popup(|p| p.escape());
                    return LRESULT(0);
                }
                if wparam.0 == b'A' as usize && GetKeyState(VK_CONTROL.0 as i32) < 0 {
                    SendMessageW(hwnd, EM_SETSEL, WPARAM(0), LPARAM(-1));
                    return LRESULT(0);
                }
            }
            WM_CHAR => {
                if (wparam.0 == b'\r' as usize || wparam.0 == b'\n' as usize)
                    && GetKeyState(VK_SHIFT.0 as i32) >= 0
                {
                    return LRESULT(0);
                }
                if wparam.0 == 0x1B || (wparam.0 == 0x01 && GetKeyState(VK_CONTROL.0 as i32) < 0) {
                    return LRESULT(0);
                }
            }
            WM_SETFOCUS => {
                with_popup(|p| {
                    p.input_focused = true;
                    let _ = InvalidateRect(p.hwnd, None, false);
                });
            }
            WM_KILLFOCUS => {
                with_popup(|p| {
                    p.input_focused = false;
                    let _ = InvalidateRect(p.hwnd, None, false);
                });
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as f32 / 120.0;
                with_popup(|p| {
                    p.set_scroll(p.scroll_y - delta * SCROLL_STEP);
                    let _ = InvalidateRect(p.hwnd, None, false);
                });
                return LRESULT(0);
            }
            _ => {}
        }
        let r = call_orig(orig, hwnd, msg, wparam, lparam);
        // L'EDIT redessine le texte tapé ou sélectionné tout seul, hors WM_PAINT,
        // avec un alpha à 0 : l'Acrylique transparaît et le fond change de gris.
        // On repasse aussitôt par notre peinture opaque.
        const WM_PASTE: u32 = 0x0302;
        const WM_CUT: u32 = 0x0300;
        const WM_CLEAR: u32 = 0x0303;
        const WM_UNDO: u32 = 0x0304;
        let repaint = match msg {
            WM_CHAR | WM_KEYDOWN | WM_KEYUP | WM_PASTE | WM_CUT | WM_CLEAR | WM_UNDO | WM_SETTEXT
            | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_SETFOCUS | WM_KILLFOCUS => true,
            WM_MOUSEMOVE => (wparam.0 & 0x0001) != 0, // MK_LBUTTON : sélection à la souris
            _ => msg == EM_SETSEL,
        };
        if repaint {
            let _ = RedrawWindow(hwnd, None, None, RDW_INVALIDATE | RDW_UPDATENOW);
        }
        r
    }
}

extern "system" fn popup_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                with_popup(|p| p.render(hdc));
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_SIZE => {
                with_popup(|p| p.layout_children());
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let dpi = (wparam.0 & 0xFFFF) as u32;
                with_popup(|p| {
                    p.set_dpi(dpi);
                    p.layout_children();
                    p.refresh_data();
                });
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = wparam.0 & 0xFFFF;
                let code = (wparam.0 >> 16) & 0xFFFF;
                if id == ID_INPUT && code == EN_CHANGE {
                    with_popup(|p| {
                        p.sync_composer_height();
                        if GetWindowTextLengthW(p.input_edit) == 0 {
                            let _ = InvalidateRect(p.input_edit, None, true);
                        }
                    });
                }
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                let theme = TaskbarTheme::current();
                with_popup(|p| {
                    if p.theme != theme {
                        p.apply_theme(theme);
                        p.refresh_data();
                        let _ = InvalidateRect(p.input_edit, None, true);
                    }
                });
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wparam.0 as *mut c_void);
                SetTextColor(hdc, COLORREF(INPUT_FG.with(Cell::get)));
                SetBkColor(hdc, COLORREF(INPUT_BG.with(Cell::get)));
                LRESULT(input_brush().0 as isize)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as f32 / 120.0;
                with_popup(|p| {
                    p.set_scroll(p.scroll_y - delta * SCROLL_STEP);
                    let _ = InvalidateRect(hwnd, None, false);
                });
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (xp, yp) = (lo_word_signed(lparam.0), hi_word_signed(lparam.0));
                with_popup(|p| {
                    let s = p.scale();
                    let (x, y) = (xp as f32 / s, yp as f32 / s);
                    if p.dragging_thumb {
                        let (cw, ch) = p.client_dip();
                        let vp = p.viewport_rect(cw, ch, p.is_pending());
                        let view_h = (vp.bottom - vp.top).max(1.0);
                        if let Some(thumb) = p.thumb_rect(cw, ch, p.is_pending()) {
                            let avail = (view_h - (thumb.bottom - thumb.top)).max(1.0);
                            let max_scroll = (p.content_h - view_h).max(1.0);
                            p.set_scroll(p.drag_start_scroll + (y - p.drag_start_y) * (max_scroll / avail));
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return;
                    }
                    let h = p.hit_test(x, y);
                    if h != p.hover {
                        p.hover = h;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    if !p.tracking_mouse {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        p.tracking_mouse = TrackMouseEvent(&mut tme).is_ok();
                    }
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                with_popup(|p| {
                    p.tracking_mouse = false;
                    if !p.dragging_thumb && (p.hover != HoverTarget::None || p.send_pressed) {
                        p.hover = HoverTarget::None;
                        p.send_pressed = false;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (xp, yp) = (lo_word_signed(lparam.0), hi_word_signed(lparam.0));
                let mut focus_input = false;
                with_popup(|p| {
                    let s = p.scale();
                    let (x, y) = (xp as f32 / s, yp as f32 / s);
                    match p.hit_test(x, y) {
                        HoverTarget::Send => {
                            p.send_pressed = true;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        HoverTarget::Thumb => {
                            p.dragging_thumb = true;
                            p.drag_start_y = y;
                            p.drag_start_scroll = p.scroll_y;
                            let _ = SetCapture(hwnd);
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        _ => {
                            let (cw, ch) = p.client_dip();
                            if p.owned && pt_in(p.composer_rect(cw, ch), x, y) {
                                focus_input = true;
                            }
                        }
                    }
                });
                if focus_input {
                    with_popup(|p| {
                        let _ = SetFocus(p.input_edit);
                    });
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (xp, yp) = (lo_word_signed(lparam.0), hi_word_signed(lparam.0));
                let mut refocus = false;
                with_popup(|p| {
                    let s = p.scale();
                    let (x, y) = (xp as f32 / s, yp as f32 / s);
                    if p.dragging_thumb {
                        p.dragging_thumb = false;
                        let _ = ReleaseCapture();
                        let _ = InvalidateRect(hwnd, None, false);
                        return;
                    }
                    let was_pressed = p.send_pressed;
                    p.send_pressed = false;
                    match p.hit_test(x, y) {
                        HoverTarget::Close => p.hide(),
                        HoverTarget::Footer => {
                            let w = p.host_window();
                            p.hide();
                            crate::host::focus(w);
                        }
                        HoverTarget::Allow => p.answer_perm(true),
                        HoverTarget::Deny => p.answer_perm(false),
                        HoverTarget::Send if was_pressed => {
                            if p.is_pending() {
                                p.stop_prompt();
                            } else {
                                p.submit_prompt();
                            }
                            refocus = true;
                        }
                        _ => {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                });
                if refocus {
                    with_popup(|p| {
                        let _ = SetFocus(p.input_edit);
                    });
                }
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == TIMER_ANIM {
                    let redraw = with_popup(|p| p.tick_anim()).flatten();
                    if let Some(input) = redraw {
                        let _ = RedrawWindow(input, None, None, RDW_ERASE | RDW_INVALIDATE | RDW_UPDATENOW);
                    }
                } else if wparam.0 == TIMER_LIVE {
                    with_popup(|p| {
                        p.update_live_timer();
                        if p.live_timer {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    });
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if wparam.0 == VK_ESCAPE.0 as usize {
                    with_popup(|p| p.escape());
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) == WA_INACTIVE as usize {
                    let other = HWND(lparam.0 as *mut c_void);
                    if other != hwnd && !IsChild(hwnd, other).as_bool() {
                        with_popup(|p| p.hide());
                    }
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                with_popup(|p| p.hide());
                LRESULT(0)
            }
            WM_APP_PROMPT_DONE => {
                let res = Box::from_raw(lparam.0 as *mut PromptResult);
                with_popup(|p| {
                    p.pending.remove(&res.session_id);
                    p.pending_prompts.remove(&res.session_id);
                    p.running.remove(&res.session_id);
                    if p.cancelled.remove(&res.session_id) {
                        p.prompt_errors.insert(res.session_id.clone(), "Prompt arrêté.".to_string());
                        // Le processus tué n'enverra pas « Stop » : on sort l'agent de « travaille ».
                        if let Some(mut a) = crate::status::read(&res.session_id) {
                            if a.state == State::Work {
                                let now = crate::status::now();
                                a.state = State::Done;
                                a.detail = "Arrêté".to_string();
                                a.since = now;
                                a.updated = now;
                                crate::status::write(&a);
                            }
                        }
                    } else if let Err(e) = res.result {
                        // La réponse elle-même arrive par le transcript ; on ne garde que les erreurs.
                        p.prompt_errors.insert(res.session_id.clone(), e);
                    }
                    if p.agent.as_ref().is_some_and(|a| a.id == res.session_id) {
                        p.stick_bottom = true;
                        p.refresh_data();
                    }
                });
                LRESULT(0)
            }
            WM_DESTROY => {
                POPUP.with(|cell| {
                    if let Some(mut p) = cell.borrow_mut().take() {
                        p.rendered.clear();
                        p.res = None;
                        p.free_surface();
                        if !p.br_input.is_invalid() {
                            let _ = DeleteObject(p.br_input);
                        }
                        INPUT_BRUSH.with(|c| c.set(0));
                        if !p.input_font.is_invalid() {
                            let _ = DeleteObject(p.input_font);
                        }
                        INPUT_FONT.with(|c| c.set(0));
                        ORIG_INPUT_PROC.with(|c| c.set(0));
                    }
                });
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe fn apply_win11_style(hwnd: HWND, theme: TaskbarTheme, border: COLORREF) {
    let dark: i32 = if theme.light { 0 } else { 1 };
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        &dark as *const i32 as *const c_void,
        std::mem::size_of::<i32>() as u32,
    );
    let corner = DWMWCP_ROUND;
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        &corner as *const DWM_WINDOW_CORNER_PREFERENCE as *const c_void,
        std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
    );
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_BORDER_COLOR,
        &border as *const COLORREF as *const c_void,
        std::mem::size_of::<COLORREF>() as u32,
    );
    // Désactive `DWMWA_SYSTEMBACKDROP_TYPE` (qui produit un fond plat #545454 sur
    // les popups) et applique le vrai Acrylique teinté via `SetWindowCompositionAttribute`.
    let backdrop: i32 = DWMSBT_NONE_VAL;
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_SYSTEMBACKDROP_TYPE_ATTR,
        &backdrop as *const i32 as *const c_void,
        std::mem::size_of::<i32>() as u32,
    );
    let margins = if theme.transparent {
        MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 }
    } else {
        MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 0, cyBottomHeight: 0 }
    };
    let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    set_acrylic_policy(hwnd, theme);
}

unsafe fn ensure_created(dpi: u32) -> bool {
    if POPUP.with(|cell| cell.borrow().is_some()) {
        return true;
    }
    let Ok(instance) = GetModuleHandleW(None) else {
        return false;
    };
    let hinst: HINSTANCE = instance.into();
    let class = w!("ClaudeAgentBarPopup");
    let wc = WNDCLASSW {
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hInstance: hinst,
        lpszClassName: class,
        lpfnWndProc: Some(popup_wndproc),
        ..Default::default()
    };
    RegisterClassW(&wc);

    let theme = TaskbarTheme::current();
    let pal = Palette::for_theme(theme);

    let Ok(hwnd) = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        class,
        w!("Claude Agent"),
        WS_POPUP | WS_CLIPCHILDREN,
        0,
        0,
        590,
        340,
        None,
        None,
        hinst,
        None,
    ) else {
        return false;
    };
    apply_win11_style(hwnd, theme, pal.border_dwm);

    let Ok(input_edit) = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("EDIT"),
        PCWSTR::null(),
        WS_CHILD | WS_VISIBLE | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL) as u32),
        0,
        0,
        10,
        10,
        hwnd,
        HMENU(ID_INPUT as *mut c_void),
        hinst,
        None,
    ) else {
        let _ = DestroyWindow(hwnd);
        return false;
    };

    let Ok(d2d): windows::core::Result<ID2D1Factory> =
        D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
    else {
        let _ = DestroyWindow(hwnd);
        return false;
    };
    let Ok(dw): windows::core::Result<IDWriteFactory> = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) else {
        let _ = DestroyWindow(hwnd);
        return false;
    };

    let (
        Ok(fmt_title),
        Ok(fmt_body),
        Ok(fmt_h1),
        Ok(fmt_h2),
        Ok(fmt_h3),
        Ok(fmt_code),
        Ok(fmt_table),
        Ok(fmt_lang),
        Ok(fmt_quote),
        Ok(fmt_tool),
    ) = (
        make_text_format(&dw, w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.5, false, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, true),
        make_text_format(&dw, w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_NORMAL, 12.5, true, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, false),
        make_text_format(&dw, w!("Segoe UI Variable Display"), DWRITE_FONT_WEIGHT_SEMI_BOLD, 15.5, true, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, false),
        make_text_format(&dw, w!("Segoe UI Variable Display"), DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.5, true, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, false),
        make_text_format(&dw, w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.5, true, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, false),
        make_text_format(&dw, w!("Consolas"), DWRITE_FONT_WEIGHT_NORMAL, 11.5, true, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, false),
        make_text_format(&dw, w!("Consolas"), DWRITE_FONT_WEIGHT_NORMAL, 11.2, false, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, false),
        make_text_format(&dw, w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_MEDIUM, 10.5, false, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, true),
        make_text_format(&dw, w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_NORMAL, 12.0, true, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, false),
        make_text_format(&dw, w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_NORMAL, 11.5, false, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, true),
    ) else {
        let _ = DestroyWindow(hwnd);
        return false;
    };

    let br_input = CreateSolidBrush(pal.input_bg_gdi);
    INPUT_BRUSH.with(|c| c.set(br_input.0 as isize));
    INPUT_FG.with(|c| c.set(pal.input_fg_gdi.0));
    INPUT_BG.with(|c| c.set(pal.input_bg_gdi.0));
    INPUT_PLACEHOLDER.with(|c| c.set(pal.placeholder_gdi.0));

    let orig_input_proc = SetWindowLongPtrW(input_edit, GWLP_WNDPROC, input_subclass as *const () as isize);
    ORIG_INPUT_PROC.with(|c| c.set(orig_input_proc));
    let dpi = dpi.max(96);
    let mut state = PopupState {
        hwnd,
        input_edit,
        d2d,
        dw,
        fmt_title,
        fmt_body,
        fmt_h1,
        fmt_h2,
        fmt_h3,
        fmt_code,
        fmt_table,
        fmt_lang,
        fmt_quote,
        fmt_tool,
        res: None,
        mem_dc: HDC::default(),
        dib: HBITMAP::default(),
        surface_size: (0, 0),
        br_input,
        input_font: HFONT::default(),
        input_line_px: 17,
        dpi,
        theme,
        pal,
        agent: None,
        look: (octo::Animal::Octo, octo::Animal::Octo.color()),
        title: String::new(),
        chat: ChatLog::new(),
        view_sig: (u64::MAX, None, None, String::new(), Live::None, None, false),
        view_version: 0,
        live: Live::None,
        live_timer: false,
        live_y: 0.0,
        anim_t0: Instant::now(),
        rendered: Vec::new(),
        layout_key: (u64::MAX, 0, 0),
        item_cache: HashMap::new(),
        item_cache_key: (0, 0),
        content_h: 0.0,
        scroll_y: 0.0,
        stick_bottom: true,
        composer_h: COMPOSER_MIN_H,
        prompt_errors: HashMap::new(),
        pending_prompts: HashMap::new(),
        owned: false,
        perm: None,
        answered: HashSet::new(),
        perm_y: 0.0,
        perm_allow: rect(0.0, 0.0, 0.0, 0.0),
        perm_deny: rect(0.0, 0.0, 0.0, 0.0),
        pending: HashSet::new(),
        running: HashMap::new(),
        cancelled: HashSet::new(),
        drafts: HashMap::new(),
        hover: HoverTarget::None,
        send_pressed: false,
        dragging_thumb: false,
        drag_start_y: 0.0,
        drag_start_scroll: 0.0,
        input_focused: false,
        tracking_mouse: false,
        anim_mode: AnimMode::None,
        anim_start: Instant::now(),
        anim_x: 0,
        anim_start_y: 0,
        anim_target_y: 0,
        anim_base_y: 0,
    };
    state.apply_input_font();
    POPUP.with(|cell| *cell.borrow_mut() = Some(state));
    true
}

/// Ouvre la fenêtre flottante pour `agent`, ou la ferme si elle est déjà ouverte sur ce même agent.
pub fn toggle(agent: &Agent, anchor_x: i32, bar_top: i32, dpi: u32) {
    unsafe {
        if !ensure_created(dpi) {
            return;
        }
        let action = with_popup(|p| {
            let visible = IsWindowVisible(p.hwnd).as_bool() && p.anim_mode != AnimMode::Hide;
            let same = p.agent.as_ref().is_some_and(|a| a.id == agent.id);
            if visible && same {
                p.hide();
                None
            } else {
                Some(p.open_for(agent.clone(), anchor_x, bar_top, dpi))
            }
        })
        .flatten();
        // Libère l'emprunt `POPUP` avant les appels synchrones Win32 pour que
        // WM_SETFOCUS / WM_PAINT / WM_SIZE / EN_CHANGE puissent y accéder.
        if let Some((hwnd, input_edit, x, start_y, w, h, animate)) = action {
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, start_y, w, h, SWP_NOACTIVATE);
            let _ = ShowWindow(hwnd, SW_SHOW);
            if animate {
                SetTimer(hwnd, TIMER_ANIM, ANIM_TICK_MS, None);
            }
            let _ = SetForegroundWindow(hwnd);
            let owned = with_popup(|p| p.owned).unwrap_or(false);
            let _ = SetFocus(if owned { input_edit } else { hwnd });
            with_popup(|p| p.update_live_timer());
            let _ = RedrawWindow(input_edit, None, None, RDW_ERASE | RDW_INVALIDATE | RDW_UPDATENOW);
        }
    }
}

/// Ouvre la popup sur `agent` sans lui donner le focus : pour l'ouverture
/// automatique, qui ne doit pas voler la saisie en cours ailleurs.
pub fn show_passive(agent: &Agent, anchor_x: i32, bar_top: i32, dpi: u32) {
    unsafe {
        if !ensure_created(dpi) {
            return;
        }
        let action = with_popup(|p| {
            let visible = IsWindowVisible(p.hwnd).as_bool() && p.anim_mode != AnimMode::Hide;
            if visible && p.agent.as_ref().is_some_and(|a| a.id == agent.id) {
                None
            } else {
                Some(p.open_for(agent.clone(), anchor_x, bar_top, dpi))
            }
        })
        .flatten();
        if let Some((hwnd, input_edit, x, start_y, w, h, animate)) = action {
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, start_y, w, h, SWP_NOACTIVATE);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            if animate {
                SetTimer(hwnd, TIMER_ANIM, ANIM_TICK_MS, None);
            }
            with_popup(|p| p.update_live_timer());
            let _ = RedrawWindow(input_edit, None, None, RDW_ERASE | RDW_INVALIDATE | RDW_UPDATENOW);
        }
    }
}

/// Une popup est-elle ouverte (sur n'importe quel agent) ?
pub fn is_open() -> bool {
    unsafe { with_popup(|p| IsWindowVisible(p.hwnd).as_bool() && p.anim_mode != AnimMode::Hide).unwrap_or(false) }
}

/// Referme la popup si elle affiche cet agent.
pub fn hide_if_open_for(id: &str) {
    if is_open_for(id) {
        unsafe {
            with_popup(|p| p.hide());
        }
    }
}

/// Met à jour l'état et la réponse affichés si la popup est ouverte.
pub fn sync_agents(agents: &[Agent]) {
    unsafe {
        with_popup(|p| {
            if !IsWindowVisible(p.hwnd).as_bool() || p.anim_mode == AnimMode::Hide {
                return;
            }
            let Some(current_id) = p.agent.as_ref().map(|a| a.id.clone()) else {
                return;
            };
            if let Some(updated) = agents.iter().find(|a| a.id == current_id) {
                p.agent = Some(updated.clone());
                p.refresh_data();
            }
        });
    }
}

/// Détruit la fenêtre flottante à la fermeture de la barre.
pub fn destroy() {
    let hwnd = POPUP.with(|cell| cell.borrow().as_ref().map(|p| p.hwnd));
    if let Some(h) = hwnd {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_code_tokens() {
        let code = "let path = data_dir().join(\"agent-bar-pos.txt\"); // note\nfs::write(&path)?;";
        let r = code_tokens(code);
        assert!(r.iter().any(|(_, k)| *k == CodeKind::Keyword));
        assert!(r.iter().any(|(_, k)| *k == CodeKind::Func));
        assert!(r.iter().any(|(_, k)| *k == CodeKind::String));
        assert!(r.iter().any(|(_, k)| *k == CodeKind::Comment));
    }

    #[test]
    fn input_edit_accepts_typed_text_and_renders_pixels() {
        unsafe {
            assert!(ensure_created(96));
            let input = with_popup(|p| p.input_edit).unwrap();
            let _ = SetWindowPos(input, HWND::default(), 0, 0, 260, 24, SWP_NOZORDER | SWP_NOACTIVATE);
            for ch in "bonjour".encode_utf16() {
                SendMessageW(input, WM_CHAR, WPARAM(ch as usize), LPARAM(0));
            }
            assert_eq!(get_window_text(input), "bonjour");

            // Vérifie que WM_PRINT peint bien du texte clair sur fond #1E1E1C.
            let (w, h) = (260i32, 24i32);
            let dc = CreateCompatibleDC(HDC::default());
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0).unwrap();
            SelectObject(dc, dib);
            const WM_PRINT: u32 = 0x0317;
            const PRF_ERASEBKGND_CLIENT: isize = 0x04 | 0x08;
            SendMessageW(input, WM_PRINT, WPARAM(dc.0 as usize), LPARAM(PRF_ERASEBKGND_CLIENT));
            let slice = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
            let bg_ref = with_popup(|p| p.pal.input_bg_gdi).unwrap();
            let (br_r, br_g, br_b) = (
                (bg_ref.0 & 0xFF) as u8,
                ((bg_ref.0 >> 8) & 0xFF) as u8,
                ((bg_ref.0 >> 16) & 0xFF) as u8,
            );
            let light = with_popup(|p| p.theme.light).unwrap();
            let mut text_px = 0usize;
            let mut bg = 0usize;
            for px in slice.chunks_exact(4) {
                if px[2] == br_r && px[1] == br_g && px[0] == br_b {
                    bg += 1;
                } else if (light && px[2] < 120) || (!light && px[2] > 140) {
                    text_px += 1;
                }
            }
            let _ = DeleteObject(dib);
            let _ = DeleteDC(dc);
            destroy();
            assert!(bg > 1000, "fond input manquant ({bg} px)");
            assert!(text_px > 20, "texte invisible ({text_px} px)");
        }
    }

    #[test]
    fn renders_visual_preview_bmp() {
        unsafe {
            if !ensure_created(96) {
                return;
            }
            let sample = "## Position de la fenêtre sauvegardée\n\n\
- Lecture et écriture persistante dans `agent-bar-pos.txt`.\n\
- Restauration automatique des coordonnées au démarrage.\n\n\
> Note : l'ancienne position mémorisée est ignorée.\n\n\
```rust\n\
let path = data_dir().join(\"agent-bar-pos.txt\");\n\
// Sauvegarde atomique\n\
fs::write(&path, format!(\"{x},{y}\"))?;\n\
```\n\n\
La version installée est à jour et tourne.";
            let out_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join("popup_preview.bmp");
            with_popup(|p| {
                p.agent = Some(Agent {
                    id: "preview".into(),
                    project: "claude-agent-bar".into(),
                    cwd: String::new(),
                    state: State::Work,
                    detail: "Edit popup.rs".into(),
                    since: 0,
                    started: 0,
                    updated: 0,
                    transcript_path: String::new(),
                    last_response: String::new(),
                    window: 0,
                });
                p.chat.items = vec![
                    ChatItem::User("Sauvegarde la position de la fenêtre entre deux lancements".into()),
                    ChatItem::Thinking("Il faut lire le fichier au démarrage et l'écrire à chaque déplacement.".into()),
                    ChatItem::Tool { id: "1".into(), name: "Read".into(), summary: "bar.rs".into(), status: ToolStatus::Ok },
                    ChatItem::Tool { id: "2".into(), name: "Bash".into(), summary: "cargo test".into(), status: ToolStatus::Error },
                    ChatItem::Assistant(sample.into()),
                    ChatItem::Tool { id: "3".into(), name: "Edit".into(), summary: "popup.rs".into(), status: ToolStatus::Running },
                ];
                p.chat.version += 1;
                p.live = Live::Tool("Edit".into());
                p.view_version += 1;
                p.stick_bottom = true;
                let (w, h) = (590i32, 440i32);
                let _ = SetWindowPos(p.hwnd, HWND::default(), 0, 0, w, h, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE);
                let _ = p.draw_scene(w, h);

                // Écrit la surface DIB en BMP 32 bits pour inspection visuelle.
                let mut bi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w,
                        biHeight: -h,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut px_buf = vec![0u8; (w * h * 4) as usize];
                let got = GetDIBits(
                    p.mem_dc,
                    p.dib,
                    0,
                    h as u32,
                    Some(px_buf.as_mut_ptr() as *mut c_void),
                    &mut bi,
                    DIB_RGB_COLORS,
                );
                if got > 0 {
                    let file_size = 54 + px_buf.len() as u32;
                    let mut bmp = Vec::with_capacity(file_size as usize);
                    bmp.extend_from_slice(b"BM");
                    bmp.extend_from_slice(&file_size.to_le_bytes());
                    bmp.extend_from_slice(&0u32.to_le_bytes());
                    bmp.extend_from_slice(&54u32.to_le_bytes());
                    bmp.extend_from_slice(&40u32.to_le_bytes());
                    bmp.extend_from_slice(&w.to_le_bytes());
                    bmp.extend_from_slice(&h.to_le_bytes());
                    bmp.extend_from_slice(&1u16.to_le_bytes());
                    bmp.extend_from_slice(&32u16.to_le_bytes());
                    bmp.extend_from_slice(&0u32.to_le_bytes());
                    bmp.extend_from_slice(&(px_buf.len() as u32).to_le_bytes());
                    bmp.extend_from_slice(&[0u8; 16]);
                    // Flip vertical (top-down -> bottom-up BMP standard).
                    let stride = (w * 4) as usize;
                    for row in (0..h as usize).rev() {
                        bmp.extend_from_slice(&px_buf[row * stride..(row + 1) * stride]);
                    }
                    let _ = std::fs::write(&out_path, bmp);
                }
            });
            destroy();
        }
    }
}
