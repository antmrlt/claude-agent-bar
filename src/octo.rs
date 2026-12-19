//! Les avatars pixel : 12 colonnes × 11 lignes (voir docs/design.md).
//! La pieuvre et six autres animaux, mêmes yeux pour chaque état.
//! `.` transparent, `X` corps, `L` reflet, `S` ombre, `W` blanc, `K` noir,
//! `P` rose, `O` jaune.

use crate::status::State;

pub type Rgb = (u8, u8, u8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Animal {
    Octo,
    Cat,
    Fox,
    Frog,
    Crab,
    Owl,
    Rabbit,
}

struct Sprite {
    /// 8 lignes de corps : les lignes 3 et 4 reçoivent les yeux.
    body: [&'static str; 8],
    /// Pattes, deux images pour l'animation.
    a: [&'static str; 3],
    b: [&'static str; 3],
    color: Rgb,
}

const OCTO: Sprite = Sprite {
    body: ["....XXXX....", "..XLLXXXXX..", ".XLXXXXXXXX.", ".XXXXXXXXXX.", ".XXXXXXXXXX.", ".XXXXXXXXXX.", ".XXXXXXXXXX.", "..SXXXXXXS.."],
    a: [".X.XX..XX.X.", "X..X.XX.X..X", "X.X......X.X"],
    b: ["..X.X..X.X..", ".X..X..X..X.", "..X......X.."],
    color: (0xD9, 0x77, 0x57),
};
const CAT: Sprite = Sprite {
    body: [".X........X.", ".XX......XX.", ".XXXXXXXXXX.", ".XXXXXXXXXX.", ".XXXXXXXXXX.", ".XXXXPPXXXX.", "..XXXXXXXX..", "..XLLLLLLX.X"],
    a: ["..XXXXXXXXX.", "..X.X..X.X..", "..X.X..X.X.."],
    b: ["..XXXXXXXXX.", "...X.XX.X...", "...X.XX.X..."],
    color: (0x9A, 0xA0, 0xA6),
};
const FOX: Sprite = Sprite {
    body: [".X........X.", ".XX......XX.", ".XXXXXXXXXX.", ".XXXXXXXXXX.", ".XXXXXXXXXX.", "..XWWWWWWX..", "...WWKKWW...", "..XXXXXXXXWW"],
    a: ["..XXXXXXXXX.", "..X.X..X.X..", "..X.X..X.X.."],
    b: ["..XXXXXXXXX.", "...X.XX.X...", "...X.XX.X..."],
    color: (0xE8, 0x83, 0x3A),
};
const FROG: Sprite = Sprite {
    body: ["............", "..XX....XX..", ".XXXX..XXXX.", ".XXXXXXXXXX.", ".XXXXXXXXXX.", "XXXXXXXXXXXX", ".XSSSSSSSSX.", ".XLLLLLLLLX."],
    a: ["XX.XXXXXX.XX", "X..X....X..X", "............"],
    b: [".XXXXXXXXXX.", "XX..X..X..XX", "............"],
    color: (0x4C, 0xAF, 0x6A),
};
const CRAB: Sprite = Sprite {
    body: ["X.X......X.X", "XXX......XXX", ".X.XXXXXX.X.", ".XXXXXXXXXX.", ".XXXXXXXXXX.", "XXXXXXXXXXXX", ".XXXXXXXXXX.", "..SXXXXXXS.."],
    a: [".X.X....X.X.", "X.X......X.X", "............"],
    b: ["X.X......X.X", ".X.X....X.X.", "............"],
    color: (0xE5, 0x48, 0x4D),
};
const OWL: Sprite = Sprite {
    body: [".XX......XX.", ".XXX....XXX.", ".XXXXXXXXXX.", ".XLLLXXLLLX.", ".XLLLXXLLLX.", ".XXXXOOXXXX.", "XXLLLLLLLLXX", ".XLLLLLLLLX."],
    a: ["..XXXXXXXX..", "...OO..OO...", "............"],
    b: ["..XXXXXXXX..", "..OO....OO..", "............"],
    color: (0xA0, 0x71, 0x4F),
};
const RABBIT: Sprite = Sprite {
    body: ["..XX....XX..", "..XP....PX..", "..XP....PX..", ".XXXXXXXXXX.", ".XXXXXXXXXX.", ".XXXXPPXXXX.", "..XWWWWWWX..", "..XXXXXXXX.."],
    a: ["..XXXXXXXX..", "..XX....XX..", "............"],
    b: ["..XXXXXXXX..", ".XX......XX.", "............"],
    color: (0xB9, 0xB4, 0xC7),
};

impl Animal {
    pub const ALL: [Animal; 7] = [Animal::Octo, Animal::Cat, Animal::Fox, Animal::Frog, Animal::Crab, Animal::Owl, Animal::Rabbit];

    fn sprite(self) -> &'static Sprite {
        match self {
            Animal::Octo => &OCTO,
            Animal::Cat => &CAT,
            Animal::Fox => &FOX,
            Animal::Frog => &FROG,
            Animal::Crab => &CRAB,
            Animal::Owl => &OWL,
            Animal::Rabbit => &RABBIT,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Animal::Octo => "octo",
            Animal::Cat => "cat",
            Animal::Fox => "fox",
            Animal::Frog => "frog",
            Animal::Crab => "crab",
            Animal::Owl => "owl",
            Animal::Rabbit => "rabbit",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Animal::Octo => "Pieuvre",
            Animal::Cat => "Chat",
            Animal::Fox => "Renard",
            Animal::Frog => "Grenouille",
            Animal::Crab => "Crabe",
            Animal::Owl => "Hibou",
            Animal::Rabbit => "Lapin",
        }
    }

    pub fn from_id(id: &str) -> Option<Animal> {
        Animal::ALL.into_iter().find(|a| a.id() == id)
    }

    /// Couleur d'origine de l'animal.
    pub fn color(self) -> Rgb {
        self.sprite().color
    }

    /// Animal attribué d'office à un projet : toujours le même pour un même nom.
    pub fn for_project(project: &str) -> Animal {
        // FNV-1a : stable d'une version à l'autre, contrairement au hachage de std.
        let mut h: u32 = 0x811C_9DC5;
        for b in project.bytes() {
            h ^= b as u32;
            h = h.wrapping_mul(0x0100_0193);
        }
        Animal::ALL[(h % Animal::ALL.len() as u32) as usize]
    }
}

/// Les couleurs proposées dans les réglages, lisibles sur fond clair et sombre.
pub const PALETTE: [(&str, Rgb); 10] = [
    ("Orange Claude", (0xD9, 0x77, 0x57)),
    ("Rouge", (0xE5, 0x48, 0x4D)),
    ("Ambre", (0xE8, 0xA3, 0x3D)),
    ("Vert", (0x4C, 0xAF, 0x6A)),
    ("Menthe", (0x3F, 0xBF, 0xA5)),
    ("Bleu", (0x4C, 0x8D, 0xF6)),
    ("Indigo", (0x7C, 0x6C, 0xF0)),
    ("Rose", (0xE0, 0x6C, 0xA8)),
    ("Brun", (0xA0, 0x71, 0x4F)),
    ("Gris", (0x9A, 0xA0, 0xA6)),
];

fn eyes(state: State) -> [&'static [u8; 12]; 2] {
    match state {
        State::Work => [b".XXWKXXWKXX.", b".XXKKXXKKXX."],
        State::Wait => [b".XXKWXXKWXX.", b".XXKKXXKKXX."],
        State::Done => [b".XXXKXXKXXX.", b".XXKXKKXKXX."],
        State::Idle => [b".XXXXXXXXXX.", b".XXKKXXKKXX."],
        State::Error => [b".XXKXKKXKXX.", b".XXXKXXKXXX."],
    }
}

fn row(s: &str) -> [u8; 12] {
    let mut r = [b'.'; 12];
    r.copy_from_slice(&s.as_bytes()[..12]);
    r
}

/// Les 11 lignes de 12 pixels de l'animal dans cet état.
pub fn rows(animal: Animal, state: State, frame_b: bool) -> [[u8; 12]; 11] {
    let sp = animal.sprite();
    let mut out = [[b'.'; 12]; 11];
    for (i, r) in sp.body.iter().enumerate() {
        out[i] = row(r);
    }
    // Les yeux se posent sur les colonnes 3 à 8, sans toucher au reste du corps.
    for (k, eye) in eyes(state).iter().enumerate() {
        for c in 3..=8 {
            if matches!(eye[c], b'W' | b'K') {
                out[3 + k][c] = eye[c];
            }
        }
    }
    let legs = if frame_b { &sp.b } else { &sp.a };
    for (i, r) in legs.iter().enumerate() {
        out[8 + i] = row(r);
    }
    out
}

fn mix(c: Rgb, t: u8, keep: u32) -> Rgb {
    let m = |x: u8| ((x as u32 * keep + t as u32 * (100 - keep) + 50) / 100) as u8;
    (m(c.0), m(c.1), m(c.2))
}

/// Couleur d'un pixel pour la couleur de corps `base`, ou `None` s'il est transparent.
pub fn color(ch: u8, base: Rgb) -> Option<Rgb> {
    Some(match ch {
        b'X' => base,
        b'L' => mix(base, 255, 60), // corps + 40 % de blanc
        b'S' => mix(base, 0, 75),   // corps + 25 % de noir
        b'W' => (0xFA, 0xF9, 0xF5),
        b'K' => (0x14, 0x14, 0x13),
        b'P' => (0xF2, 0xA7, 0xB5),
        b'O' => (0xF2, 0xC1, 0x4E),
        _ => return None,
    })
}

pub fn parse_hex(s: &str) -> Option<Rgb> {
    let h = s.trim().strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

pub fn to_hex(c: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", c.0, c.1, c.2)
}

/// Icône Windows de la pieuvre au repos, de `size` × `size` pixels.
pub fn icon(size: i32) -> windows::Win32::UI::WindowsAndMessaging::HICON {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};
    let size = size.max(12);
    let px = (size / 12).max(1);
    let (ox, oy) = ((size - 12 * px) / 2, (size - 11 * px) / 2);
    let mut pixels = vec![0u32; (size * size) as usize];
    for (ry, row) in rows(Animal::Octo, State::Idle, false).iter().enumerate() {
        for (cx, &ch) in row.iter().enumerate() {
            if let Some((r, g, b)) = color(ch, OCTO.color) {
                let argb = 0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32;
                for dy in 0..px {
                    for dx in 0..px {
                        let x = ox + cx as i32 * px + dx;
                        let y = oy + ry as i32 * px + dy;
                        pixels[(y * size + x) as usize] = argb;
                    }
                }
            }
        }
    }
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(color_bmp) = CreateDIBSection(HDC::default(), &info, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0) else {
            return HICON::default();
        };
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u32, pixels.len());
        let mask = CreateBitmap(size, size, 1, 1, None);
        let ii = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color_bmp };
        let icon = CreateIconIndirect(&ii).unwrap_or_default();
        let _ = DeleteObject(color_bmp);
        let _ = DeleteObject(mask);
        icon
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sprite_is_12_by_11() {
        for sp in [&OCTO, &CAT, &FOX, &FROG, &CRAB, &OWL, &RABBIT] {
            for r in sp.body.iter().chain(sp.a.iter()).chain(sp.b.iter()) {
                assert_eq!(r.len(), 12, "{r}");
            }
        }
        for r in OCTO.a.iter().chain(OCTO.b.iter()) {
            let rev: String = r.chars().rev().collect();
            assert_eq!(*r, rev);
        }
    }

    #[test]
    fn octopus_keeps_its_original_colors() {
        assert_eq!(color(b'L', OCTO.color), Some((0xE8, 0xAD, 0x9A)));
        assert_eq!(color(b'S', OCTO.color), Some((0xA3, 0x59, 0x41)));
        let r = rows(Animal::Octo, State::Work, false);
        assert_eq!(&r[3], b".XXWKXXWKXX.");
        assert_eq!(&r[0], b"....XXXX....");
    }

    #[test]
    fn ids_and_project_animals_are_stable() {
        for a in Animal::ALL {
            assert_eq!(Animal::from_id(a.id()), Some(a));
        }
        assert_eq!(Animal::for_project("api-backend"), Animal::for_project("api-backend"));
        assert_eq!(parse_hex("#4C8DF6"), Some((0x4C, 0x8D, 0xF6)));
        assert_eq!(to_hex((0x4C, 0x8D, 0xF6)), "#4C8DF6");
        assert_eq!(parse_hex("bleu"), None);
    }
}
