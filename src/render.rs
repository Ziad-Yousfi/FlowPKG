//! Rasterizer logiciel 2D minimaliste vers un buffer BGRA 32 bits (`0x00RRGGBB`).
//! Conçu pour éviter toute dépendance GPU/OpenGL et toute allocation par frame.

/// Couleur RGBA pré-calculable en constante.
#[derive(Clone, Copy)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    #[inline(always)]
    pub const fn as_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }
}

/// Rectangle flottant.
#[derive(Clone, Copy, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    #[inline]
    pub fn right(self) -> f32 {
        self.x + self.w
    }

    #[inline]
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    #[inline]
    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    #[inline]
    pub fn shrink(self, d: f32) -> Self {
        Self {
            x: self.x + d,
            y: self.y + d,
            w: (self.w - 2.0 * d).max(0.0),
            h: (self.h - 2.0 * d).max(0.0),
        }
    }
}

/// Icône décodée en mémoire (BGRA non-prémultiplié, `0xAARRGGBB`).
pub struct DecodedIcon {
    pub width: u32,
    pub height: u32,
    pub pixels: Box<[u32]>,
}

/// Tampons réutilisables pour le fond animé (aucune allocation par frame).
pub struct FlowScratch {
    grad_lut: Vec<u32>,
    grad_height: i32,
    wave_y1: Vec<i32>,
    wave_y2: Vec<i32>,
    wave_y3: Vec<i32>,
}

impl FlowScratch {
    pub fn new() -> Self {
        Self {
            grad_lut: Vec::new(),
            grad_height: 0,
            wave_y1: Vec::new(),
            wave_y2: Vec::new(),
            wave_y3: Vec::new(),
        }
    }

    fn ensure_grad(&mut self, height: i32) {
        if self.grad_height == height && self.grad_lut.len() == height as usize {
            return;
        }
        self.grad_height = height;
        self.grad_lut.clear();
        self.grad_lut.reserve(height.max(0) as usize);

        let stops = [
            (0.0_f32, [0.0_f32, 24.0, 68.0]),
            (0.35, [0.0, 16.0, 48.0]),
            (0.7, [4.0, 8.0, 20.0]),
            (1.0, [3.0, 4.0, 12.0]),
        ];
        let h_f = height.max(1) as f32;
        for y in 0..height {
            let t = (y as f32 + 0.5) / h_f;
            self.grad_lut.push(gradient_color(&stops, t));
        }
    }

    fn ensure_waves(&mut self, width: usize) {
        if self.wave_y1.len() != width {
            self.wave_y1.resize(width, 0);
            self.wave_y2.resize(width, 0);
            self.wave_y3.resize(width, 0);
        }
    }
}

/// Particule flottante du fond PS4 "Flow".
pub struct Particle {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub vx: f32,
    pub vy: f32,
    pub alpha: i32,
    pub pulse_offset: f32,
}

impl Particle {
    pub fn new(w: f32, h: f32, seed: usize) -> Self {
        let mut s = seed.wrapping_mul(2654435761).wrapping_add(12345);
        let mut next = || {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            ((s >> 8) & 0xFF_FFFF) as f32 / 16_777_216.0
        };
        let n = next();
        let n2 = next();
        let n3 = next();
        let n4 = next();
        let n5 = next();
        let n6 = next();
        Self {
            x: n * w,
            y: h * 0.3 + n2 * h * 0.7,
            r: 1.0 + n3 * 2.0,
            vx: -0.15 + n4 * 0.30,
            vy: -0.35 + n5 * 0.27,
            alpha: 15 + (n6 * 45.0) as i32,
            pulse_offset: n3 * 6.28,
        }
    }

    pub fn move_particle(&mut self, w: f32, h: f32, ticks: f32, seed: usize) {
        self.x += self.vx * ticks;
        self.y += self.vy * ticks;
        if self.y + self.r < 0.0 {
            *self = Particle::new(w, h, seed);
            self.y = h + self.r;
        }
        if self.x < -10.0 {
            self.x = w + 10.0;
        } else if self.x > w + 10.0 {
            self.x = -10.0;
        }
    }
}

/// Vue mutable sur le DIBSection courant.
pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: i32,
    pub height: i32,
}

#[inline(always)]
fn blend_px(dst: u32, r: u32, g: u32, b: u32, a: u32) -> u32 {
    if a == 0 {
        return dst;
    }
    if a >= 255 {
        return (r << 16) | (g << 8) | b;
    }
    let inv = 255 - a;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;
    let nr = (dr * inv + r * a + 127) / 255;
    let ng = (dg * inv + g * a + 127) / 255;
    let nb = (db * inv + b * a + 127) / 255;
    (nr << 16) | (ng << 8) | nb
}

fn gradient_color(stops: &[(f32, [f32; 3])], t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    for pair in stops.windows(2) {
        let (t0, c0) = pair[0];
        let (t1, c1) = pair[1];
        if t <= t1 {
            let f = if t1 > t0 { (t - t0) / (t1 - t0) } else { 0.0 };
            let r = (c0[0] + (c1[0] - c0[0]) * f) as u32;
            let g = (c0[1] + (c1[1] - c0[1]) * f) as u32;
            let b = (c0[2] + (c1[2] - c0[2]) * f) as u32;
            return (r << 16) | (g << 8) | b;
        }
    }
    let last = stops.last().map(|s| s.1).unwrap_or([0.0, 0.0, 0.0]);
    ((last[0] as u32) << 16) | ((last[1] as u32) << 8) | (last[2] as u32)
}

impl<'a> Canvas<'a> {
    pub fn paint_flow_background(
        &mut self,
        scratch: &mut FlowScratch,
        phase: f32,
        particles: &[Particle],
        scale: f32,
    ) {
        let w = self.width;
        let h = self.height;
        if w <= 0 || h <= 0 {
            return;
        }
        let wu = w as usize;

        // 1. Dégradé vertical (LUT 1D réutilisée)
        scratch.ensure_grad(h);
        for y in 0..h as usize {
            let c = scratch.grad_lut[y];
            let row = &mut self.pixels[y * wu..(y + 1) * wu];
            row.fill(c);
        }

        // 2. Lueurs ambiantes radiales (sans tampon supplémentaire)
        self.draw_glow(w as f32 * 0.48, h as f32 * 0.58, w as f32 * 0.52, [0, 48, 135], 38.0);
        self.draw_glow(w as f32 * 0.12, h as f32 * 0.10, w as f32 * 0.30, [0, 80, 200], 18.0);

        // 3. Trois vagues "Flow" superposées (calculées dans 3 petits tampons 1D)
        scratch.ensure_waves(wu);
        let inv_scale = 1.0 / scale.max(0.5);
        let hf = h as f32;
        let mut min_y = h;
        for x in 0..wu {
            let lx = x as f32 * inv_scale;
            let y1 = (hf * 0.52 + (30.0 * scale) * (0.004 * lx + phase * 0.55).sin()) as i32;
            let y2 = (hf * 0.64 + (22.0 * scale) * (0.006 * lx + phase * 0.85).sin()) as i32;
            let y3 = (hf * 0.78 + (18.0 * scale) * (0.009 * lx + phase * 1.20).sin()) as i32;
            scratch.wave_y1[x] = y1;
            scratch.wave_y2[x] = y2;
            scratch.wave_y3[x] = y3;
            min_y = min_y.min(y1).min(y2).min(y3);
        }

        let start_y = min_y.max(0);
        for y in start_y..h {
            let row = &mut self.pixels[y as usize * wu..(y as usize + 1) * wu];
            for x in 0..wu {
                let mut px = row[x];
                if y >= scratch.wave_y1[x] {
                    px = blend_px(px, 0, 60, 170, 22);
                }
                if y >= scratch.wave_y2[x] {
                    px = blend_px(px, 0, 48, 135, 28);
                }
                if y >= scratch.wave_y3[x] {
                    px = blend_px(px, 0, 35, 100, 18);
                }
                row[x] = px;
            }
        }

        // 4. Particules flottantes
        for pt in particles {
            let pulse = 0.7 + 0.3 * (phase * 1.5 + pt.pulse_offset).sin();
            let alpha = ((pt.alpha as f32 * pulse) as i32).clamp(0, 255) as u8;
            if pt.r > 1.8 {
                let halo_peak = ((alpha as f32) * 0.45).clamp(1.0, 255.0);
                self.draw_soft_circle(pt.x, pt.y, pt.r * 3.0, [100, 160, 255], halo_peak);
            }
            self.draw_circle_aa(pt.x, pt.y, pt.r, Rgba::new(140, 180, 255, alpha));
        }
    }

    fn draw_glow(&mut self, cx: f32, cy: f32, radius: f32, rgb: [u8; 3], peak_alpha: f32) {
        if radius <= 1.0 || peak_alpha <= 0.0 {
            return;
        }
        // LUT 256 niveaux pour un dégradé radial parfaitement lisse
        let mut lut = [0u8; 256];
        for (i, slot) in lut.iter_mut().enumerate() {
            let dist_norm = (i as f32 / 255.0).sqrt();
            let a = peak_alpha * (1.0 - dist_norm);
            *slot = a.round().clamp(0.0, 255.0) as u8;
        }

        let x0 = ((cx - radius).floor() as i32).max(0);
        let y0 = ((cy - radius).floor() as i32).max(0);
        let x1 = ((cx + radius).ceil() as i32).min(self.width - 1);
        let y1 = ((cy + radius).ceil() as i32).min(self.height - 1);
        if x0 > x1 || y0 > y1 {
            return;
        }

        let r2 = radius * radius;
        let inv_r2_255 = 255.0 / r2;
        let wu = self.width as usize;
        let (cr, cg, cb) = (rgb[0] as u32, rgb[1] as u32, rgb[2] as u32);

        for y in y0..=y1 {
            let dy = y as f32 - cy;
            let dy2 = dy * dy;
            if dy2 >= r2 {
                continue;
            }
            let max_dx = (r2 - dy2).sqrt();
            let rx0 = ((cx - max_dx).ceil() as i32).max(x0);
            let rx1 = ((cx + max_dx).floor() as i32).min(x1);
            if rx0 > rx1 {
                continue;
            }
            let row = &mut self.pixels[y as usize * wu..];
            for x in rx0..=rx1 {
                let dx = x as f32 - cx;
                let d2 = dx * dx + dy2;
                let idx = ((d2 * inv_r2_255) as usize).min(255);
                let a = lut[idx] as u32;
                if a > 0 {
                    row[x as usize] = blend_px(row[x as usize], cr, cg, cb, a);
                }
            }
        }
    }

    fn draw_soft_circle(&mut self, cx: f32, cy: f32, radius: f32, rgb: [u8; 3], peak_alpha: f32) {
        let x0 = ((cx - radius).floor() as i32).max(0);
        let y0 = ((cy - radius).floor() as i32).max(0);
        let x1 = ((cx + radius).ceil() as i32).min(self.width - 1);
        let y1 = ((cy + radius).ceil() as i32).min(self.height - 1);
        if x0 > x1 || y0 > y1 || radius <= 0.0 {
            return;
        }
        let r2 = radius * radius;
        let wu = self.width as usize;
        let (cr, cg, cb) = (rgb[0] as u32, rgb[1] as u32, rgb[2] as u32);

        for y in y0..=y1 {
            let dy = y as f32 - cy;
            let dy2 = dy * dy;
            let row = &mut self.pixels[y as usize * wu..];
            for x in x0..=x1 {
                let dx = x as f32 - cx;
                let d2 = dx * dx + dy2;
                if d2 < r2 {
                    let t = 1.0 - d2.sqrt() / radius;
                    let a = (peak_alpha * t) as u32;
                    if a > 0 {
                        row[x as usize] = blend_px(row[x as usize], cr, cg, cb, a);
                    }
                }
            }
        }
    }

    pub fn draw_circle_aa(&mut self, cx: f32, cy: f32, r: f32, color: Rgba) {
        let x0 = ((cx - r - 1.0).floor() as i32).max(0);
        let y0 = ((cy - r - 1.0).floor() as i32).max(0);
        let x1 = ((cx + r + 1.0).ceil() as i32).min(self.width - 1);
        let y1 = ((cy + r + 1.0).ceil() as i32).min(self.height - 1);
        if x0 > x1 || y0 > y1 {
            return;
        }
        let wu = self.width as usize;
        let (cr, cg, cb, ca) = (color.r as u32, color.g as u32, color.b as u32, color.a as f32);

        for y in y0..=y1 {
            let dy = y as f32 + 0.5 - cy;
            let row = &mut self.pixels[y as usize * wu..];
            for x in x0..=x1 {
                let dx = x as f32 + 0.5 - cx;
                let d = (dx * dx + dy * dy).sqrt();
                let cov = (r + 0.5 - d).clamp(0.0, 1.0);
                let a = (ca * cov) as u32;
                if a > 0 {
                    row[x as usize] = blend_px(row[x as usize], cr, cg, cb, a);
                }
            }
        }
    }

    pub fn fill_rect_clipped(&mut self, rect: Rect, clip: Rect, color: Rgba) {
        let x0 = (rect.x.max(clip.x).round() as i32).max(0);
        let y0 = (rect.y.max(clip.y).round() as i32).max(0);
        let x1 = (rect.right().min(clip.right()).round() as i32).min(self.width);
        let y1 = (rect.bottom().min(clip.bottom()).round() as i32).min(self.height);
        if x0 >= x1 || y0 >= y1 || color.a == 0 {
            return;
        }
        let wu = self.width as usize;
        let (cr, cg, cb, ca) = (color.r as u32, color.g as u32, color.b as u32, color.a as u32);
        for y in y0..y1 {
            let row = &mut self.pixels[y as usize * wu..];
            if ca >= 255 {
                let c = color.as_u32();
                row[x0 as usize..x1 as usize].fill(c);
            } else {
                for x in x0..x1 {
                    row[x as usize] = blend_px(row[x as usize], cr, cg, cb, ca);
                }
            }
        }
    }

    /// Remplit un rectangle arrondi avec anticrénelage sur les coins.
    pub fn fill_rounded_rect(&mut self, rect: Rect, radius: f32, color: Rgba) {
        if rect.w <= 0.0 || rect.h <= 0.0 || color.a == 0 {
            return;
        }
        let r = radius.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0);
        let x0 = (rect.x.floor() as i32).max(0);
        let y0 = (rect.y.floor() as i32).max(0);
        let x1 = (rect.right().ceil() as i32).min(self.width - 1);
        let y1 = (rect.bottom().ceil() as i32).min(self.height - 1);
        if x0 > x1 || y0 > y1 {
            return;
        }

        let inner_x0 = rect.x + r;
        let inner_x1 = rect.right() - r;
        let inner_y0 = rect.y + r;
        let inner_y1 = rect.bottom() - r;
        let wu = self.width as usize;
        let (cr, cg, cb, ca) = (color.r as u32, color.g as u32, color.b as u32, color.a as f32);

        for y in y0..=y1 {
            let py = y as f32 + 0.5;
            if py < rect.y - 0.5 || py > rect.bottom() + 0.5 {
                continue;
            }
            let row = &mut self.pixels[y as usize * wu..];

            // Bande centrale verticale : pas de calcul de distance coin nécessaire
            if py >= inner_y0 && py <= inner_y1 {
                let bx0 = (rect.x.ceil() as i32).max(x0);
                let bx1 = (rect.right().floor() as i32).min(x1);
                let ca_u = color.a as u32;
                for x in bx0..=bx1 {
                    row[x as usize] = blend_px(row[x as usize], cr, cg, cb, ca_u);
                }
                continue;
            }

            let cy = if py < inner_y0 { inner_y0 } else { inner_y1 };
            let dy = py - cy;
            for x in x0..=x1 {
                let px = x as f32 + 0.5;
                if px < rect.x - 0.5 || px > rect.right() + 0.5 {
                    continue;
                }
                let cov = if px >= inner_x0 && px <= inner_x1 {
                    let dist_y = if py < inner_y0 {
                        rect.y - py
                    } else {
                        py - rect.bottom()
                    };
                    (0.5 - dist_y).clamp(0.0, 1.0)
                } else {
                    let cx = if px < inner_x0 { inner_x0 } else { inner_x1 };
                    let dx = px - cx;
                    let dist = (dx * dx + dy * dy).sqrt() - r;
                    (0.5 - dist).clamp(0.0, 1.0)
                };
                let a = (ca * cov) as u32;
                if a > 0 {
                    row[x as usize] = blend_px(row[x as usize], cr, cg, cb, a);
                }
            }
        }
    }

    /// Dessine une bordure arrondie avec anticrénelage.
    pub fn stroke_rounded_rect(&mut self, rect: Rect, radius: f32, thickness: f32, color: Rgba) {
        if rect.w <= 0.0 || rect.h <= 0.0 || color.a == 0 || thickness <= 0.0 {
            return;
        }
        let r = radius.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0);
        let half_t = thickness * 0.5;
        let pad = half_t + 1.0;

        let x0 = ((rect.x - pad).floor() as i32).max(0);
        let y0 = ((rect.y - pad).floor() as i32).max(0);
        let x1 = ((rect.right() + pad).ceil() as i32).min(self.width - 1);
        let y1 = ((rect.bottom() + pad).ceil() as i32).min(self.height - 1);
        if x0 > x1 || y0 > y1 {
            return;
        }

        let hx = rect.w * 0.5 - r;
        let hy = rect.h * 0.5 - r;
        let cx = rect.x + rect.w * 0.5;
        let cy = rect.y + rect.h * 0.5;
        let wu = self.width as usize;
        let (cr, cg, cb, ca) = (color.r as u32, color.g as u32, color.b as u32, color.a as f32);

        for y in y0..=y1 {
            let py = y as f32 + 0.5;
            let qy = (py - cy).abs() - hy;
            let row = &mut self.pixels[y as usize * wu..];
            for x in x0..=x1 {
                let px = x as f32 + 0.5;
                let qx = (px - cx).abs() - hx;
                // Sauter l'intérieur loin de la bordure
                if qx < -half_t - 1.5 && qy < -half_t - 1.5 {
                    continue;
                }
                let mx = qx.max(0.0);
                let my = qy.max(0.0);
                let sdf = (mx * mx + my * my).sqrt() + qx.max(qy).min(0.0) - r;
                let cov = (half_t + 0.5 - sdf.abs()).clamp(0.0, 1.0);
                let a = (ca * cov) as u32;
                if a > 0 {
                    row[x as usize] = blend_px(row[x as usize], cr, cg, cb, a);
                }
            }
        }
    }

    /// Panneau "verre" style PS4 : ombre douce + fond translucide + bordure bleue.
    pub fn draw_glass_frame(&mut self, rect: Rect, radius: f32, scale: f32) {
        let shadow_rect = Rect::new(
            rect.x - 4.0 * scale,
            rect.y,
            rect.w + 8.0 * scale,
            rect.h + 8.0 * scale,
        );
        self.fill_rounded_rect(shadow_rect, radius + 4.0 * scale, Rgba::new(0, 48, 135, 22));
        self.fill_rounded_rect(rect, radius, Rgba::new(8, 12, 28, 184));
        self.stroke_rounded_rect(rect, radius, 1.0 * scale, Rgba::new(0, 112, 209, 64));
    }

    /// Dessine une ligne pointillée (horizontale ou verticale).
    pub fn draw_dashed_rect(&mut self, rect: Rect, thickness: f32, dash: f32, gap: f32, color: Rgba) {
        let period = dash + gap;
        // Haut & bas
        let mut x = rect.x;
        while x < rect.right() {
            let end = (x + dash).min(rect.right());
            self.fill_rect_aa(x, rect.y, end - x, thickness, color);
            self.fill_rect_aa(x, rect.bottom() - thickness, end - x, thickness, color);
            x += period;
        }
        // Gauche & droite
        let mut y = rect.y;
        while y < rect.bottom() {
            let end = (y + dash).min(rect.bottom());
            self.fill_rect_aa(rect.x, y, thickness, end - y, color);
            self.fill_rect_aa(rect.right() - thickness, y, thickness, end - y, color);
            y += period;
        }
    }

    pub fn fill_rect_aa(&mut self, x: f32, y: f32, w: f32, h: f32, color: Rgba) {
        let x0 = (x.floor() as i32).max(0);
        let y0 = (y.floor() as i32).max(0);
        let x1 = ((x + w).ceil() as i32).min(self.width - 1);
        let y1 = ((y + h).ceil() as i32).min(self.height - 1);
        if x0 > x1 || y0 > y1 || color.a == 0 {
            return;
        }
        let wu = self.width as usize;
        let (cr, cg, cb, ca) = (color.r as u32, color.g as u32, color.b as u32, color.a as f32);
        for py in y0..=y1 {
            let cy = ((py as f32 + 1.0).min(y + h) - (py as f32).max(y)).clamp(0.0, 1.0);
            if cy <= 0.0 {
                continue;
            }
            let row = &mut self.pixels[py as usize * wu..];
            for px in x0..=x1 {
                let cx = ((px as f32 + 1.0).min(x + w) - (px as f32).max(x)).clamp(0.0, 1.0);
                let a = (ca * cx * cy) as u32;
                if a > 0 {
                    row[px as usize] = blend_px(row[px as usize], cr, cg, cb, a);
                }
            }
        }
    }

    /// Affiche l'icône du jeu mise à l'échelle (filtrage bilinéaire) dans `dst`.
    pub fn draw_icon_bilinear(&mut self, icon: &DecodedIcon, dst: Rect) {
        if icon.width == 0 || icon.height == 0 || dst.w <= 0.0 || dst.h <= 0.0 {
            return;
        }
        let x0 = (dst.x.floor() as i32).max(0);
        let y0 = (dst.y.floor() as i32).max(0);
        let x1 = (dst.right().ceil() as i32).min(self.width - 1);
        let y1 = (dst.bottom().ceil() as i32).min(self.height - 1);
        if x0 > x1 || y0 > y1 {
            return;
        }

        let iw = icon.width as i32;
        let ih = icon.height as i32;
        let sx_scale = icon.width as f32 / dst.w;
        let sy_scale = icon.height as f32 / dst.h;
        let wu = self.width as usize;

        for py in y0..=y1 {
            let fy = ((py as f32 + 0.5 - dst.y) * sy_scale - 0.5).clamp(0.0, (ih - 1) as f32);
            let iy0 = fy.floor() as i32;
            let iy1 = (iy0 + 1).min(ih - 1);
            let wy = fy - iy0 as f32;
            let row = &mut self.pixels[py as usize * wu..];

            for px in x0..=x1 {
                let fx = ((px as f32 + 0.5 - dst.x) * sx_scale - 0.5).clamp(0.0, (iw - 1) as f32);
                let ix0 = fx.floor() as i32;
                let ix1 = (ix0 + 1).min(iw - 1);
                let wx = fx - ix0 as f32;

                let p00 = icon.pixels[(iy0 * iw + ix0) as usize];
                let p10 = icon.pixels[(iy0 * iw + ix1) as usize];
                let p01 = icon.pixels[(iy1 * iw + ix0) as usize];
                let p11 = icon.pixels[(iy1 * iw + ix1) as usize];

                let w00 = (1.0 - wx) * (1.0 - wy);
                let w10 = wx * (1.0 - wy);
                let w01 = (1.0 - wx) * wy;
                let w11 = wx * wy;

                let ch = |shift: u32| -> u32 {
                    let v = ((p00 >> shift) & 0xFF) as f32 * w00
                        + ((p10 >> shift) & 0xFF) as f32 * w10
                        + ((p01 >> shift) & 0xFF) as f32 * w01
                        + ((p11 >> shift) & 0xFF) as f32 * w11;
                    v.round().clamp(0.0, 255.0) as u32
                };

                let a = ch(24);
                if a > 0 {
                    row[px as usize] = blend_px(row[px as usize], ch(16), ch(8), ch(0), a);
                }
            }
        }
    }

    // ─── Icônes vectorielles simples et nettes ─────────────────────────────────

    pub fn draw_segment_aa(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32, color: Rgba) {
        let half_t = thickness * 0.5;
        let pad = half_t + 1.5;
        let min_x = (x0.min(x1) - pad).floor() as i32;
        let max_x = (x0.max(x1) + pad).ceil() as i32;
        let min_y = (y0.min(y1) - pad).floor() as i32;
        let max_y = (y0.max(y1) + pad).ceil() as i32;

        let bx0 = min_x.max(0);
        let by0 = min_y.max(0);
        let bx1 = max_x.min(self.width - 1);
        let by1 = max_y.min(self.height - 1);
        if bx0 > bx1 || by0 > by1 {
            return;
        }

        let vx = x1 - x0;
        let vy = y1 - y0;
        let len2 = vx * vx + vy * vy;
        let wu = self.width as usize;
        let (cr, cg, cb, ca) = (color.r as u32, color.g as u32, color.b as u32, color.a as f32);

        for py in by0..=by1 {
            let p_y = py as f32 + 0.5;
            let row = &mut self.pixels[py as usize * wu..];
            for px in bx0..=bx1 {
                let p_x = px as f32 + 0.5;
                let t = if len2 > 1e-6 {
                    (((p_x - x0) * vx + (p_y - y0) * vy) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let dx = p_x - (x0 + vx * t);
                let dy = p_y - (y0 + vy * t);
                let dist = (dx * dx + dy * dy).sqrt();
                let cov = (half_t + 0.5 - dist).clamp(0.0, 1.0);
                let a = (ca * cov) as u32;
                if a > 0 {
                    row[px as usize] = blend_px(row[px as usize], cr, cg, cb, a);
                }
            }
        }
    }

    /// Icône cube/paquet 3D pour la zone de dépôt.
    pub fn draw_package_icon(&mut self, cx: f32, cy: f32, s: f32) {
        let top = [
            (cx, cy - 0.9 * s),
            (cx + 0.85 * s, cy - 0.45 * s),
            (cx, cy),
            (cx - 0.85 * s, cy - 0.45 * s),
        ];
        let stroke = Rgba::rgb(0, 162, 255);
        let fill_top = Rgba::new(0, 112, 209, 90);
        let fill_side = Rgba::new(0, 70, 160, 70);
        // Remplissage simplifié via cercles/polygones ou quadrilatères par scanline
        self.fill_convex_quad(top, fill_top);
        self.fill_convex_quad(
            [
                (cx - 0.85 * s, cy - 0.45 * s),
                (cx, cy),
                (cx, cy + 0.9 * s),
                (cx - 0.85 * s, cy + 0.45 * s),
            ],
            fill_side,
        );
        self.fill_convex_quad(
            [
                (cx, cy),
                (cx + 0.85 * s, cy - 0.45 * s),
                (cx + 0.85 * s, cy + 0.45 * s),
                (cx, cy + 0.9 * s),
            ],
            Rgba::new(0, 50, 130, 85),
        );

        let t = (2.2 * (s / 28.0)).max(1.5);
        for w in top.windows(2) {
            self.draw_segment_aa(w[0].0, w[0].1, w[1].0, w[1].1, t, stroke);
        }
        self.draw_segment_aa(top[3].0, top[3].1, top[0].0, top[0].1, t, stroke);
        self.draw_segment_aa(cx, cy, cx, cy + 0.9 * s, t, stroke);
        self.draw_segment_aa(
            cx - 0.85 * s,
            cy - 0.45 * s,
            cx - 0.85 * s,
            cy + 0.45 * s,
            t,
            stroke,
        );
        self.draw_segment_aa(
            cx + 0.85 * s,
            cy - 0.45 * s,
            cx + 0.85 * s,
            cy + 0.45 * s,
            t,
            stroke,
        );
        self.draw_segment_aa(cx - 0.85 * s, cy + 0.45 * s, cx, cy + 0.9 * s, t, stroke);
        self.draw_segment_aa(cx + 0.85 * s, cy + 0.45 * s, cx, cy + 0.9 * s, t, stroke);
    }

    /// Icône triangle d'alerte pour les erreurs de lecture.
    pub fn draw_warning_icon(&mut self, cx: f32, cy: f32, s: f32) {
        let col = Rgba::rgb(239, 83, 80);
        let t = (2.8 * (s / 28.0)).max(1.8);
        let p0 = (cx, cy - 0.82 * s);
        let p1 = (cx + 0.88 * s, cy + 0.72 * s);
        let p2 = (cx - 0.88 * s, cy + 0.72 * s);
        self.draw_segment_aa(p0.0, p0.1, p1.0, p1.1, t, col);
        self.draw_segment_aa(p1.0, p1.1, p2.0, p2.1, t, col);
        self.draw_segment_aa(p2.0, p2.1, p0.0, p0.1, t, col);
        self.draw_segment_aa(cx, cy - 0.28 * s, cx, cy + 0.25 * s, t * 1.1, col);
        self.draw_circle_aa(cx, cy + 0.46 * s, t * 0.65, col);
    }

    /// Icône dossier minimaliste pour le bouton "Open PKG".
    pub fn draw_folder_icon(&mut self, x: f32, y: f32, s: f32, color: Rgba) {
        self.fill_rounded_rect(Rect::new(x, y + 0.15 * s, 0.45 * s, 0.28 * s), 1.5, color);
        self.fill_rounded_rect(Rect::new(x, y + 0.28 * s, s, 0.65 * s), 2.0, color);
    }

    /// Icône engrenage minimaliste pour le titre Parameters.
    pub fn draw_gear_icon(&mut self, cx: f32, cy: f32, r: f32, color: Rgba) {
        for i in 0..8 {
            let ang = i as f32 * std::f32::consts::FRAC_PI_4;
            let x1 = cx + ang.cos() * r;
            let y1 = cy + ang.sin() * r;
            self.draw_segment_aa(cx, cy, x1, y1, r * 0.36, color);
        }
        self.draw_circle_aa(cx, cy, r * 0.70, color);
        self.draw_circle_aa(cx, cy, r * 0.32, Rgba::rgb(8, 12, 28));
    }

    /// Icône manette simple si aucune `icon0.png` n'est présente.
    pub fn draw_gamepad_icon(&mut self, cx: f32, cy: f32, s: f32, color: Rgba) {
        self.fill_rounded_rect(
            Rect::new(cx - 0.9 * s, cy - 0.35 * s, 1.8 * s, 0.85 * s),
            0.4 * s,
            color,
        );
        self.draw_circle_aa(cx - 0.45 * s, cy + 0.05 * s, 0.16 * s, Rgba::rgb(0, 18, 50));
        self.draw_circle_aa(cx + 0.45 * s, cy + 0.05 * s, 0.16 * s, Rgba::rgb(0, 18, 50));
    }

    fn fill_convex_quad(&mut self, pts: [(f32, f32); 4], color: Rgba) {
        let min_y = (pts.iter().map(|p| p.1).fold(f32::INFINITY, f32::min).floor() as i32).max(0);
        let max_y =
            (pts.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max).ceil() as i32).min(self.height - 1);
        let wu = self.width as usize;
        let (cr, cg, cb, ca) = (color.r as u32, color.g as u32, color.b as u32, color.a as u32);

        for y in min_y..=max_y {
            let py = y as f32 + 0.5;
            let mut xs = [0.0_f32; 4];
            let mut count = 0usize;
            for i in 0..4 {
                let (x0, y0) = pts[i];
                let (x1, y1) = pts[(i + 1) % 4];
                if (y0 <= py && y1 > py) || (y1 <= py && y0 > py) {
                    let t = (py - y0) / (y1 - y0);
                    xs[count] = x0 + t * (x1 - x0);
                    count += 1;
                }
            }
            if count >= 2 {
                let slice = &mut xs[..count];
                slice.sort_by(|a, b| a.total_cmp(b));
                let x_start = (slice[0].ceil() as i32).max(0);
                let x_end = (slice[count - 1].floor() as i32).min(self.width - 1);
                let row = &mut self.pixels[y as usize * wu..];
                for x in x_start..=x_end {
                    row[x as usize] = blend_px(row[x as usize], cr, cg, cb, ca);
                }
            }
        }
    }
}

/// Décode un PNG (typiquement `icon0.png`) en pixels `0xAARRGGBB`, en le réduisant
/// à 512 px max pour borner l'empreinte mémoire à <= 1 Mo.
pub fn decode_png_icon(bytes: &[u8]) -> Option<DecodedIcon> {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    let buf_size = reader.output_buffer_size()?;
    if buf_size > 16 * 1024 * 1024 {
        return None;
    }

    let color_type = info.color_type;
    let bit_depth = info.bit_depth;
    if bit_depth != png::BitDepth::Eight {
        return None;
    }

    let mut raw = vec![0u8; buf_size];
    let frame = reader.next_frame(&mut raw).ok()?;
    let w = frame.width;
    let h = frame.height;
    let data = &raw[..frame.buffer_size()];

    let mut pixels = Vec::with_capacity((w * h) as usize);
    match color_type {
        png::ColorType::Rgba => {
            for px in data.chunks_exact(4) {
                pixels.push(
                    ((px[3] as u32) << 24)
                        | ((px[0] as u32) << 16)
                        | ((px[1] as u32) << 8)
                        | (px[2] as u32),
                );
            }
        }
        png::ColorType::Rgb => {
            for px in data.chunks_exact(3) {
                pixels.push(
                    0xFF00_0000 | ((px[0] as u32) << 16) | ((px[1] as u32) << 8) | (px[2] as u32),
                );
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for px in data.chunks_exact(2) {
                let g = px[0] as u32;
                pixels.push(((px[1] as u32) << 24) | (g << 16) | (g << 8) | g);
            }
        }
        png::ColorType::Grayscale => {
            for &g in data {
                let g = g as u32;
                pixels.push(0xFF00_0000 | (g << 16) | (g << 8) | g);
            }
        }
        png::ColorType::Indexed => {
            let palette = reader.info().palette.as_deref()?;
            let trns = reader.info().trns.as_deref();
            for &idx in data {
                let i = idx as usize;
                let base = i * 3;
                if base + 2 >= palette.len() {
                    pixels.push(0);
                } else {
                    let a = trns.and_then(|t| t.get(i).copied()).unwrap_or(255) as u32;
                    pixels.push(
                        (a << 24)
                            | ((palette[base] as u32) << 16)
                            | ((palette[base + 1] as u32) << 8)
                            | (palette[base + 2] as u32),
                    );
                }
            }
        }
    }
    drop(raw);

    // Si l'image dépasse 512 px, réduction immédiate (nearest/box) pour limiter la RAM à <= 1 Mo
    const MAX_DIM: u32 = 512;
    if w > MAX_DIM || h > MAX_DIM {
        let scale = (MAX_DIM as f32 / w as f32).min(MAX_DIM as f32 / h as f32);
        let nw = ((w as f32 * scale).round() as u32).max(1);
        let nh = ((h as f32 * scale).round() as u32).max(1);
        let mut small = Vec::with_capacity((nw * nh) as usize);
        for ny in 0..nh {
            let sy = ((ny as u64 * h as u64) / nh as u64) as usize;
            for nx in 0..nw {
                let sx = ((nx as u64 * w as u64) / nw as u64) as usize;
                small.push(pixels[sy * w as usize + sx]);
            }
        }
        return Some(DecodedIcon {
            width: nw,
            height: nh,
            pixels: small.into_boxed_slice(),
        });
    }

    Some(DecodedIcon {
        width: w,
        height: h,
        pixels: pixels.into_boxed_slice(),
    })
}
