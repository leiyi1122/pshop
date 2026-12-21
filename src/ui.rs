//! 界面主题与矢量图标（供工具栏 / 设置 / 托盘菜单 / 选区浮层共用的 RGBA 抗锯齿 UI 绘制）
#![allow(dead_code)]
use crate::imgutil::{self, Pt};
use crate::text;
use image::RgbaImage;

// 明亮主题（浅色）：参考 Ant Design / Fluent / Carbon 的中性灰阶 + 品牌蓝
// 底色 #ECEFF5、卡片纯白、文字一级 rgba(0,0,0,.88)≈#1D2129、二级≈#5A6474，主色 Ant 蓝 #1677FF
pub const BG: [u8; 3] = [236, 239, 245];
pub const SURFACE: [u8; 3] = [255, 255, 255];
pub const SURFACE2: [u8; 3] = [241, 244, 249];
pub const SURFACE3: [u8; 3] = [228, 233, 242];
pub const BORDER: [u8; 3] = [211, 217, 228];
pub const TEXT: [u8; 3] = [29, 33, 41];
pub const TEXT_DIM: [u8; 3] = [90, 100, 116];
pub const TEXT_MUTED: [u8; 3] = [140, 149, 166];
pub const ACCENT: [u8; 3] = [22, 119, 255];
pub const ACCENT_LIGHT: [u8; 3] = [64, 150, 255];
pub const ACCENT_CYAN: [u8; 3] = [14, 165, 233];
pub const GREEN: [u8; 3] = [22, 163, 74];
pub const GREEN_HOVER: [u8; 3] = [21, 128, 61];
pub const RED: [u8; 3] = [229, 72, 77];
/// 浅色主题下的深色描边（代替原来靠白色高光做边缘）
pub const INK: [u8; 3] = [15, 23, 42];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Icon {
    Select,
    Rect,
    Ellipse,
    Arrow,
    Pen,
    Highlighter,
    Text,
    Mosaic,
    Number,
    Spotlight,
    Magnifier,
    Undo,
    Redo,
    Copy,
    Save,
    Pin,
    Ocr,
    Clock,
    Check,
    Close,
    Width,
    Chevron,
    Shot,
    Window,
    Fullscreen,
    Scroll,
    Color,
    Ruler,
    Clip,
    Settings,
    Folder,
    Quit,
    Monitor,
    Image,
    Toggle,
}

fn arc(pts: &mut Vec<Pt>, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, steps: i32) {
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = (a0 + (a1 - a0) * t).to_radians();
        pts.push(Pt::new(cx + r * a.cos(), cy + r * a.sin()));
    }
}

/// 在 RGBA 图像上绘制一个居中矢量图标。s 为图标外框尺寸（像素）
pub fn draw_icon(img: &mut RgbaImage, icon: Icon, cx: f32, cy: f32, s: f32, rgb: [u8; 3], alpha: f32) {
    let w = (s * 0.105).clamp(1.4, 2.6);
    let u = s / 2.0; // 半边长
    let p = |x: f32, y: f32| Pt::new(cx + x * u, cy + y * u);
    let ln = |img: &mut RgbaImage, a: Pt, b: Pt, ww: f32, aa: f32| imgutil::line(img, a, b, rgb, ww, aa * alpha);
    match icon {
        Icon::Select => {
            let pts = [p(0.18, -0.62), p(0.18, 0.62), p(0.42, 0.40), p(0.62, 0.82), p(0.82, 0.72), p(0.62, 0.30), p(0.92, 0.28), p(0.18, -0.62)];
            for seg in pts.windows(2) {
                ln(img, seg[0], seg[1], w * 1.05, 0.95);
            }
        }
        Icon::Rect => {
            imgutil::stroke_round_rect(img, cx - 0.62 * u, cy - 0.52 * u, 1.24 * u, 1.04 * u, 0.26 * u, rgb, w, alpha);
        }
        Icon::Ellipse => {
            imgutil::ellipse_outline(img, cx - 0.64 * u, cy - 0.56 * u, 1.28 * u, 1.12 * u, rgb, w, alpha);
        }
        Icon::Arrow => {
            ln(img, p(-0.62, 0.62), p(0.42, -0.42), w, 1.0);
            ln(img, p(0.62, -0.62), p(0.22, -0.56), w, 1.0);
            ln(img, p(0.62, -0.62), p(0.56, -0.22), w, 1.0);
        }
        Icon::Pen => {
            ln(img, p(-0.50, 0.50), p(0.36, -0.36), w * 1.15, 1.0);
            imgutil::dot(img, p(-0.50, 0.50), w * 0.95, rgb, alpha);
            ln(img, p(-0.62, 0.66), p(-0.28, 0.66), w * 0.8, 0.6);
        }
        Icon::Highlighter => {
            ln(img, p(-0.56, 0.32), p(0.10, -0.34), w * 2.1, 0.55);
            ln(img, p(-0.30, 0.06), p(0.46, -0.70), w * 1.0, 1.0);
            imgutil::dot(img, p(0.50, -0.74), w * 0.85, rgb, alpha);
        }
        Icon::Text => {
            let mask = text::text_mask("Segoe UI", s * 1.02, "A");
            if !mask.is_empty() {
                let ox = (cx - mask.w as f32 / 2.0).round() as i32;
                let oy = (cy - mask.h as f32 / 2.0).round() as i32;
                text::blend_mask(img, ox, oy, &mask, rgb, alpha);
            }
        }
        Icon::Mosaic => {
            let c = s * 0.30;
            for (i, (ix, iy)) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)].iter().enumerate() {
                let x = cx + ix * (c * 0.55) - c / 2.0;
                let y = cy + iy * (c * 0.55) - c / 2.0;
                if i % 2 == 0 {
                    imgutil::fill_round_rect(img, x, y, c, c, c * 0.18, rgb, alpha);
                } else {
                    imgutil::stroke_round_rect(img, x, y, c, c, c * 0.18, rgb, w * 0.85, alpha);
                }
            }
        }
        Icon::Number => {
            imgutil::ellipse_outline(img, cx - 0.66 * u, cy - 0.66 * u, 1.32 * u, 1.32 * u, rgb, w, alpha);
            let mask = text::text_mask("Segoe UI", s * 0.72, "1");
            if !mask.is_empty() {
                text::blend_mask(img, (cx - mask.w as f32 / 2.0).round() as i32, (cy - mask.h as f32 / 2.0).round() as i32, &mask, rgb, alpha);
            }
        }
        Icon::Spotlight => {
            imgutil::ellipse_outline(img, cx - 0.64 * u, cy - 0.48 * u, 1.28 * u, 0.96 * u, rgb, w, alpha);
            imgutil::dot(img, Pt::new(cx, cy), s * 0.10, rgb, alpha);
        }
        Icon::Magnifier => {
            imgutil::ellipse_outline(img, cx - 0.62 * u, cy - 0.62 * u, 0.84 * u, 0.84 * u, rgb, w, alpha);
            ln(img, p(0.22, 0.22), p(0.64, 0.64), w * 1.25, 1.0);
        }
        Icon::Undo | Icon::Redo => {
            let flip = if icon == Icon::Undo { -1.0 } else { 1.0 };
            let mut pts = Vec::new();
            arc(&mut pts, cx, cy + 0.10 * u, 0.50 * u, 30.0, 300.0, 22);
            let mapped: Vec<Pt> = if flip < 0.0 { pts.iter().map(|q| Pt::new(cx - (q.x - cx), q.y)).collect() } else { pts };
            imgutil::polyline(img, &mapped, rgb, w, alpha);
            // 箭头（在开口端）
            let tip = if flip < 0.0 { mapped[0] } else { mapped[mapped.len() - 1] };
            let sxj = if flip < 0.0 { 1.0 } else { -1.0 };
            imgutil::line(img, tip, Pt::new(tip.x + sxj * 0.34 * u, tip.y - 0.04 * u), rgb, w, alpha);
            imgutil::line(img, tip, Pt::new(tip.x - sxj * 0.08 * u, tip.y - 0.32 * u), rgb, w, alpha);
        }
        Icon::Copy => {
            imgutil::stroke_round_rect(img, cx - 0.64 * u, cy - 0.30 * u, 0.84 * u, 0.86 * u, 0.16 * u, rgb, w, alpha);
            imgutil::stroke_round_rect(img, cx - 0.20 * u, cy - 0.64 * u, 0.84 * u, 0.86 * u, 0.16 * u, rgb, w, alpha);
        }
        Icon::Save => {
            ln(img, p(0.0, -0.62), p(0.0, 0.14), w, 1.0);
            ln(img, p(-0.34, -0.16), p(0.0, 0.18), w, 1.0);
            ln(img, p(0.34, -0.16), p(0.0, 0.18), w, 1.0);
            ln(img, p(-0.56, 0.44), p(-0.56, 0.62), w, 1.0);
            ln(img, p(-0.56, 0.62), p(0.56, 0.62), w, 1.0);
            ln(img, p(0.56, 0.62), p(0.56, 0.44), w, 1.0);
        }
        Icon::Pin => {
            imgutil::ellipse_outline(img, cx - 0.34 * u, cy - 0.60 * u, 0.68 * u, 0.68 * u, rgb, w, alpha);
            ln(img, p(0.0, 0.08), p(0.0, 0.64), w, 1.0);
            ln(img, p(-0.28, 0.30), p(0.28, 0.30), w, 1.0);
        }
        Icon::Ocr => {
            let b = |img: &mut RgbaImage, x0: f32, y0: f32, dx: f32, dy: f32| {
                ln(img, p(x0, y0), p(x0 + dx, y0), w, 1.0);
                ln(img, p(x0, y0), p(x0, y0 + dy), w, 1.0);
            };
            b(img, -0.60, -0.58, 0.34, 0.34);
            b(img, 0.60, -0.58, -0.34, 0.34);
            b(img, -0.60, 0.58, 0.34, -0.34);
            b(img, 0.60, 0.58, -0.34, -0.34);
            ln(img, p(-0.26, -0.16), p(0.26, -0.16), w * 0.9, 1.0);
            ln(img, p(-0.26, 0.14), p(0.12, 0.14), w * 0.9, 1.0);
        }
        Icon::Clock => {
            imgutil::ellipse_outline(img, cx - 0.64 * u, cy - 0.64 * u, 1.28 * u, 1.28 * u, rgb, w, alpha);
            ln(img, Pt::new(cx, cy - 0.36 * u), Pt::new(cx, cy + 0.04 * u), w, 1.0);
            ln(img, Pt::new(cx, cy + 0.04 * u), Pt::new(cx + 0.30 * u, cy + 0.20 * u), w, 1.0);
        }
        Icon::Check => {
            ln(img, p(-0.42, 0.02), p(-0.10, 0.34), w * 1.25, 1.0);
            ln(img, p(-0.10, 0.34), p(0.44, -0.34), w * 1.25, 1.0);
        }
        Icon::Close => {
            ln(img, p(-0.36, -0.36), p(0.36, 0.36), w * 1.2, 1.0);
            ln(img, p(0.36, -0.36), p(-0.36, 0.36), w * 1.2, 1.0);
        }
        Icon::Width => {
            ln(img, p(-0.56, -0.34), p(0.56, -0.34), w * 0.55, 0.9);
            ln(img, p(-0.56, 0.0), p(0.56, 0.0), w * 1.1, 1.0);
            ln(img, p(-0.56, 0.36), p(0.56, 0.36), w * 1.9, 1.0);
        }
        Icon::Chevron => {
            ln(img, p(-0.20, -0.34), p(0.22, 0.0), w, 1.0);
            ln(img, p(0.22, 0.0), p(-0.20, 0.34), w, 1.0);
        }
        Icon::Shot => {
            // 取景角标
            let c = 0.60;
            let d = 0.34;
            for (x, y, dx, dy) in [(-c, -c, d, d), (c, -c, -d, d), (-c, c, d, -d), (c, c, -d, -d)] {
                ln(img, p(x, y), p(x + dx, y), w, 1.0);
                ln(img, p(x, y), p(x, y + dy), w, 1.0);
            }
            imgutil::dot(img, Pt::new(cx, cy), s * 0.11, rgb, alpha);
        }
        Icon::Window => {
            imgutil::stroke_round_rect(img, cx - 0.64 * u, cy - 0.56 * u, 1.28 * u, 1.12 * u, 0.18 * u, rgb, w, alpha);
            ln(img, p(-0.62, -0.22), p(0.62, -0.22), w * 0.85, 0.9);
        }
        Icon::Fullscreen => {
            let c = 0.62;
            let d = 0.28;
            for (x, y, dx, dy) in [(-c, -c, d, d), (c, -c, -d, d), (-c, c, d, -d), (c, c, -d, -d)] {
                ln(img, p(x, y), p(x + dx, y), w, 1.0);
                ln(img, p(x, y), p(x, y + dy), w, 1.0);
            }
        }
        Icon::Scroll => {
            imgutil::stroke_round_rect(img, cx - 0.42 * u, cy - 0.68 * u, 0.84 * u, 1.24 * u, 0.16 * u, rgb, w, alpha);
            ln(img, p(0.0, -0.46), p(0.0, 0.26), w, 1.0);
            ln(img, p(-0.24, 0.04), p(0.0, 0.28), w, 1.0);
            ln(img, p(0.24, 0.04), p(0.0, 0.28), w, 1.0);
        }
        Icon::Color => {
            imgutil::fill_round_rect(img, cx - 0.34 * u, cy - 0.30 * u, 0.68 * u, 0.68 * u, 0.14 * u, rgb, alpha);
            imgutil::stroke_round_rect(img, cx - 0.56 * u, cy - 0.52 * u, 1.12 * u, 1.12 * u, 0.24 * u, rgb, w * 0.85, 0.8);
        }
        Icon::Ruler => {
            imgutil::stroke_round_rect(img, cx - 0.66 * u, cy - 0.26 * u, 1.32 * u, 0.52 * u, 0.08 * u, rgb, w, alpha);
            for i in 0..4 {
                let x = -0.42 + i as f32 * 0.28;
                ln(img, p(x, -0.22), p(x, if i % 2 == 0 { -0.02 } else { -0.10 }), w * 0.8, 1.0);
            }
        }
        Icon::Clip => {
            imgutil::stroke_round_rect(img, cx - 0.46 * u, cy - 0.54 * u, 0.92 * u, 1.16 * u, 0.18 * u, rgb, w, alpha);
            ln(img, p(-0.20, -0.54), p(-0.20, -0.72), w, 1.0);
            ln(img, p(-0.20, -0.72), p(0.20, -0.72), w, 1.0);
            ln(img, p(0.20, -0.72), p(0.20, -0.54), w, 1.0);
            ln(img, p(-0.20, 0.02), p(0.20, 0.02), w * 0.85, 0.9);
            ln(img, p(-0.20, 0.28), p(0.08, 0.28), w * 0.85, 0.9);
        }
        Icon::Settings => {
            imgutil::ellipse_outline(img, cx - 0.34 * u, cy - 0.34 * u, 0.68 * u, 0.68 * u, rgb, w, alpha);
            for i in 0..8 {
                let a = i as f32 * 45.0_f32.to_radians();
                let r0 = 0.42 * u;
                let r1 = 0.62 * u;
                ln(img, Pt::new(cx + a.cos() * r0, cy + a.sin() * r0), Pt::new(cx + a.cos() * r1, cy + a.sin() * r1), w * 1.2, 1.0);
            }
        }
        Icon::Folder => {
            let pts = [p(-0.66, -0.40), p(-0.16, -0.40), p(0.02, -0.18), p(0.66, -0.18), p(0.66, 0.48), p(-0.66, 0.48), p(-0.66, -0.40)];
            imgutil::polyline(img, &pts, rgb, w, alpha);
        }
        Icon::Quit => {
            ln(img, p(-0.52, -0.54), p(-0.52, 0.54), w, 1.0);
            ln(img, p(-0.52, 0.54), p(0.16, 0.54), w, 1.0);
            ln(img, p(-0.52, -0.54), p(0.16, -0.54), w, 1.0);
            ln(img, p(-0.10, 0.0), p(0.58, 0.0), w, 1.0);
            ln(img, p(0.30, -0.26), p(0.58, 0.0), w, 1.0);
            ln(img, p(0.30, 0.26), p(0.58, 0.0), w, 1.0);
        }
        Icon::Monitor => {
            imgutil::stroke_round_rect(img, cx - 0.66 * u, cy - 0.54 * u, 1.32 * u, 0.86 * u, 0.14 * u, rgb, w, alpha);
            ln(img, p(0.0, 0.32), p(0.0, 0.58), w, 1.0);
            ln(img, p(-0.30, 0.58), p(0.30, 0.58), w, 1.0);
        }
        Icon::Image => {
            imgutil::stroke_round_rect(img, cx - 0.64 * u, cy - 0.52 * u, 1.28 * u, 1.04 * u, 0.16 * u, rgb, w, alpha);
            imgutil::dot(img, p(-0.28, -0.20), s * 0.08, rgb, alpha);
            let pts = [p(-0.48, 0.38), p(-0.10, 0.0), p(0.16, 0.24), p(0.36, 0.04), p(0.56, 0.38)];
            imgutil::polyline(img, &pts, rgb, w, alpha);
        }
        Icon::Toggle => {}
    }
}

/// 居中绘制一行文字，返回 (宽, 高)
pub fn draw_text_c(img: &mut RgbaImage, cx: f32, cy: f32, s: &str, family: &str, size: f32, rgb: [u8; 3], alpha: f32) -> (f32, f32) {
    let mask = text::text_mask(family, size, s);
    if mask.is_empty() {
        return (0.0, 0.0);
    }
    let ox = (cx - mask.w as f32 / 2.0).round() as i32;
    let oy = (cy - mask.h as f32 / 2.0).round() as i32;
    text::blend_mask(img, ox, oy, &mask, rgb, alpha);
    (mask.w as f32, mask.h as f32)
}

/// 左对齐绘制文字，返回文字宽度
pub fn draw_text_l(img: &mut RgbaImage, x: i32, cy: f32, s: &str, family: &str, size: f32, rgb: [u8; 3], alpha: f32) -> f32 {
    let mask = text::text_mask(family, size, s);
    if mask.is_empty() {
        return 0.0;
    }
    let oy = (cy - mask.h as f32 / 2.0).round() as i32;
    text::blend_mask(img, x, oy, &mask, rgb, alpha);
    mask.w as f32
}

/// 右对齐绘制文字
pub fn draw_text_r(img: &mut RgbaImage, right_x: i32, cy: f32, s: &str, family: &str, size: f32, rgb: [u8; 3], alpha: f32) -> f32 {
    let mask = text::text_mask(family, size, s);
    if mask.is_empty() {
        return 0.0;
    }
    let oy = (cy - mask.h as f32 / 2.0).round() as i32;
    text::blend_mask(img, right_x - mask.w as i32, oy, &mask, rgb, alpha);
    mask.w as f32
}

/// 文字（含内边距）的视觉宽高
pub fn text_size(s: &str, family: &str, size: f32) -> (f32, f32) {
    let m = text::text_mask(family, size, s);
    (m.w as f32, m.h as f32)
}

/// 在现代玻璃胶囊里画一行标签（叠加大小 / 提示 / 位置）
pub fn draw_pill_label(img: &mut RgbaImage, x: i32, y: i32, s: &str, size: f32, accent: Option<[u8; 3]>, fg: [u8; 3]) -> (i32, i32) {
    let mask = text::text_mask("微软雅黑", size, s);
    if mask.is_empty() {
        return (0, 0);
    }
    let dot_w = if accent.is_some() { 14.0 } else { 0.0 };
    let pad_x = 10.0f32;
    let bw = mask.w as f32 + pad_x * 2.0 + dot_w;
    let bh = (mask.h as f32 + 8.0).max(26.0);
    imgutil::shadow_round(img, x as f32, y as f32, bw, bh, bh / 2.0, 4.0, 2.0, 0.20);
    imgutil::fill_round_rect(img, x as f32, y as f32, bw, bh, bh / 2.0, [255, 255, 255], 0.95);
    if let Some(ac) = accent {
        imgutil::stroke_round_rect(img, x as f32, y as f32, bw, bh, bh / 2.0, ac, 1.2, 0.65);
        imgutil::dot(img, Pt::new(x as f32 + pad_x + 2.0, y as f32 + bh / 2.0), 3.0, ac, 1.0);
    } else {
        imgutil::stroke_round_rect(img, x as f32, y as f32, bw, bh, bh / 2.0, INK, 1.0, 0.16);
    }
    let tx = (x as f32 + pad_x + dot_w) as i32;
    let ty = (y as f32 + (bh - mask.h as f32) / 2.0).round() as i32;
    text::blend_mask(img, tx, ty, &mask, fg, 1.0);
    (bw as i32, bh as i32)
}

/// 小圆点
pub fn dot_c(img: &mut RgbaImage, cx: f32, cy: f32, r: f32, rgb: [u8; 3], a: f32) {
    imgutil::dot(img, Pt::new(cx, cy), r, rgb, a);
}

/// 把一张“不透明画布”收尾成带圆角 + 外侧柔和投影的 BGRA（可直接交给 UpdateLayeredWindow 做菜单/气泡窗）。
/// 卡片位于画布内 (cx, cy, cw, ch)，四角半径 radius，外圈 shadow_spread 像素渐隐投影。
pub fn card_to_bgra(canvas: &RgbaImage, cx: f32, cy: f32, cw: f32, ch: f32, radius: f32, spread: f32) -> Vec<u8> {
    let (w, h) = (canvas.width() as i32, canvas.height() as i32);
    let mut out = vec![0u8; (w * h * 4) as usize];
    let raw = canvas.as_raw();
    let hx = (cw / 2.0 - radius).max(0.0);
    let hy = (ch / 2.0 - radius).max(0.0);
    let mx = cx + cw / 2.0;
    let my = cy + ch / 2.0;
    for y in 0..h {
        for x in 0..w {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let dx = (px - mx).abs() - hx;
            let dy = (py - my).abs() - hy;
            let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - radius;
            let i = ((y * w + x) * 4) as usize;
            if d <= -0.5 {
                out[i] = raw[i + 2];
                out[i + 1] = raw[i + 1];
                out[i + 2] = raw[i];
                out[i + 3] = 255;
            } else if d < 0.5 {
                // UpdateLayeredWindow 要求预乘 alpha
                let cov = (0.5 - d).clamp(0.0, 1.0);
                out[i] = (raw[i + 2] as f32 * cov).round() as u8;
                out[i + 1] = (raw[i + 1] as f32 * cov).round() as u8;
                out[i + 2] = (raw[i] as f32 * cov).round() as u8;
                out[i + 3] = (cov * 255.0).round() as u8;
            } else if d < spread {
                let t = 1.0 - (d - 0.5) / (spread - 0.5);
                let a = (t * t * 0.42).clamp(0.0, 1.0);
                out[i] = 0;
                out[i + 1] = 0;
                out[i + 2] = 0;
                out[i + 3] = (a * 255.0).round() as u8;
            }
        }
    }
    out
}
/// 玻璃卡片：柔和投影 + 上亮下暗的渐变底色 + 顶部柔光 + 上亮下隐的边缘描边
/// （参考 Windows 11 材料规范：Acrylic 用于菜单/浮层等临时表面，这里用静态渐变+高光模拟，零逐帧模糊开销）
pub fn glass_card(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, radius: f32, bg: [u8; 3], alpha: f32, shadow_spread: f32, shadow_dy: f32) {
    // 浅色玻璃卡片：上沿略亮、下沿略暗；投影更淡；边缘用深色细描边而不是白色高光
    let lift = |v: u8, add: f32, mul: f32| ((v as f32 * mul + add).clamp(0.0, 255.0)) as u8;
    let top = [lift(bg[0], 3.0, 1.03), lift(bg[1], 3.0, 1.03), lift(bg[2], 3.0, 1.03)];
    let bot = [lift(bg[0], 0.0, 0.955), lift(bg[1], 0.0, 0.96), lift(bg[2], 0.0, 0.975)];
    imgutil::shadow_round(img, x, y, w, h, radius, shadow_spread, shadow_dy, 0.20);
    imgutil::fill_round_rect_v(img, x, y, w, h, radius, top, alpha, bot, alpha);
    // 顶部高光（很淡，只覆盖上半部）
    let sh = (h * 0.46).max(radius + 1.0).min(h);
    imgutil::fill_round_rect_v(img, x + 0.5, y + 0.5, w - 1.0, sh, (radius - 0.5).max(0.0), [255, 255, 255], 0.55, [255, 255, 255], 0.0);
    // 边缘：深色细描边
    imgutil::stroke_round_rect_v(img, x + 0.5, y + 0.5, w - 1.0, h - 1.0, (radius - 0.5).max(0.0), INK, 1.0, 0.16, 0.09);
}

/// 玻璃按钮（工具栏按钮 / 激活态 / 悬停态）：渐变底 + 顶部高光 + 亮边；可选彩色光晕
pub fn glass_button(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, radius: f32, top: [u8; 3], bot: [u8; 3], alpha: f32, rim: f32, glow: Option<([u8; 3], f32)> ) {
    if let Some((gc, ga)) = glow {
        imgutil::glow_round(img, x, y, w, h, radius, gc, 4.0, ga * 0.75);
    }
    imgutil::fill_round_rect_v(img, x, y, w, h, radius, top, alpha, bot, alpha);
    imgutil::fill_round_rect_v(img, x + 0.5, y + 0.5, w - 1.0, h * 0.5, (radius - 0.5).max(0.0), [255, 255, 255], 0.22, [255, 255, 255], 0.0);
    imgutil::stroke_round_rect_v(img, x + 0.5, y + 0.5, w - 1.0, h - 1.0, (radius - 0.5).max(0.0), INK, 1.0, rim * 0.55, rim * 0.22);
}
/// 取系统个性化主题色（太暗/读不到时退回界面主蓝）
pub fn accent_or_default() -> [u8; 3] {
    match crate::win::accent_color() {
        Some(c) if (c[0] as u32 + c[1] as u32 + c[2] as u32) >= 90 && (c[0] as u32 + c[1] as u32 + c[2] as u32) <= 700 => c,
        _ => ACCENT,
    }
}
