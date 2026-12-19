//! La mini-barre : une fenêtre Win32 sans bordure, toujours au premier plan,
//! dessinée avec Direct2D et DirectWrite. Style « Pilule Mica » (docs/design.md).
//!
//! Toutes les mesures sont en DIP (pixels à 96 ppp) ; Direct2D les met à
//! l'échelle de l'écran.

use std::cell::RefCell;
use std::ffi::c_void;

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::octo;
use crate::popup;
use crate::settings::{self, Position, Settings, Size};
use crate::status::{self, Agent, State};
use crate::quota;
use crate::settings::{QuotaStyle, QuotaWindow};
use crate::subagents::{self, Kind, Sub};
use crate::transcript;

// Mesures (DIP). Sans fond : la fenêtre fait la hauteur de la barre des
// tâches (48) et son contenu est centré dedans.
const PAD: f32 = 2.0;
const GAP: f32 = 2.0;
const H: f32 = 48.0;
const ITEM_L: f32 = 6.0;
const ITEM_R: f32 = 10.0;
const TEXT_MAX: f32 = 180.0;
/// Les sous-agents : avatar aux deux tiers, sans texte, collé à gauche de sa session.
const SUB_SCALE: f32 = 2.0 / 3.0;
const SUB_PAD: f32 = 2.0;
/// Animations d'apparition, de disparition et nuage de fumée (ms).
const MOTION_MS: u32 = 16;
const APPEAR_MS: f32 = 280.0;
const VANISH_MS: f32 = 240.0;
const PUFF_MS: f32 = 560.0;
/// Couleur des sous-agents Gemini.
const GEMINI_RGB: octo::Rgb = (0x9B, 0x72, 0xF2);

/// Mesures qui dépendent du réglage « Taille » (pieuvre de 24 ou 36 px).
#[derive(Clone, Copy, PartialEq)]
struct Metrics {
    box_h: f32,
    px: f32,
    octo_w: f32,
    octo_h: f32,
    item_mid: f32,
    dot: f32,
    dot_w: f32,
    name_size: f32,
    status_size: f32,
    /// Hauteur de chaque ligne de texte, de part et d'autre du milieu.
    half: f32,
}

impl Metrics {
    fn for_size(size: Size) -> Metrics {
        match size {
            Size::Compact => Metrics {
                box_h: 34.0,
                px: 2.0,
                octo_w: 24.0,
                octo_h: 22.0,
                item_mid: 8.0,
                dot: 6.0,
                dot_w: 11.0,
                name_size: 12.0,
                status_size: 11.0,
                half: 15.0,
            },
            Size::Normal => Metrics {
                box_h: 44.0,
                px: 3.0,
                octo_w: 36.0,
                octo_h: 33.0,
                item_mid: 10.0,
                dot: 7.0,
                dot_w: 12.0,
                name_size: 13.0,
                status_size: 12.0,
                half: 17.0,
            },
        }
    }
}

const TIMER_POLL: usize = 1;
const TIMER_ANIM: usize = 2;
const TIMER_HOVER: usize = 3;
const TIMER_MOTION: usize = 4;
const POLL_MS: u32 = 500;
const ANIM_MS: u32 = 250;
const HOVER_MS: u32 = 450;

/// Absent de la version de `windows` utilisée.
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_APP_RENDER: u32 = WM_APP + 1;
const WM_APP_TRAY: u32 = WM_APP + 2;
/// Un agent vient de se mettre à attendre : ouvrir sa popup (`App::wait_open`).
const WM_APP_OPEN_WAIT: u32 = WM_APP + 3;

const CMD_REMOVE: usize = 1;
const CMD_REMOVE_DONE: usize = 2;
const CMD_QUIT: usize = 3;
const CMD_SETTINGS: usize = 4;
const CMD_NEW_AGENT: usize = 5;
const CMD_NEW_CHAT: usize = 6;
const CMD_FOCUS: usize = 7;
const CMD_MUTE: usize = 8;
const CMD_DND_HOUR: usize = 9;
const CMD_DND_MORNING: usize = 10;
const CMD_DND_FOREVER: usize = 11;
const CMD_DND_OFF: usize = 12;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

fn rounded(r: D2D_RECT_F, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }
}

/// (couleur du point, couleur du texte) pour chaque état, en thème sombre ou clair.
fn state_colors(s: State, light: bool) -> (D2D1_COLOR_F, D2D1_COLOR_F) {
    let ((dr, dg, db), (tr, tg, tb)) = crate::settings_ui::preview_colors(s, light);
    (rgba(dr, dg, db, 1.0), rgba(tr, tg, tb, 1.0))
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

fn fmt_dur(secs: u64) -> String {
    if secs < 3600 {
        format!("{} min", secs / 60)
    } else {
        format!("{} h", secs / 3600)
    }
}

/// Ce que la barre affiche pour un agent.
#[derive(Clone, PartialEq)]
struct View {
    /// Vide pour la case « Aucun agent » et pour « +N ».
    id: String,
    name: String,
    state: State,
    label: String,
    detail: String,
    /// Indice dans `App::agents`.
    agent: Option<usize>,
    /// Case « +N » des agents qui ne tiennent pas.
    overflow: bool,
    /// Avatar : animal et couleur du projet.
    look: (octo::Animal, octo::Rgb),
    /// Sous-agent, affiché juste à gauche de sa session.
    sub: Option<Kind>,
}

/// Couleur d'avatar : celle de l'état si le réglage le demande.
fn look_for(look: (octo::Animal, octo::Rgb), state: State, s: &Settings) -> (octo::Animal, octo::Rgb) {
    if s.color_by_state {
        (look.0, crate::settings_ui::preview_colors(state, false).0)
    } else {
        look
    }
}

fn make_view(a: &Agent, idx: usize, now: u64, s: &Settings) -> View {
    let ago = |t: u64| now.saturating_sub(t);
    let stale = s.stale_after as u64 * 60;
    let (state, label) = match a.state {
        State::Work if ago(a.updated) > stale => {
            (State::Error, format!("Sans nouvelles · {}", fmt_dur(ago(a.updated))))
        }
        State::Work if ago(a.since) < 60 => (State::Work, "Travaille".to_string()),
        State::Work => (State::Work, format!("Travaille · {}", fmt_dur(ago(a.since)))),
        State::Wait => (State::Wait, "Attend ta réponse".to_string()),
        State::Done if ago(a.since) < 60 => (State::Done, "A fini".to_string()),
        State::Done => (State::Done, format!("A fini · il y a {}", fmt_dur(ago(a.since)))),
        State::Idle => (State::Idle, "Au repos".to_string()),
        State::Error => (State::Error, "Erreur".to_string()),
    };
    View {
        id: a.id.clone(),
        name: s.display_name(&a.project).to_string(),
        state,
        label,
        detail: a.detail.clone(),
        agent: Some(idx),
        overflow: false,
        look: look_for(s.look(&a.project), state, s),
        sub: None,
    }
}

fn sub_view(sub: &Sub, parent: &View, now: u64, s: &Settings) -> View {
    let ago = |t: u64| now.saturating_sub(t);
    let elapsed = if sub.ended == 0 { ago(sub.started) } else { sub.ended.saturating_sub(sub.started) };
    let label = if sub.detail.is_empty() {
        if sub.ended == 0 { "Travaille".to_string() } else { "A fini".to_string() }
    } else {
        sub.detail.clone()
    };
    let detail = match (sub.ended, elapsed) {
        (0, e) if e < 60 => "Travaille".to_string(),
        (0, e) => format!("Travaille · {}", fmt_dur(e)),
        (_, e) if e < 60 => "A fini".to_string(),
        (_, e) => format!("A fini en {}", fmt_dur(e)),
    };
    View {
        id: sub.id.clone(),
        name: sub.name.clone(),
        state: sub.state(),
        label,
        detail,
        // Rattaché à la session parente ; un clic ouvre la conversation du
        // sous-agent s'il en a une (voir `open_popup`), sinon celle du parent.
        agent: parent.agent,
        overflow: false,
        look: match sub.kind {
            Kind::Claude => look_for(parent.look, sub.state(), s),
            Kind::Gemini => (octo::Animal::Octo, GEMINI_RGB),
        },
        sub: Some(sub.kind),
    }
}

fn empty_view() -> View {
    View {
        id: String::new(),
        name: "Aucun agent".to_string(),
        state: State::Idle,
        label: "Claude Code inactif".to_string(),
        detail: String::new(),
        agent: None,
        overflow: false,
        look: (octo::Animal::Octo, octo::Animal::Octo.color()),
        sub: None,
    }
}

fn overflow_view(n: usize) -> View {
    View {
        id: String::new(),
        name: format!("+{n}"),
        state: State::Idle,
        label: if n == 1 { "autre".into() } else { "autres".into() },
        detail: String::new(),
        agent: None,
        overflow: true,
        look: (octo::Animal::Octo, octo::Animal::Octo.color()),
        sub: None,
    }
}

/// Case « 42 % » du quota du forfait (forme Texte).
fn quota_view(q: quota::Window, s: &Settings, now: u64) -> View {
    let state = match q.pct.round() {
        p if p < 50.0 => State::Done,
        p if p < 80.0 => State::Wait,
        _ => State::Error,
    };
    let window = match s.quota_window {
        QuotaWindow::FiveHour => "Quota 5 h",
        QuotaWindow::SevenDay => "Quota 7 jours",
    };
    let detail = if q.resets_at > now {
        format!("Remis à zéro dans {}", fmt_dur(q.resets_at - now))
    } else {
        window.to_string()
    };
    View {
        id: "#quota".to_string(),
        name: format!("{:.0} %", q.pct.round()),
        state,
        label: window.to_string(),
        detail,
        agent: None,
        // Forme Texte : une case de texte seul, comme « +N ».
        overflow: s.quota_style == QuotaStyle::Text,
        look: (octo::Animal::Octo, octo::Animal::Octo.color()),
        sub: None,
    }
}

fn is_quota(v: &View) -> bool {
    v.id == "#quota"
}

/// Mascotte du quota (12 × 11) : `K` contour, `I` intérieur qui se remplit
/// du bas vers le haut, `W` blanc des yeux, `P` pupilles.
const QUOTA_MASCOT: [&str; 11] = [
    "....KKKK....",
    "..KKIIIIKK..",
    ".KIIIIIIIIK.",
    ".KIWPIIWPIK.",
    "KIIWPIIWPIIK",
    "KIIIIIIIIIIK",
    "KIIIIIIIIIIK",
    "KIIIIIIIIIIK",
    "KIIIIIIIIIIK",
    "KIIIKIIKIIIK",
    ".KKK.KK.KKK.",
];

/// Lignes de la mascotte remplies pour `pct` (l'intérieur va des lignes 1 à 9).
fn mascot_rows_filled(pct: f32) -> usize {
    (pct.clamp(0.0, 100.0) / 100.0 * 9.0).round() as usize
}

/// Cases d'une jauge circulaire en pixels de `n` × `n` : (colonne, ligne, remplie).
/// Remplie dans le sens des aiguilles d'une montre depuis midi.
fn ring_cells(n: i32, pct: f32) -> Vec<(i32, i32, bool)> {
    let c = (n as f32 - 1.0) / 2.0;
    let (r_out, r_in) = (n as f32 / 2.0, n as f32 / 2.0 - 2.0);
    let frac = pct.clamp(0.0, 100.0) / 100.0;
    let mut out = Vec::new();
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = (x as f32 - c, y as f32 - c);
            let d = (dx * dx + dy * dy).sqrt();
            if d > r_out - 0.15 || d < r_in {
                continue;
            }
            // Angle depuis midi, dans le sens horaire, de 0 à 1.
            let a = (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.0);
            out.push((x, y, a < frac));
        }
    }
    out
}

/// Les vues à afficher : filtres, renommage et limite du nombre d'agents.
/// Les sous-agents précèdent leur session et ne comptent pas dans la limite.
fn build_views(agents: &[Agent], subs: &[Sub], quota: Option<quota::Window>, now: u64, s: &Settings) -> Vec<View> {
    let has_subs = |a: &Agent| subs.iter().any(|x| x.parent == a.id);
    let mut views: Vec<View> = agents
        .iter()
        .enumerate()
        .filter(|(_, a)| !(s.hide_idle && a.state == State::Idle) || has_subs(a))
        .map(|(i, a)| make_view(a, i, now, s))
        .collect();
    let max = s.max_agents as usize;
    let mut more = 0;
    if max > 0 && views.len() > max {
        more = views.len() - max;
        views = crate::settings_ui::keep_most_urgent(views, max, |v| v.state);
    }
    let mut out = Vec::with_capacity(views.len() + subs.len() + 1);
    for v in views {
        let children: Vec<View> = subs.iter().filter(|x| x.parent == v.id).map(|x| sub_view(x, &v, now, s)).collect();
        out.extend(children);
        out.push(v);
    }
    if more > 0 {
        out.push(overflow_view(more));
    }
    if out.is_empty() {
        out.push(empty_view());
    }
    if let (true, Some(q)) = (s.quota_style != QuotaStyle::Off, quota) {
        out.push(quota_view(q, s, now));
    }
    out
}

/// Bords (gauche, droite) des boutons de la barre des tâches, lus avec UI Automation.
fn taskbar_spans(taskbar_hwnd: HWND, tb: &RECT) -> Vec<(i32, i32)> {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Accessibility::*;
    let read = || -> Option<Vec<(i32, i32)>> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let root = uia.ElementFromHandle(taskbar_hwnd).ok()?;
            let all = root.FindAll(TreeScope_Descendants, &uia.CreateTrueCondition().ok()?).ok()?;
            let tb_w = tb.right - tb.left;
            let mut spans = Vec::new();
            for i in 0..all.Length().unwrap_or(0) {
                let Ok(el) = all.GetElement(i) else { continue };
                let Ok(r) = el.CurrentBoundingRectangle() else { continue };
                let w = r.right - r.left;
                // Les conteneurs qui couvrent presque toute la barre ne comptent pas.
                if w <= 0 || w > tb_w * 2 / 5 || r.bottom <= tb.top || r.top >= tb.bottom {
                    continue;
                }
                spans.push((r.left, r.right));
            }
            spans.sort();
            Some(spans)
        }
    };
    read().unwrap_or_default()
}

/// Fin du groupe de boutons collé au bord gauche (icônes d'applis ou widgets).
fn left_cluster_end(spans: &[(i32, i32)], from: i32, tolerance: i32) -> i32 {
    let mut cursor = from;
    for &(l, r) in spans {
        if r <= cursor {
            continue;
        }
        if l > cursor + tolerance {
            break;
        }
        cursor = r;
    }
    cursor
}

/// Début du groupe de boutons collé à `limit` (météo avant les icônes système).
fn right_cluster_start(spans: &[(i32, i32)], limit: i32, tolerance: i32) -> i32 {
    let mut by_right: Vec<(i32, i32)> = spans.iter().copied().filter(|&(l, _)| l < limit).collect();
    by_right.sort_by_key(|&(_, r)| std::cmp::Reverse(r));
    let mut cursor = limit;
    for (l, r) in by_right {
        if l >= cursor {
            continue;
        }
        if r < cursor - tolerance {
            break;
        }
        cursor = l;
    }
    cursor
}

#[derive(Clone)]
struct Item {
    /// Position affichée, relative à la fenêtre (suit l'animation).
    x: f32,
    w: f32,
    text_w: f32,
}

/// Case qui vient de quitter la barre : elle rapetisse et s'efface.
struct Ghost {
    view: View,
    item: Item,
    /// Position dans le repère d'ancrage (voir `App::ref_off`).
    x_ref: f32,
    t: f32,
}

/// Nuage de fumée en pixels (« pouf ») à l'arrivée ou au départ d'un agent.
struct Puff {
    x_ref: f32,
    y: f32,
    size: f32,
    t: f32,
}

/// Clé stable d'une case, pour suivre ses mouvements d'une mise en page à l'autre.
fn view_key(v: &View) -> String {
    if v.id.starts_with('#') {
        v.id.clone()
    } else if v.overflow {
        "#more".to_string()
    } else if v.id.is_empty() {
        "#empty".to_string()
    } else {
        v.id.clone()
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// Dépasse un peu puis revient : effet « pop ».
fn ease_out_back(t: f32) -> f32 {
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

struct App {
    hwnd: HWND,
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    fmt_name: IDWriteTextFormat,
    fmt_status: IDWriteTextFormat,
    rt: Option<ID2D1DCRenderTarget>,
    mem_dc: HDC,
    dib: HBITMAP,
    surface_size: (i32, i32),
    render_pending: std::cell::Cell<bool>,
    dpi: u32,
    agents: Vec<Agent>,
    /// Sous-agents du dernier relevé.
    subs: Vec<Sub>,
    views: Vec<View>,
    items: Vec<Item>,
    /// Largeur voulue par la mise en page (DIP).
    width: f32,
    /// Largeur réelle de la fenêtre : reste large le temps d'une animation.
    win_w: f32,
    /// Suivi des cases pour les animations (alignés sur `items`).
    keys: Vec<String>,
    tgt_ref: Vec<f32>,
    cur_ref: Vec<f32>,
    appear: Vec<f32>,
    /// Vues de la dernière mise en page (pour savoir qui est parti).
    laid_views: Vec<View>,
    laid_out: bool,
    ghosts: Vec<Ghost>,
    puffs: Vec<Puff>,
    motion_on: bool,
    /// Quota du forfait suivi (fenêtre choisie dans les réglages).
    quota: Option<quota::Window>,
    hover: Option<usize>,
    tracking_mouse: bool,
    /// Centre horizontal et bas de la fenêtre, en pixels écran.
    anchor: Anchor,
    hidden: bool,
    animations_enabled: bool,
    anim_on: bool,
    tick: u32,
    /// Réglages et date du fichier lu.
    s: Settings,
    s_stamp: Option<std::time::SystemTime>,
    m: Metrics,
    light: bool,
    /// Boutons de la barre des tâches (pour les positions Gauche et Droite).
    spans: Vec<(i32, i32)>,
    spans_age: u32,
    /// Dernier état connu de chaque agent, pour les notifications.
    last_states: std::collections::HashMap<String, State>,
    states_ready: bool,
    tray_on: bool,
    /// Agent à ouvrir automatiquement au prochain `WM_APP_OPEN_WAIT`.
    wait_open: Option<String>,
    /// Agent dont la popup a été ouverte automatiquement : refermée quand il n'attend plus.
    auto_opened: Option<String>,
}

static TASKBAR_CREATED_MSG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Exécute `f` sur l'état de l'appli, sauf si on est déjà dedans (message
/// réentrant envoyé par Windows pendant un SetWindowPos, par exemple).
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

unsafe fn make_format(dw: &IDWriteFactory, weight: DWRITE_FONT_WEIGHT, size: f32) -> Result<IDWriteTextFormat> {
    let f = dw.CreateTextFormat(
        w!("Segoe UI Variable Text"),
        None,
        weight,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        size,
        w!("fr-fr"),
    )?;
    f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    let sign = dw.CreateEllipsisTrimmingSign(&f)?;
    let trimming = DWRITE_TRIMMING {
        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
        delimiter: 0,
        delimiterCount: 0,
    };
    f.SetTrimming(&trimming, &sign)?;
    Ok(f)
}

/// Rectangle de la barre des tâches principale.
fn taskbar_rect() -> Option<RECT> {
    unsafe {
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
        let mut tb = RECT::default();
        GetWindowRect(taskbar, &mut tb).ok()?;
        Some(tb)
    }
}

/// Zone des icônes système (horloge, réseau…) dans la barre des tâches.
fn tray_rect() -> Option<RECT> {
    unsafe {
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
        let tray = FindWindowExW(taskbar, None, w!("TrayNotifyWnd"), PCWSTR::null()).ok()?;
        let mut r = RECT::default();
        GetWindowRect(tray, &mut r).ok()?;
        Some(r)
    }
}

/// Copie `s` dans un tampon UTF-16 fixe, terminé par un zéro.
fn copy_wide(dst: &mut [u16], s: &str) {
    let mut n = 0;
    for (i, ch) in s.encode_utf16().take(dst.len().saturating_sub(1)).enumerate() {
        dst[i] = ch;
        n = i + 1;
    }
    dst[n] = 0;
}

/// Ouvre la fenêtre de réglages (un processus à part).
fn open_settings() {
    if let Ok(exe) = std::env::current_exe() {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new(exe).arg("settings").creation_flags(CREATE_NO_WINDOW).spawn();
    }
}

/// Position de la barre : `x` est son centre horizontal, `bottom` son bord bas, en pixels écran.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Anchor {
    x: i32,
    bottom: i32,
}

impl Anchor {
    fn left(&self, width: i32) -> i32 {
        self.x - width / 2
    }
}

/// Position centrée horizontalement et verticalement dans la barre des tâches.
fn centered_anchor(taskbar: &RECT, h: i32) -> Anchor {
    Anchor {
        x: (taskbar.left + taskbar.right) / 2,
        bottom: taskbar.bottom - (taskbar.bottom - taskbar.top - h) / 2,
    }
}

impl App {
    unsafe fn new(hwnd: HWND) -> Result<App> {
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let s = settings::load();
        let m = Metrics::for_size(s.size);
        let fmt_name = make_format(&dw, DWRITE_FONT_WEIGHT_SEMI_BOLD, m.name_size)?;
        let fmt_status = make_format(&dw, DWRITE_FONT_WEIGHT_NORMAL, m.status_size)?;
        let dpi = GetDpiForWindow(hwnd).max(96);
        let mut app = App {
            hwnd,
            d2d,
            dw,
            fmt_name,
            fmt_status,
            rt: None,
            mem_dc: HDC::default(),
            dib: HBITMAP::default(),
            surface_size: (0, 0),
            render_pending: std::cell::Cell::new(false),
            dpi,
            agents: Vec::new(),
            subs: Vec::new(),
            views: Vec::new(),
            items: Vec::new(),
            width: 0.0,
            win_w: 0.0,
            keys: Vec::new(),
            tgt_ref: Vec::new(),
            cur_ref: Vec::new(),
            appear: Vec::new(),
            laid_views: Vec::new(),
            laid_out: false,
            ghosts: Vec::new(),
            puffs: Vec::new(),
            motion_on: false,
            quota: None,
            hover: None,
            tracking_mouse: false,
            anchor: Anchor { x: 0, bottom: 0 },
            hidden: false,
            animations_enabled: true,
            anim_on: false,
            tick: 0,
            light: s.light(),
            s,
            s_stamp: settings::modified(),
            m,
            spans: Vec::new(),
            spans_age: u32::MAX,
            last_states: std::collections::HashMap::new(),
            states_ready: false,
            wait_open: None,
            auto_opened: None,
            tray_on: false,
        };
        app.anchor = app.compute_anchor(0);
        Ok(app)
    }

    /// Relit les réglages si le fichier a changé ; renvoie vrai s'il faut tout redessiner.
    fn reload_settings(&mut self) -> bool {
        let stamp = settings::modified();
        if stamp == self.s_stamp {
            return false;
        }
        self.s_stamp = stamp;
        let s = settings::load();
        if s == self.s {
            return false;
        }
        let m = Metrics::for_size(s.size);
        if m != self.m {
            unsafe {
                if let (Ok(n), Ok(st)) = (
                    make_format(&self.dw, DWRITE_FONT_WEIGHT_SEMI_BOLD, m.name_size),
                    make_format(&self.dw, DWRITE_FONT_WEIGHT_NORMAL, m.status_size),
                ) {
                    self.fmt_name = n;
                    self.fmt_status = st;
                }
            }
            self.m = m;
        }
        if s.position != self.s.position {
            self.spans_age = u32::MAX;
            // Le repère des animations change : on repart d'une mise en page nette.
            self.laid_out = false;
            self.ghosts.clear();
            self.puffs.clear();
        }
        self.s = s;
        self.views.clear();
        self.update_tray();
        true
    }

    /// Icône dans la zone de notification, seulement si une notification est activée.
    fn update_tray(&mut self) {
        let want = self.s.notify_wait || self.s.notify_done;
        if want == self.tray_on {
            return;
        }
        unsafe {
            let mut nid = self.tray_data();
            if want {
                nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
                self.tray_on = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
            } else {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                self.tray_on = false;
            }
            // Windows garde sa propre copie de l'icône.
            let _ = DestroyIcon(nid.hIcon);
        }
    }

    fn tray_data(&self) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: octo::icon(16),
            ..Default::default()
        };
        copy_wide(&mut nid.szTip, "Claude Agent Bar");
        nid
    }

    /// Notification Windows (bulle de l'icône, affichée en toast sous Windows 11).
    fn notify(&self, title: &str, body: &str) {
        if !self.tray_on {
            return;
        }
        let mut nid = self.tray_data();
        nid.uFlags = NIF_INFO;
        copy_wide(&mut nid.szInfoTitle, title);
        copy_wide(&mut nid.szInfo, if body.is_empty() { " " } else { body });
        nid.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON;
        if !self.s.notify_sound {
            nid.dwInfoFlags |= NIIF_NOSOUND;
        }
        nid.hBalloonIcon = octo::icon(32);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            let _ = DestroyIcon(nid.hIcon);
            let _ = DestroyIcon(nid.hBalloonIcon);
        }
    }

    /// Prévient quand un agent se met à attendre ou finit.
    fn check_transitions(&mut self) {
        let mut seen = std::collections::HashMap::new();
        let now = status::now();
        for a in &self.agents {
            let prev = self.last_states.get(&a.id).copied();
            if self.states_ready && prev != Some(a.state) && !self.s.silenced(&a.project, now) {
                let name = self.s.display_name(&a.project).to_string();
                if a.state == State::Wait && self.s.popup_on_wait && !self.hidden {
                    self.wait_open = Some(a.id.clone());
                    unsafe {
                        let _ = PostMessageW(self.hwnd, WM_APP_OPEN_WAIT, WPARAM(0), LPARAM(0));
                    }
                }
                if a.state == State::Wait && self.s.notify_wait {
                    let body = if a.detail.is_empty() { "Claude a besoin de toi." } else { a.detail.as_str() };
                    self.notify(&format!("{name} attend ta réponse"), body);
                } else if a.state == State::Done && self.s.notify_done && matches!(prev, Some(State::Work) | Some(State::Wait)) {
                    self.notify(&format!("{name} a fini"), "La tâche est terminée.");
                }
            }
            seen.insert(a.id.clone(), a.state);
        }
        self.last_states = seen;
        self.states_ready = true;
    }

    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    fn height_px(&self) -> i32 {
        (H * self.scale()).ceil() as i32
    }

    /// Centrée verticalement dans la barre des tâches ; à gauche, au centre ou
    /// à droite selon le réglage. `w` est la largeur de la fenêtre en pixels.
    fn compute_anchor(&self, w: i32) -> Anchor {
        let h = self.height_px();
        if let Some(taskbar) = taskbar_rect() {
            let horizontal = taskbar.right - taskbar.left > taskbar.bottom - taskbar.top;
            if horizontal {
                let mut a = centered_anchor(&taskbar, h);
                let gap = (8.0 * self.scale()).round() as i32;
                let tol = (24.0 * self.scale()).round() as i32;
                match self.s.position {
                    Position::Center => {}
                    Position::Left => {
                        a.x = left_cluster_end(&self.spans, taskbar.left, tol) + gap + w / 2;
                    }
                    Position::Right => {
                        let limit = tray_rect().map(|t| t.left).filter(|&l| l > taskbar.left).unwrap_or(taskbar.right);
                        a.x = right_cluster_start(&self.spans, limit, tol) - gap - (w - w / 2);
                    }
                }
                return a;
            }
        }
        // Barre des tâches verticale ou introuvable : centrée en bas de l'écran.
        let mut work = RECT::default();
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut work as *mut RECT as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        Anchor {
            x: (work.left + work.right) / 2,
            bottom: work.bottom - (12.0 * self.scale()) as i32,
        }
    }

    /// La barre des tâches passe devant les autres fenêtres « toujours
    /// au premier plan » quand on clique dessus : on repasse devant elle.
    fn raise(&self) {
        if self.hidden {
            return;
        }
        unsafe {
            // Ne repasse devant que si c'est la barre des tâches qui nous couvre,
            // pour ne pas se battre avec les autres fenêtres au premier plan.
            let Ok(taskbar) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) else { return };
            let mut above = GetWindow(self.hwnd, GW_HWNDPREV);
            let mut covered = false;
            for _ in 0..64 {
                match above {
                    Ok(h) if !h.is_invalid() => {
                        if h == taskbar {
                            covered = true;
                            break;
                        }
                        above = GetWindow(h, GW_HWNDPREV);
                    }
                    _ => break,
                }
            }
            if !covered {
                return;
            }
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    fn measure(&self, text: &str, format: &IDWriteTextFormat) -> f32 {
        unsafe {
            let Ok(layout) = self.dw.CreateTextLayout(&wide(text), format, 2000.0, 100.0) else {
                return 0.0;
            };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() {
                m.widthIncludingTrailingWhitespace
            } else {
                0.0
            }
        }
    }

    /// Taille de l'avatar d'une case : (pixel, largeur, hauteur), plus petit pour un sous-agent.
    fn octo_size(&self, v: &View) -> (f32, f32, f32) {
        let m = self.m;
        if v.sub.is_some() {
            (m.px * SUB_SCALE, (m.octo_w * SUB_SCALE).ceil(), m.octo_h * SUB_SCALE)
        } else {
            (m.px, m.octo_w, m.octo_h)
        }
    }

    /// Centre de l'avatar d'une case posée en `x` (relatif à la fenêtre).
    /// Un sous-agent est posé en bas, à côté de la pieuvre de sa session.
    fn octo_center(&self, v: &View, x: f32) -> (f32, f32) {
        let (_, ow, oh) = self.octo_size(v);
        if v.sub.is_some() {
            (x + SUB_PAD + ow / 2.0, H / 2.0 + self.m.octo_h / 2.0 - oh / 2.0)
        } else {
            (x + ITEM_L + ow / 2.0, H / 2.0)
        }
    }

    /// Décalage du point d'ancrage dans une fenêtre de largeur `w` : les
    /// positions animées sont gardées par rapport à ce point, qui ne bouge
    /// pas à l'écran quand la fenêtre change de largeur.
    fn ref_off(&self, w: f32) -> f32 {
        match self.s.position {
            Position::Left => 0.0,
            Position::Center => w / 2.0,
            Position::Right => w,
        }
    }

    /// Recalcule la largeur de chaque agent puis redimensionne la fenêtre.
    /// Les cases qui arrivent ou partent sont animées.
    fn relayout(&mut self) {
        let m = self.m;
        let mut items = Vec::with_capacity(self.views.len());
        let mut x = PAD;
        for (i, v) in self.views.iter().enumerate() {
            // Un sous-agent colle à sa session, à sa gauche.
            if i > 0 && self.views[i - 1].sub.is_none() {
                x += GAP;
            }
            let (_, octo_w, _) = self.octo_size(v);
            let (w, text_w) = if v.sub.is_some() {
                (SUB_PAD + octo_w + SUB_PAD, 0.0)
            } else if !self.s.show_text && !v.overflow {
                (ITEM_L + octo_w + ITEM_L, 0.0)
            } else {
                let name_w = self.measure(&v.name, &self.fmt_name);
                let dot_w = if v.overflow { 0.0 } else { m.dot_w };
                let mut label_w = dot_w + self.measure(&v.label, &self.fmt_status);
                // Le quota montre au survol quand il repart à zéro : on lui fait la place.
                if is_quota(v) {
                    label_w = label_w.max(dot_w + self.measure(&v.detail, &self.fmt_status));
                }
                let text_w = name_w.max(label_w).min(TEXT_MAX).ceil();
                let w = if v.overflow { ITEM_R + text_w + ITEM_R } else { ITEM_L + octo_w + m.item_mid + text_w + ITEM_R };
                (w, text_w)
            };
            items.push(Item { x, w, text_w });
            x += w;
        }
        let width = x + PAD;
        let animate = self.laid_out && self.animations_enabled && !self.hidden;
        let off = self.ref_off(width);
        let keys: Vec<String> = self.views.iter().map(view_key).collect();

        let mut tgt_ref = Vec::with_capacity(items.len());
        let mut cur_ref = Vec::with_capacity(items.len());
        let mut appear = Vec::with_capacity(items.len());
        let mut puffs = Vec::new();
        for (i, (k, it)) in keys.iter().zip(&items).enumerate() {
            let tgt = it.x - off;
            tgt_ref.push(tgt);
            match self.keys.iter().position(|o| o == k) {
                Some(p) if animate => {
                    cur_ref.push(self.cur_ref[p]);
                    appear.push(self.appear[p]);
                }
                _ => {
                    cur_ref.push(tgt);
                    let fresh = animate && !k.starts_with('#');
                    appear.push(if fresh { 0.0 } else { 1.0 });
                    if fresh {
                        let v = &self.views[i];
                        let (cx, cy) = self.octo_center(v, it.x);
                        puffs.push(Puff { x_ref: cx - off, y: cy, size: self.octo_size(v).1, t: 0.0 });
                    }
                }
            }
        }
        if animate {
            let old_off = self.ref_off(self.win_w);
            for (p, k) in self.keys.iter().enumerate() {
                if keys.contains(k) || k.starts_with('#') {
                    continue;
                }
                let (Some(v), Some(it)) = (self.laid_views.get(p), self.items.get(p)) else { continue };
                let (cx, cy) = self.octo_center(v, it.x);
                puffs.push(Puff { x_ref: cx - old_off, y: cy, size: self.octo_size(v).1, t: 0.0 });
                self.ghosts.push(Ghost { view: v.clone(), item: it.clone(), x_ref: self.cur_ref[p], t: 0.0 });
            }
        } else {
            self.ghosts.clear();
            self.puffs.clear();
        }
        self.puffs.extend(puffs);

        self.items = items;
        self.keys = keys;
        self.tgt_ref = tgt_ref;
        self.cur_ref = cur_ref;
        self.appear = appear;
        self.laid_views = self.views.clone();
        self.laid_out = true;
        self.width = width;
        let moving = self.cur_ref.iter().zip(&self.tgt_ref).any(|(c, t)| (c - t).abs() > 0.25)
            || self.appear.iter().any(|&a| a < 1.0)
            || !self.ghosts.is_empty()
            || !self.puffs.is_empty();
        // Pendant l'animation, la fenêtre garde la place des cases qui bougent,
        // plus une marge pour que la fumée ne soit pas coupée au bord.
        self.win_w = if animate && moving {
            let margin = if self.puffs.is_empty() { 0.0 } else { 2.0 * self.m.octo_w };
            self.win_w.max(width + margin)
        } else {
            width
        };
        self.update_disp();
        self.place();
        if moving {
            self.start_motion();
        }
    }

    /// Positions affichées (relatives à la fenêtre) depuis le repère d'ancrage.
    fn update_disp(&mut self) {
        let off = self.ref_off(self.win_w);
        for (it, c) in self.items.iter_mut().zip(&self.cur_ref) {
            it.x = c + off;
        }
    }

    fn start_motion(&mut self) {
        if !self.motion_on {
            self.motion_on = true;
            unsafe {
                SetTimer(self.hwnd, TIMER_MOTION, MOTION_MS, None);
            }
        }
    }

    /// Une image d'animation : glissement des cases, apparitions, départs, fumée.
    fn step_motion(&mut self) {
        let dt = MOTION_MS as f32;
        let mut busy = false;
        for (c, t) in self.cur_ref.iter_mut().zip(&self.tgt_ref) {
            let d = t - *c;
            if d.abs() > 0.25 {
                *c += d * 0.22;
                busy = true;
            } else {
                *c = *t;
            }
        }
        for a in &mut self.appear {
            if *a < 1.0 {
                *a = (*a + dt / APPEAR_MS).min(1.0);
                busy = true;
            }
        }
        for g in &mut self.ghosts {
            g.t += dt / VANISH_MS;
        }
        self.ghosts.retain(|g| g.t < 1.0);
        for p in &mut self.puffs {
            p.t += dt / PUFF_MS;
        }
        self.puffs.retain(|p| p.t < 1.0);
        busy |= !self.ghosts.is_empty() || !self.puffs.is_empty();
        if !busy {
            self.motion_on = false;
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_MOTION);
            }
            if self.win_w != self.width {
                self.win_w = self.width;
                self.update_disp();
                self.place();
                return;
            }
        }
        self.update_disp();
        self.invalidate();
    }

    fn window_width_px(&self) -> i32 {
        (self.win_w * self.scale()).ceil() as i32
    }

    fn place(&mut self) {
        let w = self.window_width_px();
        self.anchor = self.compute_anchor(w);
        let h = self.height_px();
        let a = self.anchor;
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, a.left(w), a.bottom - h, w, h, SWP_NOACTIVATE);
        }
        self.invalidate();
    }

    /// Demande un redessin. Une fenêtre à transparence par pixel ne reçoit
    /// pas de WM_PAINT : on se poste un message, une seule fois par vague.
    fn invalidate(&self) {
        if !self.render_pending.replace(true) {
            unsafe {
                let _ = PostMessageW(self.hwnd, WM_APP_RENDER, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Relit les fichiers d'état ; ne redessine que si l'affichage change.
    fn poll(&mut self) {
        unsafe {
            // Masquée pendant un jeu, une vidéo plein écran ou une présentation.
            let busy = matches!(
                SHQueryUserNotificationState(),
                Ok(s) if s == QUNS_BUSY || s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE
            );
            if busy != self.hidden {
                self.hidden = busy;
                let _ = ShowWindow(self.hwnd, if busy { SW_HIDE } else { SW_SHOWNOACTIVATE });
            }
            let mut anim = BOOL(1);
            let _ = SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some(&mut anim as *mut BOOL as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
            self.animations_enabled = anim.as_bool() && self.s.animations;
        }
        self.raise();

        let mut redraw = self.reload_settings();
        let light = self.s.light();
        if light != self.light {
            self.light = light;
            redraw = true;
        }
        // Positions Gauche et Droite : les boutons de la barre des tâches bougent
        // quand on ouvre des applis, on les relit toutes les 3 s.
        if self.s.position != Position::Center {
            self.spans_age = self.spans_age.saturating_add(1);
            if self.spans_age >= 6 {
                self.spans_age = 0;
                if let (Ok(h), Some(tb)) = (unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }, taskbar_rect()) {
                    self.spans = taskbar_spans(h, &tb);
                }
            }
        }

        let now = status::now();
        let mut agents = status::load_all();
        // Interruption (Échap) : aucun hook ne part, on la lit dans le transcript.
        for a in agents.iter_mut().filter(|a| a.state == State::Work) {
            if !transcript::interrupted(a) {
                continue;
            }
            // Relu juste avant d'écrire, pour ne pas écraser un hook arrivé entre-temps.
            if status::read(&a.id).is_some_and(|f| f.state == State::Work && f.since == a.since) {
                a.state = State::Idle;
                a.detail = "Interrompu".to_string();
                a.since = now;
                a.updated = now;
                status::write(a);
            }
        }
        // Agents qui ont fini depuis longtemps : retirés.
        if self.s.remove_done_after > 0 {
            let limit = self.s.remove_done_after as u64 * 60;
            agents.retain(|a| {
                let old = a.state == State::Done && now.saturating_sub(a.since) > limit;
                if old {
                    status::remove(&a.id);
                }
                !old
            });
        }
        let subs = subagents::collect(&agents, now);
        {
            // La popup peut afficher une session ou l'un de ses sous-agents.
            let mut shown = agents.clone();
            shown.extend(subs.iter().filter_map(|x| x.as_agent(agents.iter().find(|a| a.id == x.parent)?)));
            popup::sync_agents(&shown);
        }
        let q = if self.s.quota_style == QuotaStyle::Off {
            None
        } else {
            let q = quota::load(now);
            match self.s.quota_window {
                QuotaWindow::FiveHour => q.five_hour,
                QuotaWindow::SevenDay => q.seven_day,
            }
        };
        // Redessin seulement quand ce qui est affiché change : pourcentage
        // arrondi, ou nombre de lignes remplies de la pieuvre.
        let shown = |w: Option<quota::Window>| {
            w.map(|w| (w.pct.round() as i32, mascot_rows_filled(w.pct), ring_cells(11, w.pct).iter().filter(|c| c.2).count()))
        };
        if shown(q) != shown(self.quota) {
            redraw = true;
        }
        self.quota = q;
        let views = build_views(&agents, &subs, q, now, &self.s);
        self.agents = agents;
        self.subs = subs;
        self.check_transitions();
        // Popup ouverte d'office : refermée dès que l'agent n'attend plus.
        if let Some(id) = &self.auto_opened {
            if !self.agents.iter().any(|a| &a.id == id && a.state == State::Wait) {
                popup::hide_if_open_for(id);
                self.auto_opened = None;
            } else if !popup::is_open_for(id) {
                self.auto_opened = None;
            }
        }
        if views != self.views || redraw {
            // La case survolée garde le survol même si elle change de place.
            let hovered = self.hover.and_then(|i| self.views.get(i)).map(view_key);
            self.views = views;
            let remapped = hovered.and_then(|k| self.views.iter().position(|v| view_key(v) == k));
            if remapped.is_none() && self.hover.is_some() {
                unsafe {
                    let _ = KillTimer(self.hwnd, TIMER_HOVER);
                }
            }
            self.hover = remapped;
            self.relayout();
            self.invalidate();
        } else if self.compute_anchor(self.window_width_px()) != self.anchor {
            self.place();
        }

        // Le minuteur d'animation ne tourne que si une pieuvre doit bouger.
        let need = self.animations_enabled
            && !self.hidden
            && self.views.iter().any(|v| !is_quota(v) && matches!(v.state, State::Work | State::Wait));
        if need != self.anim_on {
            self.anim_on = need;
            unsafe {
                if need {
                    SetTimer(self.hwnd, TIMER_ANIM, ANIM_MS, None);
                } else {
                    let _ = KillTimer(self.hwnd, TIMER_ANIM);
                }
            }
            self.invalidate();
        }
    }

    fn item_at(&self, x_dip: f32) -> Option<usize> {
        self.items.iter().position(|it| x_dip >= it.x && x_dip < it.x + it.w)
    }

    fn item_at_screen(&self, x: i32, y: i32) -> Option<usize> {
        let mut pt = POINT { x, y };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut pt);
        }
        self.item_at(pt.x as f32 / self.scale())
    }

    fn on_mouse_move(&mut self, x_px: i32) {
        let hover = self.item_at(x_px as f32 / self.scale());
        if hover != self.hover {
            self.hover = hover;
            self.invalidate();
            // Réglage « Ouvrir la popup : Survol » : après un court arrêt sur un agent.
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_HOVER);
                let on_agent = hover.and_then(|i| self.views.get(i)).is_some_and(|v| v.agent.is_some());
                if self.s.popup_on_hover && on_agent {
                    SetTimer(self.hwnd, TIMER_HOVER, HOVER_MS, None);
                }
            }
        }
        if !self.tracking_mouse {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            self.tracking_mouse = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
    }

    fn on_mouse_leave(&mut self) {
        self.tracking_mouse = false;
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_HOVER);
        }
        if self.hover.take().is_some() {
            self.invalidate();
        }
    }

    fn on_dpi_changed(&mut self, dpi: u32) {
        self.dpi = dpi.max(96);
        if let Some(rt) = &self.rt {
            unsafe { rt.SetDpi(self.dpi as f32, self.dpi as f32) };
        }
        self.relayout();
        self.invalidate();
    }

    /// Décalage vertical et image des tentacules pour l'animation en cours.
    fn anim_for(&self, state: State) -> (f32, bool) {
        if !self.anim_on {
            return (0.0, false);
        }
        match state {
            State::Work => (if (self.tick / 2) % 2 == 1 { -self.m.px } else { 0.0 }, self.tick % 2 == 1),
            State::Wait => (if (self.tick / 3) % 2 == 1 { -self.m.px } else { 0.0 }, false),
            _ => (0.0, false),
        }
    }

    unsafe fn create_target(&self) -> Option<ID2D1DCRenderTarget> {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: self.dpi as f32,
            dpiY: self.dpi as f32,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        self.d2d.CreateDCRenderTarget(&props).ok()
    }

    /// Image 32 bits en mémoire, à la taille de la fenêtre, où l'on dessine
    /// avant de la donner à Windows avec sa transparence.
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

    fn render(&mut self) {
        unsafe {
            let mut wr = RECT::default();
            if GetWindowRect(self.hwnd, &mut wr).is_err() {
                return;
            }
            let (w, h) = ((wr.right - wr.left).max(1), (wr.bottom - wr.top).max(1));
            if !self.ensure_surface(w, h) {
                return;
            }
            if self.rt.is_none() {
                self.rt = self.create_target();
            }
            let Some(rt) = self.rt.clone() else { return };
            if rt.BindDC(self.mem_dc, &RECT { left: 0, top: 0, right: w, bottom: h }).is_err() {
                return;
            }
            let Ok(brush) = rt.CreateSolidColorBrush(&rgba(0, 0, 0, 1.0), None) else {
                return;
            };

            rt.BeginDraw();
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            // Pas de fond visible. Une opacité de 1/255 garde la fenêtre
            // cliquable partout (Windows laisse passer les clics sur les pixels
            // totalement transparents).
            rt.Clear(Some(&rgba(0, 0, 0, 1.0 / 255.0)));

            let off = self.ref_off(self.win_w);
            for g in &self.ghosts {
                let it = Item { x: g.x_ref + off, ..g.item.clone() };
                self.draw_item(&rt, &brush, usize::MAX, &g.view, &it, -g.t);
            }
            for (i, (view, item)) in self.views.iter().zip(&self.items).enumerate() {
                self.draw_item(&rt, &brush, i, view, item, self.appear.get(i).copied().unwrap_or(1.0));
            }
            self.draw_puffs(&rt, &brush);

            if let Err(e) = rt.EndDraw(None, None) {
                if e.code() == D2DERR_RECREATE_TARGET {
                    self.rt = None;
                }
                return;
            }

            let size = SIZE { cx: w, cy: h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                HDC::default(),
                None,
                Some(&size),
                self.mem_dc,
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }

    /// Icône du quota centrée en (cx, cy) : jauge circulaire ou mascotte qui
    /// se remplit, en pixels de taille `px`, couleur selon le niveau.
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_quota_icon(&self, rt: &ID2D1DCRenderTarget, brush: &ID2D1SolidColorBrush, cx: f32, cy: f32, px: f32, pct: f32, fade: f32) {
        let (lr, lg, lb) = quota::level_rgb(pct);
        let empty = if self.light { rgba(0, 0, 0, 0.14 * fade) } else { rgba(255, 255, 255, 0.16 * fade) };
        rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
        let cell = |x: f32, y: f32, color: D2D1_COLOR_F| {
            brush.SetColor(&color);
            rt.FillRectangle(&rect(x, y, x + px, y + px), brush);
        };
        brush.SetOpacity(1.0);
        match self.s.quota_style {
            QuotaStyle::Ring => {
                let n = 11;
                let (ox, oy) = (cx - n as f32 * px / 2.0, cy - n as f32 * px / 2.0);
                for (x, y, on) in ring_cells(n, pct) {
                    let c = if on { rgba(lr, lg, lb, fade) } else { empty };
                    cell(ox + x as f32 * px, oy + y as f32 * px, c);
                }
            }
            _ => {
                let (ox, oy) = (cx - 12.0 * px / 2.0, cy - 11.0 * px / 2.0);
                let filled = mascot_rows_filled(pct);
                let (dr, dg, db) = octo::color(b'S', (lr, lg, lb)).unwrap_or((lr, lg, lb));
                for (ry, row) in QUOTA_MASCOT.iter().enumerate() {
                    for (rx, ch) in row.bytes().enumerate() {
                        let c = match ch {
                            b'K' => rgba(dr, dg, db, fade),
                            b'I' if ry + filled >= 10 => rgba(lr, lg, lb, fade),
                            b'I' => empty,
                            b'W' => rgba(0xFA, 0xF9, 0xF5, fade),
                            b'P' => rgba(0x14, 0x14, 0x13, fade),
                            _ => continue,
                        };
                        cell(ox + rx as f32 * px, oy + ry as f32 * px, c);
                    }
                }
            }
        }
    }

    /// Nuages de fumée en pixels : des boules qui s'écartent, montent et s'effacent.
    unsafe fn draw_puffs(&self, rt: &ID2D1DCRenderTarget, brush: &ID2D1SolidColorBrush) {
        if self.puffs.is_empty() {
            return;
        }
        let off = self.ref_off(self.win_w);
        let px = self.m.px.max(2.0);
        let (r, g, b) = if self.light { (0x9A, 0x9E, 0xA6) } else { (0xE4, 0xE4, 0xE7) };
        rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
        let snap = |v: f32| (v / px).round() * px;
        let disc = |cx: f32, cy: f32, cells: i32, alpha: f32| {
            brush.SetColor(&rgba(r, g, b, alpha));
            for dy in -cells..=cells {
                for dx in -cells..=cells {
                    if dx * dx + dy * dy <= cells * cells + cells / 2 {
                        let x = snap(cx) + dx as f32 * px;
                        let y = snap(cy) + dy as f32 * px;
                        rt.FillRectangle(&rect(x, y, x + px, y + px), brush);
                    }
                }
            }
        };
        for p in &self.puffs {
            let t = p.t.clamp(0.0, 1.0);
            let e = ease_out_cubic(t);
            let (cx, cy) = (p.x_ref + off, p.y);
            // Éclair central au tout début.
            if t < 0.22 {
                let k = 1.0 - t / 0.22;
                disc(cx, cy, ((p.size / px) * 0.28 * k).round() as i32 + 1, 0.85 * k);
            }
            let alpha = (1.0 - t).powf(1.4) * 0.9;
            let cells = ((1.0 - t) * 2.2).round() as i32;
            for k in 0..8 {
                let ang = k as f32 * std::f32::consts::FRAC_PI_4 + 0.35;
                // Aplati en hauteur pour tenir dans les 48 px de la fenêtre.
                let rad = p.size.min(28.0) * (0.2 + 0.75 * e);
                let bx = cx + ang.cos() * rad;
                let by = cy + ang.sin() * rad * 0.45 - e * px * 1.5;
                disc(bx, by, cells, alpha);
            }
        }
    }

    /// `phase` : 1 = case normale ; de 0 à 1 = elle apparaît ; de 0 à -1 = elle part.
    unsafe fn draw_item(&self, rt: &ID2D1DCRenderTarget, brush: &ID2D1SolidColorBrush, i: usize, v: &View, it: &Item, phase: f32) {
        let m = self.m;
        // `-0.0` (fantôme tout juste créé) compte comme un départ.
        let (fade, scale, lift) = if !phase.is_sign_negative() {
            let t = phase.min(1.0);
            (ease_out_cubic(t), ease_out_back(t).max(0.0), (1.0 - ease_out_cubic(t)) * 8.0)
        } else {
            let t = (-phase).min(1.0);
            (1.0 - t, (1.0 - t * t).max(0.0), t * t * 8.0)
        };
        if fade <= 0.0 {
            return;
        }
        let mid = H / 2.0;
        let (top, bottom) = (mid - m.box_h / 2.0, mid + m.box_h / 2.0);
        let box_ = rounded(rect(it.x, top, it.x + it.w, bottom), 6.0);
        let hovered = self.hover == Some(i);
        brush.SetOpacity(fade);

        rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        if v.state == State::Wait && !v.overflow && !is_quota(v) {
            brush.SetColor(&rgba(245, 165, 36, 0.16));
            rt.FillRoundedRectangle(&box_, brush);
            brush.SetColor(&rgba(245, 165, 36, 0.45));
            let inner = rounded(rect(it.x + 0.5, top + 0.5, it.x + it.w - 0.5, bottom - 0.5), 5.5);
            rt.DrawRoundedRectangle(&inner, brush, 1.0, None);
        }
        if hovered && !v.id.is_empty() && !v.id.starts_with('#') {
            brush.SetColor(&if self.light { rgba(0, 0, 0, 0.06) } else { rgba(255, 255, 255, 0.08) });
            rt.FillRoundedRectangle(&box_, brush);
        }

        let mut tx = it.x + ITEM_R;
        if is_quota(v) && !v.overflow {
            let (cx, cy) = self.octo_center(v, it.x);
            let pct = self.quota.map_or(0.0, |q| q.pct);
            self.draw_quota_icon(rt, brush, cx, cy + lift, m.px * scale, pct, fade);
            brush.SetOpacity(fade);
            tx = it.x + ITEM_L + m.octo_w + m.item_mid;
        } else if !v.overflow {
            // L'avatar, pixel par pixel, mis à l'échelle autour de son centre.
            let (bob, frame_b) = self.anim_for(v.state);
            let (px0, octo_w, octo_h0) = self.octo_size(v);
            let (cx, cy) = self.octo_center(v, it.x);
            let px = px0 * scale;
            let ox = cx - 12.0 * px / 2.0;
            let oy = cy - octo_h0 * scale / 2.0 + bob * (px0 / m.px) + lift;
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            brush.SetOpacity(fade * if v.id.is_empty() { 0.5 } else { 1.0 });
            for (ry, row) in octo::rows(v.look.0, v.state, frame_b).iter().enumerate() {
                for (cx, &ch) in row.iter().enumerate() {
                    if let Some((r, g, b)) = octo::color(ch, v.look.1) {
                        brush.SetColor(&rgba(r, g, b, 1.0));
                        let x = ox + cx as f32 * px;
                        let y = oy + ry as f32 * px;
                        rt.FillRectangle(&rect(x, y, x + px, y + px), brush);
                    }
                }
            }
            brush.SetOpacity(fade);
            tx = it.x + ITEM_L + octo_w + m.item_mid;
        }
        // Sous-agent ou mode « avatar seul » : pas de texte.
        if v.sub.is_some() || (!self.s.show_text && !v.overflow) {
            brush.SetOpacity(1.0);
            return;
        }

        // Nom du projet, puis point + état (ou dernière action au survol).
        brush.SetColor(&if self.light { rgba(0x1B, 0x1B, 0x1B, 1.0) } else { rgba(0xF4, 0xF4, 0xF5, 1.0) });
        rt.DrawText(
            &wide(&v.name),
            &self.fmt_name,
            &rect(tx, mid - m.half, tx + it.text_w, mid),
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );

        let (dot, text_color) = state_colors(v.state, self.light);
        let mut sx = tx;
        if !v.overflow {
            let dot_y = mid + m.half / 2.0;
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            brush.SetColor(&dot);
            rt.FillRoundedRectangle(&rounded(rect(tx, dot_y - m.dot / 2.0, tx + m.dot, dot_y + m.dot / 2.0), m.dot / 2.0), brush);
            sx += m.dot_w;
        }

        // Survol d'un de ses sous-agents : la session affiche ce qu'il fait.
        let sub_line = self.hovered_sub_of(i).map(|s| {
            let what = if s.label.is_empty() { &s.detail } else { &s.label };
            format!("{} · {}", s.name, what)
        });
        let show_detail = sub_line.is_some() || (hovered && !v.detail.is_empty());
        let line = sub_line.as_ref().unwrap_or(if hovered && !v.detail.is_empty() { &v.detail } else { &v.label });
        let detail_color = if self.light { rgba(0x3F, 0x3F, 0x46, 1.0) } else { rgba(0xD4, 0xD4, 0xD8, 1.0) };
        brush.SetColor(&if show_detail { detail_color } else { text_color });
        rt.DrawText(
            &wide(line),
            &self.fmt_status,
            &rect(sx, mid, tx + it.text_w, mid + m.half),
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        brush.SetOpacity(1.0);
    }

    /// Le sous-agent survolé, s'il appartient à la session de la case `i`
    /// (les sous-agents sont juste à gauche de leur session).
    fn hovered_sub_of(&self, i: usize) -> Option<&View> {
        let h = self.hover?;
        let v = self.views.get(h)?;
        v.sub?;
        let parent = (h + 1..self.views.len()).find(|&k| self.views[k].sub.is_none())?;
        (parent == i).then_some(v)
    }
}

/// L'agent sous le curseur au clic droit.
struct MenuTarget {
    id: String,
    name: String,
    project: String,
    window: u64,
}

/// « 1 h 05 », « 42 min ».
pub fn short_duration(secs: u64) -> String {
    let m = secs.div_ceil(60);
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m:02}"),
    }
}

/// Menu du clic droit. Renvoie la commande choisie (0 si aucune).
unsafe fn show_menu(hwnd: HWND, x: i32, y: i32, target: Option<&MenuTarget>, s: &Settings) -> usize {
    let Ok(menu) = CreatePopupMenu() else { return 0 };
    let mut labels: Vec<HSTRING> = Vec::new();
    let mut add = |m: HMENU, flags: MENU_ITEM_FLAGS, id: usize, text: String| {
        labels.push(HSTRING::from(text));
        let _ = AppendMenuW(m, flags, id, labels.last().unwrap());
    };
    let _ = AppendMenuW(menu, MF_STRING, CMD_NEW_AGENT, w!("Nouvel agent…"));
    let _ = AppendMenuW(menu, MF_STRING, CMD_NEW_CHAT, w!("Nouvelle discussion"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    if let Some(t) = target {
        let focus = if crate::host::is_alive(t.window) { MF_STRING } else { MF_STRING | MF_GRAYED };
        let _ = AppendMenuW(menu, focus, CMD_FOCUS, w!("Aller au terminal"));
        let mute = if s.is_muted(&t.project) { MF_STRING | MF_CHECKED } else { MF_STRING };
        add(menu, mute, CMD_MUTE, format!("Couper les notifications de « {} »", t.name));
        add(menu, MF_STRING, CMD_REMOVE, format!("Retirer « {} »", t.name));
    }
    let _ = AppendMenuW(menu, MF_STRING, CMD_REMOVE_DONE, w!("Retirer les agents qui ont fini"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

    // Ne pas déranger.
    if let Ok(dnd) = CreatePopupMenu() {
        let now = status::now();
        let quiet = crate::settings::in_quiet_hours(s.quiet_hours, crate::settings::local_minutes());
        if s.dnd_until > now {
            let state = if s.dnd_until == crate::settings::DND_FOREVER {
                "Activé jusqu'à ce que tu le désactives".to_string()
            } else {
                format!("Activé encore {}", short_duration(s.dnd_until - now))
            };
            add(dnd, MF_STRING | MF_GRAYED, 0, state);
            let _ = AppendMenuW(dnd, MF_STRING, CMD_DND_OFF, w!("Désactiver"));
        } else {
            if quiet {
                add(dnd, MF_STRING | MF_GRAYED, 0, format!("Heures calmes en cours (jusqu'à {} h)", s.quiet_hours % 100));
                let _ = AppendMenuW(dnd, MF_SEPARATOR, 0, PCWSTR::null());
            }
            let _ = AppendMenuW(dnd, MF_STRING, CMD_DND_HOUR, w!("Pendant 1 heure"));
            let _ = AppendMenuW(dnd, MF_STRING, CMD_DND_MORNING, w!("Jusqu'à demain 8 h"));
            let _ = AppendMenuW(dnd, MF_STRING, CMD_DND_FOREVER, w!("Jusqu'à ce que je le désactive"));
        }
        let on = s.dnd_until > now || quiet;
        let flags = if on { MF_POPUP | MF_CHECKED } else { MF_POPUP };
        add(menu, flags, dnd.0 as usize, "Ne pas déranger".to_string());
    }
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS, w!("Réglages…"));
    let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Quitter"));
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, x, y, 0, hwnd, None);
    let _ = DestroyMenu(menu);
    cmd.0 as usize
}

/// Modifie le fichier de réglages (la barre le relit au passage suivant).
fn change_settings(f: impl FnOnce(&mut Settings)) {
    let mut s = crate::settings::load();
    f(&mut s);
    let _ = s.save();
}

/// Ouvre le menu à (x, y) et exécute la commande choisie.
unsafe fn run_menu(hwnd: HWND, x: i32, y: i32) {
    let target = with_app(|a| {
        let v = a
            .item_at_screen(x, y)
            .and_then(|i| a.views.get(i))
            .filter(|v| !v.id.is_empty() && !v.id.starts_with('#') && v.sub.is_none())?;
        let agent = a.agents.iter().find(|ag| ag.id == v.id)?;
        Some(MenuTarget { id: v.id.clone(), name: v.name.clone(), project: agent.project.clone(), window: agent.window })
    })
    .flatten();
    let s = with_app(|a| a.s.clone()).unwrap_or_default();
    // Le menu fait tourner sa propre boucle de messages : on ne
    // garde pas l'état emprunté pendant qu'il est ouvert.
    match show_menu(hwnd, x, y, target.as_ref(), &s) {
        CMD_REMOVE => {
            if let Some(t) = &target {
                status::remove(&t.id);
            }
            with_app(|a| a.poll());
        }
        CMD_FOCUS => {
            if let Some(t) = &target {
                crate::host::focus(t.window);
            }
        }
        CMD_MUTE => {
            if let Some(t) = &target {
                change_settings(|s| {
                    let muted = s.is_muted(&t.project);
                    s.edit_project(&t.project, |p| p.muted = !muted);
                });
            }
        }
        CMD_DND_HOUR => change_settings(|s| s.dnd_until = status::now() + 3600),
        CMD_DND_MORNING => change_settings(|s| s.dnd_until = status::now() + crate::settings::secs_until_local_hour(8)),
        CMD_DND_FOREVER => change_settings(|s| s.dnd_until = crate::settings::DND_FOREVER),
        CMD_DND_OFF => change_settings(|s| s.dnd_until = 0),
        CMD_REMOVE_DONE => {
            status::remove_done();
            with_app(|a| a.poll());
        }
        CMD_SETTINGS => open_settings(),
        CMD_NEW_AGENT => {
            if let Some(cwd) = crate::owned::pick_folder(hwnd) {
                open_new_agent(hwnd, x, crate::owned::create(&cwd));
            }
        }
        CMD_NEW_CHAT => open_new_agent(hwnd, x, crate::owned::create_chat()),
        CMD_QUIT => {
            let _ = DestroyWindow(hwnd);
        }
        _ => {}
    }
}

/// Après « Nouvel agent… » ou « Nouvelle discussion » : ouvre la popup de
/// l'agent créé pour lui écrire.
unsafe fn open_new_agent(hwnd: HWND, x: i32, agent: Agent) {
    with_app(|a| a.poll());
    let idx = with_app(|a| a.views.iter().position(|v| v.id == agent.id)).flatten();
    if let Some(i) = idx {
        open_popup(hwnd, i, false);
    }
    if !popup::is_open_for(&agent.id) {
        // Case pas encore placée (ou regroupée dans « +N ») : on ancre au clic.
        let mut wr = RECT::default();
        let _ = GetWindowRect(hwnd, &mut wr);
        let dpi = with_app(|a| a.dpi).unwrap_or(96);
        popup::toggle(&agent, x, wr.top, dpi);
    }
}

/// Ouvre la popup de l'agent de la case `idx`. `toggle` : la referme si elle l'affiche déjà.
unsafe fn open_popup(hwnd: HWND, idx: usize, toggle: bool) {
    open_popup_with(hwnd, idx, toggle, false);
}

/// `passive` : sans prendre le focus (ouverture automatique).
unsafe fn open_popup_with(hwnd: HWND, idx: usize, toggle: bool, passive: bool) {
    let target = with_app(|a| {
        let scale = a.scale();
        let view = a.views.get(idx)?;
        let parent = a.agents.get(view.agent?)?;
        let agent = match view.sub {
            Some(_) => a.subs.iter().find(|x| x.id == view.id).and_then(|x| x.as_agent(parent)),
            None => None,
        }
        .unwrap_or_else(|| parent.clone());
        let item = a.items.get(idx)?;
        let mut wr = RECT::default();
        let _ = GetWindowRect(hwnd, &mut wr);
        let anchor_x = wr.left + ((item.x + item.w / 2.0) * scale).round() as i32;
        Some((agent, anchor_x, wr.top, a.dpi))
    })
    .flatten();
    if let Some((agent, anchor_x, bar_top, dpi)) = target {
        if passive {
            popup::show_passive(&agent, anchor_x, bar_top, dpi);
        } else if toggle || !popup::is_open_for(&agent.id) {
            popup::toggle(&agent, anchor_x, bar_top, dpi);
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCHITTEST => LRESULT(HTCLIENT as isize),
            WM_APP_RENDER => {
                with_app(|a| {
                    a.render_pending.set(false);
                    a.render();
                });
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_TIMER => {
                match wparam.0 {
                    TIMER_POLL => {
                        with_app(|a| a.poll());
                    }
                    TIMER_ANIM => {
                        with_app(|a| {
                            a.tick = a.tick.wrapping_add(1);
                            a.invalidate();
                        });
                    }
                    TIMER_MOTION => {
                        with_app(|a| a.step_motion());
                    }
                    TIMER_HOVER => {
                        let _ = KillTimer(hwnd, TIMER_HOVER);
                        if let Some(idx) = with_app(|a| a.hover).flatten() {
                            open_popup(hwnd, idx, false);
                        }
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let x = lo_word_signed(lparam.0);
                with_app(|a| a.on_mouse_move(x));
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                with_app(|a| a.on_mouse_leave());
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let x = lo_word_signed(lparam.0);
                if let Some(idx) = with_app(|a| a.item_at(x as f32 / a.scale())).flatten() {
                    open_popup(hwnd, idx, true);
                }
                LRESULT(0)
            }
            WM_CONTEXTMENU => {
                let (mut x, mut y) = (lo_word_signed(lparam.0), hi_word_signed(lparam.0));
                if x == -1 && y == -1 {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    (x, y) = (pt.x, pt.y);
                }
                run_menu(hwnd, x, y);
                LRESULT(0)
            }
            WM_APP_OPEN_WAIT => {
                // Pas par-dessus une popup déjà ouverte : on ne coupe pas une lecture.
                let target = with_app(|a| {
                    let id = a.wait_open.take()?;
                    let idx = a.views.iter().position(|v| v.id == id && v.sub.is_none())?;
                    Some((id, idx))
                })
                .flatten();
                if let Some((id, idx)) = target {
                    if !popup::is_open() {
                        open_popup_with(hwnd, idx, false, true);
                        if popup::is_open_for(&id) {
                            with_app(|a| a.auto_opened = Some(id));
                        }
                    }
                }
                LRESULT(0)
            }
            WM_APP_TRAY => {
                match (lparam.0 & 0xFFFF) as u32 {
                    WM_LBUTTONUP => open_settings(),
                    WM_RBUTTONUP => {
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        run_menu(hwnd, pt.x, pt.y);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_DISPLAYCHANGE => {
                with_app(|a| a.place());
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let dpi = (wparam.0 & 0xFFFF) as u32;
                with_app(|a| a.on_dpi_changed(dpi));
                LRESULT(0)
            }
            WM_DESTROY => {
                with_app(|a| {
                    if a.tray_on {
                        let nid = a.tray_data();
                        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                        let _ = DestroyIcon(nid.hIcon);
                        a.tray_on = false;
                    }
                });
                popup::destroy();
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => {
                let tc = TASKBAR_CREATED_MSG.load(std::sync::atomic::Ordering::Relaxed);
                if tc != 0 && msg == tc {
                    if let Ok(tb) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) {
                        SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, tb.0 as isize);
                    }
                    with_app(|a| {
                        // L'explorateur a redémarré : l'icône de notification est à remettre.
                        a.tray_on = false;
                        a.update_tray();
                        a.spans_age = u32::MAX;
                        a.place();
                        a.raise();
                    });
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
    }
}

/// Appelé quand une autre fenêtre passe au premier plan (la barre des tâches
/// après un clic, par exemple) : la mini-barre repasse aussitôt devant.
unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    with_app(|a| a.raise());
}

pub fn run() -> Result<()> {
    unsafe {
        // Une seule barre à la fois.
        let _mutex = CreateMutexW(None, true, w!("Local\\ClaudeAgentBar"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }

        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = w!("ClaudeAgentBar");
        let wc = WNDCLASSW {
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hInstance: instance,
            lpszClassName: class,
            lpfnWndProc: Some(wndproc),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let taskbar = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).unwrap_or_default();
        let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        // Passer `Shell_TrayWnd` comme fenêtre propriétaire d'un `WS_POPUP` garantit
        // que Windows garde la mini-barre au-dessus de la barre des tâches à chaque
        // clic, sans clignotement ni frame cachée.
        let make_window = |owner: HWND| {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class,
                w!("Claude Agent Bar"),
                WS_POPUP,
                0,
                0,
                200,
                48,
                owner,
                None,
                instance,
                None,
            )
        };
        let hwnd = make_window(taskbar).or_else(|_| make_window(HWND::default()))?;
        TASKBAR_CREATED_MSG.store(taskbar_created_msg, std::sync::atomic::Ordering::Relaxed);

        let app = App::new(hwnd)?;
        APP.with(|cell| *cell.borrow_mut() = Some(app));
        with_app(|a| {
            a.update_tray();
            a.poll();
        });
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(hwnd, TIMER_POLL, POLL_MS, None);
        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWinEvent(hook);
        APP.with(|cell| cell.borrow_mut().take());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagents_follow_their_session_outside_the_limit() {
        let agent = |id: &str, state: State| Agent {
            id: id.into(),
            project: id.into(),
            cwd: String::new(),
            state,
            detail: String::new(),
            since: 0,
            started: 0,
            updated: 100,
            transcript_path: String::new(),
            last_response: String::new(),
            window: 0,
        };
        let sub = |id: &str, parent: &str, kind: Kind| Sub {
            id: id.into(),
            parent: parent.into(),
            kind,
            name: "x".into(),
            detail: "tâche".into(),
            started: 90,
            ended: 0,
            transcript: String::new(),
        };
        let agents = [agent("a", State::Work), agent("b", State::Idle)];
        let subs = [sub("g", "b", Kind::Gemini), sub("c", "a", Kind::Claude)];
        let mut s = Settings::default();
        s.hide_idle = true;
        let views = build_views(&agents, &subs, None, 100, &s);
        let ids: Vec<&str> = views.iter().map(|v| v.id.as_str()).collect();
        // Sous-agents juste à gauche de leur session ; « b » est au repos mais
        // reste affiché tant qu'il a un sous-agent.
        assert_eq!(ids, ["c", "a", "g", "b"]);
        assert_eq!(views[0].agent, Some(0));
        assert_eq!(views[2].agent, Some(1));
        assert_eq!(views[2].look.1, GEMINI_RGB);
        assert_eq!(views[0].state, State::Work);
        assert_eq!(views[0].look, views[1].look);

        // Couleur selon l'état : la session au repos devient grise, le
        // sous-agent Claude qui travaille bleu, Gemini reste violet.
        s.color_by_state = true;
        let views = build_views(&agents, &subs, None, 100, &s);
        assert_eq!(views[1].look.1, (0x4C, 0x8D, 0xF6));
        assert_eq!(views[3].look.1, (0x8A, 0x8F, 0x98));
        assert_eq!(views[0].look.1, (0x4C, 0x8D, 0xF6));
        assert_eq!(views[2].look.1, GEMINI_RGB);
    }

    #[test]
    fn quota_ring_and_text_case() {
        // Jauge : vide à 0 %, pleine à 100 %, à moitié à 50 % (côté droit).
        let ring = ring_cells(11, 0.0);
        assert!(!ring.is_empty() && ring.iter().all(|c| !c.2));
        assert!(ring_cells(11, 100.0).iter().all(|c| c.2));
        let half = ring_cells(11, 50.0);
        assert!(half.iter().filter(|c| c.2).all(|c| c.0 >= 5));
        // Mascotte : rien à 0 %, tout l'intérieur à 100 %.
        assert_eq!(mascot_rows_filled(0.0), 0);
        assert_eq!(mascot_rows_filled(100.0), 9);
        assert_eq!(mascot_rows_filled(83.0), 7);
        assert!(QUOTA_MASCOT.iter().all(|r| r.len() == 12));
        let mut s = Settings::default();
        s.quota_style = QuotaStyle::Text;
        let q = Some(quota::Window { pct: 62.4, resets_at: 0 });
        let views = build_views(&[], &[], q, 100, &s);
        let last = views.last().unwrap();
        assert_eq!((last.id.as_str(), last.name.as_str(), last.state), ("#quota", "62 %", State::Wait));
        assert_eq!(view_key(last), "#quota");
        assert!(last.overflow);
        // Cercle : une case à part, avec icône (pas en texte seul).
        s.quota_style = QuotaStyle::Ring;
        let views = build_views(&[], &[], q, 100, &s);
        assert!(views.last().is_some_and(|v| is_quota(v) && !v.overflow));
        s.quota_style = QuotaStyle::Off;
        assert!(build_views(&[], &[], q, 100, &s).iter().all(|v| !is_quota(v)));
    }

    #[test]
    fn easing_and_keys() {
        assert!((ease_out_cubic(0.0)).abs() < 1e-6 && (ease_out_cubic(1.0) - 1.0).abs() < 1e-6);
        assert!((ease_out_back(1.0) - 1.0).abs() < 1e-5);
        // L'effet « pop » dépasse 1 avant de revenir.
        assert!((0..100).map(|i| ease_out_back(i as f32 / 100.0)).any(|v| v > 1.0));
        let mut v = empty_view();
        assert_eq!(view_key(&v), "#empty");
        v = overflow_view(3);
        assert_eq!(view_key(&v), "#more");
    }

    #[test]
    fn centers_horizontally_and_vertically_in_taskbar() {
        let tb = RECT { left: 0, top: 1392, right: 2560, bottom: 1440 };
        let a = centered_anchor(&tb, 48);
        assert_eq!(a, Anchor { x: 1280, bottom: 1440 });
        assert_eq!(a.left(200), 1180);

        // Icônes d'applis collées à gauche, météo collée aux icônes système.
        let spans = [(0, 48), (50, 96), (96, 540), (1100, 1150), (2180, 2290), (2300, 2330)];
        assert_eq!(left_cluster_end(&spans, 0, 24), 540);
        assert_eq!(right_cluster_start(&spans, 2340, 24), 2180);
        assert_eq!(right_cluster_start(&[], 2340, 24), 2340);

        let taller_tb = RECT { left: 100, top: 1020, right: 2020, bottom: 1080 };
        let a2 = centered_anchor(&taller_tb, 48);
        assert_eq!(a2, Anchor { x: 1060, bottom: 1074 });
    }
}
