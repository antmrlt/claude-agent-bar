//! Fenêtre de réglages (`claude-agent-bar settings`), proposition C corrigée de
//! la maquette : un aperçu en direct de la barre, puis des onglets et une
//! colonne de réglages (une ligne par réglage, contrôle à droite).
//! Chaque changement est enregistré aussitôt ; la barre le relit toute seule.
//!
//! Mesures en DIP, dessin Direct2D comme la barre et la popup.

use std::cell::RefCell;
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::Command;

use windows::core::{w, Interface, Result, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::install;
use crate::octo::{self, Animal, PALETTE};
use crate::settings::{self, Avatars, Position, QuotaStyle, QuotaWindow, Settings, Size, Theme};
use crate::status::{self, Agent, State};

const W: f32 = 900.0;
const H: f32 = 720.0;
const M: f32 = 28.0;
const PREVIEW_TOP: f32 = 36.0;
const PREVIEW_BOTTOM: f32 = 148.0;
const TASKBAR_H: f32 = 48.0;
const TABS_TOP: f32 = 160.0;
const TABS_BOTTOM: f32 = 200.0;
const GRID_TOP: f32 = 216.0;
const ROW_H: f32 = 64.0;
const ROW_GAP: f32 = 4.0;
const PAD_X: f32 = 18.0;
const CONFIRM_H: f32 = 50.0;
const PROJECT_H: f32 = 56.0;
/// Retrait du détail d'un projet ouvert, et largeur de la colonne des libellés.
const DETAIL_X: f32 = 68.0;
const DETAIL_LABEL_W: f32 = 90.0;
const TILE_W: f32 = 72.0;
const TILE_H: f32 = 66.0;
const SWATCH: f32 = 28.0;

const TIMER_REFRESH: usize = 1;
const TIMER_ANIM: usize = 2;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const WM_MOUSELEAVE: u32 = 0x02A3;
const EM_SETSEL: u32 = 0x00B1;
const EM_LIMITTEXT: u32 = 0x00C5;

const TABS: [&str; 5] = ["Général", "Apparence", "Agents", "Projets", "Notifications"];
const TAB_PROJECTS: usize = 3;

type Rgb = (u8, u8, u8);
const BG: Rgb = (0x1F, 0x1F, 0x1F);
const CARD: Rgb = (0x2B, 0x2B, 0x2B);
const CARD_BORDER: Rgb = (0x33, 0x33, 0x33);
const TEXT: Rgb = (0xF3, 0xF3, 0xF3);
const MUTED: Rgb = (0xA8, 0xA8, 0xA8);
const SOFT: Rgb = (0xE0, 0xE0, 0xE0);
const CTRL: Rgb = (0x37, 0x37, 0x37);
const CTRL_HOVER: Rgb = (0x42, 0x42, 0x42);
const CTRL_BORDER: Rgb = (0x45, 0x45, 0x45);
const WELL: Rgb = (0x1F, 0x1F, 0x1F);
const WELL_BORDER: Rgb = (0x3A, 0x3A, 0x3A);
const ACCENT: Rgb = (0xD9, 0x77, 0x57);
const ON_ACCENT: Rgb = (0x1F, 0x1F, 0x1F);
const GREEN: Rgb = (0x6F, 0xDB, 0xA4);
const AMBER: Rgb = (0xF7, 0xC0, 0x63);
const GREY: Rgb = (0xC8, 0xC8, 0xC8);
const DESKTOP: Rgb = (0x2A, 0x34, 0x42);
const WARN: Rgb = (0xF5, 0xA5, 0x24);

fn c(rgb: Rgb) -> D2D1_COLOR_F {
    ca(rgb, 1.0)
}

fn ca(rgb: Rgb, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: rgb.0 as f32 / 255.0, g: rgb.1 as f32 / 255.0, b: rgb.2 as f32 / 255.0, a }
}

fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}

fn rounded(r: D2D_RECT_F, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }
}

fn inset(r: D2D_RECT_F, d: f32) -> D2D_RECT_F {
    rect(r.left + d, r.top + d, r.right - d, r.bottom - d)
}

fn pt(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn lo(v: isize) -> i32 {
    (v & 0xFFFF) as u16 as i16 as i32
}

fn hi(v: isize) -> i32 {
    ((v >> 16) & 0xFFFF) as u16 as i16 as i32
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tk {
    Autostart,
    Animations,
    ShowText,
    ColorByState,
    HideIdle,
    NotifyWait,
    NotifyDone,
    PopupOnWait,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Sk {
    Theme,
    Size,
    Position,
    QuotaStyle,
    QuotaWindow,
    PopupOpen,
    Avatars,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Lk {
    MaxAgents,
    RemoveDone,
    Stale,
    Sound,
    Quiet,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Btn {
    InstallHooks,
    /// Demande confirmation avant de retirer les hooks.
    RemoveHooks,
    ConfirmRemove,
    CancelRemove,
    Restart,
    QuitBar,
    StartBar,
    Browse,
    AutoExe,
    /// Rend au projet ouvert le nom de son dossier.
    ResetName,
    DndHour,
    DndMorning,
    DndOff,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Tab(usize),
    Toggle(Tk),
    Seg(Sk, usize),
    Select(Lk),
    Button(Btn),
    /// Ouvre ou ferme le détail du n-ième projet de la liste.
    Project(usize),
    EditName,
    Animal(Animal),
    /// `None` : couleur d'origine ; sinon indice dans `PALETTE`.
    Color(Option<usize>),
}

enum Ctl {
    None,
    Toggle(Tk),
    Seg(Sk, &'static [&'static str]),
    Select(Lk),
    Status(String, Rgb),
}

struct Row {
    label: String,
    desc: String,
    ctl: Ctl,
    path: Option<String>,
    buttons: Vec<(String, Btn)>,
    /// Grisé et inactif (le libellé dit pourquoi).
    disabled: bool,
    /// Bandeau de confirmation sous la ligne.
    confirm: bool,
}

impl Row {
    fn new(label: &str, desc: &str, ctl: Ctl) -> Row {
        Row { label: label.into(), desc: desc.into(), ctl, path: None, buttons: Vec::new(), disabled: false, confirm: false }
    }
    fn btn(mut self, label: &str, b: Btn) -> Row {
        self.buttons.push((label.into(), b));
        self
    }
}

fn select_opts(lk: Lk) -> &'static [(&'static str, u32)] {
    match lk {
        Lk::MaxAgents => &[("4", 4), ("6", 6), ("8", 8), ("Tous", 0)],
        Lk::RemoveDone => &[("Après 10 min", 10), ("Après 30 min", 30), ("Après 1 h", 60), ("Jamais", 0)],
        Lk::Stale => &[("5 min", 5), ("15 min", 15), ("1 h", 60)],
        Lk::Sound => &[("Aucun", 0), ("Son de Windows", 1)],
        Lk::Quiet => &[("Aucune", 0), ("22 h – 8 h", 2208), ("23 h – 7 h", 2307), ("21 h – 9 h", 2109), ("20 h – 8 h", 2008)],
    }
}

struct Hit {
    r: D2D_RECT_F,
    a: Action,
}

/// Un agent tel que l'aperçu le dessine.
#[derive(Clone)]
struct PView {
    /// Dossier du projet (pour l'animal et la couleur).
    key: String,
    name: String,
    state: State,
    label: String,
    overflow: bool,
}

struct Fmts {
    label: IDWriteTextFormat,
    label_sb: IDWriteTextFormat,
    desc: IDWriteTextFormat,
    small_center: IDWriteTextFormat,
    caps: IDWriteTextFormat,
    tab: IDWriteTextFormat,
    tab_on: IDWriteTextFormat,
    ctrl: IDWriteTextFormat,
    center: IDWriteTextFormat,
    mono: IDWriteTextFormat,
    pname: [IDWriteTextFormat; 2],
    pstatus: [IDWriteTextFormat; 2],
}

unsafe fn fmt(dw: &IDWriteFactory, family: PCWSTR, weight: DWRITE_FONT_WEIGHT, size: f32, center: bool) -> Result<IDWriteTextFormat> {
    let f = dw.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("fr-fr"))?;
    f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    if center {
        f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
    }
    let sign = dw.CreateEllipsisTrimmingSign(&f)?;
    let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
    f.SetTrimming(&trimming, &sign)?;
    Ok(f)
}

unsafe fn make_fmts(dw: &IDWriteFactory) -> Result<Fmts> {
    let ui = w!("Segoe UI Variable Text");
    let n = DWRITE_FONT_WEIGHT_NORMAL;
    let sb = DWRITE_FONT_WEIGHT_SEMI_BOLD;
    Ok(Fmts {
        label: fmt(dw, ui, n, 14.0, false)?,
        label_sb: fmt(dw, ui, sb, 14.0, false)?,
        desc: fmt(dw, ui, n, 12.0, false)?,
        small_center: fmt(dw, ui, n, 11.0, true)?,
        caps: fmt(dw, ui, sb, 12.0, false)?,
        tab: fmt(dw, ui, n, 14.0, false)?,
        tab_on: fmt(dw, ui, sb, 14.0, false)?,
        ctrl: fmt(dw, ui, n, 13.0, false)?,
        center: fmt(dw, ui, n, 13.0, true)?,
        mono: fmt(dw, w!("Consolas"), n, 12.0, false)?,
        pname: [fmt(dw, ui, sb, 12.0, false)?, fmt(dw, ui, sb, 13.0, false)?],
        pstatus: [fmt(dw, ui, n, 11.0, false)?, fmt(dw, ui, n, 12.0, false)?],
    })
}

struct Ui {
    hwnd: HWND,
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    f: Fmts,
    rt: Option<ID2D1DCRenderTarget>,
    dpi: u32,
    s: Settings,
    tab: usize,
    agents: Vec<Agent>,
    hooks: bool,
    autostart: bool,
    bar_running: bool,
    hits: Vec<Hit>,
    hover: Option<Action>,
    tracking: bool,
    tick: u32,
    anim_on: bool,
    edit: HWND,
    edit_font: HFONT,
    edit_brush: HBRUSH,
    edit_project: Option<String>,
    /// Où poser le champ de saisie du nom (détail du projet ouvert).
    edit_rect: D2D_RECT_F,
    /// Bandeau « Retirer les hooks ? » affiché.
    confirm_hooks: bool,
    /// Projet dont le détail est ouvert (onglet Projets).
    open_project: Option<String>,
    /// Défilement de la colonne de réglages, et sa hauteur totale.
    scroll: f32,
    content_h: f32,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

fn bar_window() -> Option<HWND> {
    unsafe { FindWindowW(w!("ClaudeAgentBar"), PCWSTR::null()).ok().filter(|h| !h.is_invalid()) }
}

/// Ferme la barre et attend la fin de son processus (3 s au plus).
fn quit_bar() {
    let Some(h) = bar_window() else { return };
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok();
        let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
        if let Some(p) = process {
            WaitForSingleObject(p, 3000);
            let _ = CloseHandle(p);
        }
    }
}

fn start_bar() {
    let _ = Command::new(install::installed_exe()).creation_flags(CREATE_NO_WINDOW).spawn();
}

fn make_edit_font(scale: f32) -> HFONT {
    unsafe {
        CreateFontW(
            -((14.0 * scale).round() as i32),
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
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            w!("Segoe UI Variable Text"),
        )
    }
}

impl Ui {
    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    fn refresh(&mut self) {
        let agents = status::load_all();
        let hooks = install::hooks_installed();
        let autostart = settings::autostart::enabled();
        let bar_running = bar_window().is_some();
        let mut changed = agents != self.agents || hooks != self.hooks || autostart != self.autostart || bar_running != self.bar_running;
        // La barre écrit aussi ces réglages (menu du clic droit) : on les reprend
        // pour ne pas les écraser au prochain enregistrement.
        let disk = settings::load();
        if disk.dnd_until != self.s.dnd_until {
            self.s.dnd_until = disk.dnd_until;
            changed = true;
        }
        let muted = |s: &Settings| s.projects.iter().filter(|p| p.muted).map(|p| p.key.clone()).collect::<Vec<_>>();
        let (want, have) = (muted(&disk), muted(&self.s));
        if want != have {
            for k in have.iter().chain(want.iter()) {
                let m = want.contains(k);
                self.s.edit_project(k, |p| p.muted = m);
            }
            changed = true;
        }
        // Le décompte « Encore 42 min » avance.
        if self.tab == 4 && self.s.dnd_until > status::now() {
            changed = true;
        }
        self.agents = agents;
        self.hooks = hooks;
        self.autostart = autostart;
        self.bar_running = bar_running;
        if changed {
            self.update_anim();
            self.invalidate();
        }
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    fn save(&mut self) {
        let _ = self.s.save();
        self.update_anim();
        self.invalidate();
    }

    fn update_anim(&mut self) {
        let need = self.s.animations && self.preview().0.iter().any(|v| matches!(v.state, State::Work | State::Wait));
        if need != self.anim_on {
            self.anim_on = need;
            unsafe {
                if need {
                    SetTimer(self.hwnd, TIMER_ANIM, 250, None);
                } else {
                    let _ = KillTimer(self.hwnd, TIMER_ANIM);
                }
            }
        }
    }

    // ----- Valeurs -----

    fn toggle_get(&self, t: Tk) -> bool {
        match t {
            Tk::Autostart => self.autostart,
            Tk::Animations => self.s.animations,
            Tk::ShowText => self.s.show_text,
            Tk::ColorByState => self.s.color_by_state,
            Tk::HideIdle => self.s.hide_idle,
            Tk::NotifyWait => self.s.notify_wait,
            Tk::NotifyDone => self.s.notify_done,
            Tk::PopupOnWait => self.s.popup_on_wait,
        }
    }

    fn toggle_flip(&mut self, t: Tk) {
        match t {
            Tk::Autostart => {
                settings::autostart::set(!self.autostart, &install::installed_exe());
                self.autostart = settings::autostart::enabled();
                self.invalidate();
                return;
            }
            Tk::Animations => self.s.animations = !self.s.animations,
            Tk::ShowText => self.s.show_text = !self.s.show_text,
            Tk::ColorByState => self.s.color_by_state = !self.s.color_by_state,
            Tk::HideIdle => self.s.hide_idle = !self.s.hide_idle,
            Tk::NotifyWait => self.s.notify_wait = !self.s.notify_wait,
            Tk::NotifyDone => self.s.notify_done = !self.s.notify_done,
            Tk::PopupOnWait => self.s.popup_on_wait = !self.s.popup_on_wait,
        }
        self.save();
    }

    fn seg_get(&self, k: Sk) -> usize {
        match k {
            Sk::Theme => match self.s.theme {
                Theme::Auto => 0,
                Theme::Dark => 1,
                Theme::Light => 2,
            },
            Sk::Size => (self.s.size == Size::Normal) as usize,
            Sk::Position => match self.s.position {
                Position::Left => 0,
                Position::Center => 1,
                Position::Right => 2,
            },
            Sk::QuotaStyle => match self.s.quota_style {
                QuotaStyle::Off => 0,
                QuotaStyle::Text => 1,
                QuotaStyle::Ring => 2,
                QuotaStyle::Fill => 3,
            },
            Sk::QuotaWindow => (self.s.quota_window == QuotaWindow::SevenDay) as usize,
            Sk::PopupOpen => self.s.popup_on_hover as usize,
            Sk::Avatars => (self.s.avatars == Avatars::PerProject) as usize,
        }
    }

    fn seg_set(&mut self, k: Sk, i: usize) {
        match k {
            Sk::Theme => self.s.theme = [Theme::Auto, Theme::Dark, Theme::Light][i.min(2)],
            Sk::Size => self.s.size = if i == 1 { Size::Normal } else { Size::Compact },
            Sk::Position => self.s.position = [Position::Left, Position::Center, Position::Right][i.min(2)],
            Sk::QuotaStyle => {
                self.s.quota_style = [QuotaStyle::Off, QuotaStyle::Text, QuotaStyle::Ring, QuotaStyle::Fill][i.min(3)]
            }
            Sk::QuotaWindow => self.s.quota_window = [QuotaWindow::FiveHour, QuotaWindow::SevenDay][i.min(1)],
            Sk::PopupOpen => self.s.popup_on_hover = i == 1,
            Sk::Avatars => self.s.avatars = if i == 1 { Avatars::PerProject } else { Avatars::Octo },
        }
        self.save();
    }

    fn select_get(&self, k: Lk) -> u32 {
        match k {
            Lk::MaxAgents => self.s.max_agents,
            Lk::RemoveDone => self.s.remove_done_after,
            Lk::Stale => self.s.stale_after,
            Lk::Sound => self.s.notify_sound as u32,
            Lk::Quiet => self.s.quiet_hours,
        }
    }

    fn select_label(&self, k: Lk) -> String {
        let v = self.select_get(k);
        select_opts(k)
            .iter()
            .find(|(_, x)| *x == v)
            .map(|(l, _)| l.to_string())
            .unwrap_or_else(|| format!("{v} min"))
    }

    fn select_set(&mut self, k: Lk, v: u32) {
        match k {
            Lk::MaxAgents => self.s.max_agents = v,
            Lk::RemoveDone => self.s.remove_done_after = v,
            Lk::Stale => self.s.stale_after = v.max(1),
            Lk::Sound => self.s.notify_sound = v != 0,
            Lk::Quiet => self.s.quiet_hours = v,
        }
        self.save();
    }

    // ----- Contenu des onglets -----

    fn rows(&self) -> Vec<Row> {
        match self.tab {
            0 => {
                let hooks = if self.hooks {
                    let mut r = Row::new("Hooks Claude Code", "C'est ainsi que la barre voit tes sessions.", Ctl::Status("● Installés".into(), GREEN));
                    if !self.confirm_hooks {
                        r = r.btn("Retirer…", Btn::RemoveHooks);
                    }
                    r.confirm = self.confirm_hooks;
                    r
                } else {
                    Row::new("Hooks Claude Code", "Sans eux, la barre ne voit aucune session.", Ctl::Status("● Absents".into(), AMBER))
                        .btn("Installer", Btn::InstallHooks)
                };
                let bar = if self.bar_running {
                    Row::new("La barre", "Relance-la après une mise à jour.", Ctl::Status("● En cours".into(), GREEN))
                        .btn("Redémarrer", Btn::Restart)
                        .btn("Quitter", Btn::QuitBar)
                } else {
                    Row::new("La barre", "Elle n'est pas lancée.", Ctl::Status("● Arrêtée".into(), GREY)).btn("Lancer", Btn::StartBar)
                };
                let mut exe = Row::new("Exécutable claude", "Utilisé pour répondre depuis la popup.", Ctl::None);
                if self.s.claude_exe.is_empty() {
                    exe.path = Some(format!("Automatique · {}", crate::popup::detected_claude_exe().display()));
                    exe = exe.btn("Parcourir…", Btn::Browse);
                } else {
                    exe.path = Some(self.s.claude_exe.clone());
                    exe = exe.btn("Automatique", Btn::AutoExe).btn("Parcourir…", Btn::Browse);
                }
                vec![
                    Row::new("Lancer au démarrage de Windows", "La barre s'ouvre à la connexion.", Ctl::Toggle(Tk::Autostart)),
                    hooks,
                    bar,
                    exe,
                    Row::new("Version", "claude-agent-bar", Ctl::Status(env!("CARGO_PKG_VERSION").into(), GREY)),
                ]
            }
            1 => vec![
                Row::new("Thème", "Auto suit la couleur de la barre des tâches.", Ctl::Seg(Sk::Theme, &["Auto", "Sombre", "Clair"])),
                Row::new("Taille", "Avatar de 24 ou de 36 px.", Ctl::Seg(Sk::Size, &["Compacte", "Grande"])),
                Row::new("Position", "Place dans la barre des tâches.", Ctl::Seg(Sk::Position, &["Gauche", "Centre", "Droite"])),
                Row::new("Afficher le texte", "Nom et état à côté de l'avatar ; sinon l'avatar seul.", Ctl::Toggle(Tk::ShowText)),
                Row::new("Couleur selon l'état", "L'avatar devient bleu, orange, vert… au lieu de la couleur du projet.", Ctl::Toggle(Tk::ColorByState)),
                Row::new("Animations", "Coupées aussi quand Windows les désactive.", Ctl::Toggle(Tk::Animations)),
                Row::new(
                    "Quota du forfait",
                    "Une case à côté des agents : pourcentage, jauge ronde ou mascotte qui se remplit.",
                    Ctl::Seg(Sk::QuotaStyle, &["Masqué", "Texte", "Cercle", "Mascotte"]),
                ),
                Row::new("Fenêtre du quota", "La limite de 5 heures ou celle de la semaine.", Ctl::Seg(Sk::QuotaWindow, &["5 heures", "7 jours"])),
            ],
            2 => vec![
                Row::new("Ouvrir la popup d'un agent", "Sa dernière réponse et un champ pour lui écrire.", Ctl::Seg(Sk::PopupOpen, &["Au clic", "Au survol"])),
                Row::new(
                    "Agents affichés au maximum",
                    "Les autres vont dans une case « +N » ; ceux qui attendent restent visibles.",
                    Ctl::Select(Lk::MaxAgents),
                ),
                Row::new(
                    "Ouvrir la popup quand un agent attend",
                    "Sans voler le focus ; elle se referme une fois la réponse donnée.",
                    Ctl::Toggle(Tk::PopupOnWait),
                ),
                Row::new("Masquer les sessions au repos", "Sessions ouvertes sans demande en cours.", Ctl::Toggle(Tk::HideIdle)),
                Row::new("Retirer les agents qui ont fini", "Ils quittent la barre après ce délai.", Ctl::Select(Lk::RemoveDone)),
                Row::new("Afficher « Sans nouvelles » après", "Quand un agent qui travaille ne donne plus signe de vie.", Ctl::Select(Lk::Stale)),
            ],
            TAB_PROJECTS => vec![Row::new(
                "Avatars",
                "La pieuvre pour tous, ou un animal différent par projet.",
                Ctl::Seg(Sk::Avatars, &["La pieuvre partout", "Un animal par projet"]),
            )],
            _ => {
                let silent = !self.s.notify_wait && !self.s.notify_done;
                let mut sound = Row::new(
                    "Son",
                    if silent { "Active une notification pour choisir le son." } else { "Joué avec la notification." },
                    Ctl::Select(Lk::Sound),
                );
                sound.disabled = silent;
                let now = status::now();
                let dnd = if self.s.dnd_until > now {
                    let left = if self.s.dnd_until == settings::DND_FOREVER {
                        "● Activé".to_string()
                    } else {
                        format!("● Encore {}", crate::bar::short_duration(self.s.dnd_until - now))
                    };
                    Row::new("Ne pas déranger", "Ni notification ni popup automatique.", Ctl::Status(left, ACCENT)).btn("Désactiver", Btn::DndOff)
                } else {
                    Row::new("Ne pas déranger", "Ni notification ni popup automatique.", Ctl::None)
                        .btn("1 heure", Btn::DndHour)
                        .btn("Jusqu'à demain 8 h", Btn::DndMorning)
                };
                vec![
                    Row::new("Quand un agent attend ta réponse", "Notification Windows avec le nom du projet.", Ctl::Toggle(Tk::NotifyWait)),
                    Row::new("Quand un agent a fini", "Utile pour les longues tâches.", Ctl::Toggle(Tk::NotifyDone)),
                    sound,
                    dnd,
                    Row::new("Heures calmes", "« Ne pas déranger » chaque jour sur cette plage.", Ctl::Select(Lk::Quiet)),
                    Row::new(
                        "Couper un seul projet",
                        "Clic droit sur son agent dans la barre › Couper les notifications.",
                        Ctl::None,
                    ),
                ]
            }
        }
    }

    /// Projets de l'onglet Projets : ceux des sessions connues et ceux déjà personnalisés.
    fn project_list(&self) -> Vec<String> {
        let mut ps: Vec<String> = self
            .agents
            .iter()
            .map(|a| a.project.clone())
            .chain(self.s.projects.iter().map(|p| p.key.clone()))
            .filter(|p| !p.is_empty())
            .collect();
        ps.sort_by_key(|p| p.to_lowercase());
        ps.dedup();
        ps
    }

    /// Agents de l'aperçu (les vrais, sinon des exemples) et nombre regroupé en « +N ».
    fn preview(&self) -> (Vec<PView>, usize) {
        let now = status::now();
        let stale = self.s.stale_after as u64 * 60;
        let mut list: Vec<PView> = if self.agents.is_empty() {
            [("api-backend", State::Work), ("site-vitrine", State::Wait), ("refacto-auth", State::Done), ("notes", State::Idle)]
                .iter()
                .map(|(n, s)| PView { key: n.to_string(), name: self.s.display_name(n).to_string(), state: *s, label: String::new(), overflow: false })
                .collect()
        } else {
            self.agents
                .iter()
                .map(|a| {
                    let state = if a.state == State::Work && now.saturating_sub(a.updated) > stale { State::Error } else { a.state };
                    PView { key: a.project.clone(), name: self.s.display_name(&a.project).to_string(), state, label: String::new(), overflow: false }
                })
                .collect()
        };
        if self.s.hide_idle {
            list.retain(|v| v.state != State::Idle);
        }
        for v in &mut list {
            v.label = match v.state {
                State::Work => "Travaille",
                State::Wait => "Attend ta réponse",
                State::Done => "A fini",
                State::Idle => "Au repos",
                State::Error => "Sans nouvelles",
            }
            .to_string();
        }
        let max = self.s.max_agents as usize;
        let mut more = 0;
        if max > 0 && list.len() > max {
            more = list.len() - max;
            list = keep_most_urgent(list, max, |v| v.state);
            list.push(PView { key: String::new(), name: format!("+{more}"), state: State::Idle, label: "autres".into(), overflow: true });
        }
        (list, more)
    }

    fn measure(&self, s: &str, f: &IDWriteTextFormat) -> f32 {
        unsafe {
            let Ok(layout) = self.dw.CreateTextLayout(&wide(s), f, 4000.0, 100.0) else { return 0.0 };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() {
                m.widthIncludingTrailingWhitespace.ceil()
            } else {
                0.0
            }
        }
    }

    // ----- Dessin -----

    /// Cible liée au DC de `WM_PAINT`. Une `ID2D1HwndRenderTarget` dessinait
    /// sans erreur mais rien n'arrivait à l'écran sur certaines machines.
    unsafe fn create_target(&self) -> Option<ID2D1DCRenderTarget> {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
            dpiX: self.dpi as f32,
            dpiY: self.dpi as f32,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        self.d2d.CreateDCRenderTarget(&props).ok()
    }

    fn render(&mut self, hdc: HDC) {
        unsafe {
            if self.rt.is_none() {
                self.rt = self.create_target();
            }
            let Some(rt) = self.rt.clone() else { return };
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            if rt.BindDC(hdc, &rc).is_err() {
                return;
            }
            let Ok(br) = rt.CreateSolidColorBrush(&c(TEXT), None) else { return };
            let rt: ID2D1RenderTarget = rt.cast().unwrap();
            self.hits.clear();

            rt.BeginDraw();
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.Clear(Some(&c(BG)));

            // Aperçu.
            self.text(&rt, &br, "APERÇU", &self.f.caps, rect(M, 12.0, 300.0, 30.0), MUTED);
            let hint = if self.agents.is_empty() {
                "Exemple : aucune session Claude Code pour l'instant."
            } else {
                "Tes sessions, avec les réglages en cours."
            };
            let hw = self.measure(hint, &self.f.desc);
            self.text(&rt, &br, hint, &self.f.desc, rect(W - M - hw, 12.0, W - M, 30.0), MUTED);
            self.draw_preview(&rt, &br);

            // Onglets.
            let mut x = M;
            for (i, label) in TABS.iter().enumerate() {
                let on = i == self.tab;
                let w = self.measure(label, &self.f.tab_on);
                let f = if on { &self.f.tab_on } else { &self.f.tab };
                self.text(&rt, &br, label, f, rect(x, TABS_TOP, x + w + 2.0, TABS_BOTTOM - 3.0), if on { TEXT } else { MUTED });
                if on {
                    br.SetColor(&c(ACCENT));
                    rt.FillRoundedRectangle(&rounded(rect(x, TABS_BOTTOM - 3.0, x + w, TABS_BOTTOM), 1.5), &br);
                }
                self.hits.push(Hit { r: rect(x - 6.0, TABS_TOP, x + w + 6.0, TABS_BOTTOM), a: Action::Tab(i) });
                x += w + 24.0;
            }
            br.SetColor(&c(CARD_BORDER));
            rt.FillRectangle(&rect(0.0, TABS_BOTTOM, W, TABS_BOTTOM + 1.0), &br);

            // Colonne de réglages, qui défile sous les onglets.
            let view_top = TABS_BOTTOM + 1.0;
            rt.PushAxisAlignedClip(&rect(0.0, view_top, W, H), D2D1_ANTIALIAS_MODE_ALIASED);
            let mut y = GRID_TOP - self.scroll;
            for row in self.rows() {
                y += self.row_card(&rt, &br, M, y, W - 2.0 * M, &row) + ROW_GAP;
            }
            if self.tab == TAB_PROJECTS {
                y = self.draw_projects(&rt, &br, y);
            }
            rt.PopAxisAlignedClip();
            self.content_h = y + self.scroll - GRID_TOP + 20.0;
            let view_h = H - GRID_TOP;
            let max = (self.content_h - view_h).max(0.0);
            if self.scroll > max {
                self.scroll = max;
                self.invalidate();
            }
            if max > 0.0 {
                // Indicateur de défilement.
                let track = H - view_top - 8.0;
                let thumb = (track * view_h / self.content_h).max(24.0);
                let top = view_top + 4.0 + (track - thumb) * self.scroll / max;
                br.SetColor(&ca(TEXT, 0.25));
                rt.FillRoundedRectangle(&rounded(rect(W - 7.0, top, W - 4.0, top + thumb), 1.5), &br);
            }

            if let Err(e) = rt.EndDraw(None, None) {
                if e.code() == D2DERR_RECREATE_TARGET {
                    self.rt = None;
                }
            }
        }
    }

    unsafe fn text(&self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, s: &str, f: &IDWriteTextFormat, r: D2D_RECT_F, color: Rgb) {
        br.SetColor(&c(color));
        rt.DrawText(&wide(s), f, &r, br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
    }

    unsafe fn card_box(&self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, r: D2D_RECT_F, border: Rgb) {
        rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        br.SetColor(&c(CARD));
        rt.FillRoundedRectangle(&rounded(r, 6.0), br);
        br.SetColor(&c(border));
        rt.DrawRoundedRectangle(&rounded(inset(r, 0.5), 5.5), br, 1.0, None);
    }

    fn hovered(&self, a: Action) -> bool {
        self.hover == Some(a)
    }

    /// Zone cliquable, limitée à la partie visible de la colonne qui défile.
    fn hit(&mut self, r: D2D_RECT_F, a: Action) {
        let top = r.top.max(TABS_BOTTOM + 1.0);
        let bottom = r.bottom.min(H);
        if bottom > top {
            self.hits.push(Hit { r: rect(r.left, top, r.right, bottom), a });
        }
    }

    /// Bouton gris avec un libellé centré.
    unsafe fn button(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, r: D2D_RECT_F, label: &str, a: Action) {
        self.button_box(rt, br, r, self.hovered(a));
        self.text(rt, br, label, &self.f.center, r, TEXT);
        self.hit(r, a);
    }

    fn button_w(&self, label: &str) -> f32 {
        self.measure(label, &self.f.center) + 32.0
    }

    /// Avatar pixel en haut à gauche `(x, y)`, pixels de `px` DIP.
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_avatar(
        &self,
        rt: &ID2D1RenderTarget,
        br: &ID2D1SolidColorBrush,
        x: f32,
        y: f32,
        px: f32,
        (animal, color): (Animal, Rgb),
        state: State,
        frame_b: bool,
    ) {
        rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
        for (ry, row) in octo::rows(animal, state, frame_b).iter().enumerate() {
            for (cx, &ch) in row.iter().enumerate() {
                if let Some(rgb) = octo::color(ch, color) {
                    br.SetColor(&c(rgb));
                    let (px0, py0) = (x + cx as f32 * px, y + ry as f32 * px);
                    rt.FillRectangle(&rect(px0, py0, px0 + px, py0 + px), br);
                }
            }
        }
        rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }

    /// Dessine une ligne de réglage et renvoie sa hauteur.
    unsafe fn row_card(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, x: f32, y: f32, w: f32, row: &Row) -> f32 {
        let h = ROW_H + if row.confirm { CONFIRM_H } else { 0.0 };
        self.card_box(rt, br, rect(x, y, x + w, y + h), CARD_BORDER);
        let (l, mut r) = (x + PAD_X, x + w - PAD_X);
        let mid = y + ROW_H / 2.0;

        // Contrôles, posés de droite à gauche.
        if let Ctl::Toggle(t) = row.ctl {
            let on = self.toggle_get(t);
            let a = Action::Toggle(t);
            let tr = rect(r - 40.0, mid - 10.0, r, mid + 10.0);
            if on {
                br.SetColor(&c(ACCENT));
                rt.FillRoundedRectangle(&rounded(tr, 10.0), br);
            } else {
                br.SetColor(&c(if self.hovered(a) { TEXT } else { (0x9A, 0x9A, 0x9A) }));
                rt.DrawRoundedRectangle(&rounded(inset(tr, 0.5), 9.5), br, 1.0, None);
            }
            let cx = if on { tr.right - 10.0 } else { tr.left + 10.0 };
            br.SetColor(&c(if on { ON_ACCENT } else { GREY }));
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(cx, mid), radiusX: 6.0, radiusY: 6.0 }, br);
            let word = if on { "Activé" } else { "Désactivé" };
            let ww = self.measure(word, &self.f.ctrl);
            self.text(rt, br, word, &self.f.ctrl, rect(tr.left - 12.0 - ww, mid - 10.0, tr.left - 10.0, mid + 10.0), GREY);
            // Le mot et l'interrupteur se cliquent ensemble.
            self.hit(rect(tr.left - 12.0 - ww, mid - 16.0, tr.right + 4.0, mid + 16.0), a);
            r = tr.left - 12.0 - ww - 16.0;
        }
        for (label, b) in row.buttons.iter().rev() {
            let bw = self.button_w(label);
            self.button(rt, br, rect(r - bw, mid - 16.0, r, mid + 16.0), label, Action::Button(*b));
            r -= bw + 8.0;
        }
        if !row.buttons.is_empty() {
            r -= 4.0;
        }
        match &row.ctl {
            Ctl::Select(k) => {
                let label = self.select_label(*k);
                let sw = (self.measure(&label, &self.f.ctrl) + 44.0).max(150.0);
                let a = Action::Select(*k);
                let sr = rect(r - sw, mid - 16.0, r, mid + 16.0);
                self.button_box(rt, br, sr, !row.disabled && self.hovered(a));
                let fg = if row.disabled { (0x80, 0x80, 0x80) } else { TEXT };
                self.text(rt, br, &label, &self.f.ctrl, rect(sr.left + 12.0, sr.top, sr.right - 28.0, sr.bottom), fg);
                br.SetColor(&c(if row.disabled { (0x6A, 0x6A, 0x6A) } else { MUTED }));
                let (cx, cy) = (sr.right - 16.0, mid);
                rt.DrawLine(pt(cx - 4.0, cy - 2.0), pt(cx, cy + 2.0), br, 1.3, None);
                rt.DrawLine(pt(cx, cy + 2.0), pt(cx + 4.0, cy - 2.0), br, 1.3, None);
                if !row.disabled {
                    self.hit(sr, a);
                }
                r = sr.left - 16.0;
            }
            Ctl::Seg(k, opts) => {
                let widths: Vec<f32> = opts.iter().map(|o| self.measure(o, &self.f.center) + 28.0).collect();
                let total = widths.iter().sum::<f32>() + 2.0 * (opts.len() as f32 - 1.0) + 4.0;
                let wr = rect(r - total, mid - 17.0, r, mid + 17.0);
                br.SetColor(&c(WELL));
                rt.FillRoundedRectangle(&rounded(wr, 6.0), br);
                br.SetColor(&c(WELL_BORDER));
                rt.DrawRoundedRectangle(&rounded(inset(wr, 0.5), 5.5), br, 1.0, None);
                let cur = self.seg_get(*k);
                let mut ox = wr.left + 2.0;
                for (i, (o, ow)) in opts.iter().zip(&widths).enumerate() {
                    let orr = rect(ox, wr.top + 2.0, ox + ow, wr.bottom - 2.0);
                    let a = Action::Seg(*k, i);
                    if i == cur {
                        br.SetColor(&c(ACCENT));
                        rt.FillRoundedRectangle(&rounded(orr, 4.0), br);
                    } else if self.hovered(a) {
                        br.SetColor(&ca(TEXT, 0.08));
                        rt.FillRoundedRectangle(&rounded(orr, 4.0), br);
                    }
                    self.text(rt, br, o, &self.f.center, orr, if i == cur { ON_ACCENT } else { SOFT });
                    self.hit(orr, a);
                    ox += ow + 2.0;
                }
                r = wr.left - 16.0;
            }
            Ctl::Status(s, color) => {
                let sw = self.measure(s, &self.f.ctrl);
                self.text(rt, br, s, &self.f.ctrl, rect(r - sw - 1.0, mid - 10.0, r + 1.0, mid + 10.0), *color);
                r -= sw + 16.0;
            }
            _ => {}
        }
        if let Some(p) = &row.path {
            let pw = (self.measure(p, &self.f.mono) + 22.0).min(320.0).min(r - l - 200.0).max(80.0);
            let pr = rect(r - pw, mid - 15.0, r, mid + 15.0);
            br.SetColor(&c(WELL));
            rt.FillRoundedRectangle(&rounded(pr, 4.0), br);
            br.SetColor(&c(WELL_BORDER));
            rt.DrawRoundedRectangle(&rounded(inset(pr, 0.5), 3.5), br, 1.0, None);
            self.text(rt, br, p, &self.f.mono, rect(pr.left + 10.0, pr.top, pr.right - 10.0, pr.bottom), (0xD0, 0xD0, 0xD0));
            r = pr.left - 16.0;
        }

        self.text(rt, br, &row.label, &self.f.label, rect(l, y + 12.0, r, y + 32.0), TEXT);
        self.text(rt, br, &row.desc, &self.f.desc, rect(l, y + 35.0, r, y + 51.0), MUTED);

        if row.confirm {
            let sr = rect(l, y + ROW_H - 4.0, x + w - PAD_X, y + ROW_H - 4.0 + 40.0);
            br.SetColor(&ca(WARN, 0.10));
            rt.FillRoundedRectangle(&rounded(sr, 4.0), br);
            br.SetColor(&ca(WARN, 0.35));
            rt.DrawRoundedRectangle(&rounded(inset(sr, 0.5), 3.5), br, 1.0, None);
            let smid = (sr.top + sr.bottom) / 2.0;
            let mut bx = sr.right - 6.0;
            let go = "Retirer les hooks";
            let gw = self.button_w(go);
            let gr = rect(bx - gw, smid - 15.0, bx, smid + 15.0);
            let ga = Action::Button(Btn::ConfirmRemove);
            br.SetColor(&c(if self.hovered(ga) { (0xFF, 0xB8, 0x4A) } else { WARN }));
            rt.FillRoundedRectangle(&rounded(gr, 4.0), br);
            self.text(rt, br, go, &self.f.center, gr, ON_ACCENT);
            self.hit(gr, ga);
            bx = gr.left - 8.0;
            let cw = self.button_w("Annuler");
            self.button(rt, br, rect(bx - cw, smid - 15.0, bx, smid + 15.0), "Annuler", Action::Button(Btn::CancelRemove));
            bx -= cw + 12.0;
            self.text(
                rt,
                br,
                "Les sessions Claude Code ne seront plus suivies par la barre.",
                &self.f.ctrl,
                rect(sr.left + 12.0, sr.top, bx, sr.bottom),
                AMBER,
            );
        }
        h
    }

    /// Liste des projets de l'onglet Projets ; renvoie le bas de la liste.
    unsafe fn draw_projects(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, mut y: f32) -> f32 {
        let (x, w) = (M, W - 2.0 * M);
        y += 10.0;
        self.text(rt, br, "PROJETS", &self.f.caps, rect(x + 2.0, y, x + 300.0, y + 20.0), MUTED);
        let hint = "Sessions récentes et projets personnalisés";
        let hw = self.measure(hint, &self.f.desc);
        self.text(rt, br, hint, &self.f.desc, rect(x + w - hw - 2.0, y, x + w, y + 20.0), MUTED);
        y += 28.0;

        let list = self.project_list();
        if list.is_empty() {
            let r = rect(x, y, x + w, y + ROW_H);
            self.card_box(rt, br, r, CARD_BORDER);
            self.text(rt, br, "Aucun projet pour l'instant", &self.f.label, rect(x + PAD_X, y + 12.0, x + w, y + 32.0), TEXT);
            self.text(
                rt,
                br,
                "Ouvre une session Claude Code : son projet apparaîtra ici.",
                &self.f.desc,
                rect(x + PAD_X, y + 35.0, x + w, y + 51.0),
                MUTED,
            );
            return y + ROW_H;
        }

        let per_project = self.s.avatars == Avatars::PerProject;
        for (i, key) in list.iter().enumerate() {
            let open = self.open_project.as_deref() == Some(key.as_str());
            let detail_h = 32.0 + 16.0 + TILE_H + if per_project { 0.0 } else { 24.0 } + 16.0 + SWATCH + 18.0;
            let h = PROJECT_H + if open { detail_h } else { 0.0 };
            let a = Action::Project(i);
            self.card_box(rt, br, rect(x, y, x + w, y + h), if open { (0x4A, 0x4A, 0x4A) } else { CARD_BORDER });
            if self.hovered(a) {
                br.SetColor(&ca(TEXT, 0.04));
                rt.FillRoundedRectangle(&rounded(inset(rect(x, y, x + w, y + PROJECT_H), 1.0), 5.0), br);
            }
            self.hit(rect(x, y, x + w, y + PROJECT_H), a);

            let look = self.s.look(key);
            self.draw_avatar(rt, br, x + PAD_X, y + (PROJECT_H - 33.0) / 2.0, 3.0, look, State::Idle, false);
            let tx = x + PAD_X + 36.0 + 14.0;
            let name = self.s.display_name(key).to_string();
            let renamed = name != *key;
            let color_name = match self.s.project(key).and_then(|p| p.color) {
                Some(col) => PALETTE.iter().find(|(_, v)| *v == col).map(|(n, _)| *n).unwrap_or("couleur perso").to_string(),
                None => "couleur d'origine".to_string(),
            };
            let mut sub = format!("{} · {}", look.0.name(), color_name);
            if renamed {
                sub = format!("Dossier {key} · {sub}");
            }
            self.text(rt, br, &name, &self.f.label_sb, rect(tx, y + 9.0, x + w - 60.0, y + 29.0), TEXT);
            self.text(rt, br, &sub, &self.f.desc, rect(tx, y + 30.0, x + w - 60.0, y + 47.0), MUTED);
            // Chevron, vers le haut quand le détail est ouvert.
            br.SetColor(&c(MUTED));
            let (cx, cy) = (x + w - PAD_X - 6.0, y + PROJECT_H / 2.0);
            let d = if open { -2.5 } else { 2.5 };
            rt.DrawLine(pt(cx - 5.0, cy - d), pt(cx, cy + d), br, 1.4, None);
            rt.DrawLine(pt(cx, cy + d), pt(cx + 5.0, cy - d), br, 1.4, None);

            if open {
                self.draw_project_detail(rt, br, key, y + PROJECT_H, per_project);
            }
            y += h + ROW_GAP;
        }
        y
    }

    /// Nom, animal et couleur du projet ouvert, sous son en-tête.
    unsafe fn draw_project_detail(&mut self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, key: &str, top: f32, per_project: bool) {
        let lx = M + DETAIL_X;
        let cx = lx + DETAIL_LABEL_W + 16.0;
        let mut y = top;

        // Nom affiché.
        self.text(rt, br, "Nom affiché", &self.f.ctrl, rect(lx, y, cx, y + 32.0), GREY);
        let fr = rect(cx, y, cx + 320.0, y + 32.0);
        let editing = self.edit_project.is_some();
        br.SetColor(&c(WELL));
        rt.FillRoundedRectangle(&rounded(fr, 4.0), br);
        br.SetColor(&c(if self.hovered(Action::EditName) { (0x5A, 0x5A, 0x5A) } else { CTRL_BORDER }));
        rt.DrawRoundedRectangle(&rounded(inset(fr, 0.5), 3.5), br, 1.0, None);
        br.SetColor(&c(ACCENT));
        rt.FillRectangle(&rect(fr.left + 2.0, fr.bottom - 2.0, fr.right - 2.0, fr.bottom - 0.5), br);
        if !editing {
            let name = self.s.display_name(key).to_string();
            self.text(rt, br, &name, &self.f.label, rect(fr.left + 10.0, fr.top, fr.right - 10.0, fr.bottom), TEXT);
        }
        self.edit_rect = fr;
        self.hit(fr, Action::EditName);
        if self.s.display_name(key) != key {
            let label = "Nom du dossier";
            let bw = self.measure(label, &self.f.ctrl) + 24.0;
            let a = Action::Button(Btn::ResetName);
            let r = rect(fr.right + 12.0, y, fr.right + 12.0 + bw, y + 32.0);
            if self.hovered(a) {
                br.SetColor(&ca(TEXT, 0.06));
                rt.FillRoundedRectangle(&rounded(r, 4.0), br);
            }
            self.text(rt, br, label, &self.f.center, r, GREY);
            let tw = self.measure(label, &self.f.center);
            br.SetColor(&c(GREY));
            let ux = (r.left + r.right - tw) / 2.0;
            rt.FillRectangle(&rect(ux, r.bottom - 8.0, ux + tw, r.bottom - 7.0), br);
            self.hit(r, a);
        }
        y += 32.0 + 16.0;

        // Animal : choisi pour le projet, actif seulement en mode « un animal par projet ».
        self.text(rt, br, "Animal", &self.f.ctrl, rect(lx, y, cx, y + TILE_H), GREY);
        let current = self.s.project_animal(key);
        let color = self.s.project(key).and_then(|p| p.color);
        let mut tx = cx;
        for animal in Animal::ALL {
            let tr = rect(tx, y, tx + TILE_W, y + TILE_H);
            let a = Action::Animal(animal);
            let on = animal == current;
            if on {
                br.SetColor(&c((0x38, 0x38, 0x38)));
                rt.FillRoundedRectangle(&rounded(tr, 6.0), br);
            } else if per_project && self.hovered(a) {
                br.SetColor(&ca(TEXT, 0.05));
                rt.FillRoundedRectangle(&rounded(tr, 6.0), br);
            }
            br.SetColor(&c(if on { ACCENT } else { WELL_BORDER }));
            rt.DrawRoundedRectangle(&rounded(inset(tr, 0.5), 5.5), br, 1.0, None);
            let look = (animal, color.unwrap_or(animal.color()));
            self.draw_avatar(rt, br, tx + (TILE_W - 30.0) / 2.0, y + 9.0, 2.5, look, State::Idle, false);
            self.text(rt, br, animal.name(), &self.f.small_center, rect(tr.left, tr.bottom - 22.0, tr.right, tr.bottom - 6.0), SOFT);
            if per_project {
                self.hit(tr, a);
            }
            tx += TILE_W + 6.0;
        }
        if !per_project {
            // Voile sur les animaux : la pieuvre s'affiche pour tous.
            br.SetColor(&ca(CARD, 0.6));
            rt.FillRectangle(&rect(cx - 1.0, y - 1.0, tx, y + TILE_H + 1.0), br);
            y += TILE_H + 4.0;
            self.text(
                rt,
                br,
                "Choisis « Un animal par projet » en haut pour changer d'animal.",
                &self.f.desc,
                rect(cx, y, W - M - PAD_X, y + 20.0),
                MUTED,
            );
            y += 20.0 + 16.0;
        } else {
            y += TILE_H + 16.0;
        }

        // Couleur.
        self.text(rt, br, "Couleur", &self.f.ctrl, rect(lx, y, cx, y + SWATCH), GREY);
        let label = "D'origine";
        let ow = self.measure(label, &self.f.desc) + 24.0;
        let or = rect(cx, y, cx + ow, y + SWATCH);
        let a = Action::Color(None);
        let on = color.is_none();
        if self.hovered(a) && !on {
            br.SetColor(&ca(TEXT, 0.06));
            rt.FillRoundedRectangle(&rounded(or, 14.0), br);
        }
        if on {
            br.SetColor(&c(TEXT));
            rt.DrawRoundedRectangle(&rounded(inset(or, 1.0), 13.0), br, 2.0, None);
        } else {
            br.SetColor(&c(CTRL_BORDER));
            rt.DrawRoundedRectangle(&rounded(inset(or, 0.5), 13.5), br, 1.0, None);
        }
        self.text(rt, br, label, &self.f.small_center, or, SOFT);
        self.hit(or, a);
        let mut sx = or.right + 10.0;
        for (i, (_, rgb)) in PALETTE.iter().enumerate() {
            let a = Action::Color(Some(i));
            let on = color == Some(*rgb);
            let center = pt(sx + SWATCH / 2.0, y + SWATCH / 2.0);
            if on {
                br.SetColor(&c(TEXT));
                rt.DrawEllipse(&D2D1_ELLIPSE { point: center, radiusX: 13.0, radiusY: 13.0 }, br, 2.0, None);
            } else if self.hovered(a) {
                br.SetColor(&ca(TEXT, 0.5));
                rt.DrawEllipse(&D2D1_ELLIPSE { point: center, radiusX: 13.5, radiusY: 13.5 }, br, 1.0, None);
            }
            br.SetColor(&c(*rgb));
            let rad = if on { 9.5 } else { 11.0 };
            rt.FillEllipse(&D2D1_ELLIPSE { point: center, radiusX: rad, radiusY: rad }, br);
            self.hit(rect(sx, y, sx + SWATCH, y + SWATCH), a);
            sx += SWATCH + 8.0;
        }
    }

    unsafe fn button_box(&self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, r: D2D_RECT_F, hover: bool) {
        rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        br.SetColor(&c(if hover { CTRL_HOVER } else { CTRL }));
        rt.FillRoundedRectangle(&rounded(r, 4.0), br);
        br.SetColor(&c(CTRL_BORDER));
        rt.DrawRoundedRectangle(&rounded(inset(r, 0.5), 3.5), br, 1.0, None);
    }

    unsafe fn draw_preview(&self, rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush) {
        let outer = rect(M, PREVIEW_TOP, W - M, PREVIEW_BOTTOM);
        let light = self.s.light();
        rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        br.SetColor(&c(DESKTOP));
        rt.FillRoundedRectangle(&rounded(outer, 8.0), br);
        let tb_top = PREVIEW_BOTTOM - TASKBAR_H;
        br.SetColor(&c(if light { (0xEE, 0xEE, 0xEE) } else { (0x1C, 0x1C, 0x1C) }));
        rt.FillRoundedRectangle(&rounded(rect(outer.left, tb_top, outer.right, outer.bottom), 8.0), br);
        rt.FillRectangle(&rect(outer.left, tb_top, outer.right, tb_top + 10.0), br);
        br.SetColor(&c(CARD_BORDER));
        rt.DrawRoundedRectangle(&rounded(inset(outer, 0.5), 7.5), br, 1.0, None);

        let big = self.s.size == Size::Normal;
        let si = big as usize;
        let px = if big { 3.0 } else { 2.0 };
        let (octo_w, octo_h) = (12.0 * px, 11.0 * px);
        let box_h = if big { 44.0 } else { 34.0 };
        let mid_gap = if big { 10.0 } else { 8.0 };
        let dot = if big { 7.0 } else { 6.0 };
        let dot_w = dot + 5.0;
        let half = if big { 17.0 } else { 15.0 };

        let (views, _) = self.preview();
        let widths: Vec<(f32, f32)> = views
            .iter()
            .map(|v| {
                let name_w = self.measure(&v.name, &self.f.pname[si]);
                let status_w = dot_w + self.measure(&v.label, &self.f.pstatus[si]);
                let tw = name_w.max(status_w).min(180.0);
                let w = if v.overflow {
                    10.0 + tw + 10.0
                } else if !self.s.show_text {
                    6.0 + octo_w + 6.0
                } else {
                    6.0 + octo_w + mid_gap + tw + 10.0
                };
                (w, tw)
            })
            .collect();
        let total: f32 = widths.iter().map(|(w, _)| w).sum::<f32>() + 2.0 * (views.len().max(1) as f32 - 1.0);
        let mut x = match self.s.position {
            Position::Left => outer.left + 16.0,
            Position::Center => (outer.left + outer.right - total) / 2.0,
            Position::Right => outer.right - 16.0 - total,
        };
        let mid = tb_top + TASKBAR_H / 2.0;
        let name_fg = if light { (0x1B, 0x1B, 0x1B) } else { (0xF4, 0xF4, 0xF5) };

        for (v, (w, tw)) in views.iter().zip(widths) {
            let bx = rect(x, mid - box_h / 2.0, x + w, mid + box_h / 2.0);
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            if v.state == State::Wait && !v.overflow {
                br.SetColor(&D2D1_COLOR_F { r: 245.0 / 255.0, g: 165.0 / 255.0, b: 36.0 / 255.0, a: 0.16 });
                rt.FillRoundedRectangle(&rounded(bx, 6.0), br);
                br.SetColor(&D2D1_COLOR_F { r: 245.0 / 255.0, g: 165.0 / 255.0, b: 36.0 / 255.0, a: 0.45 });
                rt.DrawRoundedRectangle(&rounded(inset(bx, 0.5), 5.5), br, 1.0, None);
            }
            let mut tx = x + 10.0;
            if !v.overflow {
                let bob = if self.anim_on && v.state == State::Work && (self.tick / 2) % 2 == 1
                    || self.anim_on && v.state == State::Wait && (self.tick / 3) % 2 == 1
                {
                    -px
                } else {
                    0.0
                };
                let frame_b = self.anim_on && v.state == State::Work && self.tick % 2 == 1;
                let (ox, oy) = (x + 6.0, mid - octo_h / 2.0 + bob);
                let mut look = self.s.look(&v.key);
                if self.s.color_by_state {
                    look.1 = preview_colors(v.state, false).0;
                }
                self.draw_avatar(rt, br, ox, oy, px, look, v.state, frame_b);
                tx = ox + octo_w + mid_gap;
                if !self.s.show_text {
                    x += w + 2.0;
                    continue;
                }
            }
            self.text(rt, br, &v.name, &self.f.pname[si], rect(tx, mid - half, tx + tw, mid), name_fg);
            let (dot_c, text_c) = preview_colors(v.state, light);
            let mut sx = tx;
            if !v.overflow {
                rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                br.SetColor(&c(dot_c));
                let dy = mid + half / 2.0;
                rt.FillEllipse(&D2D1_ELLIPSE { point: pt(tx + dot / 2.0, dy), radiusX: dot / 2.0, radiusY: dot / 2.0 }, br);
                sx += dot_w;
            }
            self.text(rt, br, &v.label, &self.f.pstatus[si], rect(sx, mid, tx + tw, mid + half), text_c);
            x += w + 2.0;
        }
    }

    // ----- Souris -----

    fn hit_at(&self, x_px: i32, y_px: i32) -> Option<Action> {
        let (x, y) = (x_px as f32 / self.scale(), y_px as f32 / self.scale());
        self.hits
            .iter()
            .find(|h| x >= h.r.left && x < h.r.right && y >= h.r.top && y < h.r.bottom)
            .map(|h| h.a)
    }

    fn hit_rect(&self, a: Action) -> Option<D2D_RECT_F> {
        self.hits.iter().find(|h| h.a == a).map(|h| h.r)
    }

    /// Coin bas-gauche d'une zone, en pixels écran (pour ouvrir un menu dessous).
    fn screen_point(&self, r: D2D_RECT_F) -> (i32, i32) {
        let s = self.scale();
        let mut p = POINT { x: (r.left * s) as i32, y: (r.bottom * s) as i32 + 2 };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut p);
        }
        (p.x, p.y)
    }

    fn on_wheel(&mut self, delta: i32) {
        let max = (self.content_h - (H - GRID_TOP)).max(0.0);
        let next = (self.scroll - delta as f32 / 120.0 * 48.0).clamp(0.0, max);
        if next != self.scroll {
            self.finish_edit(true);
            self.scroll = next;
            self.invalidate();
        }
    }

    fn on_mouse_move(&mut self, x: i32, y: i32) {
        let h = self.hit_at(x, y);
        if h != self.hover {
            self.hover = h;
            self.invalidate();
        }
        if !self.tracking {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            self.tracking = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
        }
    }

    // ----- Champ de saisie d'un nom -----

    fn start_edit(&mut self) {
        let Some(project) = self.open_project.clone() else { return };
        let current = self.s.display_name(&project).to_string();
        self.edit_project = Some(project);
        let s = self.scale();
        let r = rect(self.edit_rect.left + 9.0, self.edit_rect.top + 1.0, self.edit_rect.right - 6.0, self.edit_rect.bottom - 3.0);
        unsafe {
            let _ = SetWindowTextW(self.edit, &HSTRING::from(current));
            let _ = SetWindowPos(
                self.edit,
                HWND_TOP,
                (r.left * s) as i32,
                ((r.top + 5.0) * s) as i32,
                ((r.right - r.left) * s) as i32,
                (20.0 * s) as i32,
                SWP_SHOWWINDOW,
            );
            let _ = SetFocus(self.edit);
            SendMessageW(self.edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
        }
        self.invalidate();
    }

    fn finish_edit(&mut self, commit: bool) {
        let Some(project) = self.edit_project.take() else { return };
        unsafe {
            if commit {
                let mut buf = [0u16; 256];
                let n = GetWindowTextW(self.edit, &mut buf);
                let name = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
                self.s.set_rename(&project, &name);
                let _ = self.s.save();
                self.update_anim();
            }
            let _ = ShowWindow(self.edit, SW_HIDE);
            let _ = SetFocus(self.hwnd);
        }
        self.invalidate();
    }
}

/// Garde les `max` agents les plus urgents (attente, erreur, travail…) dans leur ordre d'origine.
pub(crate) fn keep_most_urgent<T>(list: Vec<T>, max: usize, state: impl Fn(&T) -> State) -> Vec<T> {
    let rank = |s: State| match s {
        State::Wait => 0,
        State::Error => 1,
        State::Work => 2,
        State::Done => 3,
        State::Idle => 4,
    };
    let mut order: Vec<usize> = (0..list.len()).collect();
    order.sort_by_key(|&i| (rank(state(&list[i])), i));
    let mut keep: Vec<usize> = order.into_iter().take(max).collect();
    keep.sort_unstable();
    list.into_iter().enumerate().filter(|(i, _)| keep.contains(i)).map(|(_, v)| v).collect()
}

/// (point, texte) de chaque état, en thème sombre ou clair.
pub fn preview_colors(s: State, light: bool) -> (Rgb, Rgb) {
    let dot = match s {
        State::Work => (0x4C, 0x8D, 0xF6),
        State::Wait => (0xF5, 0xA5, 0x24),
        State::Done => (0x3D, 0xBE, 0x7A),
        State::Idle => (0x8A, 0x8F, 0x98),
        State::Error => (0xE5, 0x48, 0x4D),
    };
    let text = if light {
        match s {
            State::Work => (0x1D, 0x4E, 0xD8),
            State::Wait => (0x9A, 0x5B, 0x00),
            State::Done => (0x15, 0x80, 0x3D),
            State::Idle => (0x52, 0x52, 0x5B),
            State::Error => (0xB9, 0x1C, 0x1C),
        }
    } else {
        match s {
            State::Work => (0x8F, 0xB8, 0xFF),
            State::Wait => (0xF7, 0xC0, 0x63),
            State::Done => (0x6F, 0xDB, 0xA4),
            State::Idle => (0xA9, 0xAD, 0xB5),
            State::Error => (0xFF, 0x8A, 0x8D),
        }
    };
    (dot, text)
}

/// Menu sous une zone ; renvoie l'identifiant choisi (0 si aucun).
unsafe fn popup_menu(hwnd: HWND, at: (i32, i32), items: &[(String, usize, bool, bool)]) -> usize {
    let Ok(menu) = CreatePopupMenu() else { return 0 };
    for (label, id, checked, enabled) in items {
        let mut flags = MF_STRING;
        if *checked {
            flags |= MF_CHECKED;
        }
        if !*enabled {
            flags |= MF_GRAYED;
        }
        let _ = AppendMenuW(menu, flags, *id, &HSTRING::from(label.as_str()));
    }
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, at.0, at.1, 0, hwnd, None);
    let _ = DestroyMenu(menu);
    cmd.0 as usize
}

/// Boîte « Ouvrir » limitée aux .exe.
unsafe fn browse_exe(hwnd: HWND) -> Option<String> {
    let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    let filters = [
        COMDLG_FILTERSPEC { pszName: w!("Programmes"), pszSpec: w!("*.exe") },
        COMDLG_FILTERSPEC { pszName: w!("Tous les fichiers"), pszSpec: w!("*.*") },
    ];
    dlg.SetFileTypes(&filters).ok()?;
    dlg.SetTitle(w!("Choisir l'exécutable claude")).ok()?;
    dlg.Show(hwnd).ok()?;
    let item = dlg.GetResult().ok()?;
    let p: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as *const c_void));
    s
}

/// Exécute une action après le clic (sans garder l'état emprunté pendant un menu ou une boîte).
unsafe fn perform(hwnd: HWND, a: Action) {
    match a {
        Action::Tab(i) => {
            with_ui(|u| {
                u.finish_edit(false);
                u.tab = i;
                u.scroll = 0.0;
                u.confirm_hooks = false;
                u.hover = None;
                u.invalidate();
            });
        }
        Action::Toggle(t) => {
            with_ui(|u| u.toggle_flip(t));
        }
        Action::Seg(k, i) => {
            with_ui(|u| u.seg_set(k, i));
        }
        Action::Select(k) => {
            let Some((at, cur)) = with_ui(|u| (u.hit_rect(a).map(|r| u.screen_point(r)), u.select_get(k))) else { return };
            let Some(at) = at else { return };
            let items: Vec<_> = select_opts(k).iter().enumerate().map(|(i, (l, v))| (l.to_string(), i + 1, *v == cur, true)).collect();
            let cmd = popup_menu(hwnd, at, &items);
            if cmd > 0 {
                let v = select_opts(k)[cmd - 1].1;
                with_ui(|u| u.select_set(k, v));
            }
        }
        Action::Project(i) => {
            with_ui(|u| {
                u.finish_edit(true);
                let key = u.project_list().get(i).cloned();
                u.open_project = if u.open_project == key { None } else { key };
                u.invalidate();
            });
        }
        Action::EditName => {
            with_ui(|u| u.start_edit());
        }
        Action::Animal(animal) => {
            with_ui(|u| {
                let Some(key) = u.open_project.clone() else { return };
                // L'animal attribué d'office n'a pas besoin d'être enregistré.
                let pick = (animal != Animal::for_project(&key)).then_some(animal);
                u.s.edit_project(&key, |p| p.animal = pick);
                u.save();
            });
        }
        Action::Color(i) => {
            with_ui(|u| {
                let Some(key) = u.open_project.clone() else { return };
                u.s.edit_project(&key, |p| p.color = i.map(|i| PALETTE[i].1));
                u.save();
            });
        }
        Action::Button(b) => match b {
            Btn::InstallHooks | Btn::ConfirmRemove => {
                with_ui(|u| {
                    u.confirm_hooks = false;
                    if let Err(e) = install::set_hooks_enabled(b == Btn::InstallHooks) {
                        install::message(&e, true);
                    }
                    u.refresh();
                    u.invalidate();
                });
            }
            Btn::RemoveHooks => {
                with_ui(|u| {
                    u.confirm_hooks = true;
                    u.invalidate();
                });
            }
            Btn::CancelRemove => {
                with_ui(|u| {
                    u.confirm_hooks = false;
                    u.invalidate();
                });
            }
            Btn::DndHour | Btn::DndMorning | Btn::DndOff => {
                with_ui(|u| {
                    u.s.dnd_until = match b {
                        Btn::DndHour => status::now() + 3600,
                        Btn::DndMorning => status::now() + settings::secs_until_local_hour(8),
                        _ => 0,
                    };
                    u.save();
                });
            }
            Btn::ResetName => {
                with_ui(|u| {
                    u.finish_edit(false);
                    if let Some(key) = u.open_project.clone() {
                        u.s.set_rename(&key, "");
                        u.save();
                    }
                });
            }
            Btn::QuitBar => {
                quit_bar();
                with_ui(|u| u.refresh());
            }
            Btn::StartBar => {
                start_bar();
                SetTimer(hwnd, TIMER_REFRESH, 300, None);
            }
            Btn::Restart => {
                quit_bar();
                start_bar();
                SetTimer(hwnd, TIMER_REFRESH, 300, None);
            }
            Btn::Browse => {
                if let Some(path) = browse_exe(hwnd) {
                    with_ui(|u| {
                        u.s.claude_exe = path;
                        u.save();
                    });
                }
            }
            Btn::AutoExe => {
                with_ui(|u| {
                    u.s.claude_exe.clear();
                    u.save();
                });
            }
        },
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with_ui(|u| u.render(ps.hdc));
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_TIMER => {
                match wparam.0 {
                    TIMER_REFRESH => {
                        SetTimer(hwnd, TIMER_REFRESH, 1000, None);
                        with_ui(|u| u.refresh());
                    }
                    TIMER_ANIM => {
                        with_ui(|u| {
                            u.tick = u.tick.wrapping_add(1);
                            let r = RECT {
                                left: 0,
                                top: 0,
                                right: (W * u.scale()) as i32,
                                bottom: (PREVIEW_BOTTOM * u.scale()) as i32 + 1,
                            };
                            let _ = InvalidateRect(hwnd, Some(&r), false);
                        });
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                with_ui(|u| u.on_wheel(delta));
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = (lo(lparam.0), hi(lparam.0));
                with_ui(|u| u.on_mouse_move(x, y));
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                with_ui(|u| {
                    u.tracking = false;
                    if u.hover.take().is_some() {
                        u.invalidate();
                    }
                });
                LRESULT(0)
            }
            WM_SETCURSOR => {
                if (lparam.0 & 0xFFFF) as u32 == HTCLIENT && with_ui(|u| u.hover.is_some()).unwrap_or(false) {
                    if let Ok(cur) = LoadCursorW(None, IDC_HAND) {
                        SetCursor(cur);
                        return LRESULT(1);
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_LBUTTONDOWN => {
                with_ui(|u| u.finish_edit(true));
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = (lo(lparam.0), hi(lparam.0));
                if let Some(a) = with_ui(|u| u.hit_at(x, y)).flatten() {
                    perform(hwnd, a);
                }
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wparam.0 as *mut c_void);
                SetTextColor(hdc, COLORREF(0x00F3F3F3));
                SetBkColor(hdc, COLORREF(0x001F1F1F));
                LRESULT(with_ui(|u| u.edit_brush.0 as isize).unwrap_or(0))
            }
            WM_DPICHANGED => {
                let dpi = (wparam.0 & 0xFFFF) as u32;
                let r = *(lparam.0 as *const RECT);
                with_ui(|u| {
                    u.dpi = dpi.max(96);
                    if let Some(rt) = &u.rt {
                        rt.SetDpi(u.dpi as f32, u.dpi as f32);
                    }
                    let old = u.edit_font;
                    u.edit_font = make_edit_font(u.scale());
                    SendMessageW(u.edit, WM_SETFONT, WPARAM(u.edit_font.0 as usize), LPARAM(1));
                    let _ = DeleteObject(old);
                });
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

pub fn run() -> Result<()> {
    unsafe {
        let _mutex = CreateMutexW(None, true, w!("Local\\ClaudeAgentBarSettings"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Déjà ouverte : on la ramène devant.
            if let Ok(h) = FindWindowW(w!("ClaudeAgentBarSettings"), PCWSTR::null()) {
                let _ = ShowWindow(h, SW_RESTORE);
                let _ = SetForegroundWindow(h);
            }
            return Ok(());
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = w!("ClaudeAgentBarSettings");
        let wc = WNDCLASSW {
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: octo::icon(32),
            hInstance: instance,
            lpszClassName: class,
            lpfnWndProc: Some(wndproc),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("Claude Agent Bar · Réglages"),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            W as i32,
            H as i32,
            None,
            None,
            instance,
            None,
        )?;
        let dpi = GetDpiForWindow(hwnd).max(96);
        let scale = dpi as f32 / 96.0;

        // Taille extérieure pour une zone cliente de W × H DIP, centrée sur l'écran de travail.
        let mut r = RECT { left: 0, top: 0, right: (W * scale).round() as i32, bottom: (H * scale).round() as i32 };
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), dpi);
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let (ow, oh) = (r.right - r.left, r.bottom - r.top);
        let _ = SetWindowPos(
            hwnd,
            None,
            work.left + (work.right - work.left - ow) / 2,
            work.top + (work.bottom - work.top - oh) / 2,
            ow,
            oh,
            SWP_NOZORDER,
        );

        // Barre de titre sombre, de la couleur du fond.
        let dark = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const c_void, 4);
        let caption = COLORREF(0x001F1F1F);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &caption as *const _ as *const c_void, 4);
        SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(octo::icon(16).0 as isize));

        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            100,
            24,
            hwnd,
            None,
            instance,
            None,
        )?;
        let edit_font = make_edit_font(scale);
        SendMessageW(edit, WM_SETFONT, WPARAM(edit_font.0 as usize), LPARAM(1));
        SendMessageW(edit, EM_LIMITTEXT, WPARAM(60), LPARAM(0));

        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let f = make_fmts(&dw)?;
        let mut ui = Ui {
            hwnd,
            d2d,
            dw,
            f,
            rt: None,
            dpi,
            s: settings::load(),
            tab: 1,
            agents: Vec::new(),
            hooks: false,
            autostart: false,
            bar_running: false,
            hits: Vec::new(),
            hover: None,
            tracking: false,
            tick: 0,
            anim_on: false,
            edit,
            edit_font,
            edit_brush: CreateSolidBrush(COLORREF(0x001F1F1F)),
            edit_project: None,
            edit_rect: rect(0.0, 0.0, 0.0, 0.0),
            confirm_hooks: false,
            open_project: None,
            scroll: 0.0,
            content_h: 0.0,
        };
        ui.agents = status::load_all();
        ui.hooks = install::hooks_installed();
        ui.autostart = settings::autostart::enabled();
        ui.bar_running = bar_window().is_some();
        UI.with(|cell| *cell.borrow_mut() = Some(ui));
        with_ui(|u| u.update_anim());

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        SetTimer(hwnd, TIMER_REFRESH, 1000, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            // Entrée valide le nom, Échap l'abandonne.
            if msg.hwnd == edit && msg.message == WM_KEYDOWN {
                let key = VIRTUAL_KEY(msg.wParam.0 as u16);
                if key == VK_RETURN || key == VK_ESCAPE {
                    with_ui(|u| u.finish_edit(key == VK_RETURN));
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UI.with(|cell| {
            if let Some(u) = cell.borrow_mut().take() {
                let _ = DeleteObject(u.edit_font);
                let _ = DeleteObject(u.edit_brush);
            }
        });
        CoUninitialize();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_most_urgent_in_order() {
        let list = vec![State::Done, State::Work, State::Idle, State::Wait, State::Done];
        let kept = keep_most_urgent(list, 3, |s| *s);
        assert_eq!(kept, vec![State::Done, State::Work, State::Wait]);
    }

    #[test]
    fn every_select_has_options() {
        for k in [Lk::MaxAgents, Lk::RemoveDone, Lk::Stale, Lk::Sound] {
            assert!(select_opts(k).len() >= 2);
        }
    }
}
