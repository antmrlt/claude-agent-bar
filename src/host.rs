//! La fenêtre qui héberge une session Claude Code (terminal, IDE, appli
//! Claude) : le hook la retrouve, la barre la ramène au premier plan.

use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM};
use windows::Win32::System::Console::{AttachConsole, FreeConsole, GetConsoleWindow, ATTACH_PARENT_PROCESS};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Ancêtres remontés au plus, du hook jusqu'au terminal.
const MAX_DEPTH: usize = 16;

/// Cherche la fenêtre de la session qui a lancé ce processus. Appelé depuis le
/// hook (enfant de `claude`). 0 si rien de convenable n'est trouvé.
pub fn find_for_current_process() -> u64 {
    unsafe {
        // Console classique (conhost) : la fenêtre n'appartient à aucun ancêtre,
        // mais c'est la console de `claude`. Sous Windows Terminal, cette
        // console est une pseudo-fenêtre invisible : on passe à la suite.
        if AttachConsole(ATTACH_PARENT_PROCESS).is_ok() {
            let w = GetConsoleWindow();
            let _ = FreeConsole();
            if !w.is_invalid() && IsWindowVisible(w).as_bool() {
                return w.0 as u64;
            }
        }
        let parents = process_parents();
        let mut pid = std::process::id();
        for _ in 0..MAX_DEPTH {
            let Some((ppid, exe)) = parents.iter().find(|p| p.0 == pid).map(|p| (p.1, p.2.clone())) else { break };
            // Arrivé au bureau : pas de terminal dans la lignée.
            if exe.eq_ignore_ascii_case("explorer.exe") {
                break;
            }
            if pid != std::process::id() {
                if let Some(w) = main_window_of(pid) {
                    return w.0 as u64;
                }
            }
            if ppid == 0 || ppid == pid {
                break;
            }
            pid = ppid;
        }
        0
    }
}

/// (pid, pid du parent, nom de l'exe) de tous les processus.
unsafe fn process_parents() -> Vec<(u32, u32, String)> {
    let mut out = Vec::new();
    let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
    let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut ok = Process32FirstW(snap, &mut e).is_ok();
    while ok {
        let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
        out.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..len])));
        ok = Process32NextW(snap, &mut e).is_ok();
    }
    let _ = CloseHandle(snap);
    out
}

/// Fenêtre principale d'un processus : visible, sans propriétaire, avec un titre.
unsafe fn main_window_of(pid: u32) -> Option<HWND> {
    struct Search {
        pid: u32,
        found: HWND,
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        let s = &mut *(l.0 as *mut Search);
        let mut owner = 0u32;
        GetWindowThreadProcessId(h, Some(&mut owner));
        if owner == s.pid && is_main_window(h) {
            s.found = h;
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut s = Search { pid, found: HWND::default() };
    let _ = EnumWindows(Some(each), LPARAM(&mut s as *mut Search as isize));
    (!s.found.is_invalid()).then_some(s.found)
}

unsafe fn is_main_window(h: HWND) -> bool {
    if !IsWindowVisible(h).as_bool() || GetWindowTextLengthW(h) == 0 {
        return false;
    }
    if GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
        return false;
    }
    let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
    ex & WS_EX_TOOLWINDOW.0 == 0
}

/// La fenêtre existe encore ?
pub fn is_alive(window: u64) -> bool {
    window != 0 && unsafe { IsWindow(HWND(window as *mut _)).as_bool() }
}

/// Ramène la fenêtre au premier plan (et la restaure si elle est réduite).
/// À appeler juste après un clic de l'utilisateur, sinon Windows refuse.
pub fn focus(window: u64) -> bool {
    if !is_alive(window) {
        return false;
    }
    unsafe {
        let h = HWND(window as *mut _);
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        SetForegroundWindow(h).as_bool()
    }
}
