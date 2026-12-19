//! Quota du forfait Claude (fenêtres de 5 h et de 7 jours).
//!
//! Claude Code ne le donne qu'à la commande de sa *status line*. L'exe
//! s'installe donc aussi comme status line (`claude-agent-bar statusline`) :
//! il recopie le quota dans `agent-status/quota.json`, que la barre lit, et
//! affiche une ligne courte dans le terminal.

use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;

use crate::status;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    /// Pourcentage utilisé, de 0 à 100.
    pub pct: f32,
    /// Fin de la fenêtre (secondes Unix).
    pub resets_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Quota {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
}

fn file() -> PathBuf {
    status::status_dir().join("quota.json")
}

fn window(v: Option<&Value>) -> Option<Window> {
    let v = v?;
    let pct = v.get("used_percentage").and_then(Value::as_f64)?;
    let resets_at = v.get("resets_at").and_then(Value::as_f64).filter(|t| t.is_finite() && *t > 0.0).unwrap_or(0.0) as u64;
    Some(Window { pct: pct.clamp(0.0, 100.0) as f32, resets_at })
}

/// Lit le quota dans le JSON que Claude Code passe à la status line.
pub fn parse(input: &Value) -> Quota {
    let rl = input.get("rate_limits");
    Quota {
        five_hour: window(rl.and_then(|r| r.get("five_hour"))),
        seven_day: window(rl.and_then(|r| r.get("seven_day"))),
    }
}

fn to_json(w: Option<Window>) -> Value {
    match w {
        Some(w) => json!({ "used_percentage": w.pct, "resets_at": w.resets_at }),
        None => Value::Null,
    }
}

/// Ligne affichée sous la saisie de Claude Code.
fn line(q: &Quota, input: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(w) = q.five_hour {
        parts.push(format!("5 h {:.0} %", w.pct));
    }
    if let Some(w) = q.seven_day {
        parts.push(format!("7 j {:.0} %", w.pct));
    }
    if let Some(c) = input.get("context_window").and_then(|c| c.get("used_percentage")).and_then(Value::as_f64) {
        parts.push(format!("contexte {c:.0} %"));
    }
    parts.join(" · ")
}

/// `claude-agent-bar statusline` : appelé par Claude Code à chaque réponse.
pub fn run_statusline() {
    let mut text = String::new();
    if std::io::stdin().read_to_string(&mut text).is_err() {
        return;
    }
    let Ok(input) = serde_json::from_str::<Value>(&text) else { return };
    let q = parse(&input);
    if q.five_hour.is_some() || q.seven_day.is_some() {
        // Une fenêtre absente garde sa dernière valeur encore valable.
        let now = status::now();
        let old = load(now);
        let obj = json!({
            "five_hour": to_json(q.five_hour.or(old.five_hour)),
            "seven_day": to_json(q.seven_day.or(old.seven_day)),
            "updated": now,
        });
        write_atomic(&obj.to_string());
    }
    let mut out = std::io::stdout();
    let _ = write!(out, "{}", line(&q, &input));
    let _ = out.flush();
}

/// Fichier temporaire puis renommage, réessayé si la barre lit le fichier.
fn write_atomic(text: &str) {
    let dir = status::status_dir();
    let _ = fs::create_dir_all(&dir);
    let tmp = dir.join(format!("quota.{}.tmp", std::process::id()));
    if fs::write(&tmp, text).is_err() {
        return;
    }
    for _ in 0..5 {
        if fs::rename(&tmp, file()).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = fs::remove_file(&tmp);
    let _ = fs::write(file(), text);
}

/// Sans date de remise à zéro, une valeur n'est plus crue après ce délai.
const UNDATED_MAX_AGE: u64 = 6 * 3600;

/// Dernier quota connu ; une fenêtre déjà réinitialisée est ignorée.
pub fn load(now: u64) -> Quota {
    let Some(v) = fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
        return Quota::default();
    };
    let updated = v.get("updated").and_then(Value::as_u64).unwrap_or(0);
    let fresh = |w: Option<Window>| {
        w.filter(|w| if w.resets_at == 0 { now.saturating_sub(updated) < UNDATED_MAX_AGE } else { w.resets_at > now })
    };
    Quota { five_hour: fresh(window(v.get("five_hour"))), seven_day: fresh(window(v.get("seven_day"))) }
}

/// Couleur selon le niveau : vert, orange puis rouge.
pub fn level_rgb(pct: f32) -> (u8, u8, u8) {
    // Sur la valeur affichée : « 50 % » n'est jamais vert.
    let pct = pct.round();
    if pct < 50.0 {
        (0x3D, 0xBE, 0x7A)
    } else if pct < 80.0 {
        (0xF5, 0xA5, 0x24)
    } else {
        (0xE5, 0x48, 0x4D)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_rate_limits_from_status_line_input() {
        let v: Value = serde_json::from_str(
            r#"{"rate_limits":{"five_hour":{"used_percentage":42.4,"resets_at":2000},"seven_day":{"used_percentage":10}},
                "context_window":{"used_percentage":23.0}}"#,
        )
        .unwrap();
        let q = parse(&v);
        assert_eq!(q.five_hour, Some(Window { pct: 42.4, resets_at: 2000 }));
        assert_eq!(q.seven_day.map(|w| w.pct), Some(10.0));
        assert_eq!(line(&q, &v), "5 h 42 % · 7 j 10 % · contexte 23 %");
        assert_eq!(parse(&json!({})), Quota::default());
        assert_eq!(level_rgb(10.0), (0x3D, 0xBE, 0x7A));
        assert_eq!(level_rgb(95.0), (0xE5, 0x48, 0x4D));
    }
}
