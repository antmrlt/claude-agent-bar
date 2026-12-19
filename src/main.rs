// Pas de console : la barre est une fenêtre, et le mode hook doit rester invisible.
#![windows_subsystem = "windows"]

mod bar;
mod hook;
mod host;
mod install;
mod markdown;
mod octo;
mod owned;
mod quota;
mod popup;
mod settings;
mod settings_ui;
mod status;
mod subagents;
mod transcript;

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("hook") => hook::run(),
        Some("statusline") => quota::run_statusline(),
        Some("install") => install::install(),
        Some("uninstall") => install::uninstall(),
        Some("settings") => {
            if let Err(e) = settings_ui::run() {
                install::message(&format!("Impossible d'ouvrir les réglages : {e}"), true);
            }
        }
        _ => {
            if let Err(e) = bar::run() {
                install::message(&format!("La mini-barre n'a pas pu démarrer :\n{e}"), true);
            }
        }
    }
}
