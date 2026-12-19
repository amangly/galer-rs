use galer_drawings::{ChartPoint, DrawingKind, DrawingObject};
use galer_indicators::IndicatorPlot;
use galer_liquidity::ConsolidatedDepth;
use galer_series::BarSeries;
use galer_theme::{Rgba8, ThemePalette, palette_for};
use galer_types::{Bar, ColorScheme, GalerError, GalerResult, PriceStyle};
use std::io::BufWriter;
use std::path::Path;

const FIB_RETRACEMENT_LEVELS: &[(f64, u32)] = &[
    (0.0, 0x787B86),
    (0.236, 0xF23645),
    (0.382, 0xFF9800),
    (0.5, 0x4CAF50),
    (0.618, 0x089981),
    (0.786, 0x2962FF),
    (1.0, 0x787B86),
];

const FIB_EXTENSION_LEVELS: &[(f64, u32)] = &[
    (0.0, 0x787B86),
    (0.236, 0xF23645),
    (0.382, 0xFF9800),
    (0.5, 0x4CAF50),
    (0.618, 0x089981),
    (0.786, 0x2962FF),
    (1.0, 0x787B86),
    (1.272, 0x9C27B0),
    (1.618, 0xE91E63),
];

/// Input scene description shared between the CPU oracle and `wgpu` GPU renderer.
#[derive(Debug, Clone)]
pub struct ChartScene<'a> {
    pub width: u32,
    pub height: u32,
    pub scheme: ColorScheme,
    pub style: PriceStyle,
    pub visible_bars: usize,
    pub series: &'a BarSeries,
    pub indicators: &'a [IndicatorPlot],
    pub drawings: &'a [&'a DrawingObject],
    pub depth: Option<&'a ConsolidatedDepth>,
    pub show_depth_overlay: bool,
}

/// Deterministic RGBA8 software framebuffer produced by the CPU oracle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl CpuFrame {
    pub fn new(width: u32, height: u32, fill: Rgba8) -> GalerResult<Self> {
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| GalerError::Overflow("framebuffer size overflow".to_owned()))?;
        if width == 0 || height == 0 || width > 8192 || height > 8192 {
            return Err(GalerError::InvalidInput(format!(
                "invalid render dimensions {width}x{height}"
            )));
        }
        let mut pixels = vec![0_u8; pixel_count];
        for chunk in pixels.as_chunks_mut::<4>().0 {
            let [r, g, b, a] = chunk;
            *r = fill.r;
            *g = fill.g;
            *b = fill.b;
            *a = fill.a;
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    pub fn blend_pixel(&mut self, x: i32, y: i32, color: Rgba8) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let Some(dst) = self.pixels.get_mut(idx..idx.saturating_add(4)) else {
            return;
        };
        if let [dr, dg, db, da] = dst {
            if color.a == 255 {
                *dr = color.r;
                *dg = color.g;
                *db = color.b;
                *da = 255;
            } else {
                let alpha = u16::from(color.a);
                let inv = 255_u16.saturating_sub(alpha);
                *dr = ((u16::from(color.r) * alpha + u16::from(*dr) * inv) / 255) as u8;
                *dg = ((u16::from(color.g) * alpha + u16::from(*dg) * inv) / 255) as u8;
                *db = ((u16::from(color.b) * alpha + u16::from(*db) * inv) / 255) as u8;
                *da = 255;
            }
        }
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgba8) {
        if w <= 0 || h <= 0 {
            return;
        }
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = x.saturating_add(w).min(self.width as i32);
        let y1 = y.saturating_add(h).min(self.height as i32);
        for py in y0..y1 {
            for px in x0..x1 {
                self.blend_pixel(px, py, color);
            }
        }
    }

    pub fn stroke_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgba8) {
        self.fill_rect(x, y, w, 1, color);
        self.fill_rect(x, y.saturating_add(h).saturating_sub(1), w, 1, color);
        self.fill_rect(x, y, 1, h, color);
        self.fill_rect(x.saturating_add(w).saturating_sub(1), y, 1, h, color);
    }

    pub fn draw_line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: Rgba8) {
        let mut x = x0;
        let mut y = y0;
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let mut guard = 0_u32;
        while guard < 32_768 {
            guard = guard.saturating_add(1);
            self.blend_pixel(x, y, color);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = err.saturating_mul(2);
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    /// FNV-1a 64-bit deterministic digest for golden-master oracle regression checks.
    pub fn fnv1a_checksum(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        for &b in &self.pixels {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    /// Encodes the RGBA8 frame as a PNG file.
    pub fn write_png(&self, path: impl AsRef<Path>) -> GalerResult<()> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| GalerError::Render(format!("create snapshot dir failed: {e}")))?;
        }
        let file = std::fs::File::create(path)
            .map_err(|e| GalerError::Render(format!("create png failed: {e}")))?;
        let writer = BufWriter::new(file);
        let mut encoder = png::Encoder::new(writer, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut png_writer = encoder
            .write_header()
            .map_err(|e| GalerError::Render(format!("png header failed: {e}")))?;
        png_writer
            .write_image_data(&self.pixels)
            .map_err(|e| GalerError::Render(format!("png data write failed: {e}")))?;
        Ok(())
    }

    /// Computes maximum per-channel error and mean absolute pixel difference against another frame.
    pub fn diff_metrics(&self, other: &Self) -> GalerResult<(u8, f64)> {
        if self.width != other.width || self.height != other.height {
            return Err(GalerError::Render("frame dimension mismatch".to_owned()));
        }
        let mut max_diff = 0_u8;
        let mut sum = 0_u64;
        for (&a, &b) in self.pixels.iter().zip(other.pixels.iter()) {
            let d = a.abs_diff(b);
            if d > max_diff {
                max_diff = d;
            }
            sum = sum.saturating_add(u64::from(d));
        }
        let mean = if self.pixels.is_empty() {
            0.0
        } else {
            (sum as f64) / (self.pixels.len() as f64)
        };
        Ok((max_diff, mean))
    }
}

#[derive(Debug, Clone, Copy)]
struct CpuProj {
    pad_left: i32,
    pad_top: i32,
    plot_w: i32,
    plot_h: i32,
    price_h: i32,
    step_x: f64,
    min_p: f64,
    max_p: f64,
    tf_ms: i64,
}

impl CpuProj {
    fn bar_center_x(&self, idx: usize) -> i32 {
        self.pad_left + (((idx as f64) + 0.5) * self.step_x).round() as i32
    }

    fn price_to_y(&self, p: f64) -> i32 {
        let span = (self.max_p - self.min_p).max(1e-9);
        let norm = (p - self.min_p) / span;
        self.pad_top + ((1.0 - norm) * (self.price_h as f64)).round() as i32
    }

    fn price_to_y_clamped(&self, p: f64) -> i32 {
        self.price_to_y(p)
            .clamp(self.pad_top, self.pad_top + self.price_h)
    }

    fn time_to_x(&self, bars: &[Bar], time_ms: i64) -> i32 {
        let (Some(first), Some(last)) = (bars.first(), bars.last()) else {
            return self.pad_left + self.plot_w / 2;
        };
        if bars.len() == 1 || time_ms <= first.time_ms {
            let dt = ((time_ms - first.time_ms) as f64) / (self.tf_ms as f64);
            return self.pad_left + ((0.5 + dt) * self.step_x).round() as i32;
        }
        if time_ms >= last.time_ms {
            let dt = ((time_ms - last.time_ms) as f64) / (self.tf_ms as f64);
            let idx = bars.len().saturating_sub(1) as f64;
            return self.pad_left + ((idx + 0.5 + dt) * self.step_x).round() as i32;
        }
        match bars.binary_search_by_key(&time_ms, |b| b.time_ms) {
            Ok(idx) => self.bar_center_x(idx),
            Err(idx) => {
                let prev = idx.saturating_sub(1);
                let (Some(b0), Some(b1)) = (bars.get(prev), bars.get(idx)) else {
                    return self.bar_center_x(prev);
                };
                let span_ms = (b1.time_ms - b0.time_ms).max(1) as f64;
                let frac = ((time_ms - b0.time_ms) as f64 / span_ms).clamp(0.0, 1.0);
                self.pad_left + (((prev as f64) + 0.5 + frac) * self.step_x).round() as i32
            }
        }
    }

    fn project_point(&self, bars: &[Bar], pt: ChartPoint) -> (i32, i32) {
        (self.time_to_x(bars, pt.time_ms), self.price_to_y(pt.price))
    }

    fn plot_right(&self) -> i32 {
        self.pad_left + self.plot_w
    }

    fn plot_bottom(&self) -> i32 {
        self.pad_top + self.plot_h
    }
}

fn clip_cpu_line(
    proj: &CpuProj,
    a: (i32, i32),
    b: (i32, i32),
    t_range: (f64, f64),
) -> Option<((i32, i32), (i32, i32))> {
    let ax = f64::from(a.0);
    let ay = f64::from(a.1);
    let dx = f64::from(b.0 - a.0);
    let dy = f64::from(b.1 - a.1);
    let (mut t0, mut t1) = t_range;
    let checks = [
        (-dx, ax - f64::from(proj.pad_left)),
        (dx, f64::from(proj.plot_right().saturating_sub(1)) - ax),
        (-dy, ay - f64::from(proj.pad_top)),
        (dy, f64::from(proj.plot_bottom().saturating_sub(1)) - ay),
    ];
    for (p, q) in checks {
        if p.abs() < 1e-6 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                if t > t1 {
                    return None;
                }
                if t > t0 {
                    t0 = t;
                }
            } else {
                if t < t0 {
                    return None;
                }
                if t < t1 {
                    t1 = t;
                }
            }
        }
    }
    Some((
        ((ax + t0 * dx).round() as i32, (ay + t0 * dy).round() as i32),
        ((ax + t1 * dx).round() as i32, (ay + t1 * dy).round() as i32),
    ))
}

fn render_cpu_baseline(frame: &mut CpuFrame, proj: &CpuProj, bars: &[Bar], pal: ThemePalette) {
    let Some(first) = bars.first() else {
        return;
    };
    let base_p = first.close;
    let base_y = proj.price_to_y_clamped(base_p);
    let mid_col = Rgba8::rgba(pal.fg_muted.r, pal.fg_muted.g, pal.fg_muted.b, 120);
    for x in (proj.pad_left..proj.plot_right()).step_by(8) {
        frame.fill_rect(x, base_y, 4, 1, mid_col);
    }

    let up_fill = Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 44);
    let dn_fill = Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 44);

    let fill_seg = |f: &mut CpuFrame, x0: i32, y0: i32, x1: i32, y1: i32, up: bool| {
        let fill_col = if up { up_fill } else { dn_fill };
        let line_col = if up { pal.up } else { pal.down };
        let span_x = (x1 - x0).max(1);
        for dx in 0..span_x {
            let t = f64::from(dx) / f64::from(span_x);
            let y = (f64::from(y0) + t * f64::from(y1 - y0)).round() as i32;
            let top = y.min(base_y);
            let h = (y - base_y).abs();
            f.fill_rect(x0 + dx, top, 1, h, fill_col);
        }
        f.draw_line(x0, y0, x1, y1, line_col);
    };

    for i in 1..bars.len() {
        let (Some(prev), Some(curr)) = (bars.get(i.saturating_sub(1)), bars.get(i)) else {
            continue;
        };
        let x0 = proj.bar_center_x(i.saturating_sub(1));
        let y0 = proj.price_to_y_clamped(prev.close);
        let x1 = proj.bar_center_x(i);
        let y1 = proj.price_to_y_clamped(curr.close);
        let d0 = prev.close - base_p;
        let d1 = curr.close - base_p;

        if (d0 >= 0.0 && d1 >= 0.0) || (d0 < 0.0 && d1 < 0.0) {
            fill_seg(frame, x0, y0, x1, y1, d0 >= 0.0);
        } else {
            let denom = curr.close - prev.close;
            let t = if denom.abs() > 1e-12 {
                ((base_p - prev.close) / denom).clamp(0.0, 1.0)
            } else {
                0.5
            };
            let xm = x0 + (t * f64::from(x1 - x0)).round() as i32;
            fill_seg(frame, x0, y0, xm, base_y, d0 >= 0.0);
            fill_seg(frame, xm, base_y, x1, y1, d1 >= 0.0);
        }
    }
}

fn render_cpu_footprint(
    frame: &mut CpuFrame,
    proj: &CpuProj,
    bars: &[Bar],
    pal: ThemePalette,
    max_vol: f64,
    body_w: i32,
) {
    let half_body = (body_w - 1) / 2;
    let max_micro_w = (proj.step_x * 0.44).max(2.0);
    for (i, bar) in bars.iter().enumerate() {
        let cx = proj.bar_center_x(i);
        let y_hi = proj.price_to_y_clamped(bar.high);
        let y_lo = proj.price_to_y_clamped(bar.low);
        let y_op = proj.price_to_y_clamped(bar.open);
        let y_cl = proj.price_to_y_clamped(bar.close);
        let top = y_op.min(y_cl);
        let bot = y_op.max(y_cl);
        let range_h = (y_lo - y_hi).max(2);
        let col = if bar.is_bullish() { pal.up } else { pal.down };

        frame.fill_rect(cx, y_hi, 1, range_h, Rgba8::rgba(col.r, col.g, col.b, 170));

        let rows = ((range_h / 4).clamp(3, 9)) as usize;
        let row_h = (range_h / (rows as i32)).max(1);
        let vol_scale = ((bar.volume / max_vol).clamp(0.15, 1.0)).sqrt();
        let price_range = (bar.high - bar.low).max(1e-9);
        let close_bias = ((bar.close - bar.open) / price_range).clamp(-1.0, 1.0);

        for r in 0..rows {
            let frac = (r as f64 + 0.5) / (rows as f64);
            let wave = (((i.wrapping_mul(19).wrapping_add(r.wrapping_mul(37))) % 100) as f64) / 100.0;
            let buy_s = ((0.35 + 0.45 * (1.0 - frac) + 0.25 * close_bias.max(0.0) + 0.25 * wave)
                * vol_scale)
                .clamp(0.12, 1.0);
            let sell_s = ((0.35
                + 0.45 * frac
                + 0.25 * (-close_bias).max(0.0)
                + 0.25 * (1.0 - wave))
                * vol_scale)
                .clamp(0.12, 1.0);
            let ry = y_hi + (r as i32) * row_h;
            let bh = (row_h - 1).clamp(1, 3);
            let buy_w = (buy_s * max_micro_w).round().max(1.0) as i32;
            let sell_w = (sell_s * max_micro_w).round().max(1.0) as i32;
            frame.fill_rect(
                cx + 1,
                ry,
                buy_w,
                bh,
                Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 185),
            );
            frame.fill_rect(
                cx - sell_w,
                ry,
                sell_w,
                bh,
                Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 185),
            );
        }

        frame.stroke_rect(cx - half_body, top, body_w.max(3), (bot - top).max(1), col);
    }
}

fn render_cpu_tpo(frame: &mut CpuFrame, proj: &CpuProj, bars: &[Bar], pal: ThemePalette) {
    let n = bars.len();
    if n == 0 {
        return;
    }
    let cluster_size = (n / 6).clamp(4, 24);
    let bins = 16_usize;
    let div_col = Rgba8::rgba(pal.border_strong.r, pal.border_strong.g, pal.border_strong.b, 95);

    let mut start = 0_usize;
    while start < n {
        let end = (start + cluster_size).min(n);
        let Some(slice) = bars.get(start..end) else {
            break;
        };
        let Some((c_low, c_high)) = BarSeries::price_bounds(slice) else {
            start = end;
            continue;
        };
        let c_span = (c_high - c_low).max(1e-6);
        let mut counts = vec![0_u32; bins];
        for bar in slice {
            for (b_idx, slot) in counts.iter_mut().enumerate() {
                let lo = c_low + ((b_idx as f64) / (bins as f64)) * c_span;
                let hi = c_low + (((b_idx + 1) as f64) / (bins as f64)) * c_span;
                if bar.high >= lo && bar.low <= hi {
                    *slot = slot.saturating_add(1);
                }
            }
        }
        let max_cnt = counts.iter().copied().max().unwrap_or(1).max(1);
        let poc_idx = counts
            .iter()
            .enumerate()
            .max_by_key(|&(_, &c)| c)
            .map_or(0, |(idx, _)| idx);

        let cluster_x = proj.pad_left + ((start as f64) * proj.step_x).round() as i32;
        let cluster_w = (((end - start) as f64) * proj.step_x).round().max(4.0) as i32;
        frame.fill_rect(cluster_x, proj.pad_top, 1, proj.price_h, div_col);

        let stride = (((cluster_w - 3) as f64) / (max_cnt as f64)).clamp(2.0, 6.0) as i32;
        let cell_w = (stride - 1).max(1);

        for (b_idx, &cnt) in counts.iter().enumerate() {
            if cnt == 0 {
                continue;
            }
            let p_lo = c_low + ((b_idx as f64) / (bins as f64)) * c_span;
            let p_hi = c_low + (((b_idx + 1) as f64) / (bins as f64)) * c_span;
            let y0 = proj.price_to_y_clamped(p_hi);
            let y1 = proj.price_to_y_clamped(p_lo);
            let top = y0.min(y1);
            let h = ((y0 - y1).abs() - 1).max(2);
            let col = if b_idx == poc_idx {
                Rgba8::rgba(pal.flare_warm.r, pal.flare_warm.g, pal.flare_warm.b, 235)
            } else if cnt.saturating_mul(2) >= max_cnt {
                Rgba8::rgba(pal.accent_bright.r, pal.accent_bright.g, pal.accent_bright.b, 180)
            } else {
                Rgba8::rgba(pal.accent.r, pal.accent.g, pal.accent.b, 115)
            };
            for k in 0..cnt {
                let tx = cluster_x + 2 + (k as i32) * stride;
                if tx + cell_w <= cluster_x + cluster_w {
                    frame.fill_rect(tx, top, cell_w, h, col);
                }
            }
        }
        start = end;
    }
}

fn render_cpu_drawing(
    frame: &mut CpuFrame,
    proj: &CpuProj,
    bars: &[Bar],
    pal: ThemePalette,
    drw: &DrawingObject,
) {
    let Some(&p0) = drw.points.first() else {
        return;
    };
    let col = Rgba8::from_hex(drw.color_hex);
    let fill = Rgba8::rgba(col.r, col.g, col.b, 38);
    let a = proj.project_point(bars, p0);
    let b_opt = drw.points.get(1).map(|&p| proj.project_point(bars, p));

    match drw.kind {
        DrawingKind::HorizontalLine => {
            if a.1 >= proj.pad_top && a.1 < proj.plot_bottom() {
                frame.fill_rect(proj.pad_left, a.1, proj.plot_w, 1, col);
            }
        }
        DrawingKind::HorizontalRay => {
            if a.1 >= proj.pad_top && a.1 < proj.plot_bottom() {
                let sx = a.0.clamp(proj.pad_left, proj.plot_right());
                frame.fill_rect(sx, a.1, proj.plot_right() - sx, 1, col);
            }
        }
        DrawingKind::VerticalLine => {
            if a.0 >= proj.pad_left && a.0 < proj.plot_right() {
                frame.fill_rect(a.0, proj.pad_top, 1, proj.plot_h, col);
            }
        }
        DrawingKind::CrossLine => {
            if a.1 >= proj.pad_top && a.1 < proj.plot_bottom() {
                frame.fill_rect(proj.pad_left, a.1, proj.plot_w, 1, col);
            }
            if a.0 >= proj.pad_left && a.0 < proj.plot_right() {
                frame.fill_rect(a.0, proj.pad_top, 1, proj.plot_h, col);
            }
        }
        DrawingKind::Trendline | DrawingKind::Arrow => {
            if let Some(b) = b_opt
                && let Some((ca, cb)) = clip_cpu_line(proj, a, b, (0.0, 1.0))
            {
                frame.draw_line(ca.0, ca.1, cb.0, cb.1, col);
                if drw.kind == DrawingKind::Arrow {
                    frame.fill_rect(cb.0 - 2, cb.1 - 2, 5, 5, col);
                }
            }
        }
        DrawingKind::Ray => {
            if let Some(b) = b_opt
                && let Some((ca, cb)) = clip_cpu_line(proj, a, b, (0.0, 1e4))
            {
                frame.draw_line(ca.0, ca.1, cb.0, cb.1, col);
            }
        }
        DrawingKind::ExtendedLine => {
            if let Some(b) = b_opt
                && let Some((ca, cb)) = clip_cpu_line(proj, a, b, (-1e4, 1e4))
            {
                frame.draw_line(ca.0, ca.1, cb.0, cb.1, col);
            }
        }
        DrawingKind::ParallelChannel => {
            if let Some(b) = b_opt {
                let dy = drw
                    .points
                    .get(2)
                    .map_or((proj.price_h * 7) / 100, |&p2| {
                        let c = proj.project_point(bars, p2);
                        c.1 - a.1
                    });
                let a2 = (a.0, a.1 + dy);
                let b2 = (b.0, b.1 + dy);
                if let Some((ca, cb)) = clip_cpu_line(proj, a, b, (0.0, 1.0)) {
                    frame.draw_line(ca.0, ca.1, cb.0, cb.1, col);
                }
                if let Some((ca2, cb2)) = clip_cpu_line(proj, a2, b2, (0.0, 1.0)) {
                    frame.draw_line(ca2.0, ca2.1, cb2.0, cb2.1, col);
                }
                let x0 = a.0.min(b.0).clamp(proj.pad_left, proj.plot_right());
                let x1 = a.0.max(b.0).clamp(proj.pad_left, proj.plot_right());
                let y0 = a.1.min(b.1).min(a2.1).min(b2.1).clamp(proj.pad_top, proj.plot_bottom());
                let y1 = a.1.max(b.1).max(a2.1).max(b2.1).clamp(proj.pad_top, proj.plot_bottom());
                frame.fill_rect(x0, y0, (x1 - x0).max(1), (y1 - y0).max(1), Rgba8::rgba(col.r, col.g, col.b, 24));
            }
        }
        DrawingKind::Rectangle
        | DrawingKind::FairValueGap
        | DrawingKind::OrderBlock
        | DrawingKind::DatePriceRange => {
            let b = b_opt.unwrap_or((a.0 + proj.plot_w / 6, a.1 + proj.price_h / 8));
            let x0 = a.0.min(b.0).clamp(proj.pad_left, proj.plot_right());
            let x1 = a.0.max(b.0).clamp(proj.pad_left, proj.plot_right());
            let y0 = a.1.min(b.1).clamp(proj.pad_top, proj.plot_bottom());
            let y1 = a.1.max(b.1).clamp(proj.pad_top, proj.plot_bottom());
            let w = (x1 - x0).max(2);
            let h = (y1 - y0).max(2);
            frame.fill_rect(x0, y0, w, h, fill);
            frame.stroke_rect(x0, y0, w, h, col);
            if drw.kind == DrawingKind::FairValueGap {
                let mid_y = (y0 + y1) / 2;
                for x in (x0..x0 + w).step_by(6) {
                    frame.fill_rect(x, mid_y, 3, 1, col);
                }
            } else if drw.kind == DrawingKind::OrderBlock {
                frame.fill_rect(x0, y0, 3.min(w), h, col);
            } else if drw.kind == DrawingKind::DatePriceRange {
                frame.draw_line(x0, (y0 + y1) / 2, x0 + w, (y0 + y1) / 2, col);
                frame.draw_line((x0 + x1) / 2, y0, (x0 + x1) / 2, y0 + h, col);
            }
        }
        DrawingKind::FibRetracement | DrawingKind::FibExtension => {
            if let Some(&p1) = drw.points.get(1) {
                let b = proj.project_point(bars, p1);
                let raw_x0 = a.0.min(b.0);
                let mut raw_x1 = a.0.max(b.0);
                if raw_x1 - raw_x0 < 4 {
                    raw_x1 = (raw_x0 + proj.plot_w / 4).min(proj.plot_right());
                }
                let x0 = raw_x0.clamp(proj.pad_left, proj.plot_right());
                let x1 = raw_x1.clamp(proj.pad_left, proj.plot_right());
                let w = (x1 - x0).max(1);
                let levels = if drw.kind == DrawingKind::FibExtension {
                    FIB_EXTENSION_LEVELS
                } else {
                    FIB_RETRACEMENT_LEVELS
                };
                let mut prev_y: Option<i32> = None;
                for &(lvl, hex) in levels {
                    let price = p0.price + (p1.price - p0.price) * lvl;
                    let y = proj.price_to_y(price);
                    let lc = Rgba8::from_hex(hex);
                    if let Some(py) = prev_y {
                        let bt = py.min(y).clamp(proj.pad_top, proj.plot_bottom());
                        let bb = py.max(y).clamp(proj.pad_top, proj.plot_bottom());
                        frame.fill_rect(x0, bt, w, (bb - bt).max(0), Rgba8::rgba(lc.r, lc.g, lc.b, 24));
                    }
                    if y >= proj.pad_top && y < proj.plot_bottom() {
                        frame.fill_rect(x0, y, w, 1, lc);
                    }
                    prev_y = Some(y);
                }
            }
        }
        DrawingKind::LongPosition | DrawingKind::ShortPosition => {
            let is_long = drw.kind == DrawingKind::LongPosition;
            let target_diff = match drw.points.get(1) {
                Some(&p1) if (p1.price - p0.price).abs() > 1e-9 => (p1.price - p0.price).abs(),
                _ => (p0.price.abs() * 0.02).max((proj.max_p - proj.min_p) * 0.08),
            };
            let (tp_p, sl_p) = if is_long {
                (p0.price + target_diff, p0.price - target_diff * 0.5)
            } else {
                (p0.price - target_diff, p0.price + target_diff * 0.5)
            };
            let y_entry = proj.price_to_y(p0.price);
            let y_tp = proj.price_to_y(tp_p);
            let y_sl = proj.price_to_y(sl_p);
            let min_w = (proj.plot_w / 10).max(24);
            let (x0_raw, mut x1_raw) = match b_opt {
                Some(b) => (a.0.min(b.0), a.0.max(b.0)),
                None => (a.0, a.0 + min_w),
            };
            if x1_raw - x0_raw < min_w {
                x1_raw = x0_raw + min_w;
            }
            let x0 = x0_raw.clamp(proj.pad_left, proj.plot_right());
            let x1 = x1_raw.clamp(proj.pad_left, proj.plot_right());
            let w = (x1 - x0).max(1);
            let tp_t = y_entry.min(y_tp).clamp(proj.pad_top, proj.plot_bottom());
            let tp_b = y_entry.max(y_tp).clamp(proj.pad_top, proj.plot_bottom());
            frame.fill_rect(x0, tp_t, w, (tp_b - tp_t).max(1), Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 48));
            frame.stroke_rect(x0, tp_t, w, (tp_b - tp_t).max(1), pal.up);

            let sl_t = y_entry.min(y_sl).clamp(proj.pad_top, proj.plot_bottom());
            let sl_b = y_entry.max(y_sl).clamp(proj.pad_top, proj.plot_bottom());
            frame.fill_rect(x0, sl_t, w, (sl_b - sl_t).max(1), Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 48));
            frame.stroke_rect(x0, sl_t, w, (sl_b - sl_t).max(1), pal.down);

            if y_entry >= proj.pad_top && y_entry < proj.plot_bottom() {
                frame.fill_rect(x0, y_entry, w, 1, pal.fg_bright);
            }
        }
        DrawingKind::Ellipse => {
            let b = b_opt.unwrap_or((a.0 + proj.plot_w / 8, a.1 + proj.price_h / 8));
            let cx = f64::from(a.0 + b.0) * 0.5;
            let cy = f64::from(a.1 + b.1) * 0.5;
            let rx = (f64::from((b.0 - a.0).abs()) * 0.5).max(2.0);
            let ry = (f64::from((b.1 - a.1).abs()) * 0.5).max(2.0);
            let segs = 28_usize;
            let mut prev: Option<(i32, i32)> = None;
            for i in 0..=segs {
                let th = (i as f64 / segs as f64) * std::f64::consts::TAU;
                let px = ((cx + rx * th.cos()).round() as i32).clamp(proj.pad_left, proj.plot_right().saturating_sub(1));
                let py = ((cy + ry * th.sin()).round() as i32).clamp(proj.pad_top, proj.plot_bottom().saturating_sub(1));
                if let Some((ox, oy)) = prev {
                    frame.draw_line(ox, oy, px, py, col);
                }
                prev = Some((px, py));
            }
        }
        DrawingKind::Triangle => {
            let b = b_opt.unwrap_or((a.0 + proj.plot_w / 8, a.1 + proj.price_h / 8));
            let (v0, v1, v2) = match drw.points.get(2) {
                Some(&p2) => (a, b, proj.project_point(bars, p2)),
                None => (((a.0 + b.0) / 2, a.1), (a.0, b.1), (b.0, b.1)),
            };
            for (u, v) in [(v0, v1), (v1, v2), (v2, v0)] {
                if let Some((cu, cv)) = clip_cpu_line(proj, u, v, (0.0, 1.0)) {
                    frame.draw_line(cu.0, cu.1, cv.0, cv.1, col);
                }
            }
        }
        DrawingKind::Brush | DrawingKind::XabcdPattern => {
            let pts: Vec<(i32, i32)> = if drw.kind == DrawingKind::XabcdPattern && drw.points.len() == 2 {
                if let Some(b) = b_opt {
                    let dx = f64::from(b.0 - a.0);
                    let dy = f64::from(b.1 - a.1);
                    vec![
                        a,
                        (a.0 + (dx * 0.25).round() as i32, b.1),
                        (a.0 + (dx * 0.50).round() as i32, a.1 + (dy * 0.382).round() as i32),
                        (a.0 + (dx * 0.75).round() as i32, a.1 + (dy * 0.886).round() as i32),
                        (b.0, a.1 + (dy * 0.236).round() as i32),
                    ]
                } else {
                    vec![a]
                }
            } else {
                drw.points
                    .iter()
                    .map(|&pt| proj.project_point(bars, pt))
                    .collect()
            };
            for w in pts.windows(2) {
                if let (Some(&u), Some(&v)) = (w.first(), w.get(1))
                    && let Some((cu, cv)) = clip_cpu_line(proj, u, v, (0.0, 1.0))
                {
                    frame.draw_line(cu.0, cu.1, cv.0, cv.1, col);
                }
            }
        }
        DrawingKind::AnchoredVwap => {
            let mut start_idx = 0_usize;
            let mut best_dt = i64::MAX;
            for (i, bar) in bars.iter().enumerate() {
                let dt = bar.time_ms.abs_diff(p0.time_ms).min(i64::MAX as u64) as i64;
                if dt < best_dt {
                    best_dt = dt;
                    start_idx = i;
                }
            }
            let mut cum_pv = 0.0_f64;
            let mut cum_v = 0.0_f64;
            let mut prev_pt: Option<(i32, i32)> = None;
            for (i, bar) in bars.iter().enumerate().skip(start_idx) {
                let tp = (bar.high + bar.low + bar.close) / 3.0;
                let vol = bar.volume.max(1e-9);
                cum_pv += tp * vol;
                cum_v += vol;
                let pt = (proj.bar_center_x(i), proj.price_to_y_clamped(cum_pv / cum_v));
                if let Some((ox, oy)) = prev_pt {
                    frame.draw_line(ox, oy, pt.0, pt.1, col);
                }
                prev_pt = Some(pt);
            }
        }
        DrawingKind::TextNote | DrawingKind::Callout | DrawingKind::PriceLabel | DrawingKind::Flag => {
            let x = a.0.clamp(proj.pad_left, proj.plot_right().saturating_sub(14));
            let y = a.1.clamp(proj.pad_top, proj.plot_bottom().saturating_sub(12));
            if drw.kind == DrawingKind::Callout
                && let Some(b) = b_opt
                && let Some((ca, cb)) = clip_cpu_line(proj, a, b, (0.0, 1.0))
            {
                frame.draw_line(ca.0, ca.1, cb.0, cb.1, col);
            }
            frame.fill_rect(x - 4, y - 4, 10, 8, fill);
            frame.stroke_rect(x - 4, y - 4, 10, 8, col);
        }
    }
}

/// Deterministic CPU chart oracle supporting all 12 price styles, overlays, volume, multi-point drawings & depth.
pub fn render_chart_cpu(scene: &ChartScene<'_>) -> GalerResult<CpuFrame> {
    let pal: ThemePalette = palette_for(scene.scheme);
    let mut frame = CpuFrame::new(scene.width, scene.height, pal.bg)?;

    let pad_left = 12_i32;
    let pad_top = 34_i32;
    let pad_right = 76_i32;
    let pad_bottom = 28_i32;

    let plot_w = (scene.width as i32)
        .saturating_sub(pad_left + pad_right)
        .max(16);
    let plot_h = (scene.height as i32)
        .saturating_sub(pad_top + pad_bottom)
        .max(16);
    let vol_h = (plot_h / 5).max(18);
    let price_h = plot_h.saturating_sub(vol_h + 6).max(16);

    // Header chrome strip + axis chrome
    frame.fill_rect(0, 0, scene.width as i32, pad_top.saturating_sub(2), pal.surface);
    frame.fill_rect(0, pad_top.saturating_sub(2), scene.width as i32, 1, pal.chrome_line);
    frame.fill_rect(pad_left + plot_w, pad_top, pad_right, plot_h, pal.surface);
    frame.fill_rect(pad_left + plot_w, pad_top, 1, plot_h, pal.chrome_line);
    frame.fill_rect(0, pad_top + plot_h, scene.width as i32, pad_bottom, pal.surface);
    frame.fill_rect(0, pad_top + plot_h, scene.width as i32, 1, pal.chrome_line);

    // Subtle horizontal and vertical gridlines
    for i in 1..6 {
        let gy = pad_top + (price_h * i) / 6;
        frame.fill_rect(pad_left, gy, plot_w, 1, pal.grid_line);
    }
    for i in 1..8 {
        let gx = pad_left + (plot_w * i) / 8;
        frame.fill_rect(gx, pad_top, 1, plot_h, pal.grid_line);
    }

    let raw_bars: Vec<Bar> = if scene.style == PriceStyle::HeikinAshi {
        scene.series.to_heikin_ashi()
    } else {
        scene.series.iter().collect()
    };
    let visible = scene.visible_bars.clamp(10, raw_bars.len().max(10));
    let start_idx = raw_bars.len().saturating_sub(visible);
    let bars = raw_bars.get(start_idx..).unwrap_or(&raw_bars);
    if bars.is_empty() {
        return Ok(frame);
    }

    let Some((raw_min, raw_max)) = BarSeries::price_bounds(bars) else {
        return Ok(frame);
    };
    let span = (raw_max - raw_min).max(1e-6);
    let min_p = raw_min - span * 0.08;
    let max_p = raw_max + span * 0.08;
    let max_vol = bars.iter().map(|b| b.volume).fold(1.0_f64, f64::max);

    let n = bars.len();
    let bar_plot_w = ((plot_w as f64) * 0.91).max(16.0);
    let step_x = bar_plot_w / (n as f64);
    let proj = CpuProj {
        pad_left,
        pad_top,
        plot_w,
        plot_h,
        price_h,
        step_x,
        min_p,
        max_p,
        tf_ms: (i64::from(scene.series.timeframe.seconds) * 1_000).max(1),
    };

    let raw_w = if (2.5..=4.0).contains(&step_x) {
        3.0
    } else {
        let coeff = 1.0 - 0.2 * (step_x.max(4.0) - 4.0).atan() / std::f64::consts::FRAC_PI_2;
        (step_x * coeff).floor().min(step_x.floor()).max(1.0)
    };
    let mut body_w = raw_w.clamp(1.0, 19.0) as i32;
    if body_w >= 2 && body_w % 2 == 0 {
        body_w -= 1;
    }
    let half_body = (body_w - 1) / 2;

    // Optional right-edge consolidated L2 liquidity depth histogram overlay
    if scene.show_depth_overlay
        && let Some(depth) = scene.depth
    {
        let max_qty = depth
            .bids
            .iter()
            .chain(depth.asks.iter())
            .map(|l| l.quantity)
            .fold(1e-6_f64, f64::max);
        let max_bar_w = (plot_w / 7).max(20) as f64;
        let bid_col = Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 58);
        let ask_col = Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 58);
        for lvl in &depth.bids {
            if lvl.price >= min_p && lvl.price <= max_p {
                let y = proj.price_to_y_clamped(lvl.price);
                let w = ((lvl.quantity / max_qty) * max_bar_w).round() as i32;
                frame.fill_rect(pad_left + plot_w - w, y.saturating_sub(2), w, 4, bid_col);
            }
        }
        for lvl in &depth.asks {
            if lvl.price >= min_p && lvl.price <= max_p {
                let y = proj.price_to_y_clamped(lvl.price);
                let w = ((lvl.quantity / max_qty) * max_bar_w).round() as i32;
                frame.fill_rect(pad_left + plot_w - w, y.saturating_sub(2), w, 4, ask_col);
            }
        }
    }

    // Volume histogram at bottom of plot
    let vol_base_y = pad_top + plot_h;
    for (i, bar) in bars.iter().enumerate() {
        let cx = proj.bar_center_x(i);
        let vh = ((bar.volume / max_vol) * (vol_h as f64)).round() as i32;
        let vcol = if bar.is_bullish() {
            Rgba8::rgba(pal.up.r, pal.up.g, pal.up.b, 70)
        } else {
            Rgba8::rgba(pal.down.r, pal.down.g, pal.down.b, 70)
        };
        frame.fill_rect(cx - half_body, vol_base_y - vh, body_w, vh, vcol);
    }

    // All 12 PriceStyles rendered distinctly
    match scene.style {
        PriceStyle::Candles | PriceStyle::HollowCandles | PriceStyle::HeikinAshi => {
            for (i, bar) in bars.iter().enumerate() {
                let cx = proj.bar_center_x(i);
                let y_hi = proj.price_to_y_clamped(bar.high);
                let y_lo = proj.price_to_y_clamped(bar.low);
                let y_op = proj.price_to_y_clamped(bar.open);
                let y_cl = proj.price_to_y_clamped(bar.close);
                let col = if bar.is_bullish() { pal.up } else { pal.down };
                let top = y_op.min(y_cl);
                let bottom = y_op.max(y_cl);
                let h = (bottom - top).max(1);
                if top > y_hi {
                    frame.fill_rect(cx, y_hi, 1, top - y_hi, col);
                }
                if y_lo > bottom {
                    frame.fill_rect(cx, bottom + 1, 1, (y_lo - bottom).max(1), col);
                }
                if scene.style == PriceStyle::HollowCandles && bar.is_bullish() && body_w >= 3 {
                    frame.fill_rect(cx - half_body, top, body_w, h, pal.bg);
                    frame.stroke_rect(cx - half_body, top, body_w, h, col);
                } else {
                    frame.fill_rect(cx - half_body, top, body_w, h, col);
                }
            }
        }
        PriceStyle::Bars => {
            let tick = (body_w / 2).max(2);
            for (i, bar) in bars.iter().enumerate() {
                let cx = proj.bar_center_x(i);
                let col = if bar.is_bullish() { pal.up } else { pal.down };
                let y_hi = proj.price_to_y_clamped(bar.high);
                let y_lo = proj.price_to_y_clamped(bar.low);
                frame.fill_rect(cx, y_hi, 1, (y_lo - y_hi).max(1), col);
                frame.fill_rect(cx - tick, proj.price_to_y_clamped(bar.open), tick, 1, col);
                frame.fill_rect(cx, proj.price_to_y_clamped(bar.close), tick, 1, col);
            }
        }
        PriceStyle::Line | PriceStyle::LineMarkers | PriceStyle::Area => {
            let area_fill = Rgba8::rgba(pal.accent.r, pal.accent.g, pal.accent.b, 38);
            for i in 1..bars.len() {
                let (Some(prev), Some(curr)) = (bars.get(i.saturating_sub(1)), bars.get(i)) else {
                    continue;
                };
                let x0 = proj.bar_center_x(i.saturating_sub(1));
                let y0 = proj.price_to_y_clamped(prev.close);
                let x1 = proj.bar_center_x(i);
                let y1 = proj.price_to_y_clamped(curr.close);
                if scene.style == PriceStyle::Area {
                    let top = y0.min(y1);
                    frame.fill_rect(
                        x0,
                        top,
                        (x1 - x0).max(1),
                        (pad_top + price_h - top).max(0),
                        area_fill,
                    );
                }
                frame.draw_line(x0, y0, x1, y1, pal.accent);
            }
            if scene.style == PriceStyle::LineMarkers {
                for (i, bar) in bars.iter().enumerate() {
                    let cx = proj.bar_center_x(i);
                    let cy = proj.price_to_y_clamped(bar.close);
                    frame.fill_rect(cx - 2, cy - 2, 4, 4, pal.accent_bright);
                }
            }
        }
        PriceStyle::StepLine => {
            for i in 1..bars.len() {
                let (Some(prev), Some(curr)) = (bars.get(i.saturating_sub(1)), bars.get(i)) else {
                    continue;
                };
                let x0 = proj.bar_center_x(i.saturating_sub(1));
                let y0 = proj.price_to_y_clamped(prev.close);
                let x1 = proj.bar_center_x(i);
                let y1 = proj.price_to_y_clamped(curr.close);
                frame.draw_line(x0, y0, x1, y0, pal.accent);
                frame.draw_line(x1, y0, x1, y1, pal.accent);
            }
        }
        PriceStyle::Baseline => {
            render_cpu_baseline(&mut frame, &proj, bars, pal);
        }
        PriceStyle::Columns => {
            let base_y = pad_top + price_h;
            for (i, bar) in bars.iter().enumerate() {
                let cx = proj.bar_center_x(i);
                let y_cl = proj.price_to_y_clamped(bar.close);
                let col = if bar.is_bullish() { pal.up } else { pal.down };
                frame.fill_rect(cx - half_body, y_cl, body_w, (base_y - y_cl).max(1), col);
            }
        }
        PriceStyle::Footprint => {
            render_cpu_footprint(&mut frame, &proj, bars, pal, max_vol, body_w);
        }
        PriceStyle::Tpo => {
            render_cpu_tpo(&mut frame, &proj, bars, pal);
        }
    }

    // Overlay indicators (EMA, SMA, VWAP, BB, Swings)
    for plot in scene.indicators {
        if !plot.overlay {
            continue;
        }
        let col = Rgba8::from_hex(plot.color_hex);
        let vals = plot.values.get(start_idx..).unwrap_or(&plot.values);
        let mut prev_pt: Option<(i32, i32)> = None;
        for (i, v_opt) in vals.iter().enumerate() {
            if let Some(v) = *v_opt {
                let x = proj.bar_center_x(i);
                let y = proj.price_to_y_clamped(v);
                if let Some((px, py)) = prev_pt {
                    frame.draw_line(px, py, x, y, col);
                }
                prev_pt = Some((x, y));
            } else {
                prev_pt = None;
            }
        }
    }

    // Multi-point drawings (segments, rays, fibs, FVG/OB/rects, long/short positions, AVWAP, etc.)
    for drw in scene.drawings {
        render_cpu_drawing(&mut frame, &proj, bars, pal, drw);
    }

    // Last-price horizontal reference line + right-axis price pill
    if let Some(last) = bars.last() {
        let y_last = proj.price_to_y_clamped(last.close);
        let pill_col = if last.is_bullish() { pal.up } else { pal.down };
        let dash_col = Rgba8::rgba(pill_col.r, pill_col.g, pill_col.b, 140);
        for x in (pad_left..(pad_left + plot_w)).step_by(8) {
            frame.fill_rect(x, y_last, 4, 1, dash_col);
        }
        frame.fill_rect(
            pad_left + plot_w + 2,
            y_last.saturating_sub(9),
            pad_right.saturating_sub(4),
            18,
            pill_col,
        );
    }

    Ok(frame)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use galer_types::{InstrumentId, Timeframe};
    use std::collections::BTreeSet;

    fn sample_series() -> BarSeries {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut s = BarSeries::new(inst, Timeframe::M15);
        for i in 0..80_i64 {
            let p = 94_000.0 + (i as f64) * 18.0 + ((i as f64) * 0.3).sin() * 240.0;
            let open = if i % 2 == 0 { p - 25.0 } else { p + 25.0 };
            let close = if i % 2 == 0 { p + 25.0 } else { p - 25.0 };
            s.push(Bar::new(i * 900_000, open, p + 85.0, p - 85.0, close, 42.0 + (i as f64)).unwrap())
                .unwrap();
        }
        s
    }

    #[test]
    fn renders_deterministic_frame_across_runs() {
        let s = sample_series();
        let scene = ChartScene {
            width: 640,
            height: 360,
            scheme: ColorScheme::Dark,
            style: PriceStyle::Candles,
            visible_bars: 80,
            series: &s,
            indicators: &[],
            drawings: &[],
            depth: None,
            show_depth_overlay: false,
        };
        let f1 = render_chart_cpu(&scene).unwrap();
        let f2 = render_chart_cpu(&scene).unwrap();
        assert_eq!(f1.fnv1a_checksum(), f2.fnv1a_checksum());
        assert_eq!(f1.diff_metrics(&f2).unwrap(), (0, 0.0));
    }

    #[test]
    fn renders_all_twelve_price_styles_distinctly() {
        let s = sample_series();
        let mut checksums = BTreeSet::new();
        for style in PriceStyle::ALL {
            let scene = ChartScene {
                width: 480,
                height: 280,
                scheme: ColorScheme::Dark,
                style,
                visible_bars: 80,
                series: &s,
                indicators: &[],
                drawings: &[],
                depth: None,
                show_depth_overlay: false,
            };
            let frame = render_chart_cpu(&scene).unwrap();
            assert_eq!(frame.width, 480);
            assert_eq!(frame.height, 280);
            checksums.insert(frame.fnv1a_checksum());
        }
        assert_eq!(
            checksums.len(),
            PriceStyle::ALL.len(),
            "all 12 PriceStyles should render visually distinct frames"
        );
    }

    #[test]
    fn renders_multipoint_drawings_across_kinds() {
        let s = sample_series();
        let inst = s.instrument.clone();
        let b15 = s.get(15).unwrap();
        let b55 = s.get(55).unwrap();
        let objs = [
            DrawingObject {
                id: "d1".to_owned(),
                instrument: inst.clone(),
                kind: DrawingKind::Trendline,
                points: vec![
                    ChartPoint { time_ms: b15.time_ms, price: b15.low },
                    ChartPoint { time_ms: b55.time_ms, price: b55.high },
                ],
                label: None,
                color_hex: 0x38C0FD,
                locked: false,
                style: galer_drawings::DrawingStyle::default(),
            },
            DrawingObject {
                id: "d2".to_owned(),
                instrument: inst.clone(),
                kind: DrawingKind::FairValueGap,
                points: vec![
                    ChartPoint { time_ms: b15.time_ms, price: b15.high },
                    ChartPoint { time_ms: b55.time_ms, price: b15.low },
                ],
                label: None,
                color_hex: 0xFF9800,
                locked: false,
                style: galer_drawings::DrawingStyle::default(),
            },
            DrawingObject {
                id: "d3".to_owned(),
                instrument: inst.clone(),
                kind: DrawingKind::FibRetracement,
                points: vec![
                    ChartPoint { time_ms: b15.time_ms, price: b15.low },
                    ChartPoint { time_ms: b55.time_ms, price: b55.high },
                ],
                label: None,
                color_hex: 0x2962FF,
                locked: false,
                style: galer_drawings::DrawingStyle::default(),
            },
            DrawingObject {
                id: "d4".to_owned(),
                instrument: inst.clone(),
                kind: DrawingKind::LongPosition,
                points: vec![
                    ChartPoint { time_ms: b15.time_ms, price: b15.close },
                    ChartPoint { time_ms: b55.time_ms, price: b55.high },
                ],
                label: None,
                color_hex: 0x089981,
                locked: false,
                style: galer_drawings::DrawingStyle::default(),
            },
            DrawingObject {
                id: "d5".to_owned(),
                instrument: inst,
                kind: DrawingKind::AnchoredVwap,
                points: vec![ChartPoint { time_ms: b15.time_ms, price: b15.close }],
                label: None,
                color_hex: 0xA855F7,
                locked: false,
                style: galer_drawings::DrawingStyle::default(),
            },
        ];
        let refs: Vec<&DrawingObject> = objs.iter().collect();

        let base_scene = ChartScene {
            width: 480,
            height: 280,
            scheme: ColorScheme::Dark,
            style: PriceStyle::Candles,
            visible_bars: 80,
            series: &s,
            indicators: &[],
            drawings: &[],
            depth: None,
            show_depth_overlay: false,
        };
        let drw_scene = ChartScene {
            drawings: &refs,
            ..base_scene.clone()
        };

        let f_base = render_chart_cpu(&base_scene).unwrap();
        let f_drw = render_chart_cpu(&drw_scene).unwrap();
        assert_ne!(f_base.fnv1a_checksum(), f_drw.fnv1a_checksum());
        let f_drw_2 = render_chart_cpu(&drw_scene).unwrap();
        assert_eq!(f_drw.fnv1a_checksum(), f_drw_2.fnv1a_checksum());
    }
}
