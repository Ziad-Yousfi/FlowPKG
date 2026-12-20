//! Interface portable (Linux, macOS, et Windows avec la feature `portable`).
//!
//! Même rendu logiciel que la version Windows (`render::Canvas`), mais avec une
//! fenêtre minifb, du texte vectoriel (fontdue + polices Roboto embarquées) et
//! une boîte de dialogue de fichier rfd.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use fontdue::{Font, FontSettings};
use minifb::{Key, MouseButton, MouseMode, Window, WindowOptions};

use crate::pkg_parser::{format_file_size, PKGInfo, PKGParser};
use crate::render::{decode_png_icon, Canvas, DecodedIcon, FlowScratch, Particle, Rect, Rgba};
use crate::sfo_parser::SfoValue;
use crate::updater_unix;

const BG_DEEP_BLUE: Rgba = Rgba::rgb(0, 48, 135);
const BLUE_ACCENT: Rgba = Rgba::rgb(0, 112, 209);
const BLUE_ACCENT_HOVER: Rgba = Rgba::rgb(20, 132, 230);
const BLUE_LIGHT: Rgba = Rgba::rgb(0, 162, 255);
const TEXT_PRIMARY: Rgba = Rgba::rgb(232, 234, 237);
const TEXT_SECONDARY: Rgba = Rgba::rgb(139, 146, 165);
const RED_ERROR: Rgba = Rgba::rgb(239, 83, 80);

const FONT_REGULAR: &[u8] = include_bytes!("../assets/fonts/Roboto-Regular.ttf");
const FONT_BOLD: &[u8] = include_bytes!("../assets/fonts/Roboto-Bold.ttf");
const LOGO_PNG: &[u8] = include_bytes!("../assets/logo_64.png");

// ─── Texte (fontdue) ──────────────────────────────────────────────────────────

struct Face {
    font: Rc<Font>,
    size: f32,
    ascent: f32,
    line_h: f32,
    cache: HashMap<char, (fontdue::Metrics, Vec<u8>)>,
}

impl Face {
    fn new(font: Rc<Font>, size: f32) -> Self {
        let lm = font.horizontal_line_metrics(size);
        let ascent = lm.map(|l| l.ascent).unwrap_or(size * 0.8);
        let line_h = lm.map(|l| l.new_line_size).unwrap_or(size * 1.2);
        Self {
            font,
            size,
            ascent,
            line_h,
            cache: HashMap::new(),
        }
    }

    fn glyph(&mut self, ch: char) -> &(fontdue::Metrics, Vec<u8>) {
        if !self.cache.contains_key(&ch) {
            let g = self.font.rasterize(ch, self.size);
            self.cache.insert(ch, g);
        }
        &self.cache[&ch]
    }

    fn width(&mut self, text: &str) -> f32 {
        let mut w = 0.0;
        for ch in text.chars() {
            w += self.glyph(ch).0.advance_width;
        }
        w
    }

    fn draw(
        &mut self,
        canvas: &mut Canvas,
        x: f32,
        y_top: f32,
        text: &str,
        color: Rgba,
        clip: Option<Rect>,
    ) {
        let baseline = y_top + self.ascent;
        let mut pen = x;
        for ch in text.chars() {
            let g = self.glyph(ch);
            let m = g.0;
            let adv = m.advance_width;
            let gx = pen.round() as i32 + m.xmin;
            let gy = baseline.round() as i32 - (m.ymin + m.height as i32);
            for row in 0..m.height {
                let py = gy + row as i32;
                let row_off = row * m.width;
                for col in 0..m.width {
                    let cov = g.1[row_off + col];
                    if cov > 0 {
                        blend_px(canvas, gx + col as i32, py, color, cov, clip);
                    }
                }
            }
            pen += adv;
        }
    }
}

fn blend_px(canvas: &mut Canvas, x: i32, y: i32, color: Rgba, cov: u8, clip: Option<Rect>) {
    if x < 0 || y < 0 || x >= canvas.width || y >= canvas.height {
        return;
    }
    if let Some(c) = clip {
        let xf = x as f32;
        let yf = y as f32;
        if xf < c.x || xf >= c.right() || yf < c.y || yf >= c.bottom() {
            return;
        }
    }
    let a = (cov as u32 * color.a as u32 + 127) / 255;
    if a == 0 {
        return;
    }
    let idx = y as usize * canvas.width as usize + x as usize;
    let dst = canvas.pixels[idx];
    let inv = 255 - a;
    let r = (((dst >> 16) & 0xFF) * inv + color.r as u32 * a + 127) / 255;
    let g = (((dst >> 8) & 0xFF) * inv + color.g as u32 * a + 127) / 255;
    let b = ((dst & 0xFF) * inv + color.b as u32 * a + 127) / 255;
    canvas.pixels[idx] = (r << 16) | (g << 8) | b;
}

#[derive(Clone, Copy)]
enum Align {
    Left,
    Center,
}

/// Découpe `text` en lignes qui tiennent dans `max_w` (mots, puis caractères).
fn wrap_text(face: &mut Face, text: &str, max_w: f32) -> Vec<String> {
    let max_w = max_w.max(1.0);
    let mut lines: Vec<String> = Vec::new();
    for para in text.split('\n') {
        let mut cur = String::new();
        for word in para.split_whitespace() {
            let candidate = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if face.width(&candidate) <= max_w {
                cur = candidate;
            } else {
                if !cur.is_empty() {
                    lines.push(std::mem::take(&mut cur));
                }
                if face.width(word) <= max_w {
                    cur = word.to_string();
                } else {
                    for ch in word.chars() {
                        let mut trial = cur.clone();
                        trial.push(ch);
                        if !cur.is_empty() && face.width(&trial) > max_w {
                            lines.push(std::mem::take(&mut cur));
                        }
                        cur.push(ch);
                    }
                }
            }
        }
        lines.push(cur);
    }
    lines
}

fn text_height(face: &mut Face, text: &str, max_w: f32) -> f32 {
    wrap_text(face, text, max_w).len() as f32 * face.line_h
}

/// Dessine un texte (retour à la ligne automatique) dans `rect`.
fn draw_paragraph(
    face: &mut Face,
    canvas: &mut Canvas,
    rect: Rect,
    text: &str,
    color: Rgba,
    align: Align,
    vcenter: bool,
    clip: Option<Rect>,
) {
    let lines = wrap_text(face, text, rect.w);
    let total_h = lines.len() as f32 * face.line_h;
    let start_y = if vcenter {
        rect.y + (rect.h - total_h) * 0.5
    } else {
        rect.y
    };
    for (i, line) in lines.iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let lw = face.width(line);
        let x = match align {
            Align::Left => rect.x,
            Align::Center => rect.x + (rect.w - lw) * 0.5,
        };
        face.draw(
            canvas,
            x,
            start_y + i as f32 * face.line_h,
            line,
            color,
            clip,
        );
    }
}

/// Dessine une seule ligne centrée verticalement dans `rect`.
fn draw_line_vcenter(
    face: &mut Face,
    canvas: &mut Canvas,
    rect: Rect,
    text: &str,
    color: Rgba,
    align: Align,
    clip: Option<Rect>,
) {
    let lw = face.width(text);
    let x = match align {
        Align::Left => rect.x,
        Align::Center => rect.x + (rect.w - lw) * 0.5,
    };
    let y = rect.y + (rect.h - face.line_h) * 0.5;
    face.draw(canvas, x, y, text, color, clip);
}

struct Fonts {
    title: Face,
    heading: Face,
    logo: Face,
    section: Face,
    body: Face,
    button: Face,
    badge: Face,
    label: Face,
    mono: Face,
}

impl Fonts {
    fn new() -> Self {
        let regular = Rc::new(
            Font::from_bytes(FONT_REGULAR, FontSettings::default()).expect("police Roboto-Regular"),
        );
        let bold = Rc::new(
            Font::from_bytes(FONT_BOLD, FontSettings::default()).expect("police Roboto-Bold"),
        );
        Self {
            title: Face::new(bold.clone(), 34.0),
            heading: Face::new(regular.clone(), 24.0),
            logo: Face::new(bold.clone(), 21.0),
            section: Face::new(bold.clone(), 19.0),
            body: Face::new(regular.clone(), 17.0),
            button: Face::new(bold.clone(), 15.0),
            badge: Face::new(bold.clone(), 15.0),
            label: Face::new(bold.clone(), 13.0),
            mono: Face::new(regular.clone(), 16.0),
        }
    }
}

fn format_val(val: &SfoValue) -> String {
    match val {
        SfoValue::Int(v) => format!("{v}  (0x{v:08X})"),
        SfoValue::Str(s) | SfoValue::Hex(s) => s.to_string(),
    }
}

fn is_pkg(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("pkg"))
        .unwrap_or(false)
}

fn dash(s: &str) -> &str {
    if s.is_empty() { "—" } else { s }
}

enum UpdateEvent {
    Available(updater_unix::UpdateInfo),
    UpToDate,
    Finished(Result<String, String>),
}

// ─── État de l'application ────────────────────────────────────────────────────

struct App {
    parser: PKGParser,
    info: Option<PKGInfo>,
    icon: Option<DecodedIcon>,
    error: Option<String>,
    logo: Option<DecodedIcon>,

    phase: f32,
    particles: Vec<Particle>,
    particles_w: f32,
    particles_h: f32,
    last_tick: Instant,
    scratch: FlowScratch,

    scroll_y: f32,
    max_scroll_y: f32,
    open_btn: Rect,
    about_btn: Rect,
    about_open: bool,
    update_btn: Rect,
    github_btn: Rect,
    star_toast_visible: bool,
    star_btn: Rect,
    star_dismiss: Rect,
    scroll_track: Rect,
    scroll_thumb: Rect,
    dragging_thumb: bool,
    drag_start_y: f32,
    drag_start_scroll: f32,
    prev_mouse_down: bool,

    update_tx: Sender<UpdateEvent>,
    update_rx: Receiver<UpdateEvent>,
    update_busy: bool,
}

impl App {
    fn new() -> Self {
        let (update_tx, update_rx) = mpsc::channel();
        let tx_check = update_tx.clone();
        std::thread::spawn(move || {
            if let Ok(Some(info)) = updater_unix::check_latest() {
                let _ = tx_check.send(UpdateEvent::Available(info));
            }
        });
        Self {
            parser: PKGParser::new(),
            info: None,
            icon: None,
            error: None,
            logo: decode_png_icon(LOGO_PNG),
            phase: 0.0,
            particles: Vec::new(),
            particles_w: 0.0,
            particles_h: 0.0,
            last_tick: Instant::now(),
            scratch: FlowScratch::new(),
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            open_btn: Rect::default(),
            about_btn: Rect::default(),
            about_open: false,
            update_btn: Rect::default(),
            github_btn: Rect::default(),
            star_toast_visible: !(star_prompt_done() || star_prompt_dismissed()),
            star_btn: Rect::default(),
            star_dismiss: Rect::default(),
            scroll_track: Rect::default(),
            scroll_thumb: Rect::default(),
            dragging_thumb: false,
            drag_start_y: 0.0,
            drag_start_scroll: 0.0,
            prev_mouse_down: false,
            update_tx,
            update_rx,
            update_busy: false,
        }
    }

    fn poll_updates(&mut self) {
        while let Ok(ev) = self.update_rx.try_recv() {
            match ev {
                UpdateEvent::Available(info) => {
                    let text = format!(
                        "Une nouvelle version de FlowPKG est disponible : {}\n\nVersion actuelle : {}\n\nVoulez-vous la télécharger et l'installer maintenant ?",
                        info.version,
                        env!("CARGO_PKG_VERSION")
                    );
                    let answer = rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Info)
                        .set_title("FlowPKG — Mise à jour")
                        .set_description(text)
                        .set_buttons(rfd::MessageButtons::YesNo)
                        .show();
                    if matches!(answer, rfd::MessageDialogResult::Yes) {
                        self.update_busy = true;
                        let tx = self.update_tx.clone();
                        std::thread::spawn(move || {
                            let res = updater_unix::download_and_install(&info);
                            let _ = tx.send(UpdateEvent::Finished(res));
                        });
                    }
                }
                UpdateEvent::UpToDate => {
                    self.update_busy = false;
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Info)
                        .set_title("FlowPKG")
                        .set_description("You are up to date.")
                        .set_buttons(rfd::MessageButtons::Ok)
                        .show();
                }
                UpdateEvent::Finished(res) => {
                    self.update_busy = false;
                    match res {
                        Ok(msg) => {
                            rfd::MessageDialog::new()
                                .set_level(rfd::MessageLevel::Info)
                                .set_title("FlowPKG — Mise à jour")
                                .set_description(msg)
                                .set_buttons(rfd::MessageButtons::Ok)
                                .show();
                        }
                        Err(e) => {
                            rfd::MessageDialog::new()
                                .set_level(rfd::MessageLevel::Error)
                                .set_title("FlowPKG — Mise à jour")
                                .set_description(format!("Mise à jour impossible : {e}"))
                                .set_buttons(rfd::MessageButtons::Ok)
                                .show();
                        }
                    }
                }
            }
        }
    }

    fn load_pkg(&mut self, path: &Path) {
        self.scroll_y = 0.0;
        self.max_scroll_y = 0.0;
        match self.parser.parse(path) {
            Ok(mut info) => {
                self.icon = info.icon_data.take().and_then(|b| decode_png_icon(&b));
                self.error = None;
                self.info = Some(info);
            }
            Err(e) => {
                self.info = None;
                self.icon = None;
                self.error = Some(e.to_string());
            }
        }
    }

    fn ensure_particles(&mut self, w: f32, h: f32) {
        if self.particles.is_empty() && w > 0.0 && h > 0.0 {
            self.particles_w = w;
            self.particles_h = h;
            self.particles = (0..35).map(|i| Particle::new(w, h, i + 1)).collect();
        }
    }

    fn render(
        &mut self,
        pixels: &mut [u32],
        w: i32,
        h: i32,
        fonts: &mut Fonts,
        mouse: Option<(f32, f32)>,
    ) {
        if w <= 0 || h <= 0 {
            return;
        }
        let wf = w as f32;
        let hf = h as f32;
        self.ensure_particles(wf, hf);

        let mut canvas = Canvas {
            pixels,
            width: w,
            height: h,
        };
        canvas.paint_flow_background(&mut self.scratch, self.phase, &self.particles, 1.0);

        let pad_x = 22.0;
        let pad_y = 10.0;
        let top_bar_h = 34.0;
        let logo_x = pad_x + 6.0;
        let logo_y = pad_y + top_bar_h * 0.5;

        if let Some(logo) = &self.logo {
            let side = 24.0;
            canvas.draw_icon_bilinear(
                logo,
                Rect::new(logo_x - 5.0, logo_y - side * 0.5, side, side),
            );
        }

        let btn_h = 30.0;
        let open_w = 114.0;
        let about_w = 74.0;
        let gap = 6.0;
        let mut right = wf - pad_x - 6.0;
        let open_rect = Rect::new(right - open_w, pad_y + (top_bar_h - btn_h) * 0.5, open_w, btn_h);
        right -= open_w + gap;
        let about_rect = Rect::new(right - about_w, pad_y + (top_bar_h - btn_h) * 0.5, about_w, btn_h);

        self.open_btn = open_rect;
        self.about_btn = about_rect;
        let btn_rect = open_rect;

        let hover_open = mouse.map(|(mx, my)| open_rect.contains(mx, my)).unwrap_or(false);
        canvas.fill_rounded_rect(open_rect, 8.0, if hover_open { BLUE_ACCENT_HOVER } else { BLUE_ACCENT });
        canvas.stroke_rounded_rect(open_rect, 8.0, 1.0, Rgba::new(0, 162, 255, 77));
        canvas.draw_folder_icon(open_rect.x + 14.0, open_rect.y + (open_rect.h - 12.0) * 0.5, 12.0, TEXT_PRIMARY);

        let hover_about = mouse.map(|(mx, my)| about_rect.contains(mx, my)).unwrap_or(false);
        canvas.fill_rounded_rect(about_rect, 8.0, if hover_about { BLUE_ACCENT_HOVER } else { BLUE_ACCENT });
        canvas.stroke_rounded_rect(about_rect, 8.0, 1.0, Rgba::new(0, 162, 255, 77));

        let content_y = pad_y + top_bar_h + 10.0;
        let content_rect = Rect::new(
            pad_x,
            content_y,
            (wf - 2.0 * pad_x).max(200.0),
            (hf - content_y - pad_y).max(160.0),
        );

        if self.info.is_none() {
            let border = Rgba::new(0, 112, 209, 64);
            let fill = Rgba::new(8, 12, 28, 102);
            canvas.fill_rounded_rect(content_rect, 14.0, fill);
            canvas.draw_dashed_rect(content_rect.shrink(1.5), 2.0, 9.0, 5.0, border);
            let cx = content_rect.x + content_rect.w * 0.5;
            let cy = content_rect.y + content_rect.h * 0.5;
            if self.error.is_some() {
                canvas.draw_warning_icon(cx, cy - 58.0, 26.0);
            } else {
                canvas.draw_package_icon(cx, cy - 58.0, 28.0);
            }

            draw_line_vcenter(
                &mut fonts.logo,
                &mut canvas,
                Rect::new(logo_x + 22.0, pad_y, 180.0, top_bar_h),
                "FlowPKG",
                TEXT_PRIMARY,
                Align::Left,
                None,
            );
            draw_line_vcenter(
                &mut fonts.button,
                &mut canvas,
                Rect::new(self.open_btn.x + 4.0, self.open_btn.y, self.open_btn.w - 8.0, self.open_btn.h),
                "Open PKG",
                TEXT_PRIMARY,
                Align::Center,
                None,
            );
            draw_line_vcenter(&mut fonts.button, &mut canvas, self.about_btn, "About", TEXT_PRIMARY, Align::Center, None);


            if let Some(msg) = &self.error {
                draw_line_vcenter(
                    &mut fonts.heading,
                    &mut canvas,
                    Rect::new(content_rect.x, cy - 24.0, content_rect.w, 32.0),
                    "Read Error",
                    RED_ERROR,
                    Align::Center,
                    None,
                );
                let wrap_w = (content_rect.w - 120.0).max(160.0);
                draw_paragraph(
                    &mut fonts.body,
                    &mut canvas,
                    Rect::new(cx - wrap_w * 0.5, cy + 16.0, wrap_w, 160.0),
                    msg,
                    TEXT_SECONDARY,
                    Align::Center,
                    false,
                    None,
                );
            } else {
                draw_line_vcenter(
                    &mut fonts.heading,
                    &mut canvas,
                    Rect::new(content_rect.x, cy - 24.0, content_rect.w, 32.0),
                    "Drop a .pkg file here",
                    TEXT_PRIMARY,
                    Align::Center,
                    None,
                );
                draw_line_vcenter(
                    &mut fonts.body,
                    &mut canvas,
                    Rect::new(content_rect.x, cy + 14.0, content_rect.w, 26.0),
                    "or use the \"Open PKG\" button",
                    TEXT_SECONDARY,
                    Align::Center,
                    None,
                );
            }

        // Overlays : panneau About et toast etoile
        if self.about_open {
            let panel_w = 230.0;
            let panel_h = 150.0;
            let panel_x = wf - pad_x - panel_w;
            let panel_y = pad_y + top_bar_h + 4.0;
            let panel = Rect::new(panel_x, panel_y, panel_w, panel_h);
            canvas.fill_rounded_rect(panel, 12.0, Rgba::new(8, 12, 28, 220));
            canvas.stroke_rounded_rect(panel, 12.0, 1.0, Rgba::new(0, 162, 255, 77));
            draw_line_vcenter(&mut fonts.logo, &mut canvas, Rect::new(panel.x + 12.0, panel.y + 8.0, panel.w - 24.0, 20.0), "FlowPKG (AeroPKG)", TEXT_PRIMARY, Align::Left, None);
            draw_line_vcenter(&mut fonts.body, &mut canvas, Rect::new(panel.x + 12.0, panel.y + 32.0, panel.w - 24.0, 18.0), &format!("Version: {}", env!("CARGO_PKG_VERSION")), TEXT_SECONDARY, Align::Left, None);
            draw_line_vcenter(&mut fonts.body, &mut canvas, Rect::new(panel.x + 12.0, panel.y + 52.0, panel.w - 24.0, 18.0), "Author: Ziad Yousfi", TEXT_SECONDARY, Align::Left, None);
            let ub = Rect::new(panel.x + 12.0, panel.y + 80.0, panel.w - 24.0, 26.0);
            self.update_btn = ub;
            let gb = Rect::new(panel.x + 12.0, panel.y + 112.0, panel.w - 24.0, 26.0);
            self.github_btn = gb;
            canvas.fill_rounded_rect(ub, 8.0, BLUE_ACCENT);
            canvas.stroke_rounded_rect(ub, 8.0, 1.0, Rgba::new(0, 162, 255, 77));
            draw_line_vcenter(&mut fonts.button, &mut canvas, ub, "Check updates", TEXT_PRIMARY, Align::Center, None);
            canvas.fill_rounded_rect(gb, 8.0, BLUE_ACCENT);
            canvas.stroke_rounded_rect(gb, 8.0, 1.0, Rgba::new(0, 162, 255, 77));
            draw_line_vcenter(&mut fonts.button, &mut canvas, gb, "GitHub", TEXT_PRIMARY, Align::Center, None);
        }
        if self.star_toast_visible {
            let tw = 270.0;
            let th = 86.0;
            let tx = wf - pad_x - tw;
            let ty = hf - pad_y - th;
            let toast = Rect::new(tx, ty, tw, th);
            canvas.fill_rounded_rect(toast, 12.0, Rgba::new(8, 12, 28, 230));
            canvas.stroke_rounded_rect(toast, 12.0, 1.0, Rgba::new(0, 162, 255, 77));
            draw_line_vcenter(&mut fonts.body, &mut canvas, Rect::new(toast.x + 12.0, toast.y + 8.0, toast.w - 24.0, 18.0), "Enjoying FlowPKG? Star on GitHub!", TEXT_PRIMARY, Align::Left, None);
            let sb = Rect::new(toast.x + 12.0, toast.y + 40.0, 90.0, 28.0);
            self.star_btn = sb;
            let db = Rect::new(toast.x + 110.0, toast.y + 40.0, 100.0, 28.0);
            self.star_dismiss = db;
            canvas.fill_rounded_rect(sb, 8.0, BLUE_ACCENT);
            canvas.stroke_rounded_rect(sb, 8.0, 1.0, Rgba::new(0, 162, 255, 77));
            draw_line_vcenter(&mut fonts.button, &mut canvas, sb, "Star", TEXT_PRIMARY, Align::Center, None);
            canvas.fill_rounded_rect(db, 8.0, Rgba::new(40, 40, 60, 255));
            canvas.stroke_rounded_rect(db, 8.0, 1.0, Rgba::new(0, 162, 255, 77));
            draw_line_vcenter(&mut fonts.button, &mut canvas, db, "Don't ask", TEXT_PRIMARY, Align::Center, None);
        }
            return;
        }

        draw_line_vcenter(
            &mut fonts.logo,
            &mut canvas,
            Rect::new(logo_x + 22.0, pad_y, 180.0, top_bar_h),
            "FlowPKG",
            TEXT_PRIMARY,
            Align::Left,
            None,
        );
        draw_line_vcenter(
            &mut fonts.button,
            &mut canvas,
            Rect::new(self.open_btn.x + 4.0, self.open_btn.y, self.open_btn.w - 8.0, self.open_btn.h),
            "Open PKG",
            TEXT_PRIMARY,
            Align::Center,
            None,
        );
        draw_line_vcenter(&mut fonts.button, &mut canvas, self.about_btn, "About", TEXT_PRIMARY, Align::Center, None);

        let info = self.info.as_ref().unwrap();

        let spacing = 14.0;
        let left_w = ((content_rect.w - spacing) * 5.0 / 9.0).max(320.0);
        let right_w = (content_rect.w - spacing - left_w).max(280.0);
        let left_panel = Rect::new(content_rect.x, content_rect.y, left_w, content_rect.h);
        let right_panel = Rect::new(
            content_rect.x + left_w + spacing,
            content_rect.y,
            right_w,
            content_rect.h,
        );
        canvas.draw_glass_frame(left_panel, 14.0, 1.0);
        canvas.draw_glass_frame(right_panel, 14.0, 1.0);

        // Panneau gauche
        let l_pad_x = 18.0;
        let l_pad_y = 16.0;
        let l_inner_w = left_panel.w - 2.0 * l_pad_x;
        let icon_side = (420.0_f32)
            .min(l_inner_w)
            .min((left_panel.h - 210.0).max(140.0));
        let icon_frame = Rect::new(
            left_panel.x + (left_panel.w - icon_side) * 0.5,
            left_panel.y + l_pad_y,
            icon_side,
            icon_side,
        );
        canvas.fill_rounded_rect(icon_frame, 16.0, Rgba::new(0, 18, 50, 140));
        canvas.stroke_rounded_rect(icon_frame, 16.0, 2.0, Rgba::new(0, 112, 209, 64));
        if let Some(icon) = &self.icon {
            let inner = icon_frame.shrink(12.0);
            let iw = icon.width as f32;
            let ih = icon.height as f32;
            let img_scale = (inner.w / iw).min(inner.h / ih).min(1.0);
            let dw = iw * img_scale;
            let dh = ih * img_scale;
            let dst = Rect::new(
                inner.x + (inner.w - dw) * 0.5,
                inner.y + (inner.h - dh) * 0.5,
                dw,
                dh,
            );
            canvas.draw_icon_bilinear(icon, dst);
        } else {
            canvas.draw_gamepad_icon(
                icon_frame.x + icon_frame.w * 0.5,
                icon_frame.y + icon_frame.h * 0.5,
                28.0,
                TEXT_PRIMARY,
            );
        }

        let title_str = if info.title.is_empty() {
            "Unknown title"
        } else {
            info.title.as_ref()
        };
        let title_y = icon_frame.bottom() + 10.0;
        let title_h = text_height(&mut fonts.title, title_str, l_inner_w).min(104.0);
        let title_rect = Rect::new(left_panel.x + l_pad_x, title_y, l_inner_w, title_h);
        draw_paragraph(
            &mut fonts.title,
            &mut canvas,
            title_rect,
            title_str,
            TEXT_PRIMARY,
            Align::Center,
            false,
            Some(title_rect),
        );

        let fpkg_base = if info.is_fake_pkg { "FPKG" } else { "Retail PKG" };
        let fpkg_label = if info.platform.as_ref() == "PS5" {
            "PS5".to_string()
        } else if info.platform.is_empty() {
            fpkg_base.to_string()
        } else {
            format!("{} • {}", info.platform, fpkg_base)
        };
        let cat_label = if !info.category_name.is_empty() {
            info.category_name.as_ref()
        } else if !info.category.is_empty() {
            info.category.as_ref()
        } else {
            "—"
        };
        let badge_pad_x = 14.0;
        let badge_h = 22.0;
        let badge1_w = fonts.badge.width(fpkg_label.as_str()) + 2.0 * badge_pad_x;
        let badge2_w = fonts.badge.width(cat_label) + 2.0 * badge_pad_x;
        let badge_gap = 8.0;
        let badges_total_w = badge1_w + badge_gap + badge2_w;
        let badges_y = title_rect.bottom() + 6.0;
        let badge1_rect = Rect::new(
            left_panel.x + (left_panel.w - badges_total_w) * 0.5,
            badges_y,
            badge1_w,
            badge_h,
        );
        let badge2_rect = Rect::new(badge1_rect.right() + badge_gap, badges_y, badge2_w, badge_h);
        if info.is_fake_pkg {
            canvas.fill_rounded_rect(badge1_rect, 6.0, Rgba::new(255, 152, 0, 31));
            canvas.stroke_rounded_rect(badge1_rect, 6.0, 1.0, Rgba::new(255, 152, 0, 77));
        } else {
            canvas.fill_rounded_rect(badge1_rect, 6.0, BG_DEEP_BLUE);
        }
        canvas.fill_rounded_rect(badge2_rect, 6.0, Rgba::new(0, 80, 176, 46));
        canvas.stroke_rounded_rect(badge2_rect, 6.0, 1.0, Rgba::new(0, 162, 255, 64));
        let fpkg_fg = if info.is_fake_pkg {
            Rgba::rgb(255, 152, 0)
        } else {
            Rgba::rgb(255, 255, 255)
        };
        draw_line_vcenter(
            &mut fonts.badge,
            &mut canvas,
            badge1_rect,
            fpkg_label.as_str(),
            fpkg_fg,
            Align::Center,
            None,
        );
        draw_line_vcenter(
            &mut fonts.badge,
            &mut canvas,
            badge2_rect,
            cat_label,
            BLUE_LIGHT,
            Align::Center,
            None,
        );

        let grid_y = badge1_rect.bottom() + 10.0;
        let label_w = 110.0;
        let row_gap = 5.0;
        let row_h = 24.0;
        let val_box_x = left_panel.x + l_pad_x + label_w + 8.0;
        let val_box_w = (l_inner_w - label_w - 8.0).max(80.0);
        let val_text_w = (val_box_w - 20.0).max(40.0);
        let size_str = format_file_size(info.file_size);
        let rows: [(&str, &str); 5] = [
            ("CONTENT ID", dash(&info.content_id)),
            ("REGION", dash(&info.region)),
            ("VERSION", dash(&info.app_version)),
            ("FIRMWARE", dash(&info.firmware_version)),
            ("SIZE", &size_str),
        ];
        let mut info_tops = [0.0_f32; 5];
        let mut info_heights = [0.0_f32; 5];
        let mut info_cursor = 0.0_f32;
        for (i, (_, val)) in rows.iter().enumerate() {
            let th = text_height(&mut fonts.body, val, val_text_w);
            let rh = if th <= fonts.body.line_h * 1.2 {
                row_h
            } else {
                (th + 8.0).max(row_h)
            };
            info_tops[i] = info_cursor;
            info_heights[i] = rh;
            info_cursor += rh + row_gap;
        }
        for i in 0..5 {
            let ry = grid_y + info_tops[i];
            let rh = info_heights[i];
            if ry + rh > left_panel.bottom() - 6.0 {
                break;
            }
            canvas.fill_rounded_rect(
                Rect::new(val_box_x, ry, val_box_w, rh),
                5.0,
                Rgba::new(0, 48, 135, 31),
            );
        }
        for (i, (label, val)) in rows.iter().enumerate() {
            let ry = grid_y + info_tops[i];
            let rh = info_heights[i];
            if ry + rh > left_panel.bottom() - 6.0 {
                break;
            }
            let single = rh <= row_h + 0.5;
            let (ty, th) = if single {
                (ry + (rh - fonts.label.line_h) * 0.5, rh)
            } else {
                (ry + 4.0, rh - 8.0)
            };
            fonts.label.draw(
                &mut canvas,
                left_panel.x + l_pad_x,
                ty + if single { 0.0 } else { (fonts.body.line_h - fonts.label.line_h) * 0.5 },
                label,
                TEXT_SECONDARY,
                None,
            );
            draw_paragraph(
                &mut fonts.body,
                &mut canvas,
                Rect::new(val_box_x + 10.0, ty, val_text_w, th),
                val,
                TEXT_PRIMARY,
                Align::Left,
                false,
                None,
            );
        }

        // Panneau droit (Parameters)
        let r_pad_x = 14.0;
        let r_pad_y = 12.0;
        let r_header_y = right_panel.y + r_pad_y;
        canvas.draw_gear_icon(
            right_panel.x + r_pad_x + 7.0,
            r_header_y + 10.0,
            6.5,
            TEXT_PRIMARY,
        );
        draw_line_vcenter(
            &mut fonts.section,
            &mut canvas,
            Rect::new(
                right_panel.x + r_pad_x + 20.0,
                r_header_y,
                (right_panel.w - 40.0).max(40.0),
                22.0,
            ),
            "Parameters",
            TEXT_PRIMARY,
            Align::Left,
            None,
        );

        let table_top = r_header_y + 28.0;
        let table_bottom = right_panel.bottom() - r_pad_y;
        let scrollbar_w = 6.0;
        let table_left = right_panel.x + r_pad_x;
        let table_w = (right_panel.w - 2.0 * r_pad_x - scrollbar_w - 4.0).max(160.0);
        let table_clip = Rect::new(
            table_left,
            table_top,
            table_w,
            (table_bottom - table_top).max(40.0),
        );
        let trow_h = 26.0;
        let total_rows = 1 + info.sfo_params.len();
        let col_gap = 14.0;
        let col1_w = (table_clip.w * 0.44).clamp(110.0, 230.0);
        let col2_x = table_clip.x + col1_w + col_gap;
        let col2_w = (table_clip.w - col1_w - col_gap - 6.0).max(60.0);
        let key_text_w = (col1_w - 6.0).max(40.0);

        let formatted_vals: Vec<String> = info
            .sfo_params
            .iter()
            .map(|(_, v)| format_val(v))
            .collect();
        let mut row_tops: Vec<f32> = Vec::with_capacity(total_rows);
        let mut row_heights: Vec<f32> = Vec::with_capacity(total_rows);
        row_tops.push(0.0);
        row_heights.push(trow_h);
        let mut rows_cursor = trow_h;
        for (i, (key, _)) in info.sfo_params.iter().enumerate() {
            let kh = text_height(&mut fonts.mono, key, key_text_w);
            let vh = text_height(&mut fonts.mono, &formatted_vals[i], col2_w);
            let rh = (kh.max(vh) + 8.0).max(trow_h);
            row_tops.push(rows_cursor);
            row_heights.push(rh);
            rows_cursor += rh;
        }
        let total_h = rows_cursor;
        self.max_scroll_y = (total_h - table_clip.h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);

        let view_top = self.scroll_y;
        let view_bottom = self.scroll_y + table_clip.h;
        let mut first_vis = total_rows;
        let mut last_vis = total_rows;
        for row_idx in 0..total_rows {
            let top = row_tops[row_idx];
            let bottom = top + row_heights[row_idx];
            if bottom <= view_top {
                continue;
            }
            if top >= view_bottom {
                break;
            }
            if first_vis == total_rows {
                first_vis = row_idx;
            }
            last_vis = row_idx + 1;
        }

        for row_idx in first_vis..last_vis {
            if row_idx % 2 == 1 {
                let ry = table_clip.y + row_tops[row_idx] - self.scroll_y;
                canvas.fill_rect_clipped(
                    Rect::new(table_clip.x, ry, table_clip.w, row_heights[row_idx]),
                    table_clip,
                    Rgba::new(255, 255, 255, 10),
                );
            }
        }

        let track = Rect::new(
            table_clip.right() + 4.0,
            table_clip.y,
            scrollbar_w,
            table_clip.h,
        );
        self.scroll_track = track;
        if self.max_scroll_y > 0.0 {
            canvas.fill_rounded_rect(track, 3.0, Rgba::new(255, 255, 255, 14));
            let thumb_h = (track.h * (table_clip.h / total_h))
                .max(24.0)
                .min(track.h);
            let frac = self.scroll_y / self.max_scroll_y;
            let thumb_y = track.y + frac * (track.h - thumb_h);
            let thumb = Rect::new(track.x, thumb_y, track.w, thumb_h);
            self.scroll_thumb = thumb;
            canvas.fill_rounded_rect(thumb, 3.0, Rgba::new(0, 162, 255, 140));
        } else {
            self.scroll_thumb = Rect::default();
        }

        for row_idx in first_vis..last_vis {
            let ry = table_clip.y + row_tops[row_idx] - self.scroll_y;
            let rh = row_heights[row_idx];
            if row_idx == 0 {
                draw_line_vcenter(
                    &mut fonts.badge,
                    &mut canvas,
                    Rect::new(table_clip.x + 6.0, ry, key_text_w, trow_h),
                    "Parameter",
                    BLUE_LIGHT,
                    Align::Left,
                    Some(table_clip),
                );
                draw_line_vcenter(
                    &mut fonts.badge,
                    &mut canvas,
                    Rect::new(col2_x, ry, col2_w, trow_h),
                    "Value",
                    BLUE_LIGHT,
                    Align::Left,
                    Some(table_clip),
                );
            } else if let Some((key, _)) = info.sfo_params.get(row_idx - 1) {
                let single = rh <= trow_h + 0.5;
                let (content_y, content_h) = if single {
                    (ry, rh)
                } else {
                    (ry + 4.0, rh - 8.0)
                };
                if single {
                    draw_line_vcenter(
                        &mut fonts.mono,
                        &mut canvas,
                        Rect::new(table_clip.x + 6.0, content_y, key_text_w, content_h),
                        key,
                        BLUE_LIGHT,
                        Align::Left,
                        Some(table_clip),
                    );
                    draw_line_vcenter(
                        &mut fonts.mono,
                        &mut canvas,
                        Rect::new(col2_x, content_y, col2_w, content_h),
                        &formatted_vals[row_idx - 1],
                        TEXT_PRIMARY,
                        Align::Left,
                        Some(table_clip),
                    );
                } else {
                    draw_paragraph(
                        &mut fonts.mono,
                        &mut canvas,
                        Rect::new(table_clip.x + 6.0, content_y, key_text_w, content_h),
                        key,
                        BLUE_LIGHT,
                        Align::Left,
                        false,
                        Some(table_clip),
                    );
                    draw_paragraph(
                        &mut fonts.mono,
                        &mut canvas,
                        Rect::new(col2_x, content_y, col2_w, content_h),
                        &formatted_vals[row_idx - 1],
                        TEXT_PRIMARY,
                        Align::Left,
                        false,
                        Some(table_clip),
                    );
                }
            }
        }
    }
}

// ─── Fenêtre et boucle d'événements ───────────────────────────────────────────

fn save_png(path: &str, pixels: &[u32], w: u32, h: u32) {
    let file = std::fs::File::create(path).expect("création PNG");
    let writer = std::io::BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, w, h);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("en-tête PNG");
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    for &p in pixels {
        data.push(((p >> 16) & 0xFF) as u8);
        data.push(((p >> 8) & 0xFF) as u8);
        data.push((p & 0xFF) as u8);
    }
    writer.write_image_data(&data).expect("écriture PNG");
}

pub fn run() {
    let initial = std::env::args()
        .skip(1)
        .map(PathBuf::from)
        .find(|p| p.is_file() && is_pkg(p));

    let mut app = App::new();
    if let Some(p) = &initial {
        app.load_pkg(p);
    }
    let mut fonts = Fonts::new();

    // Diagnostic : FLOWPKG_CHECK_UPDATE=1 flowpkg
    if std::env::var_os("FLOWPKG_CHECK_UPDATE").is_some() {
        match updater_unix::check_latest() {
            Ok(Some(info)) => println!("update {} {}", info.version, info.download_url),
            Ok(None) => println!("up to date"),
            Err(e) => eprintln!("error: {e}"),
        }
        return;
    }

    // Rendu hors écran pour vérifier l'interface sans fenêtre :
    // FLOWPKG_RENDER_FRAME=sortie.png flowpkg fichier.pkg
    if let Ok(out_path) = std::env::var("FLOWPKG_RENDER_FRAME") {
        let (w, h) = (1200i32, 750i32);
        let mut pixels = vec![0u32; (w * h) as usize];
        app.render(&mut pixels, w, h, &mut fonts, None);
        save_png(&out_path, &pixels, w as u32, h as u32);
        return;
    }

    let (mut w, mut h) = (1200usize, 750usize);
    let mut window = match Window::new(
        "FlowPKG",
        w,
        h,
        WindowOptions {
            resize: true,
            ..WindowOptions::default()
        },
    ) {
        Ok(win) => win,
        Err(e) => {
            eprintln!("Impossible d'ouvrir la fenêtre : {e}");
            std::process::exit(1);
        }
    };
    window.set_target_fps(5);

    let mut buffer = vec![0u32; w * h];
    while window.is_open() && !window.is_key_down(Key::Escape) {
        let (nw, nh) = window.get_size();
        if nw != w || nh != h {
            w = nw.max(640);
            h = nh.max(480);
            buffer.resize(w * h, 0);
        }
        let mouse = window.get_mouse_pos(MouseMode::Clamp);
        let left_down = window.get_mouse_down(MouseButton::Left);

        if let Some((mx, my)) = mouse {
            if left_down && !app.prev_mouse_down {
                if app.about_btn.contains(mx, my) {
                    app.about_open = !app.about_open;
                } else if app.about_open && app.update_btn.contains(mx, my) {
                    if !app.update_busy {
                        app.update_busy = true;
                        let tx = app.update_tx.clone();
                        std::thread::spawn(move || {
                            if let Ok(Some(info)) = updater_unix::check_latest() {
                                let _ = tx.send(UpdateEvent::Available(info));
                            } else {
                                let _ = tx.send(UpdateEvent::UpToDate);
                            }
                        });
                    }
                } else if app.about_open && app.github_btn.contains(mx, my) {
                    let _ = std::process::Command::new("sh")
                        .arg("-c")
                        .arg("xdg-open https://github.com/Ziad-Yousfi/FlowPKG >/dev/null 2>&1 || open https://github.com/Ziad-Yousfi/FlowPKG")
                        .spawn();
                } else if app.star_toast_visible && app.star_btn.contains(mx, my) {
                    let _ = std::process::Command::new("sh")
                        .arg("-c")
                        .arg("xdg-open https://github.com/Ziad-Yousfi/FlowPKG >/dev/null 2>&1 || open https://github.com/Ziad-Yousfi/FlowPKG")
                        .spawn();
                    set_star_prompt("done");
                    app.star_toast_visible = false;
                } else if app.star_toast_visible && app.star_dismiss.contains(mx, my) {
                    set_star_prompt("dismissed");
                    app.star_toast_visible = false;
                } else if app.update_btn.contains(mx, my) {
                    if !app.update_busy {
                        app.update_busy = true;
                        let tx = app.update_tx.clone();
                        std::thread::spawn(move || {
                            if let Ok(Some(info)) = updater_unix::check_latest() {
                                let _ = tx.send(UpdateEvent::Available(info));
                            } else {
                                let _ = tx.send(UpdateEvent::UpToDate);
                            }
                        });
                    }
                } else if app.github_btn.contains(mx, my) {
                    let _ = std::process::Command::new("sh")
                        .arg("-c")
                        .arg("xdg-open https://github.com/Ziad-Yousfi/FlowPKG >/dev/null 2>&1 || open https://github.com/Ziad-Yousfi/FlowPKG")
                        .spawn();
                } else if app.open_btn.contains(mx, my) {
                    let path = rfd::FileDialog::new()
                        .add_filter("PKG", &["pkg"])
                        .set_title("Open a PS4/PS5 PKG")
                        .pick_file()
                        .or_else(|| {
                            rfd::FileDialog::new()
                                .set_title("Open a PS4/PS5 dump folder")
                                .pick_folder()
                        });
                    if let Some(path) = path {
                        app.load_pkg(&path);
                    }
                } else if app.max_scroll_y > 0.0 && app.scroll_thumb.contains(mx, my) {
                    app.dragging_thumb = true;
                    app.drag_start_y = my;
                    app.drag_start_scroll = app.scroll_y;
                } else if app.max_scroll_y > 0.0 && app.scroll_track.contains(mx, my) {
                    let frac = ((my - app.scroll_track.y) / app.scroll_track.h.max(1.0))
                        .clamp(0.0, 1.0);
                    app.scroll_y = frac * app.max_scroll_y;
                }
            }
            if app.dragging_thumb {
                if left_down {
                    let usable = (app.scroll_track.h - app.scroll_thumb.h).max(1.0);
                    let dy = my - app.drag_start_y;
                    app.scroll_y = (app.drag_start_scroll + (dy / usable) * app.max_scroll_y)
                        .clamp(0.0, app.max_scroll_y);
                } else {
                    app.dragging_thumb = false;
                }
            }
        } else {
            app.dragging_thumb = false;
        }
        app.prev_mouse_down = left_down;

        if let Some((_, sy)) = window.get_scroll_wheel() {
            if sy != 0.0 && app.max_scroll_y > 0.0 {
                app.scroll_y = (app.scroll_y - sy * 52.0).clamp(0.0, app.max_scroll_y);
            }
        }

        app.poll_updates();
        app.render(&mut buffer, w as i32, h as i32, &mut fonts, mouse);
        if window.update_with_buffer(&buffer, w, h).is_err() {
            break;
        }
    }
}


fn prefs_dir() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(base).join(".config").join("flowpkg")
}
fn prefs_file() -> PathBuf { prefs_dir().join("prefs.txt") }
fn read_prefs() -> String { std::fs::read_to_string(prefs_file()).unwrap_or_default() }
fn star_prompt_done() -> bool { read_prefs().contains("star_prompt=done") }
fn star_prompt_dismissed() -> bool { read_prefs().contains("star_prompt=dismissed") }
fn set_star_prompt(val: &str) {
    let _ = std::fs::create_dir_all(prefs_dir());
    let _ = std::fs::write(prefs_file(), format!("star_prompt={val}"));
}
