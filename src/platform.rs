//! Plateformes de jeu reconnues : nom, constructeur, couleur et emblème.
//!
//! Les emblèmes sont des dessins originaux (pictogramme + sigle). Pour utiliser
//! une autre image, il suffit de placer `logos/<id>.png` à côté de l'exécutable.

use crate::render::{decode_png_icon, Canvas, DecodedIcon, Rect, Rgba};

/// Pictogramme générique dessiné dans l'emblème.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Media {
    Disc,
    Cartridge,
    Card,
    Handheld,
    DualScreen,
    Package,
}

macro_rules! platforms {
    ($($var:ident, $id:literal, $code:literal, $name:literal, $maker:literal, $year:literal, $media:ident, $rgb:expr;)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Platform { $($var),* }

        impl Platform {
            #[cfg(test)]
            pub const ALL: &'static [Platform] = &[$(Platform::$var),*];
            /// Identifiant : nom du fichier `logos/<id>.png`.
            pub fn id(self) -> &'static str { match self { $(Platform::$var => $id),* } }
            /// Sigle affiché dans l'emblème (aussi stocké dans `PKGInfo::platform`).
            pub fn code(self) -> &'static str { match self { $(Platform::$var => $code),* } }
            pub fn name(self) -> &'static str { match self { $(Platform::$var => $name),* } }
            pub fn maker(self) -> &'static str { match self { $(Platform::$var => $maker),* } }
            pub fn year(self) -> &'static str { match self { $(Platform::$var => $year),* } }
            pub fn media(self) -> Media { match self { $(Platform::$var => Media::$media),* } }
            pub fn color(self) -> (u8, u8, u8) { match self { $(Platform::$var => $rgb),* } }
            pub fn from_code(code: &str) -> Option<Platform> {
                match code { $($code => Some(Platform::$var),)* _ => None }
            }
        }
    };
}

platforms! {
    Ps1, "ps1", "PS1", "PlayStation", "Sony", "1994", Disc, (92, 100, 120);
    Ps2, "ps2", "PS2", "PlayStation 2", "Sony", "2000", Disc, (52, 64, 168);
    Ps3, "ps3", "PS3", "PlayStation 3", "Sony", "2006", Disc, (70, 74, 88);
    Ps4, "ps4", "PS4", "PlayStation 4", "Sony", "2013", Disc, (0, 92, 190);
    Ps5, "ps5", "PS5", "PlayStation 5", "Sony", "2020", Disc, (24, 120, 220);
    Psp, "psp", "PSP", "PlayStation Portable", "Sony", "2004", Disc, (84, 88, 104);
    Nes, "nes", "NES", "Nintendo Entertainment System", "Nintendo", "1983", Cartridge, (176, 44, 48);
    Snes, "snes", "SNES", "Super Nintendo", "Nintendo", "1990", Cartridge, (108, 84, 172);
    N64, "n64", "N64", "Nintendo 64", "Nintendo", "1996", Cartridge, (32, 128, 72);
    GameCube, "gamecube", "GC", "GameCube", "Nintendo", "2001", Disc, (92, 72, 168);
    Wii, "wii", "Wii", "Wii", "Nintendo", "2006", Disc, (40, 148, 188);
    WiiU, "wiiu", "Wii U", "Wii U", "Nintendo", "2012", Disc, (0, 132, 176);
    Switch, "switch", "NSW", "Nintendo Switch", "Nintendo", "2017", Card, (208, 36, 44);
    Gb, "gb", "GB", "Game Boy", "Nintendo", "1989", Handheld, (96, 116, 48);
    Gbc, "gbc", "GBC", "Game Boy Color", "Nintendo", "1998", Handheld, (136, 60, 168);
    Gba, "gba", "GBA", "Game Boy Advance", "Nintendo", "2001", Handheld, (72, 72, 176);
    Ds, "ds", "DS", "Nintendo DS", "Nintendo", "2004", DualScreen, (104, 116, 136);
    Saturn, "saturn", "SAT", "Saturn", "Sega", "1994", Disc, (44, 84, 176);
    Xbox, "xbox", "XBOX", "Xbox", "Microsoft", "2001", Disc, (84, 148, 28);
    Xbox360, "xbox360", "X360", "Xbox 360", "Microsoft", "2005", Disc, (72, 156, 52);
    XboxSeries, "xboxseries", "X|S", "Xbox Series X|S / Xbox One", "Microsoft", "2020 / 2013", Package, (16, 124, 32);
}

impl Platform {
    /// Image fournie par l'utilisateur : `logos/<id>.png` à côté de l'exécutable,
    /// ou à la racine du projet (exécutable dans `dist` ou `target/release`).
    pub fn load_custom_logo(self) -> Option<DecodedIcon> {
        let exe = std::env::current_exe().ok()?;
        let file = format!("{}.png", self.id());
        exe.ancestors().skip(1).take(3).find_map(|dir| {
            let path = dir.join("logos").join(&file);
            if std::fs::metadata(&path).ok()?.len() > 8 * 1024 * 1024 {
                return None;
            }
            decode_png_icon(&std::fs::read(path).ok()?)
        })
    }

    /// Dessine le fond et le pictogramme ; retourne la zone réservée au sigle.
    pub fn draw_emblem(self, c: &mut Canvas, r: Rect) -> Rect {
        let (cr, cg, cb) = self.color();
        let radius = r.h * 0.2;
        c.fill_rounded_rect(r, radius, Rgba::rgb(cr, cg, cb));
        c.stroke_rounded_rect(r, radius, (r.h * 0.025).max(1.0), Rgba::new(255, 255, 255, 60));
        let s = r.h * 0.54;
        let p = Rect::new(r.x + r.h * 0.2, r.y + (r.h - s) * 0.5, s, s);
        draw_media(c, self.media(), p, Rgba::rgb(cr, cg, cb));
        let tx = p.right() + r.h * 0.08;
        Rect::new(tx, r.y, r.right() - r.h * 0.12 - tx, r.h)
    }
}

fn draw_media(c: &mut Canvas, media: Media, r: Rect, bg: Rgba) {
    let fg = Rgba::rgb(240, 243, 248);
    let s = r.w;
    let (cx, cy) = (r.x + s * 0.5, r.y + s * 0.5);
    // Rectangle exprimé en fractions du pictogramme
    let sub = |x: f32, y: f32, w: f32, h: f32| Rect::new(r.x + x * s, r.y + y * s, w * s, h * s);
    match media {
        Media::Disc => {
            c.draw_circle_aa(cx, cy, s * 0.5, fg);
            c.draw_circle_aa(cx, cy, s * 0.17, bg);
            c.draw_circle_aa(cx, cy, s * 0.08, fg);
        }
        Media::Cartridge => {
            c.fill_rounded_rect(sub(0.04, 0.08, 0.92, 0.66), s * 0.08, fg);
            c.fill_rounded_rect(sub(0.2, 0.66, 0.6, 0.26), s * 0.04, fg);
            c.fill_rounded_rect(sub(0.2, 0.2, 0.6, 0.34), s * 0.04, bg);
        }
        Media::Card => {
            c.fill_rounded_rect(sub(0.16, 0.02, 0.68, 0.96), s * 0.1, fg);
            c.fill_rounded_rect(sub(0.26, 0.14, 0.48, 0.48), s * 0.04, bg);
            for i in 0..4 {
                c.fill_rounded_rect(sub(0.27 + 0.125 * i as f32, 0.74, 0.07, 0.16), 0.0, bg);
            }
        }
        Media::Handheld => {
            c.fill_rounded_rect(sub(0.18, 0.0, 0.64, 1.0), s * 0.09, fg);
            c.fill_rounded_rect(sub(0.27, 0.1, 0.46, 0.38), s * 0.03, bg);
            c.fill_rounded_rect(sub(0.26, 0.69, 0.2, 0.07), 0.0, bg);
            c.fill_rounded_rect(sub(0.325, 0.625, 0.07, 0.2), 0.0, bg);
            c.draw_circle_aa(r.x + s * 0.66, r.y + s * 0.72, s * 0.065, bg);
        }
        Media::DualScreen => {
            c.fill_rounded_rect(sub(0.06, 0.0, 0.88, 0.47), s * 0.07, fg);
            c.fill_rounded_rect(sub(0.06, 0.53, 0.88, 0.47), s * 0.07, fg);
            c.fill_rounded_rect(sub(0.26, 0.09, 0.48, 0.29), s * 0.02, bg);
            c.fill_rounded_rect(sub(0.26, 0.62, 0.48, 0.29), s * 0.02, bg);
        }
        Media::Package => {
            c.fill_rounded_rect(sub(0.04, 0.06, 0.92, 0.26), s * 0.05, fg);
            c.fill_rounded_rect(sub(0.1, 0.38, 0.8, 0.56), s * 0.06, fg);
            c.fill_rounded_rect(sub(0.36, 0.47, 0.28, 0.1), s * 0.04, bg);
        }
    }
}
