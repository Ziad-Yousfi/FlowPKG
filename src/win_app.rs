//! Interface native Windows (Win32 + DIBSection + GDI).

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::pkg_parser::{format_file_size, PKGInfo, PKGParser};
use crate::render::{decode_png_icon, Canvas, DecodedIcon, FlowScratch, Particle, Rect, Rgba};
use crate::sfo_parser::SfoValue;
use crate::updater;

use windows_sys::Win32::Foundation::{FreeLibrary, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    GetDC, GetDeviceCaps, IntersectClipRect, InvalidateRect, ReleaseDC, RestoreDC, SaveDC,
    SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT, DT_CENTER,
    DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FW_BOLD, FW_NORMAL, HBITMAP,
    HDC, HFONT, HGDIOBJ, LOGPIXELSX, OUT_DEFAULT_PRECIS, SRCCOPY, TRANSPARENT,
    DEFAULT_PITCH, FF_DONTCARE,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow,
    DispatchMessageW,     GetClientRect, GetForegroundWindow, GetMessageW, IsIconic, KillTimer, LoadCursorW, LoadImageW,
    PostMessageW, PostQuitMessage, RegisterClassExW, SendMessageW, SetCursor, SetTimer,
    SetWindowLongPtrW, GetWindowLongPtrW, ShowWindow, TranslateMessage, MessageBoxW,
    CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON, HTCLIENT, ICON_BIG, ICON_SMALL,
    IDC_ARROW, IDC_HAND, IDYES, MB_ICONERROR, MB_ICONQUESTION, MB_OK, MB_YESNO, IMAGE_ICON,
    LR_DEFAULTSIZE, LR_LOADFROMFILE, MINMAXINFO, MSG, SW_SHOWDEFAULT, WM_APP, WM_CREATE, WM_DESTROY,
    WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_PAINT, WM_SETCURSOR, WM_SIZE, WM_TIMER,
    WNDCLASSEXW, WS_EX_ACCEPTFILES, WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW,
};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};

// ─── Palette PS4 ──────────────────────────────────────────────────────────────

const BG_DEEP_BLUE: Rgba = Rgba::rgb(0, 48, 135);
const BLUE_ACCENT: Rgba = Rgba::rgb(0, 112, 209);
const BLUE_ACCENT_HOVER: Rgba = Rgba::rgb(20, 132, 230);
const BLUE_LIGHT: Rgba = Rgba::rgb(0, 162, 255);

const TEXT_PRIMARY: Rgba = Rgba::rgb(232, 234, 237);
const TEXT_SECONDARY: Rgba = Rgba::rgb(139, 146, 165);
const RED_ERROR: Rgba = Rgba::rgb(239, 83, 80);

const TIMER_ANIM_ID: usize = 1;
const ANIM_INTERVAL_MS: u32 = 1000; // timer léger : auto-masquage des erreurs

// Messages privés pour la mise à jour (résultats renvoyés par les fils de fond)
const WM_UPDATE_CHECKED: u32 = WM_APP + 1;
const WM_UPDATE_DOWNLOADED: u32 = WM_APP + 2;

// ─── Polices GDI mises en cache ───────────────────────────────────────────────

struct FontSet {
    title_26: HFONT,
    heading_18: HFONT,
    logo_16: HFONT,
    section_14: HFONT,
    body_13: HFONT,
    button_12: HFONT,
    badge_11: HFONT,
    label_10: HFONT,
    mono_12: HFONT,
}

impl FontSet {
    unsafe fn new(dpi: u32) -> Self {
        let make = |name: &str, pt: f32, bold: bool| -> HFONT {
            let mut wname: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let height = -((pt * dpi as f32 / 96.0).round() as i32);
            let weight = if bold { FW_BOLD } else { FW_NORMAL } as i32;
            let _ = &mut wname;
            CreateFontW(
                height,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                (DEFAULT_PITCH | FF_DONTCARE) as u32,
                wname.as_ptr(),
            )
        };

        Self {
            title_26: make("Segoe UI", 26.0, true),
            heading_18: make("Segoe UI", 18.0, false),
            logo_16: make("Segoe UI", 16.0, true),
            section_14: make("Segoe UI", 14.0, true),
            body_13: make("Segoe UI", 13.0, false),
            button_12: make("Segoe UI", 12.0, true),
            badge_11: make("Segoe UI", 11.0, true),
            label_10: make("Segoe UI", 10.0, true),
            mono_12: make("Consolas", 12.0, false),
        }
    }

    unsafe fn destroy(&mut self) {
        let handles = [
            &mut self.title_26,
            &mut self.heading_18,
            &mut self.logo_16,
            &mut self.section_14,
            &mut self.body_13,
            &mut self.button_12,
            &mut self.badge_11,
            &mut self.label_10,
            &mut self.mono_12,
        ];
        for h in handles {
            if !(*h).is_null() {
                DeleteObject(*h as HGDIOBJ);
                *h = null_mut();
            }
        }
    }
}

impl Drop for FontSet {
    fn drop(&mut self) {
        unsafe { self.destroy() };
    }
}

// ─── Surface DIBSection unique ────────────────────────────────────────────────

struct DibSurface {
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl DibSurface {
    unsafe fn new() -> Self {
        let screen_dc = GetDC(null_mut());
        let mem_dc = CreateCompatibleDC(screen_dc);
        ReleaseDC(null_mut(), screen_dc);
        Self {
            mem_dc,
            bitmap: null_mut(),
            old_bitmap: null_mut(),
            bits: null_mut(),
            width: 0,
            height: 0,
        }
    }

    unsafe fn resize(&mut self, w: i32, h: i32) {
        if w <= 0 || h <= 0 || (w == self.width && h == self.height) {
            return;
        }
        self.release_bitmap();

        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        };

        let mut raw_bits: *mut c_void = null_mut();
        let bmp = CreateDIBSection(self.mem_dc, &bmi, DIB_RGB_COLORS, &mut raw_bits, null_mut(), 0);
        if !bmp.is_null() && !raw_bits.is_null() {
            self.old_bitmap = SelectObject(self.mem_dc, bmp as HGDIOBJ);
            self.bitmap = bmp;
            self.bits = raw_bits as *mut u32;
            self.width = w;
            self.height = h;
            SetBkMode(self.mem_dc, TRANSPARENT as i32);
        }
    }

    unsafe fn release_bitmap(&mut self) {
        if !self.bitmap.is_null() {
            if !self.old_bitmap.is_null() {
                SelectObject(self.mem_dc, self.old_bitmap);
                self.old_bitmap = null_mut();
            }
            DeleteObject(self.bitmap as HGDIOBJ);
            self.bitmap = null_mut();
            self.bits = null_mut();
            self.width = 0;
            self.height = 0;
        }
    }

    unsafe fn pixels_mut(&mut self) -> Option<&mut [u32]> {
        if self.bits.is_null() || self.width <= 0 || self.height <= 0 {
            None
        } else {
            let len = (self.width as usize) * (self.height as usize);
            Some(std::slice::from_raw_parts_mut(self.bits, len))
        }
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        unsafe {
            self.release_bitmap();
            if !self.mem_dc.is_null() {
                DeleteDC(self.mem_dc);
                self.mem_dc = null_mut();
            }
        }
    }
}

// ─── État de l'application ────────────────────────────────────────────────────

struct AppState {
    hwnd: HWND,
    dpi: u32,
    surface: DibSurface,
    fonts: FontSet,
    scratch: FlowScratch,
    utf16_buf: Vec<u16>,

    app_logo: Option<DecodedIcon>,
    parser: PKGParser,
    info: Option<PKGInfo>,
    icon: Option<DecodedIcon>,
    error: Option<(Box<str>, Instant)>,

    phase: f32,
    particles: Vec<Particle>,
    particles_w: f32,
    particles_h: f32,
    last_tick: Instant,

    open_btn_rect: Rect,
    open_btn_hover: bool,
    about_btn_rect: Rect,
    about_btn_hover: bool,
    about_open: bool,
    about_panel_rect: Rect,
    update_btn_rect: Rect,
    update_btn_hover: bool,
    github_btn_rect: Rect,
    github_btn_hover: bool,
    star_toast_visible: bool,
    star_btn_rect: Rect,
    star_btn_hover: bool,
    star_dismiss_rect: Rect,
    star_dismiss_hover: bool,

    // Défilement de la table des paramètres
    table_clip_rect: Rect,
    scroll_y: f32,
    max_scroll_y: f32,
    scrollbar_track_rect: Rect,
    scrollbar_thumb_rect: Rect,
    dragging_thumb: bool,
    drag_start_y: f32,
    drag_start_scroll: f32,

    hicon: HICON,
    dialog_open: bool,
}

impl AppState {
    unsafe fn new(hwnd: HWND, dpi: u32, initial: Option<PathBuf>, hicon: HICON) -> Self {
        let mut state = Self {
            hwnd,
            dpi,
            surface: DibSurface::new(),
            fonts: FontSet::new(dpi),
            scratch: FlowScratch::new(),
            utf16_buf: Vec::with_capacity(256),
            // Logo 64x64 embarqué (~16 Ko en RAM après décodage)
            app_logo: decode_png_icon(include_bytes!("../assets/logo_64.png")),
            parser: PKGParser::new(),
            info: None,
            icon: None,
            error: None,
            phase: 0.0,
            particles: Vec::new(),
            particles_w: 0.0,
            particles_h: 0.0,
            last_tick: Instant::now(),
            open_btn_rect: Rect::default(),
            open_btn_hover: false,
            about_btn_rect: Rect::default(),
            about_btn_hover: false,
            about_open: false,
            about_panel_rect: Rect::default(),
            update_btn_rect: Rect::default(),
            update_btn_hover: false,
            github_btn_rect: Rect::default(),
            github_btn_hover: false,
            star_toast_visible: !(star_prompt_done() || star_prompt_dismissed()),
            star_btn_rect: Rect::default(),
            star_btn_hover: false,
            star_dismiss_rect: Rect::default(),
            star_dismiss_hover: false,
            table_clip_rect: Rect::default(),
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            scrollbar_track_rect: Rect::default(),
            scrollbar_thumb_rect: Rect::default(),
            dragging_thumb: false,
            drag_start_y: 0.0,
            drag_start_scroll: 0.0,
            hicon,
            dialog_open: false,
        };

        if let Some(path) = initial {
            state.load_pkg(&path);
        }
        state
    }

    #[inline]
    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    fn load_pkg(&mut self, path: &Path) {
        self.scroll_y = 0.0;
        self.max_scroll_y = 0.0;
        match self.parser.parse(path) {
            Ok(mut info) => {
                // Prendre et libérer immédiatement les octets PNG bruts après décodage
                self.icon = info.icon_data.take().and_then(|bytes| decode_png_icon(&bytes));
                self.error = None;
                self.info = Some(info);
            }
            Err(e) => {
                self.info = None;
                self.icon = None;
                self.error = Some((e.to_string().into_boxed_str(), Instant::now()));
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

    unsafe fn render_and_present(&mut self, paint_dc: HDC) {
        let w = self.surface.width;
        let h = self.surface.height;
        if w <= 0 || h <= 0 {
            return;
        }
        let scale = self.scale();
        let wf = w as f32;
        let hf = h as f32;
        self.ensure_particles(wf, hf);

        let mem_dc = self.surface.mem_dc;
        // ── Passe 1 : rasterisation logicielle dans le DIBSection ──
        let Some(pixels) = self.surface.pixels_mut() else {
            return;
        };
        let mut canvas = Canvas {
            pixels,
            width: w,
            height: h,
        };

        canvas.paint_flow_background(&mut self.scratch, self.phase, &self.particles, scale);

        let pad_x = 22.0 * scale;
        let pad_y = 10.0 * scale;
        let top_bar_h = 34.0 * scale;

        // Barre supérieure : icône + bouton "Open PKG"
        let logo_x = pad_x + 6.0 * scale;
        let logo_y = pad_y + top_bar_h * 0.5;
        // Logo FlowPKG (image 64x64 embarquée, réduite à l'affichage)
        if let Some(logo) = &self.app_logo {
            let side = 24.0 * scale;
            let logo_dst = Rect::new(logo_x - 5.0 * scale, logo_y - side * 0.5, side, side);
            canvas.draw_icon_bilinear(logo, logo_dst);
        }

        let btn_h = 30.0 * scale;
        let open_w = 114.0 * scale;
        let about_w = 74.0 * scale;
        let gap = 6.0 * scale;
        let mut right = wf - pad_x - 6.0 * scale;
        let open_rect = Rect::new(right - open_w, pad_y + (top_bar_h - btn_h) * 0.5, open_w, btn_h);
        right -= open_w + gap;
        let about_rect = Rect::new(right - about_w, pad_y + (top_bar_h - btn_h) * 0.5, about_w, btn_h);

        self.open_btn_rect = open_rect;
        self.about_btn_rect = about_rect;
        let btn_rect = open_rect;

        let btn_fill = if self.open_btn_hover {
            BLUE_ACCENT_HOVER
        } else {
            BLUE_ACCENT
        };
        canvas.fill_rounded_rect(btn_rect, 8.0 * scale, btn_fill);
        canvas.stroke_rounded_rect(
            btn_rect,
            8.0 * scale,
            1.0 * scale,
            Rgba::new(0, 162, 255, 77),
        );
        canvas.draw_folder_icon(
            btn_rect.x + 14.0 * scale,
            btn_rect.y + (btn_rect.h - 12.0 * scale) * 0.5,
            12.0 * scale,
            TEXT_PRIMARY,
        );

        let about_fill = if self.about_btn_hover { BLUE_ACCENT_HOVER } else { BLUE_ACCENT };
        canvas.fill_rounded_rect(self.about_btn_rect, 8.0 * scale, about_fill);
        canvas.stroke_rounded_rect(self.about_btn_rect, 8.0 * scale, 1.0 * scale, Rgba::new(0, 162, 255, 77));

        // Zone principale sous la barre supérieure
        let content_y = pad_y + top_bar_h + 10.0 * scale;
        let content_rect = Rect::new(
            pad_x,
            content_y,
            (wf - 2.0 * pad_x).max(200.0),
            (hf - content_y - pad_y).max(160.0),
        );

        if self.info.is_none() {
            // Zone de dépôt ou erreur
            let (border, fill) = (
                Rgba::new(0, 112, 209, 64),
                Rgba::new(8, 12, 28, 102),
            );
            canvas.fill_rounded_rect(content_rect, 14.0 * scale, fill);
            canvas.draw_dashed_rect(
                content_rect.shrink(1.5 * scale),
                2.0 * scale,
                9.0 * scale,
                5.0 * scale,
                border,
            );
            let cx = content_rect.x + content_rect.w * 0.5;
            let cy = content_rect.y + content_rect.h * 0.5;
            if self.error.is_some() {
                canvas.draw_warning_icon(cx, cy - 58.0 * scale, 26.0 * scale);
            } else {
                canvas.draw_package_icon(cx, cy - 58.0 * scale, 28.0 * scale);
            }

            // ── Passe 2 (Drop zone) : texte GDI ──
            draw_text_gdi(
                mem_dc,
                self.fonts.logo_16,
                TEXT_PRIMARY,
                Rect::new(logo_x + 20.0 * scale, pad_y, 180.0 * scale, top_bar_h),
                "FlowPKG",
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                &mut self.utf16_buf,
            );
            draw_text_gdi(
                mem_dc,
                self.fonts.button_12,
                TEXT_PRIMARY,
                Rect::new(self.open_btn_rect.x + 4.0 * scale, self.open_btn_rect.y, self.open_btn_rect.w - 8.0 * scale, self.open_btn_rect.h),
                "Open PKG",
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                &mut self.utf16_buf,
            );
            draw_text_gdi(mem_dc, self.fonts.button_12, TEXT_PRIMARY, self.about_btn_rect, "About", DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);

            if let Some((msg, _)) = &self.error {
                draw_text_gdi(
                    mem_dc,
                    self.fonts.heading_18,
                    RED_ERROR,
                    Rect::new(content_rect.x, cy - 12.0 * scale, content_rect.w, 30.0 * scale),
                    "Read Error",
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    &mut self.utf16_buf,
                );
                let wrap_w = (content_rect.w - 120.0 * scale).max(160.0);
                draw_text_gdi(
                    mem_dc,
                    self.fonts.button_12,
                    TEXT_SECONDARY,
                    Rect::new(cx - wrap_w * 0.5, cy + 24.0 * scale, wrap_w, 120.0 * scale),
                    msg,
                    DT_CENTER | DT_WORDBREAK | DT_NOPREFIX,
                    &mut self.utf16_buf,
                );
            } else {
                draw_text_gdi(
                    mem_dc,
                    self.fonts.heading_18,
                    TEXT_PRIMARY,
                    Rect::new(content_rect.x, cy - 12.0 * scale, content_rect.w, 30.0 * scale),
                    "Drop a .pkg file here",
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    &mut self.utf16_buf,
                );
                draw_text_gdi(
                    mem_dc,
                    self.fonts.body_13,
                    TEXT_SECONDARY,
                    Rect::new(content_rect.x, cy + 20.0 * scale, content_rect.w, 26.0 * scale),
                    "or use the \"Open PKG\" button",
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    &mut self.utf16_buf,
                );
            }


            // ── Overlays : panneau About et toast etoile ──
            if self.about_open {
                let panel_w = 230.0 * scale;
                let panel_h = 150.0 * scale;
                let panel_x = wf - pad_x - panel_w;
                let panel_y = pad_y + top_bar_h + 4.0 * scale;
                let panel = Rect::new(panel_x, panel_y, panel_w, panel_h);
                self.about_panel_rect = panel;
                canvas.fill_rounded_rect(panel, 12.0 * scale, Rgba::new(8, 12, 28, 220));
                canvas.stroke_rounded_rect(panel, 12.0 * scale, 1.0 * scale, Rgba::new(0, 162, 255, 77));
                draw_text_gdi(mem_dc, self.fonts.logo_16, TEXT_PRIMARY, Rect::new(panel.x + 12.0*scale, panel.y + 8.0*scale, panel.w - 24.0*scale, 20.0*scale), "FlowPKG (AeroPKG)", DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
                draw_text_gdi(mem_dc, self.fonts.body_13, TEXT_SECONDARY, Rect::new(panel.x + 12.0*scale, panel.y + 32.0*scale, panel.w - 24.0*scale, 18.0*scale), &format!("Version: {}", env!("CARGO_PKG_VERSION")), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
                draw_text_gdi(mem_dc, self.fonts.body_13, TEXT_SECONDARY, Rect::new(panel.x + 12.0*scale, panel.y + 52.0*scale, panel.w - 24.0*scale, 18.0*scale), "Author: Ziad Yousfi", DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
                let ub = Rect::new(panel.x + 12.0*scale, panel.y + 80.0*scale, panel.w - 24.0*scale, 26.0*scale);
                self.update_btn_rect = ub;
                let gb = Rect::new(panel.x + 12.0*scale, panel.y + 112.0*scale, panel.w - 24.0*scale, 26.0*scale);
                self.github_btn_rect = gb;
                let uf = if self.update_btn_hover { BLUE_ACCENT_HOVER } else { BLUE_ACCENT };
                canvas.fill_rounded_rect(ub, 8.0*scale, uf);
                canvas.stroke_rounded_rect(ub, 8.0*scale, 1.0*scale, Rgba::new(0,162,255,77));
                draw_text_gdi(mem_dc, self.fonts.button_12, TEXT_PRIMARY, ub, "Check updates", DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
                let gf = if self.github_btn_hover { BLUE_ACCENT_HOVER } else { BLUE_ACCENT };
                canvas.fill_rounded_rect(gb, 8.0*scale, gf);
                canvas.stroke_rounded_rect(gb, 8.0*scale, 1.0*scale, Rgba::new(0,162,255,77));
                draw_text_gdi(mem_dc, self.fonts.button_12, TEXT_PRIMARY, gb, "GitHub", DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
            }
            if self.star_toast_visible {
                let tw = 270.0 * scale;
                let th = 86.0 * scale;
                let tx = wf - pad_x - tw;
                let ty = hf - pad_y - th;
                let toast = Rect::new(tx, ty, tw, th);
                canvas.fill_rounded_rect(toast, 12.0 * scale, Rgba::new(8, 12, 28, 230));
                canvas.stroke_rounded_rect(toast, 12.0 * scale, 1.0 * scale, Rgba::new(0, 162, 255, 77));
                draw_text_gdi(mem_dc, self.fonts.body_13, TEXT_PRIMARY, Rect::new(toast.x + 12.0*scale, toast.y + 8.0*scale, toast.w - 24.0*scale, 18.0*scale), "Enjoying FlowPKG? Star on GitHub!", DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
                let sb = Rect::new(toast.x + 12.0*scale, toast.y + 40.0*scale, 90.0*scale, 28.0*scale);
                self.star_btn_rect = sb;
                let db = Rect::new(toast.x + 110.0*scale, toast.y + 40.0*scale, 100.0*scale, 28.0*scale);
                self.star_dismiss_rect = db;
                let sf = if self.star_btn_hover { BLUE_ACCENT_HOVER } else { BLUE_ACCENT };
                canvas.fill_rounded_rect(sb, 8.0*scale, sf);
                canvas.stroke_rounded_rect(sb, 8.0*scale, 1.0*scale, Rgba::new(0,162,255,77));
                draw_text_gdi(mem_dc, self.fonts.button_12, TEXT_PRIMARY, sb, "Star", DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
                let df = if self.star_dismiss_hover { Rgba::new(60,60,80,255) } else { Rgba::new(40,40,60,255) };
                canvas.fill_rounded_rect(db, 8.0*scale, df);
                canvas.stroke_rounded_rect(db, 8.0*scale, 1.0*scale, Rgba::new(0,162,255,77));
                draw_text_gdi(mem_dc, self.fonts.button_12, TEXT_PRIMARY, db, "Don't ask", DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
            }

            BitBlt(paint_dc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
            return;
        }

        // ── Vue données (PKG chargé) ──
        let spacing = 14.0 * scale;
        let left_w = ((content_rect.w - spacing) * 5.0 / 9.0).max(320.0 * scale);
        let right_w = (content_rect.w - spacing - left_w).max(280.0 * scale);

        let left_panel = Rect::new(content_rect.x, content_rect.y, left_w, content_rect.h);
        let right_panel = Rect::new(
            content_rect.x + left_w + spacing,
            content_rect.y,
            right_w,
            content_rect.h,
        );

        canvas.draw_glass_frame(left_panel, 14.0 * scale, scale);
        canvas.draw_glass_frame(right_panel, 14.0 * scale, scale);

        // Géométrie panneau gauche
        let l_pad_x = 18.0 * scale;
        let l_pad_y = 16.0 * scale;
        let l_inner_w = left_panel.w - 2.0 * l_pad_x;
        let icon_side = (420.0 * scale)
            .min(l_inner_w)
            .min((left_panel.h - 210.0 * scale).max(140.0 * scale));
        let icon_frame = Rect::new(
            left_panel.x + (left_panel.w - icon_side) * 0.5,
            left_panel.y + l_pad_y,
            icon_side,
            icon_side,
        );
        canvas.fill_rounded_rect(icon_frame, 16.0 * scale, Rgba::new(0, 18, 50, 140));
        canvas.stroke_rounded_rect(
            icon_frame,
            16.0 * scale,
            2.0 * scale,
            Rgba::new(0, 112, 209, 64),
        );

        if let Some(icon) = &self.icon {
            let inner = icon_frame.shrink(12.0 * scale);
            let iw = icon.width as f32;
            let ih = icon.height as f32;
            let img_scale = (inner.w / iw).min(inner.h / ih).min(scale);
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
                28.0 * scale,
                TEXT_PRIMARY,
            );
        }

        // Mesure dynamique du titre + badges avec mem_dc
        let info = self.info.as_ref().unwrap();
        let title_str = if info.title.is_empty() {
            "Unknown title"
        } else {
            info.title.as_ref()
        };
        let title_y = icon_frame.bottom() + 10.0 * scale;
        let title_h = measure_wrapped_text_height(
            mem_dc,
            self.fonts.title_26,
            title_str,
            l_inner_w,
            &mut self.utf16_buf,
        )
        .min(68.0 * scale);
        let title_rect = Rect::new(left_panel.x + l_pad_x, title_y, l_inner_w, title_h);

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

        let badge_pad_x = 14.0 * scale;
        let badge_h = 22.0 * scale;
        let badge1_w = measure_singleline_width(mem_dc, self.fonts.badge_11, fpkg_label.as_str(), &mut self.utf16_buf)
            + 2.0 * badge_pad_x;
        let badge2_w = measure_singleline_width(mem_dc, self.fonts.badge_11, cat_label, &mut self.utf16_buf)
            + 2.0 * badge_pad_x;
        let badge_gap = 8.0 * scale;
        let badges_total_w = badge1_w + badge_gap + badge2_w;
        let badges_y = title_rect.bottom() + 6.0 * scale;
        let badge1_rect = Rect::new(
            left_panel.x + (left_panel.w - badges_total_w) * 0.5,
            badges_y,
            badge1_w,
            badge_h,
        );
        let badge2_rect = Rect::new(badge1_rect.right() + badge_gap, badges_y, badge2_w, badge_h);

        if info.is_fake_pkg {
            canvas.fill_rounded_rect(badge1_rect, 6.0 * scale, Rgba::new(255, 152, 0, 31));
            canvas.stroke_rounded_rect(
                badge1_rect,
                6.0 * scale,
                1.0 * scale,
                Rgba::new(255, 152, 0, 77),
            );
        } else {
            canvas.fill_rounded_rect(badge1_rect, 6.0 * scale, BG_DEEP_BLUE);
        }
        canvas.fill_rounded_rect(badge2_rect, 6.0 * scale, Rgba::new(0, 80, 176, 46));
        canvas.stroke_rounded_rect(
            badge2_rect,
            6.0 * scale,
            1.0 * scale,
            Rgba::new(0, 162, 255, 64),
        );

        // 5 champs d'information essentiels
        let grid_y = badge1_rect.bottom() + 10.0 * scale;
        let label_w = 110.0 * scale;
        let row_gap = 5.0 * scale;
        let row_h = 24.0 * scale;
        let val_box_x = left_panel.x + l_pad_x + label_w + 8.0 * scale;
        let val_box_w = (l_inner_w - label_w - 8.0 * scale).max(80.0 * scale);
        let val_text_w = (val_box_w - 20.0 * scale).max(40.0);

        fn dash(s: &str) -> &str {
            if s.is_empty() { "—" } else { s }
        }
        let size_str = format_file_size(info.file_size);
        let rows: [(&str, &str); 5] = [
            ("CONTENT ID", dash(&info.content_id)),
            ("REGION", dash(&info.region)),
            ("VERSION", dash(&info.app_version)),
            ("FIRMWARE", dash(&info.firmware_version)),
            ("SIZE", &size_str),
        ];

        // Hauteurs dynamiques : une valeur trop longue passe à la ligne
        let info_line_h = measure_wrapped_text_height(
            mem_dc,
            self.fonts.body_13,
            "Ag",
            val_text_w,
            &mut self.utf16_buf,
        );
        let mut info_row_tops = [0.0_f32; 5];
        let mut info_row_heights = [0.0_f32; 5];
        let mut info_cursor_y = 0.0_f32;
        for (idx, (_, val)) in rows.iter().enumerate() {
            let prepared = break_long_words(
                mem_dc,
                self.fonts.body_13,
                val,
                val_text_w,
                &mut self.utf16_buf,
            );
            let text_h = measure_wrapped_text_height(
                mem_dc,
                self.fonts.body_13,
                &prepared,
                val_text_w,
                &mut self.utf16_buf,
            );
            let rh = if text_h <= info_line_h * 1.2 {
                row_h
            } else {
                (text_h + 8.0 * scale).max(row_h)
            };
            info_row_tops[idx] = info_cursor_y;
            info_row_heights[idx] = rh;
            info_cursor_y += rh + row_gap;
        }

        for idx in 0..5 {
            let ry = grid_y + info_row_tops[idx];
            let rh = info_row_heights[idx];
            if ry + rh > left_panel.bottom() - 6.0 * scale {
                break;
            }
            let pill = Rect::new(val_box_x, ry, val_box_w, rh);
            canvas.fill_rounded_rect(pill, 5.0 * scale, Rgba::new(0, 48, 135, 31));
        }

        // Géométrie panneau droit (Parameters)
        let r_pad_x = 14.0 * scale;
        let r_pad_y = 12.0 * scale;
        let r_header_y = right_panel.y + r_pad_y;
        canvas.draw_gear_icon(
            right_panel.x + r_pad_x + 7.0 * scale,
            r_header_y + 10.0 * scale,
            6.5 * scale,
            TEXT_PRIMARY,
        );

        let table_top = r_header_y + 28.0 * scale;
        let table_bottom = right_panel.bottom() - r_pad_y;
        let scrollbar_w = 6.0 * scale;
        let table_left = right_panel.x + r_pad_x;
        let table_w = (right_panel.w - 2.0 * r_pad_x - scrollbar_w - 4.0 * scale).max(160.0);
        let table_clip = Rect::new(table_left, table_top, table_w, (table_bottom - table_top).max(40.0));
        self.table_clip_rect = table_clip;

        let trow_h = 26.0 * scale;
        let total_rows = 1 + info.sfo_params.len();

        // Largeur des colonnes (nécessaire pour mesurer le retour à la ligne)
        let col_gap = 14.0 * scale;
        let col1_w = (table_clip.w * 0.44).clamp(110.0 * scale, 230.0 * scale);
        let col2_x = table_clip.x + col1_w + col_gap;
        let col2_w = (table_clip.w - col1_w - col_gap - 6.0 * scale).max(60.0);
        let key_text_w = (col1_w - 6.0 * scale).max(40.0);

        let format_val = |val: &SfoValue| -> String {
            match val {
                SfoValue::Int(v) => format!("{v}  (0x{v:08X})"),
                SfoValue::Str(s) | SfoValue::Hex(s) => s.to_string(),
            }
        };

        // Hauteurs dynamiques des lignes : le texte passe à la ligne si besoin
        let mut row_tops: Vec<f32> = Vec::with_capacity(total_rows);
        let mut row_heights: Vec<f32> = Vec::with_capacity(total_rows);
        row_tops.push(0.0);
        row_heights.push(trow_h);
        let mut rows_cursor_y = trow_h;
        for (key, val) in info.sfo_params.iter() {
            let formatted = format_val(val);
            let key_prep = break_long_words(
                mem_dc,
                self.fonts.mono_12,
                key,
                key_text_w,
                &mut self.utf16_buf,
            );
            let val_prep = break_long_words(
                mem_dc,
                self.fonts.mono_12,
                &formatted,
                col2_w,
                &mut self.utf16_buf,
            );
            let key_h = measure_wrapped_text_height(
                mem_dc,
                self.fonts.mono_12,
                &key_prep,
                key_text_w,
                &mut self.utf16_buf,
            );
            let val_h = measure_wrapped_text_height(
                mem_dc,
                self.fonts.mono_12,
                &val_prep,
                col2_w,
                &mut self.utf16_buf,
            );
            let rh = (key_h.max(val_h) + 8.0 * scale).max(trow_h);
            row_tops.push(rows_cursor_y);
            row_heights.push(rh);
            rows_cursor_y += rh;
        }
        let total_h = rows_cursor_y;
        self.max_scroll_y = (total_h - table_clip.h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);

        // Lignes visibles dans la zone découpée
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

        // Lignes zébrées de la table (dessinées uniquement pour les lignes visibles)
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

        // Scrollbar si nécessaire
        let track = Rect::new(
            table_clip.right() + 4.0 * scale,
            table_clip.y,
            scrollbar_w,
            table_clip.h,
        );
        self.scrollbar_track_rect = track;
        if self.max_scroll_y > 0.0 {
            canvas.fill_rounded_rect(track, 3.0 * scale, Rgba::new(255, 255, 255, 14));
            let thumb_h = (track.h * (table_clip.h / total_h)).max(24.0 * scale).min(track.h);
            let frac = self.scroll_y / self.max_scroll_y;
            let thumb_y = track.y + frac * (track.h - thumb_h);
            let thumb = Rect::new(track.x, thumb_y, track.w, thumb_h);
            self.scrollbar_thumb_rect = thumb;
            canvas.fill_rounded_rect(thumb, 3.0 * scale, Rgba::new(0, 162, 255, 140));
        } else {
            self.scrollbar_thumb_rect = Rect::default();
        }

        // ── Passe 2 (Vue données) : texte GDI ──
        draw_text_gdi(
            mem_dc,
            self.fonts.logo_16,
            TEXT_PRIMARY,
            Rect::new(logo_x + 20.0 * scale, pad_y, 180.0 * scale, top_bar_h),
            "FlowPKG",
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            &mut self.utf16_buf,
        );
        draw_text_gdi(
            mem_dc,
            self.fonts.button_12,
            TEXT_PRIMARY,
            Rect::new(self.open_btn_rect.x + 4.0 * scale, self.open_btn_rect.y, self.open_btn_rect.w - 8.0 * scale, self.open_btn_rect.h),
            "Open PKG",
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            &mut self.utf16_buf,
        );
        draw_text_gdi(mem_dc, self.fonts.button_12, TEXT_PRIMARY, self.about_btn_rect, "About", DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);

        draw_text_gdi(
            mem_dc,
            self.fonts.title_26,
            TEXT_PRIMARY,
            title_rect,
            title_str,
            DT_CENTER | DT_WORDBREAK | DT_NOPREFIX,
            &mut self.utf16_buf,
        );

        let fpkg_fg = if info.is_fake_pkg {
            Rgba::rgb(255, 152, 0)
        } else {
            Rgba::rgb(255, 255, 255)
        };
        draw_text_gdi(
            mem_dc,
            self.fonts.badge_11,
            fpkg_fg,
            badge1_rect,
            fpkg_label.as_str(),
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            &mut self.utf16_buf,
        );
        draw_text_gdi(
            mem_dc,
            self.fonts.badge_11,
            BLUE_LIGHT,
            badge2_rect,
            cat_label,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            &mut self.utf16_buf,
        );

        for (idx, (label, val)) in rows.iter().enumerate() {
            let ry = grid_y + info_row_tops[idx];
            let rh = info_row_heights[idx];
            if ry + rh > left_panel.bottom() - 6.0 * scale {
                break;
            }
            let single = rh <= row_h + 0.5 * scale;
            let (text_y, text_h, flags) = if single {
                (ry, rh, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX)
            } else {
                (ry + 5.0 * scale, rh - 10.0 * scale, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX)
            };
            draw_text_gdi(
                mem_dc,
                self.fonts.label_10,
                TEXT_SECONDARY,
                Rect::new(left_panel.x + l_pad_x, text_y, label_w, text_h),
                label,
                flags,
                &mut self.utf16_buf,
            );
            let prepared = break_long_words(
                mem_dc,
                self.fonts.body_13,
                val,
                val_text_w,
                &mut self.utf16_buf,
            );
            draw_text_gdi(
                mem_dc,
                self.fonts.body_13,
                TEXT_PRIMARY,
                Rect::new(val_box_x + 10.0 * scale, text_y, val_text_w, text_h),
                &prepared,
                flags,
                &mut self.utf16_buf,
            );
        }

        // En-tête Parameters
        draw_text_gdi(
            mem_dc,
            self.fonts.section_14,
            TEXT_PRIMARY,
            Rect::new(right_panel.x + r_pad_x + 20.0 * scale, r_header_y, right_panel.w - 40.0 * scale, 22.0 * scale),
            "Parameters",
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            &mut self.utf16_buf,
        );

        // Table Parameters découpée sur `table_clip`
        let saved = SaveDC(mem_dc);
        IntersectClipRect(
            mem_dc,
            table_clip.x.floor() as i32,
            table_clip.y.floor() as i32,
            table_clip.right().ceil() as i32,
            table_clip.bottom().ceil() as i32,
        );

        for row_idx in first_vis..last_vis {
            let ry = table_clip.y + row_tops[row_idx] - self.scroll_y;
            let rh = row_heights[row_idx];
            if row_idx == 0 {
                draw_text_gdi(
                    mem_dc,
                    self.fonts.badge_11,
                    BLUE_LIGHT,
                    Rect::new(table_clip.x + 6.0 * scale, ry, key_text_w, trow_h),
                    "Parameter",
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    &mut self.utf16_buf,
                );
                draw_text_gdi(
                    mem_dc,
                    self.fonts.badge_11,
                    BLUE_LIGHT,
                    Rect::new(col2_x, ry, col2_w, trow_h),
                    "Value",
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    &mut self.utf16_buf,
                );
            } else if let Some((key, val)) = info.sfo_params.get(row_idx - 1) {
                let single = rh <= trow_h + 0.5 * scale;
                let (text_y, text_h, flags) = if single {
                    (ry, rh, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX)
                } else {
                    (ry + 4.0 * scale, rh - 8.0 * scale, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX)
                };
                let key_prep = break_long_words(
                    mem_dc,
                    self.fonts.mono_12,
                    key,
                    key_text_w,
                    &mut self.utf16_buf,
                );
                draw_text_gdi(
                    mem_dc,
                    self.fonts.mono_12,
                    BLUE_LIGHT,
                    Rect::new(table_clip.x + 6.0 * scale, text_y, key_text_w, text_h),
                    &key_prep,
                    flags,
                    &mut self.utf16_buf,
                );
                let formatted = format_val(val);
                let val_prep = break_long_words(
                    mem_dc,
                    self.fonts.mono_12,
                    &formatted,
                    col2_w,
                    &mut self.utf16_buf,
                );
                draw_text_gdi(
                    mem_dc,
                    self.fonts.mono_12,
                    TEXT_PRIMARY,
                    Rect::new(col2_x, text_y, col2_w, text_h),
                    &val_prep,
                    flags,
                    &mut self.utf16_buf,
                );
            }
        }


            // ── Overlays : panneau About et toast etoile ──
            if self.about_open {
                let panel_w = 230.0 * scale;
                let panel_h = 150.0 * scale;
                let panel_x = wf - pad_x - panel_w;
                let panel_y = pad_y + top_bar_h + 4.0 * scale;
                let panel = Rect::new(panel_x, panel_y, panel_w, panel_h);
                self.about_panel_rect = panel;
                canvas.fill_rounded_rect(panel, 12.0 * scale, Rgba::new(8, 12, 28, 220));
                canvas.stroke_rounded_rect(panel, 12.0 * scale, 1.0 * scale, Rgba::new(0, 162, 255, 77));
                draw_text_gdi(mem_dc, self.fonts.logo_16, TEXT_PRIMARY, Rect::new(panel.x + 12.0*scale, panel.y + 8.0*scale, panel.w - 24.0*scale, 20.0*scale), "FlowPKG (AeroPKG)", DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
                draw_text_gdi(mem_dc, self.fonts.body_13, TEXT_SECONDARY, Rect::new(panel.x + 12.0*scale, panel.y + 32.0*scale, panel.w - 24.0*scale, 18.0*scale), &format!("Version: {}", env!("CARGO_PKG_VERSION")), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
                draw_text_gdi(mem_dc, self.fonts.body_13, TEXT_SECONDARY, Rect::new(panel.x + 12.0*scale, panel.y + 52.0*scale, panel.w - 24.0*scale, 18.0*scale), "Author: Ziad Yousfi", DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
                let ub = Rect::new(panel.x + 12.0*scale, panel.y + 80.0*scale, panel.w - 24.0*scale, 26.0*scale);
                self.update_btn_rect = ub;
                let gb = Rect::new(panel.x + 12.0*scale, panel.y + 112.0*scale, panel.w - 24.0*scale, 26.0*scale);
                self.github_btn_rect = gb;
                let uf = if self.update_btn_hover { BLUE_ACCENT_HOVER } else { BLUE_ACCENT };
                canvas.fill_rounded_rect(ub, 8.0*scale, uf);
                canvas.stroke_rounded_rect(ub, 8.0*scale, 1.0*scale, Rgba::new(0,162,255,77));
                draw_text_gdi(mem_dc, self.fonts.button_12, TEXT_PRIMARY, ub, "Check updates", DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
                let gf = if self.github_btn_hover { BLUE_ACCENT_HOVER } else { BLUE_ACCENT };
                canvas.fill_rounded_rect(gb, 8.0*scale, gf);
                canvas.stroke_rounded_rect(gb, 8.0*scale, 1.0*scale, Rgba::new(0,162,255,77));
                draw_text_gdi(mem_dc, self.fonts.button_12, TEXT_PRIMARY, gb, "GitHub", DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
            }
            if self.star_toast_visible {
                let tw = 270.0 * scale;
                let th = 86.0 * scale;
                let tx = wf - pad_x - tw;
                let ty = hf - pad_y - th;
                let toast = Rect::new(tx, ty, tw, th);
                canvas.fill_rounded_rect(toast, 12.0 * scale, Rgba::new(8, 12, 28, 230));
                canvas.stroke_rounded_rect(toast, 12.0 * scale, 1.0 * scale, Rgba::new(0, 162, 255, 77));
                draw_text_gdi(mem_dc, self.fonts.body_13, TEXT_PRIMARY, Rect::new(toast.x + 12.0*scale, toast.y + 8.0*scale, toast.w - 24.0*scale, 18.0*scale), "Enjoying FlowPKG? Star on GitHub!", DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
                let sb = Rect::new(toast.x + 12.0*scale, toast.y + 40.0*scale, 90.0*scale, 28.0*scale);
                self.star_btn_rect = sb;
                let db = Rect::new(toast.x + 110.0*scale, toast.y + 40.0*scale, 100.0*scale, 28.0*scale);
                self.star_dismiss_rect = db;
                let sf = if self.star_btn_hover { BLUE_ACCENT_HOVER } else { BLUE_ACCENT };
                canvas.fill_rounded_rect(sb, 8.0*scale, sf);
                canvas.stroke_rounded_rect(sb, 8.0*scale, 1.0*scale, Rgba::new(0,162,255,77));
                draw_text_gdi(mem_dc, self.fonts.button_12, TEXT_PRIMARY, sb, "Star", DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
                let df = if self.star_dismiss_hover { Rgba::new(60,60,80,255) } else { Rgba::new(40,40,60,255) };
                canvas.fill_rounded_rect(db, 8.0*scale, df);
                canvas.stroke_rounded_rect(db, 8.0*scale, 1.0*scale, Rgba::new(0,162,255,77));
                draw_text_gdi(mem_dc, self.fonts.button_12, TEXT_PRIMARY, db, "Don't ask", DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, &mut self.utf16_buf);
            }

        RestoreDC(mem_dc, saved);
        BitBlt(paint_dc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
    }
}

// ─── Helpers GDI ──────────────────────────────────────────────────────────────

#[inline]
fn colorref(c: Rgba) -> u32 {
    ((c.b as u32) << 16) | ((c.g as u32) << 8) | (c.r as u32)
}

unsafe fn draw_text_gdi(
    hdc: HDC,
    font: HFONT,
    color: Rgba,
    rect: Rect,
    text: &str,
    flags: u32,
    utf16_buf: &mut Vec<u16>,
) {
    if text.is_empty() || rect.w <= 0.0 || rect.h <= 0.0 {
        return;
    }
    utf16_buf.clear();
    utf16_buf.extend(text.encode_utf16());
    if utf16_buf.is_empty() {
        return;
    }
    let old = SelectObject(hdc, font as HGDIOBJ);
    SetTextColor(hdc, colorref(color));
    let mut rc = RECT {
        left: rect.x.round() as i32,
        top: rect.y.round() as i32,
        right: rect.right().round() as i32,
        bottom: rect.bottom().round() as i32,
    };
    DrawTextW(hdc, utf16_buf.as_ptr(), utf16_buf.len() as i32, &mut rc, flags);
    SelectObject(hdc, old);
}

unsafe fn measure_singleline_width(
    hdc: HDC,
    font: HFONT,
    text: &str,
    utf16_buf: &mut Vec<u16>,
) -> f32 {
    utf16_buf.clear();
    utf16_buf.extend(text.encode_utf16());
    if utf16_buf.is_empty() {
        return 0.0;
    }
    let old = SelectObject(hdc, font as HGDIOBJ);
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    DrawTextW(
        hdc,
        utf16_buf.as_ptr(),
        utf16_buf.len() as i32,
        &mut rc,
        DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
    );
    SelectObject(hdc, old);
    (rc.right - rc.left) as f32
}

/// Découpe un mot trop large en morceaux qui tiennent dans `max_w`.
unsafe fn split_word_to_width(
    hdc: HDC,
    font: HFONT,
    word: &str,
    max_w: f32,
    utf16_buf: &mut Vec<u16>,
) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in word.chars() {
        let mut trial = String::with_capacity(cur.len() + ch.len_utf8());
        trial.push_str(&cur);
        trial.push(ch);
        if !cur.is_empty() && measure_singleline_width(hdc, font, &trial, utf16_buf) > max_w {
            parts.push(std::mem::take(&mut cur));
            cur.push(ch);
        } else {
            cur = trial;
        }
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
}

/// Insère des sauts de ligne dans les mots plus larges que `max_w`, pour que
/// `DrawTextW` (DT_WORDBREAK) affiche tout le texte au lieu de le tronquer.
unsafe fn break_long_words(
    hdc: HDC,
    font: HFONT,
    text: &str,
    max_w: f32,
    utf16_buf: &mut Vec<u16>,
) -> String {
    let max_w = max_w.max(1.0);
    let mut out = String::with_capacity(text.len() + 8);
    for (li, line) in text.split('\n').enumerate() {
        if li > 0 {
            out.push('\n');
        }
        let mut first = true;
        for word in line.split(' ').filter(|w| !w.is_empty()) {
            let pieces = if measure_singleline_width(hdc, font, word, utf16_buf) > max_w {
                split_word_to_width(hdc, font, word, max_w, utf16_buf)
            } else {
                vec![word.to_string()]
            };
            if !first {
                out.push(' ');
            }
            out.push_str(&pieces.join("\n"));
            first = false;
        }
    }
    out
}

unsafe fn measure_wrapped_text_height(
    hdc: HDC,
    font: HFONT,
    text: &str,
    max_w: f32,
    utf16_buf: &mut Vec<u16>,
) -> f32 {
    utf16_buf.clear();
    utf16_buf.extend(text.encode_utf16());
    if utf16_buf.is_empty() {
        return 0.0;
    }
    let old = SelectObject(hdc, font as HGDIOBJ);
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: max_w.round().max(40.0) as i32,
        bottom: 0,
    };
    DrawTextW(
        hdc,
        utf16_buf.as_ptr(),
        utf16_buf.len() as i32,
        &mut rc,
        DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
    );
    SelectObject(hdc, old);
    (rc.bottom - rc.top) as f32
}

// ─── Boîte de dialogue native chargée à la demande (comdlg32.dll) ─────────────

#[repr(C)]
#[allow(non_snake_case)]
struct OpenFileNameW {
    lStructSize: u32,
    hwndOwner: HWND,
    hInstance: *mut c_void,
    lpstrFilter: *const u16,
    lpstrCustomFilter: *mut u16,
    nMaxCustFilter: u32,
    nFilterIndex: u32,
    lpstrFile: *mut u16,
    nMaxFile: u32,
    lpstrFileTitle: *mut u16,
    nMaxFileTitle: u32,
    lpstrInitialDir: *const u16,
    lpstrTitle: *const u16,
    Flags: u32,
    nFileOffset: u16,
    nFileExtension: u16,
    lpstrDefExt: *const u16,
    lCustData: isize,
    lpfnHook: *const c_void,
    lpTemplateName: *const u16,
    pvReserved: *mut c_void,
    dwReserved: u32,
    FlagsEx: u32,
}

unsafe fn handle_drop_files(state: &mut AppState, hdrop: *mut c_void) {
    let dll_name: Vec<u16> = "shell32.dll\0".encode_utf16().collect();
    let hmod = LoadLibraryW(dll_name.as_ptr());
    if hmod.is_null() {
        return;
    }

    type DragQueryFileFn = unsafe extern "system" fn(*mut c_void, u32, *mut u16, u32) -> u32;
    type DragFinishFn = unsafe extern "system" fn(*mut c_void);

    let qf = GetProcAddress(hmod, b"DragQueryFileW\0".as_ptr());
    let fin = GetProcAddress(hmod, b"DragFinish\0".as_ptr());
    if let (Some(qf_ptr), Some(fin_ptr)) = (qf, fin) {
        let drag_query_file: DragQueryFileFn = std::mem::transmute(qf_ptr);
        let drag_finish: DragFinishFn = std::mem::transmute(fin_ptr);

        let count = drag_query_file(hdrop, u32::MAX, null_mut(), 0);
        for i in 0..count {
            let len = drag_query_file(hdrop, i, null_mut(), 0);
            if len > 0 {
                let mut buf = vec![0u16; len as usize + 1];
                drag_query_file(hdrop, i, buf.as_mut_ptr(), buf.len() as u32);
                let path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
                if is_pkg(&path) {
                    state.load_pkg(&path);
                    break;
                }
            }
        }
        drag_finish(hdrop);
    }

    FreeLibrary(hmod);
}

unsafe fn open_pkg_dialog(hwnd: HWND) -> Option<PathBuf> {
    let dll_name: Vec<u16> = "comdlg32.dll\0".encode_utf16().collect();
    let hmod = LoadLibraryW(dll_name.as_ptr());
    if hmod.is_null() {
        return None;
    }

    type GetOpenFileNameFn = unsafe extern "system" fn(*mut OpenFileNameW) -> i32;
    let proc = GetProcAddress(hmod, b"GetOpenFileNameW\0".as_ptr());
    let Some(proc_ptr) = proc else {
        FreeLibrary(hmod);
        return None;
    };
    let get_open_file_name: GetOpenFileNameFn = std::mem::transmute(proc_ptr);

    let filter: Vec<u16> = "PKG (*.pkg)\0*.pkg\0All (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title: Vec<u16> = "Open a PS4 PKG\0".encode_utf16().collect();
    let mut file_buf = vec![0u16; 1024];

    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;

    let mut ofn: OpenFileNameW = zeroed();
    ofn.lStructSize = size_of::<OpenFileNameW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = file_buf.as_mut_ptr();
    ofn.nMaxFile = file_buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;

    let ok = get_open_file_name(&mut ofn) != 0;
    FreeLibrary(hmod);

    if ok {
        let len = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        if len > 0 {
            let s = String::from_utf16_lossy(&file_buf[..len]);
            return Some(PathBuf::from(s));
        }
    }
    None
}

// ─── DPI & icône de fenêtre ───────────────────────────────────────────────────

unsafe fn enable_dpi_awareness() {
    let user32: Vec<u16> = "user32.dll\0".encode_utf16().collect();
    let hmod = GetModuleHandleW(user32.as_ptr());
    if !hmod.is_null() {
        if let Some(p) = GetProcAddress(hmod, b"SetProcessDpiAwarenessContext\0".as_ptr()) {
            type SetDpiCtxFn = unsafe extern "system" fn(isize) -> i32;
            let f: SetDpiCtxFn = std::mem::transmute(p);
            // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = -4
            if f(-4) != 0 {
                return;
            }
        }
        if let Some(p) = GetProcAddress(hmod, b"SetProcessDPIAware\0".as_ptr()) {
            type SetDpiAwareFn = unsafe extern "system" fn() -> i32;
            let f: SetDpiAwareFn = std::mem::transmute(p);
            let _ = f();
        }
    }
}

unsafe fn query_system_dpi() -> u32 {
    let user32: Vec<u16> = "user32.dll\0".encode_utf16().collect();
    let hmod = GetModuleHandleW(user32.as_ptr());
    if !hmod.is_null() {
        if let Some(p) = GetProcAddress(hmod, b"GetDpiForSystem\0".as_ptr()) {
            type GetDpiSysFn = unsafe extern "system" fn() -> u32;
            let f: GetDpiSysFn = std::mem::transmute(p);
            let d = f();
            if d >= 96 {
                return d;
            }
        }
    }
    let dc = GetDC(null_mut());
    let d = GetDeviceCaps(dc, LOGPIXELSX as i32) as u32;
    ReleaseDC(null_mut(), dc);
    if d >= 96 { d } else { 96 }
}

unsafe fn load_window_hicon(hinstance: *mut c_void) -> HICON {
    let embedded = LoadImageW(
        hinstance,
        1usize as *const u16,
        IMAGE_ICON,
        0,
        0,
        LR_DEFAULTSIZE,
    );
    if !embedded.is_null() {
        return embedded as HICON;
    }

    let mut dirs: Vec<PathBuf> = Vec::with_capacity(2);
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.to_path_buf());
        }
    }
    for dir in dirs {
        let path = dir.join("pkg-removebg-preview.ico");
        if path.is_file() {
            let wide: Vec<u16> = path
                .as_os_str()
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let h = LoadImageW(
                null_mut(),
                wide.as_ptr(),
                IMAGE_ICON,
                0,
                0,
                LR_LOADFROMFILE | LR_DEFAULTSIZE,
            );
            if !h.is_null() {
                return h as HICON;
            }
        }
    }
    null_mut()
}

fn wide_cstr(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn is_pkg(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("pkg"))
        .unwrap_or(false)
}

// ─── Procédure de fenêtre Win32 ───────────────────────────────────────────────

#[inline]
fn loword_i16(l: isize) -> f32 {
    (l as i16) as f32
}

#[inline]
fn hiword_i16(l: isize) -> f32 {
    ((l >> 16) as i16) as f32
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    if state_ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *state_ptr;

    match msg {
        WM_CREATE => {
            SetTimer(hwnd, TIMER_ANIM_ID, ANIM_INTERVAL_MS, None);
            if !state.hicon.is_null() {
                SendMessageW(hwnd, 0x0080 /* WM_SETICON */, ICON_BIG as usize, state.hicon as isize);
                SendMessageW(hwnd, 0x0080 /* WM_SETICON */, ICON_SMALL as usize, state.hicon as isize);
            }
            0
        }

        WM_ERASEBKGND => 1,

        WM_SIZE => {
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            if w > 0 && h > 0 {
                state.surface.resize(w, h);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }

        WM_GETMINMAXINFO => {
            let mmi = &mut *(lparam as *mut MINMAXINFO);
            let s = state.scale();
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: (1000.0 * s).round() as i32,
                bottom: (650.0 * s).round() as i32,
            };
            AdjustWindowRectEx(&mut rc, WS_OVERLAPPEDWINDOW, 0, WS_EX_APPWINDOW);
            mmi.ptMinTrackSize = POINT {
                x: rc.right - rc.left,
                y: rc.bottom - rc.top,
            };
            0
        }

        WM_DPICHANGED => {
            let new_dpi = (wparam & 0xFFFF) as u32;
            if new_dpi >= 96 && new_dpi != state.dpi {
                state.dpi = new_dpi;
                state.fonts.destroy();
                state.fonts = FontSet::new(new_dpi);
                let suggested = &*(lparam as *const RECT);
                windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos(
                    hwnd,
                    null_mut(),
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    0x0004 | 0x0010, // SWP_NOZORDER | SWP_NOACTIVATE
                );
            }
            0
        }

        WM_TIMER => {
            if wparam == TIMER_ANIM_ID && !state.dialog_open && IsIconic(hwnd) == 0 {
                let mut expired = false;
                if let Some((_, when)) = &state.error {
                    if when.elapsed() >= Duration::from_secs(4) {
                        expired = true;
                    }
                }
                if expired {
                    state.error = None;
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }

        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            state.render_and_present(dc);
            EndPaint(hwnd, &ps);
            0
        }

        WM_MOUSEMOVE => {
            let mx = loword_i16(lparam);
            let my = hiword_i16(lparam);
            let hover_open = state.open_btn_rect.contains(mx, my);
            let hover_about = state.about_btn_rect.contains(mx, my);
            let hover_upd = state.about_open && state.update_btn_rect.contains(mx, my);
            let hover_gh = state.about_open && state.github_btn_rect.contains(mx, my);
            let hover_star = state.star_toast_visible && state.star_btn_rect.contains(mx, my);
            let hover_dismiss = state.star_toast_visible && state.star_dismiss_rect.contains(mx, my);
            if hover_open != state.open_btn_hover || hover_about != state.about_btn_hover
                || hover_upd != state.update_btn_hover || hover_gh != state.github_btn_hover
                || hover_star != state.star_btn_hover || hover_dismiss != state.star_dismiss_hover
            {
                state.open_btn_hover = hover_open;
                state.about_btn_hover = hover_about;
                state.update_btn_hover = hover_upd;
                state.github_btn_hover = hover_gh;
                state.star_btn_hover = hover_star;
                state.star_dismiss_hover = hover_dismiss;
                InvalidateRect(hwnd, null(), 0);
            }
            if state.dragging_thumb && state.max_scroll_y > 0.0 {
                let track_h = state.scrollbar_track_rect.h;
                let thumb_h = state.scrollbar_thumb_rect.h;
                let usable = (track_h - thumb_h).max(1.0);
                let dy = my - state.drag_start_y;
                state.scroll_y =
                    (state.drag_start_scroll + (dy / usable) * state.max_scroll_y)
                        .clamp(0.0, state.max_scroll_y);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }

        WM_SETCURSOR => {
            if (lparam & 0xFFFF) as u32 == HTCLIENT
                && (state.open_btn_hover || state.about_btn_hover || state.update_btn_hover || state.github_btn_hover || state.star_btn_hover || state.star_dismiss_hover)
            {
                SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }

        WM_LBUTTONDOWN => {
            let mx = loword_i16(lparam);
            let my = hiword_i16(lparam);
            if state.about_btn_rect.contains(mx, my) {
                state.about_open = !state.about_open;
                InvalidateRect(hwnd, null(), 0);
            } else if state.about_open && state.update_btn_rect.contains(mx, my) {
                state.dialog_open = true;
                let hwnd_raw = hwnd as usize;
                updater::spawn_check(move |result| {
                    let boxed = Box::new(result);
                    unsafe {
                        PostMessageW(hwnd_raw as HWND, WM_UPDATE_CHECKED, 0, Box::into_raw(boxed) as LPARAM);
                    }
                });
                state.dialog_open = false;
                InvalidateRect(hwnd, null(), 0);
            } else if state.about_open && state.github_btn_rect.contains(mx, my) {
                let _ = Command::new("cmd").args(["/c", "start", "", "https://github.com/Ziad-Yousfi/FlowPKG"]).spawn();
            } else if state.star_toast_visible && state.star_btn_rect.contains(mx, my) {
                let _ = Command::new("cmd").args(["/c", "start", "", "https://github.com/Ziad-Yousfi/FlowPKG"]).spawn();
                set_star_prompt("done");
                state.star_toast_visible = false;
                InvalidateRect(hwnd, null(), 0);
            } else if state.star_toast_visible && state.star_dismiss_rect.contains(mx, my) {
                set_star_prompt("dismissed");
                state.star_toast_visible = false;
                InvalidateRect(hwnd, null(), 0);
            } else if state.open_btn_rect.contains(mx, my) {
                state.dialog_open = true;
                if let Some(fp) = open_pkg_dialog(hwnd) {
                    state.load_pkg(&fp);
                }
                state.dialog_open = false;
                state.last_tick = Instant::now();
                InvalidateRect(hwnd, null(), 0);
            } else if state.max_scroll_y > 0.0 && state.scrollbar_thumb_rect.contains(mx, my) {
                state.dragging_thumb = true;
                state.drag_start_y = my;
                state.drag_start_scroll = state.scroll_y;
                windows_sys::Win32::UI::Input::KeyboardAndMouse::SetCapture(hwnd);
            } else if state.max_scroll_y > 0.0 && state.scrollbar_track_rect.contains(mx, my) {
                let frac = ((my - state.scrollbar_track_rect.y) / state.scrollbar_track_rect.h)
                    .clamp(0.0, 1.0);
                state.scroll_y = frac * state.max_scroll_y;
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }

        WM_LBUTTONUP => {
            if state.dragging_thumb {
                state.dragging_thumb = false;
                windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            }
            0
        }

        WM_MOUSEWHEEL => {
            if state.max_scroll_y > 0.0 {
                let delta = ((wparam >> 16) as i16) as f32 / 120.0;
                state.scroll_y =
                    (state.scroll_y - delta * 52.0 * state.scale()).clamp(0.0, state.max_scroll_y);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }

        WM_DROPFILES => {
            handle_drop_files(state, wparam as *mut c_void);
            InvalidateRect(hwnd, null(), 0);
            0
        }

        WM_UPDATE_CHECKED => {
            let result = Box::from_raw(lparam as *mut Option<updater::UpdateInfo>);
            if let Some(info) = *result {
                let text = format!(
                    "Une nouvelle version de FlowPKG est disponible : {}\n\nVersion actuelle : {}\n\nVoulez-vous l'installer maintenant ?",
                    info.version,
                    env!("CARGO_PKG_VERSION")
                );
                let title = "FlowPKG — Mise à jour";
                let answer = unsafe {
                    MessageBoxW(
                        hwnd,
                        wide_cstr(&text).as_ptr(),
                        wide_cstr(title).as_ptr(),
                        MB_YESNO | MB_ICONQUESTION,
                    )
                };
                if answer == IDYES {
                    let hwnd_raw = hwnd as usize;
                    std::thread::spawn(move || {
                        let res = updater::download_installer(&info);
                        let boxed = Box::new(res);
                        unsafe {
                            PostMessageW(
                                hwnd_raw as HWND,
                                WM_UPDATE_DOWNLOADED,
                                0,
                                Box::into_raw(boxed) as LPARAM,
                            );
                        }
                    });
                }
            }
            0
        }

        WM_UPDATE_DOWNLOADED => {
            let result = Box::from_raw(lparam as *mut Result<PathBuf, String>);
            match *result {
                Ok(installer) => {
                    let launched = Command::new(&installer)
                        .args(["/VERYSILENT", "/NORESTART", "/SUPPRESSMSGBOXES"])
                        .spawn();
                    match launched {
                        Ok(_) => {
                            unsafe { DestroyWindow(hwnd) };
                        }
                        Err(e) => {
                            let text = format!("Impossible de lancer l'installateur : {e}");
                            unsafe {
                                MessageBoxW(
                                    hwnd,
                                    wide_cstr(&text).as_ptr(),
                                    wide_cstr("FlowPKG — Mise à jour").as_ptr(),
                                    MB_OK | MB_ICONERROR,
                                );
                            }
                        }
                    }
                }
                Err(e) => {
                    let text = format!("Téléchargement de la mise à jour impossible : {e}");
                    unsafe {
                        MessageBoxW(
                            hwnd,
                            wide_cstr(&text).as_ptr(),
                            wide_cstr("FlowPKG — Mise à jour").as_ptr(),
                            MB_OK | MB_ICONERROR,
                        );
                    }
                }
            }
            0
        }

        WM_DESTROY => {
            KillTimer(hwnd, TIMER_ANIM_ID);
            if !state.hicon.is_null() {
                DestroyIcon(state.hicon);
                state.hicon = null_mut();
            }
            PostQuitMessage(0);
            0
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ─── Point d'entrée ───────────────────────────────────────────────────────────

pub fn run() {
    let initial = std::env::args()
        .skip(1)
        .map(PathBuf::from)
        .find(|p| p.is_file() && is_pkg(p));

    unsafe {
        enable_dpi_awareness();
        let dpi = query_system_dpi();
        let scale = dpi as f32 / 96.0;
        let hinstance = GetModuleHandleW(null());
        let hicon = load_window_hicon(hinstance);
        let class_name: Vec<u16> = "FlowPKGWindowClass\0".encode_utf16().collect();
        let title: Vec<u16> = "FlowPKG\0".encode_utf16().collect();

        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: hicon,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: hicon,
        };
        if RegisterClassExW(&wc) == 0 {
            return;
        }

        let mut win_rect = RECT {
            left: 0,
            top: 0,
            right: (1200.0 * scale).round() as i32,
            bottom: (750.0 * scale).round() as i32,
        };
        AdjustWindowRectEx(&mut win_rect, WS_OVERLAPPEDWINDOW, 0, WS_EX_APPWINDOW);

        let mut state = Box::new(AppState::new(null_mut(), dpi, initial, hicon));
        let state_ptr = &mut *state as *mut AppState;

        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW | WS_EX_ACCEPTFILES,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            windows_sys::Win32::UI::WindowsAndMessaging::CW_USEDEFAULT,
            windows_sys::Win32::UI::WindowsAndMessaging::CW_USEDEFAULT,
            win_rect.right - win_rect.left,
            win_rect.bottom - win_rect.top,
            null_mut(),
            null_mut(),
            hinstance,
            state_ptr as *const c_void,
        );
        if hwnd.is_null() {
            return;
        }
        state.hwnd = hwnd;

        ShowWindow(hwnd, SW_SHOWDEFAULT);

        // Vérification des mises à jour au démarrage (dans un fil de fond)
        let hwnd_raw = hwnd as usize;
        updater::spawn_check(move |result| {
            let boxed = Box::new(result);
            PostMessageW(
                hwnd_raw as HWND,
                WM_UPDATE_CHECKED,
                0,
                Box::into_raw(boxed) as LPARAM,
            );
        });

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // `state` est libéré proprement ici après destruction de la fenêtre
        let _ = state;
        let _ = DestroyWindow;
    }
}


fn prefs_dir() -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(base).join("FlowPKG")
}
fn prefs_file() -> PathBuf { prefs_dir().join("prefs.txt") }
fn read_prefs() -> String { std::fs::read_to_string(prefs_file()).unwrap_or_default() }
fn star_prompt_done() -> bool { read_prefs().contains("star_prompt=done") }
fn star_prompt_dismissed() -> bool { read_prefs().contains("star_prompt=dismissed") }
fn set_star_prompt(val: &str) {
    let _ = std::fs::create_dir_all(prefs_dir());
    let _ = std::fs::write(prefs_file(), format!("star_prompt={val}"));
}
