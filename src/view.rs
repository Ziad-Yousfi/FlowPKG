//! Vue d'un jeu chargé, commune aux interfaces Windows et portable.
//!
//! Les formes sont dessinées dans le `Canvas` ; les textes sont renvoyés sous
//! forme de commandes, exécutées ensuite par chaque interface (GDI ou fontdue).

use crate::pkg_parser::{format_file_size, PKGInfo};
use crate::platform::Platform;
use crate::render::{Canvas, DecodedIcon, Rect, Rgba};
use crate::sfo_parser::SfoValue;

const TEXT: Rgba = Rgba::rgb(232, 234, 237);
const MUTED: Rgba = Rgba::rgb(150, 160, 182);
const ACCENT: Rgba = Rgba::rgb(64, 180, 255);
const ORANGE: Rgba = Rgba::rgb(255, 167, 38);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FontId {
    Title,
    Section,
    Body,
    Label,
    Badge,
    Mono,
}

/// Une ligne de texte, centrée verticalement dans `rect`.
pub struct TextCmd {
    pub font: FontId,
    pub color: Rgba,
    pub rect: Rect,
    pub text: String,
    pub center: bool,
    pub clip: Option<Rect>,
}

pub trait Measure {
    fn width(&mut self, font: FontId, text: &str) -> f32;
    fn line_h(&mut self, font: FontId) -> f32;
}

/// Résultat du dessin : textes à afficher et géométrie du défilement.
#[derive(Default)]
pub struct ViewOut {
    pub texts: Vec<TextCmd>,
    pub scroll_y: f32,
    pub max_scroll_y: f32,
    pub track: Rect,
    pub thumb: Rect,
}

pub struct ViewIn<'a> {
    pub info: &'a PKGInfo,
    pub icon: Option<&'a DecodedIcon>,
    pub logo: Option<&'a DecodedIcon>,
    pub area: Rect,
    pub scale: f32,
    pub scroll_y: f32,
}

/// Découpe un texte en lignes qui tiennent dans `max_w`.
fn wrap(m: &mut dyn Measure, f: FontId, text: &str, max_w: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.lines() {
        if m.width(f, para) <= max_w {
            lines.push(para.to_string());
            continue;
        }
        let mut cur = String::new();
        for word in para.split_whitespace() {
            let trial = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
            if m.width(f, &trial) <= max_w {
                cur = trial;
                continue;
            }
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            for ch in word.chars() {
                cur.push(ch);
                if cur.chars().count() > 1 && m.width(f, &cur) > max_w {
                    cur.pop();
                    lines.push(std::mem::take(&mut cur));
                    cur.push(ch);
                }
            }
        }
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Raccourcit un texte avec « … » pour qu'il tienne sur une ligne.
fn ellipsize(m: &mut dyn Measure, f: FontId, text: &str, max_w: f32) -> String {
    if m.width(f, text) <= max_w {
        return text.to_string();
    }
    let mut s: Vec<char> = text.chars().collect();
    while s.pop().is_some() {
        let t: String = s.iter().collect::<String>().trim_end().to_string() + "…";
        if m.width(f, &t) <= max_w {
            return t;
        }
    }
    String::new()
}

fn dash(s: &str) -> &str {
    if s.is_empty() { "—" } else { s }
}

fn format_param(v: &SfoValue) -> String {
    match v {
        SfoValue::Int(v) => format!("{v}  (0x{v:08X})"),
        SfoValue::Str(s) | SfoValue::Hex(s) => s.to_string(),
    }
}

enum Row {
    Section(String),
    Pair { key: Vec<String>, val: Vec<String>, mono: bool, alt: bool },
}

pub fn draw(c: &mut Canvas, m: &mut dyn Measure, v: ViewIn) -> ViewOut {
    let s = v.scale;
    let mut out = ViewOut::default();
    let spacing = 14.0 * s;
    let left_w = ((v.area.w - spacing) * 5.0 / 9.0).max(320.0 * s);
    let right_w = (v.area.w - spacing - left_w).max(280.0 * s);
    let left = Rect::new(v.area.x, v.area.y, left_w, v.area.h);
    let right = Rect::new(v.area.x + left_w + spacing, v.area.y, right_w, v.area.h);
    c.draw_glass_frame(left, 14.0 * s, s);
    c.draw_glass_frame(right, 14.0 * s, s);
    let platform = Platform::from_code(&v.info.platform);
    draw_left(c, m, &v, left, &mut out);
    let top = draw_banner(c, m, &v, platform, right, &mut out);
    draw_table(c, m, &v, right, top, &mut out);
    out
}

/// Illustration, titre, badges et cartes d'information.
fn draw_left(c: &mut Canvas, m: &mut dyn Measure, v: &ViewIn, panel: Rect, out: &mut ViewOut) {
    let (s, info) = (v.scale, v.info);
    let pad = 18.0 * s;
    let inner_w = panel.w - 2.0 * pad;
    let x = panel.x + pad;

    // Cadre de l'icône du jeu
    let side = (420.0 * s).min(inner_w).min((panel.h - 210.0 * s).max(140.0 * s));
    let frame = Rect::new(panel.x + (panel.w - side) * 0.5, panel.y + 16.0 * s, side, side);
    c.fill_rounded_rect(frame, 16.0 * s, Rgba::new(0, 18, 50, 140));
    c.stroke_rounded_rect(frame, 16.0 * s, 2.0 * s, Rgba::new(0, 112, 209, 64));
    match v.icon {
        Some(icon) => draw_fit(c, icon, frame.shrink(12.0 * s), s),
        None => c.draw_gamepad_icon(frame.x + side * 0.5, frame.y + side * 0.5, 28.0 * s, TEXT),
    }

    // Titre sur une ligne ; il figure en entier dans les détails
    let title = if info.title.is_empty() { "Unknown title" } else { &info.title };
    let title_r = Rect::new(x, frame.bottom() + 6.0 * s, inner_w, m.line_h(FontId::Title));
    out.texts.push(TextCmd {
        font: FontId::Title,
        color: TEXT,
        rect: title_r,
        text: ellipsize(m, FontId::Title, title, inner_w),
        center: true,
        clip: None,
    });

    // Badges : type de paquet, catégorie
    let sony_pkg = matches!(&*info.platform, "PS4" | "PS5") && &*info.format == "PKG";
    let package = match (sony_pkg, info.is_fake_pkg) {
        (true, true) => "FPKG",
        (true, false) => "Retail PKG",
        _ => &info.format,
    };
    let kind = if info.category_name.is_empty() { &info.category } else { &info.category_name };
    let badge_h = 22.0 * s;
    let badges: Vec<(&str, f32, bool)> = [(&*info.platform, false), (package, sony_pkg && info.is_fake_pkg), (&**kind, false)]
        .into_iter()
        .filter(|(t, _)| !t.is_empty())
        .map(|(t, hot)| (t, m.width(FontId::Badge, t) + 24.0 * s, hot))
        .collect();
    let gap = 8.0 * s;
    let total: f32 = badges.iter().map(|b| b.1 + gap).sum::<f32>() - gap;
    let mut bx = panel.x + (panel.w - total) * 0.5;
    let by = title_r.bottom() + 4.0 * s;
    for (i, (t, w, hot)) in badges.into_iter().enumerate() {
        let r = Rect::new(bx, by, w, badge_h);
        let (fill, line, fg) = match (hot, i) {
            (true, _) => (Rgba::new(255, 152, 0, 36), Rgba::new(255, 152, 0, 100), ORANGE),
            (_, 0) => {
                let (r, g, b) = Platform::from_code(t).map(|p| p.color()).unwrap_or((0, 48, 135));
                (Rgba::rgb(r, g, b), Rgba::new(255, 255, 255, 50), Rgba::rgb(255, 255, 255))
            }
            _ => (Rgba::new(0, 80, 176, 60), Rgba::new(0, 162, 255, 80), ACCENT),
        };
        c.fill_rounded_rect(r, 6.0 * s, fill);
        c.stroke_rounded_rect(r, 6.0 * s, s, line);
        out.texts.push(TextCmd { font: FontId::Badge, color: fg, rect: r, text: t.into(), center: true, clip: None });
        bx += w + gap;
    }

    // Cartes : identifiant sur toute la largeur, puis grille 2 × 2
    let size = format_file_size(info.file_size);
    let sony = matches!(&*info.platform, "PS4" | "PS5");
    let cards: [(&str, &str); 5] = [
        (if sony { "CONTENT ID" } else { "GAME ID" }, dash(&info.content_id)),
        ("REGION", dash(&info.region)),
        ("VERSION", dash(&info.app_version)),
        if sony { ("FIRMWARE", dash(&info.firmware_version)) } else { ("FORMAT", dash(&info.format)) },
        ("SIZE", &size),
    ];
    let top = by + badge_h + 8.0 * s;
    let vgap = 5.0 * s;
    let room = panel.bottom() - 10.0 * s - top;
    let label_h = m.line_h(FontId::Label);
    let min_h = label_h + m.line_h(FontId::Body) + 1.0 * s;
    let h = ((room - 2.0 * vgap) / 3.0).clamp(min_h.min(30.0 * s), 44.0 * s);
    // Fenêtre basse : étiquette et valeur côte à côte
    let inline = h < min_h;
    let half = (inner_w - 6.0 * s) * 0.5;
    for (i, (label, val)) in cards.iter().enumerate() {
        let (cx, row, w) = match i {
            0 => (x, 0, inner_w),
            _ => (x + ((i - 1) % 2) as f32 * (half + 6.0 * s), 1 + (i - 1) / 2, half),
        };
        let r = Rect::new(cx, top + row as f32 * (h + vgap), w, h);
        if r.bottom() > panel.bottom() - 4.0 * s {
            break;
        }
        c.fill_rounded_rect(r, 7.0 * s, Rgba::new(0, 64, 160, 46));
        c.stroke_rounded_rect(r, 7.0 * s, s, Rgba::new(0, 140, 240, 38));
        let (tx, tw) = (r.x + 11.0 * s, r.w - 22.0 * s);
        let (lr, vr) = if inline {
            let lw = 84.0 * s;
            (Rect::new(tx, r.y, lw, h), Rect::new(tx + lw, r.y, tw - lw, h))
        } else {
            let y0 = r.y + (h - min_h) * 0.5;
            (Rect::new(tx, y0, tw, label_h), Rect::new(tx, y0 + label_h, tw, min_h - label_h))
        };
        out.texts.push(TextCmd { font: FontId::Label, color: MUTED, rect: lr, text: (*label).into(), center: false, clip: None });
        out.texts.push(TextCmd {
            font: FontId::Body,
            color: TEXT,
            rect: vr,
            text: ellipsize(m, FontId::Body, val, vr.w),
            center: false,
            clip: None,
        });
    }
}

/// Affiche une image entière et centrée, sans l'agrandir au-delà de `max_scale`.
fn draw_fit(c: &mut Canvas, img: &DecodedIcon, r: Rect, max_scale: f32) {
    let (iw, ih) = (img.width as f32, img.height as f32);
    let k = (r.w / iw).min(r.h / ih).min(max_scale);
    let (w, h) = (iw * k, ih * k);
    c.draw_icon_bilinear(img, Rect::new(r.x + (r.w - w) * 0.5, r.y + (r.h - h) * 0.5, w, h));
}

/// Bandeau de la plateforme ; retourne le haut de la table.
fn draw_banner(c: &mut Canvas, m: &mut dyn Measure, v: &ViewIn, platform: Option<Platform>, panel: Rect, out: &mut ViewOut) -> f32 {
    let s = v.scale;
    let Some(p) = platform else { return panel.y + 12.0 * s };
    let r = Rect::new(panel.x + 12.0 * s, panel.y + 12.0 * s, panel.w - 24.0 * s, 76.0 * s);
    let (cr, cg, cb) = p.color();
    c.fill_rounded_rect(r, 10.0 * s, Rgba::new(cr, cg, cb, 56));
    c.stroke_rounded_rect(r, 10.0 * s, s, Rgba::new(cr, cg, cb, 150));

    // Un logo fourni par l'utilisateur remplace l'emblème et le nom
    if let Some(logo) = v.logo {
        draw_fit(c, logo, r.shrink(10.0 * s), f32::MAX);
        return r.bottom() + 8.0 * s;
    }
    let e = Rect::new(r.x + 11.0 * s, r.y + 11.0 * s, 122.0 * s, 54.0 * s);
    let code = p.draw_emblem(c, e);
    let font = if m.width(FontId::Title, p.code()) <= code.w { FontId::Title } else { FontId::Section };
    out.texts.push(TextCmd { font, color: Rgba::rgb(255, 255, 255), rect: code, text: p.code().into(), center: true, clip: None });

    let tx = e.right() + 14.0 * s;
    let tw = (r.right() - 10.0 * s - tx).max(20.0);
    let name = wrap(m, FontId::Section, p.name(), tw);
    let (nh, bh) = (m.line_h(FontId::Section), m.line_h(FontId::Body));
    let n = name.len().min(2);
    let mut y = r.y + (r.h - n as f32 * nh - bh) * 0.5;
    for line in name.into_iter().take(2) {
        out.texts.push(TextCmd { font: FontId::Section, color: TEXT, rect: Rect::new(tx, y, tw, nh), text: line, center: false, clip: None });
        y += nh;
    }
    let sub = ellipsize(m, FontId::Body, &format!("{}  •  {}", p.maker(), p.year()), tw);
    out.texts.push(TextCmd { font: FontId::Body, color: MUTED, rect: Rect::new(tx, y, tw, bh), text: sub, center: false, clip: None });
    r.bottom() + 8.0 * s
}

/// Table défilante : détails lisibles, puis métadonnées brutes.
fn draw_table(c: &mut Canvas, m: &mut dyn Measure, v: &ViewIn, panel: Rect, top: f32, out: &mut ViewOut) {
    let (s, info) = (v.scale, v.info);
    let bar_w = 6.0 * s;
    let clip = Rect::new(
        panel.x + 12.0 * s,
        top,
        (panel.w - 24.0 * s - bar_w - 5.0 * s).max(160.0),
        (panel.bottom() - 12.0 * s - top).max(40.0),
    );
    let pad = 10.0 * s;
    let key_w = (clip.w * 0.36).clamp(110.0 * s, 210.0 * s);
    let val_x = clip.x + pad + key_w + 12.0 * s;
    let val_w = (clip.right() - pad - val_x).max(60.0);

    let mut rows = vec![Row::Section("Details".into())];
    for (i, (k, val)) in info.details.iter().enumerate() {
        rows.push(Row::Pair {
            key: wrap(m, FontId::Body, k, key_w),
            val: wrap(m, FontId::Body, val, val_w),
            mono: false,
            alt: i % 2 == 0,
        });
    }
    if !info.sfo_params.is_empty() {
        rows.push(Row::Section(format!("Raw metadata ({})", info.sfo_params.len())));
        for (i, (k, val)) in info.sfo_params.iter().enumerate() {
            rows.push(Row::Pair {
                key: wrap(m, FontId::Mono, k, key_w),
                val: wrap(m, FontId::Mono, &format_param(val), val_w),
                mono: true,
                alt: i % 2 == 0,
            });
        }
    }

    let section_h = 34.0 * s;
    let (body_h, mono_h) = (m.line_h(FontId::Body), m.line_h(FontId::Mono));
    let heights: Vec<f32> = rows
        .iter()
        .map(|r| match r {
            Row::Section(_) => section_h,
            Row::Pair { key, val, mono, .. } => {
                let lh = if *mono { mono_h } else { body_h };
                (key.len().max(val.len()) as f32 * lh + 9.0 * s).max(27.0 * s)
            }
        })
        .collect();
    let total: f32 = heights.iter().sum();
    out.max_scroll_y = (total - clip.h).max(0.0);
    out.scroll_y = v.scroll_y.clamp(0.0, out.max_scroll_y);

    let mut y = clip.y - out.scroll_y;
    for (row, h) in rows.into_iter().zip(heights) {
        let ry = y;
        y += h;
        if ry + h <= clip.y {
            continue;
        }
        if ry >= clip.bottom() {
            break;
        }
        match row {
            Row::Section(text) => {
                let r = Rect::new(clip.x + 4.0 * s, ry, clip.w - 8.0 * s, h - 4.0 * s);
                out.texts.push(TextCmd { font: FontId::Section, color: ACCENT, rect: r, text, center: false, clip: Some(clip) });
                let line = Rect::new(clip.x, ry + h - 4.0 * s, clip.w, s.max(1.0));
                c.fill_rect_clipped(line, clip, Rgba::new(0, 162, 255, 80));
            }
            Row::Pair { key, val, mono, alt } => {
                if alt {
                    c.fill_rect_clipped(Rect::new(clip.x, ry, clip.w, h), clip, Rgba::new(255, 255, 255, 11));
                }
                let (font, lh) = if mono { (FontId::Mono, mono_h) } else { (FontId::Body, body_h) };
                for (lines, x, w, color) in [(key, clip.x + pad, key_w, MUTED), (val, val_x, val_w, TEXT)] {
                    let y0 = ry + (h - lines.len() as f32 * lh) * 0.5;
                    for (i, text) in lines.into_iter().enumerate() {
                        let rect = Rect::new(x, y0 + i as f32 * lh, w, lh);
                        out.texts.push(TextCmd { font, color, rect, text, center: false, clip: Some(clip) });
                    }
                }
            }
        }
    }

    out.track = Rect::new(clip.right() + 5.0 * s, clip.y, bar_w, clip.h);
    if out.max_scroll_y > 0.0 {
        let t = out.track;
        c.fill_rounded_rect(t, 3.0 * s, Rgba::new(255, 255, 255, 14));
        let th = (t.h * clip.h / total).max(24.0 * s).min(t.h);
        out.thumb = Rect::new(t.x, t.y + out.scroll_y / out.max_scroll_y * (t.h - th), t.w, th);
        c.fill_rounded_rect(out.thumb, 3.0 * s, Rgba::new(0, 162, 255, 140));
    }
}
