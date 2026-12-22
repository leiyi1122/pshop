//! 图像工具：抗锯齿矢量绘制、马赛克、模糊、缩放、旋转
use image::imageops::FilterType;
use image::RgbaImage;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}
impl Pt {
    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[inline]
pub fn blend(img: &mut RgbaImage, x: i32, y: i32, rgb: [u8; 3], a: f32) {
    if a <= 0.0 {
        return;
    }
    let (w, h) = (img.width() as i32, img.height() as i32);
    if x < 0 || y < 0 || x >= w || y >= h {
        return;
    }
    let px = img.get_pixel_mut(x as u32, y as u32);
    if a >= 1.0 {
        px[0] = rgb[0];
        px[1] = rgb[1];
        px[2] = rgb[2];
        px[3] = 255;
        return;
    }
    let inv = 1.0 - a;
    px[0] = (px[0] as f32 * inv + rgb[0] as f32 * a).round().min(255.0) as u8;
    px[1] = (px[1] as f32 * inv + rgb[1] as f32 * a).round().min(255.0) as u8;
    px[2] = (px[2] as f32 * inv + rgb[2] as f32 * a).round().min(255.0) as u8;
    px[3] = 255;
}

/// 按覆盖度（0~1）混合颜色
#[inline]
pub fn blend_cov(img: &mut RgbaImage, x: i32, y: i32, rgb: [u8; 3], cov: f32, alpha: f32) {
    if cov <= 0.0 {
        return;
    }
    blend(img, x, y, rgb, (cov * alpha).min(1.0));
}

pub fn fill_rect(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, rgb: [u8; 3], alpha: f32) {
    let x0 = x.round() as i32;
    let y0 = y.round() as i32;
    let x1 = (x + w).round() as i32;
    let y1 = (y + h).round() as i32;
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    for yy in y0.max(0)..y1.min(ih) {
        for xx in x0.max(0)..x1.min(iw) {
            blend(img, xx, yy, rgb, alpha);
        }
    }
}

/// 圆角矩形填充（用于提示气泡、序号背景等）
pub fn fill_round_rect(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, r: f32, rgb: [u8; 3], alpha: f32) {
    if w <= 0.0 || h <= 0.0 || alpha <= 0.0 {
        return;
    }
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let x1 = (x + w).ceil() as i32;
    let y1 = (y + h).ceil() as i32;
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let hx = (w / 2.0 - r).max(0.0);
    let hy = (h / 2.0 - r).max(0.0);
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    // 中间“直边”行：整行都在矩形内，无需 SDF/sqrt
    let mid0 = (y + r - 0.5).ceil() as i32;
    let mid1 = (y + h - r - 0.5).floor() as i32;
    // 内部整行覆盖 [x, x+w] 之间的像素（边界交给 SDF 抗锯齿）
    let ix0 = x.ceil() as i32;
    let ix1 = (x + w).floor() as i32;
    let full_a = alpha.min(1.0);
    for yy in y0.max(0)..y1.min(ih) {
        let is_mid = yy >= mid0 && yy <= mid1;
        if is_mid {
            // 内部：整行不透明混合
            let a0 = ix0.max(0);
            let a1 = ix1.min(iw);
            if a1 > a0 {
                let iw_u = img.width() as usize;
                let (a0c, a1c) = (a0.max(0) as usize, a1.max(0) as usize);
                let row_start = (yy as usize * iw_u + a0c) * 4;
                let row_end = (yy as usize * iw_u + a1c) * 4;
                let total = img.as_raw().len();
                if row_end <= total {
                    let row = &mut img.as_mut()[row_start..row_end];
                if full_a >= 1.0 {
                    for px in row.chunks_exact_mut(4) {
                        px[0] = rgb[0];
                        px[1] = rgb[1];
                        px[2] = rgb[2];
                        px[3] = 255;
                    }
                } else {
                    // 整数 8.8 定点混合，比逐像素 f32 round 快得多（大窗口高亮铺满半屏时尤其明显）
                    let a8 = (full_a * 256.0).round().clamp(0.0, 256.0) as u32;
                    let inv = 256 - a8;
                    let (r0, g0, b0) = (rgb[0] as u32 * a8 + 128, rgb[1] as u32 * a8 + 128, rgb[2] as u32 * a8 + 128);
                    for px in row.chunks_exact_mut(4) {
                        px[0] = ((px[0] as u32 * inv + r0) >> 8).min(255) as u8;
                        px[1] = ((px[1] as u32 * inv + g0) >> 8).min(255) as u8;
                        px[2] = ((px[2] as u32 * inv + b0) >> 8).min(255) as u8;
                        px[3] = 255;
                    }
                }
                }
            }
            // 左右各 2 列边界走 SDF
            let py = yy as f32 + 0.5;
            let dy = (py - cy).abs() - hy;
            for xx in (x0.max(0)..x0.max(0) + 3).chain((x1.min(iw) - 3).max(0)..x1.min(iw)) {
                if xx >= ix0 && xx < ix1 {
                    continue;
                }
                let px = xx as f32 + 0.5;
                let dx = (px - cx).abs() - hx;
                let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    blend_cov(img, xx, yy, rgb, cov, alpha);
                }
            }
            continue;
        }
        for xx in x0.max(0)..x1.min(iw) {
            let px = xx as f32 + 0.5;
            let py = yy as f32 + 0.5;
            let dx = (px - cx).abs() - hx;
            let dy = (py - cy).abs() - hy;
            let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            blend_cov(img, xx, yy, rgb, cov, alpha);
        }
    }
}

/// 圆角矩形描边（SDF 抗锯齿，线宽向内生长）；只遍历边框附近的环形带，避免大矩形逐像素开方
/// 竖直渐变圆角矩形（顶部到渐变底部颜色/透明度线性过渡），用于玻璃质感卡片
pub fn fill_round_rect_v(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, r: f32, top: [u8; 3], top_a: f32, bot: [u8; 3], bot_a: f32) {
    if w <= 0.0 || h <= 0.0 || (top_a <= 0.0 && bot_a <= 0.0) {
        return;
    }
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let x1 = (x + w).ceil() as i32;
    let y1 = (y + h).ceil() as i32;
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let hx = (w / 2.0 - r).max(0.0);
    let hy = (h / 2.0 - r).max(0.0);
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    let mid0 = (y + r - 0.5).ceil() as i32;
    let mid1 = (y + h - r - 0.5).floor() as i32;
    let ix0 = x.ceil() as i32;
    let ix1 = (x + w).floor() as i32;
    let iwu = img.width() as usize;
    let total = img.as_raw().len();
    for yy in y0.max(0)..y1.min(ih) {
        let ty = (((yy as f32 + 0.5) - y) / h).clamp(0.0, 1.0);
        let rgb = [
            (top[0] as f32 + (bot[0] as f32 - top[0] as f32) * ty).round() as u8,
            (top[1] as f32 + (bot[1] as f32 - top[1] as f32) * ty).round() as u8,
            (top[2] as f32 + (bot[2] as f32 - top[2] as f32) * ty).round() as u8,
        ];
        let alpha = (top_a + (bot_a - top_a) * ty).clamp(0.0, 1.0);
        let is_mid = yy >= mid0 && yy <= mid1;
        if is_mid {
            let a0 = ix0.max(0) as usize;
            let a1 = ix1.min(iw).max(0) as usize;
            if a1 > a0 {
                let row_start = (yy as usize * iwu + a0) * 4;
                let row_end = (yy as usize * iwu + a1) * 4;
                if row_end <= total {
                    let row = &mut img.as_mut()[row_start..row_end];
                    let a8 = (alpha * 256.0).round().clamp(0.0, 256.0) as u32;
                    let inv = 256 - a8;
                    let (r0, g0, b0) = (rgb[0] as u32 * a8 + 128, rgb[1] as u32 * a8 + 128, rgb[2] as u32 * a8 + 128);
                    for px in row.chunks_exact_mut(4) {
                        px[0] = ((px[0] as u32 * inv + r0) >> 8).min(255) as u8;
                        px[1] = ((px[1] as u32 * inv + g0) >> 8).min(255) as u8;
                        px[2] = ((px[2] as u32 * inv + b0) >> 8).min(255) as u8;
                        px[3] = 255;
                    }
                }
            }
            let py = yy as f32 + 0.5;
            let dy = (py - cy).abs() - hy;
            for xx in (x0.max(0)..x0.max(0) + 3).chain((x1.min(iw) - 3).max(0)..x1.min(iw)) {
                if xx >= ix0 && xx < ix1 {
                    continue;
                }
                let px = xx as f32 + 0.5;
                let dx = (px - cx).abs() - hx;
                let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    blend_cov(img, xx, yy, rgb, cov, alpha);
                }
            }
            continue;
        }
        for xx in x0.max(0)..x1.min(iw) {
            let px = xx as f32 + 0.5;
            let py = yy as f32 + 0.5;
            let dx = (px - cx).abs() - hx;
            let dy = (py - cy).abs() - hy;
            let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_cov(img, xx, yy, rgb, cov, alpha);
            }
        }
    }
}

/// 圆角描边（透明度从顶部到底部线性渐隐，模拟玻璃边缘高光）
pub fn stroke_round_rect_v(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, r: f32, rgb: [u8; 3], width: f32, a_top: f32, a_bot: f32) {
    if w <= 0.0 || h <= 0.0 || width <= 0.0 {
        return;
    }
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let x0 = (x - 1.0).floor() as i32;
    let y0 = (y - 1.0).floor() as i32;
    let x1 = (x + w + 1.0).ceil() as i32;
    let y1 = (y + h + 1.0).ceil() as i32;
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let hx = (w / 2.0 - r).max(0.0);
    let hy = (h / 2.0 - r).max(0.0);
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    let band = (width + 2.0).ceil() as i32;
    for yy in y0.max(0)..y1.min(ih) {
        let py = yy as f32 + 0.5;
        let row_dy = (py - cy).abs() - hy;
        let ty = (((py - y) / h) as f32).clamp(0.0, 1.0);
        let alpha = a_top + (a_bot - a_top) * ty;
        if alpha <= 0.0 {
            continue;
        }
        let (xa, xb) = if (y + r + width + 1.0) <= py && py <= (y + h - r - width - 1.0) && x1 - x0 > band * 2 + 4 {
            (x0.max(0), x1.min(iw))
        } else {
            (x0.max(0), x1.min(iw))
        };
        for xx in xa..xb {
            // 直边行跳过中间区域，只留左右两侧条带
            if x1 - x0 > band * 2 + 4 && xx > x0 + band && xx < x1 - band && (y + r + width + 1.0) <= py && py <= (y + h - r - width - 1.0) {
                continue;
            }
            let px = xx as f32 + 0.5;
            let dx = (px - cx).abs() - hx;
            let d = (dx.max(0.0).powi(2) + row_dy.max(0.0).powi(2)).sqrt() + dx.max(row_dy).min(0.0) - r;
            let cov = ((-d) + 0.5).clamp(0.0, 1.0) * ((d + width) + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_cov(img, xx, yy, rgb, cov, alpha);
            }
        }
    }
}

/// 彩色柔光晕（激活按钮 / 主按钮的发光效果）
pub fn glow_round(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, r: f32, rgb: [u8; 3], spread: f32, alpha: f32) {
    let layers = spread.round().max(1.0) as i32;
    for i in (1..=layers).rev() {
        let t = i as f32;
        let a = alpha * (1.0 - (t - 0.5) / layers as f32) * 0.5;
        fill_round_rect(img, x - t, y - t, w + t * 2.0, h + t * 2.0, r + t, rgb, a);
    }
}
pub fn stroke_round_rect(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, r: f32, rgb: [u8; 3], width: f32, alpha: f32) {
    if w <= 0.0 || h <= 0.0 || width <= 0.0 || alpha <= 0.0 {
        return;
    }
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let x0 = (x - 1.0).floor() as i32;
    let y0 = (y - 1.0).floor() as i32;
    let x1 = (x + w + 1.0).ceil() as i32;
    let y1 = (y + h + 1.0).ceil() as i32;
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let hx = (w / 2.0 - r).max(0.0);
    let hy = (h / 2.0 - r).max(0.0);
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    let mut paint_row = |img: &mut RgbaImage, yy: i32, xa: i32, xb: i32, row_py: f32, row_dy: f32| {
        for xx in xa..xb {
            let px = xx as f32 + 0.5;
            let dx = (px - cx).abs() - hx;
            let d = (dx.max(0.0).powi(2) + row_dy.max(0.0).powi(2)).sqrt() + dx.max(row_dy).min(0.0) - r;
            let cov = ((-d) + 0.5).clamp(0.0, 1.0) * ((d + width) + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_cov(img, xx, yy, rgb, cov, alpha);
            }
            let _ = row_py;
        }
    };
    // 直边行：只处理左右两侧宽 (width + 2) 的条带
    let band = (width + 2.0).ceil() as i32;
    let mid_top = (y + r + width + 1.0).floor() as i32;
    let mid_bot = (y + h - r - width - 1.0).ceil() as i32;
    for yy in y0.max(0)..y1.min(ih) {
        let py = yy as f32 + 0.5;
        let dy = (py - cy).abs() - hy;
        if yy >= mid_top && yy <= mid_bot && x1 - x0 > (band * 2 + 4) {
            let xa_start = x0.max(0);
            let xa_end = (x0 + band).min(x1).min(iw);
            let xb_start = (x1 - band).max(x0).max(0);
            let xb_end = x1.min(iw);
            // 跳过过远的列（内/外侧离边框 > band）
            if xa_end > xa_start {
                paint_row(img, yy, xa_start, xa_end, py, dy);
            }
            if xb_end > xb_start {
                paint_row(img, yy, xb_start, xb_end, py, dy);
            }
        } else {
            paint_row(img, yy, x0.max(0), x1.min(iw), py, dy);
        }
    }
}

/// 圆环描边（SDF 抗锯齿）
/// 竖直渐变圆盘（顶部→中部→底部三色渐变），用于主按钮 / 确认按钮的立体感
pub fn fill_round_circle_v(img: &mut RgbaImage, cx: f32, cy: f32, r: f32, top: [u8; 3], mid: [u8; 3], bot: [u8; 3]) {
    if r <= 0.0 {
        return;
    }
    let x0 = (cx - r - 1.0).floor() as i32;
    let x1 = (cx + r + 1.0).ceil() as i32;
    let y0 = (cy - r - 1.0).floor() as i32;
    let y1 = (cy + r + 1.0).ceil() as i32;
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    for yy in y0.max(0)..y1.min(ih) {
        let py = yy as f32 + 0.5;
        let ty = ((py - (cy - r)) / (2.0 * r)).clamp(0.0, 1.0);
        let c = if ty < 0.5 {
            let k = ty * 2.0;
            [top[0] as f32 + (mid[0] as f32 - top[0] as f32) * k, top[1] as f32 + (mid[1] as f32 - top[1] as f32) * k, top[2] as f32 + (mid[2] as f32 - top[2] as f32) * k]
        } else {
            let k = (ty - 0.5) * 2.0;
            [mid[0] as f32 + (bot[0] as f32 - mid[0] as f32) * k, mid[1] as f32 + (bot[1] as f32 - mid[1] as f32) * k, mid[2] as f32 + (bot[2] as f32 - mid[2] as f32) * k]
        };
        let rgb = [c[0].round() as u8, c[1].round() as u8, c[2].round() as u8];
        let dy = py - cy;
        let half = (r * r - dy * dy).max(0.0).sqrt();
        let xa = ((cx - half) - 0.5).ceil() as i32;
        let xb = ((cx + half) + 0.5).ceil() as i32;
        for xx in x0.max(0)..x1.min(iw) {
            if xx < xa || xx > xb {
                continue;
            }
            let px = xx as f32 + 0.5;
            let d = ((px - cx).powi(2) + dy * dy).sqrt() - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_cov(img, xx, yy, rgb, cov, 1.0);
            }
        }
    }
}
pub fn stroke_round_circle(img: &mut RgbaImage, cx: f32, cy: f32, r: f32, rgb: [u8; 3], width: f32, alpha: f32) {
    if r <= 0.0 || width <= 0.0 {
        return;
    }
    let x0 = (cx - r - 2.0).floor() as i32;
    let y0 = (cy - r - 2.0).floor() as i32;
    let x1 = (cx + r + 2.0).ceil() as i32;
    let y1 = (cy + r + 2.0).ceil() as i32;
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    for yy in y0.max(0)..y1.min(ih) {
        for xx in x0.max(0)..x1.min(iw) {
            let d = ((xx as f32 + 0.5 - cx).powi(2) + (yy as f32 + 0.5 - cy).powi(2)).sqrt() - r;
            let cov = ((-d) + 0.5).clamp(0.0, 1.0) * ((d + width) + 0.5).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_cov(img, xx, yy, rgb, cov, alpha);
            }
        }
    }
}

/// 圆角卡片柔和投影（多层递减 alpha 近似高斯）
pub fn shadow_round(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, r: f32, spread: f32, dy: f32, alpha: f32) {
    let layers = spread.round().max(1.0) as i32;
    for i in (1..=layers).rev() {
        let t = i as f32;
        let a = alpha * (1.0 - (t - 0.5) / layers as f32) * 0.55;
        fill_round_rect(img, x - t, y - t + dy, w + t * 2.0, h + t * 2.0, r + t, [0, 0, 0], a);
    }
}

/// 把带 alpha 的 RGBA 图层以透明度 mul 叠到目标图上（clipping 安全）
pub fn blend_layer(dst: &mut RgbaImage, src: &RgbaImage, ox: i32, oy: i32, mul: f32) {
    if mul <= 0.0 || src.width() == 0 || src.height() == 0 {
        return;
    }
    let (dw, dh) = (dst.width() as i32, dst.height() as i32);
    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let x0 = ox.max(0);
    let y0 = oy.max(0);
    let x1 = (ox + sw).min(dw);
    let y1 = (oy + sh).min(dh);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let sr = src.as_raw();
    let d = dst.as_mut();
    for yy in y0..y1 {
        for xx in x0..x1 {
            let si = (((yy - oy) * sw + (xx - ox)) * 4) as usize;
            let a = (sr[si + 3] as f32 / 255.0) * mul;
            if a <= 0.0 {
                continue;
            }
            let di = ((yy * dw + xx) * 4) as usize;
            let inv = 1.0 - a;
            d[di] = (d[di] as f32 * inv + sr[si] as f32 * a).round().min(255.0) as u8;
            d[di + 1] = (d[di + 1] as f32 * inv + sr[si + 1] as f32 * a).round().min(255.0) as u8;
            d[di + 2] = (d[di + 2] as f32 * inv + sr[si + 2] as f32 * a).round().min(255.0) as u8;
            d[di + 3] = 255;
        }
    }
}

/// 不受限制的圆角填充（允许半径超过一半 → 变成胶囊形），用于 GDI 风格的胶囊按钮
pub fn pill(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, rgb: [u8; 3], alpha: f32) {
    fill_round_rect(img, x, y, w, h, h / 2.0, rgb, alpha);
}

pub fn line(img: &mut RgbaImage, p0: Pt, p1: Pt, rgb: [u8; 3], width: f32, alpha: f32) {
    let r = (width / 2.0).max(0.5);
    let x0 = (p0.x.min(p1.x) - r - 1.0).floor() as i32;
    let y0 = (p0.y.min(p1.y) - r - 1.0).floor() as i32;
    let x1 = (p0.x.max(p1.x) + r + 1.0).ceil() as i32;
    let y1 = (p0.y.max(p1.y) + r + 1.0).ceil() as i32;
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let vx = p1.x - p0.x;
    let vy = p1.y - p0.y;
    let len2 = vx * vx + vy * vy;
    for yy in y0.max(0)..y1.min(ih) {
        for xx in x0.max(0)..x1.min(iw) {
            let px = xx as f32 + 0.5;
            let py = yy as f32 + 0.5;
            let t = if len2 <= 1e-6 { 0.0 } else { (((px - p0.x) * vx + (py - p0.y) * vy) / len2).clamp(0.0, 1.0) };
            let qx = p0.x + vx * t;
            let qy = p0.y + vy * t;
            let d = ((px - qx).powi(2) + (py - qy).powi(2)).sqrt();
            let cov = (r + 0.5 - d).clamp(0.0, 1.0);
            blend_cov(img, xx, yy, rgb, cov, alpha);
        }
    }
}

pub fn polyline(img: &mut RgbaImage, pts: &[Pt], rgb: [u8; 3], width: f32, alpha: f32) {
    if pts.is_empty() {
        return;
    }
    if pts.len() == 1 {
        dot(img, pts[0], width / 2.0, rgb, alpha);
        return;
    }
    for s in pts.windows(2) {
        line(img, s[0], s[1], rgb, width, alpha);
    }
}

pub fn dot(img: &mut RgbaImage, p: Pt, r: f32, rgb: [u8; 3], alpha: f32) {
    let x0 = (p.x - r - 1.0).floor() as i32;
    let y0 = (p.y - r - 1.0).floor() as i32;
    let x1 = (p.x + r + 1.0).ceil() as i32;
    let y1 = (p.y + r + 1.0).ceil() as i32;
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    for yy in y0.max(0)..y1.min(ih) {
        for xx in x0.max(0)..x1.min(iw) {
            let d = ((xx as f32 + 0.5 - p.x).powi(2) + (yy as f32 + 0.5 - p.y).powi(2)).sqrt();
            let cov = (r + 0.5 - d).clamp(0.0, 1.0);
            blend_cov(img, xx, yy, rgb, cov, alpha);
        }
    }
}

pub fn rect_outline(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, rgb: [u8; 3], width: f32, alpha: f32) {
    let x1 = x + w;
    let y1 = y + h;
    fill_rect(img, x, y, w, width, rgb, alpha);
    fill_rect(img, x, y1 - width, w, width, rgb, alpha);
    fill_rect(img, x, y, width, h, rgb, alpha);
    fill_rect(img, x1 - width, y, width, h, rgb, alpha);
}

pub fn ellipse_outline(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32, rgb: [u8; 3], width: f32, alpha: f32) {
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    let rx = w / 2.0;
    let ry = h / 2.0;
    let steps = (((w + h) * 1.5) as i32).clamp(48, 2048);
    let mut pts = Vec::with_capacity(steps as usize + 1);
    for i in 0..=steps {
        let a = i as f32 / steps as f32 * std::f32::consts::TAU;
        pts.push(Pt::new(cx + rx * a.cos(), cy + ry * a.sin()));
    }
    for s in pts.windows(2) {
        line(img, s[0], s[1], rgb, width, alpha);
    }
}

pub fn triangle_fill(img: &mut RgbaImage, a: Pt, b: Pt, c: Pt, rgb: [u8; 3], alpha: f32) {
    let x0 = a.x.min(b.x).min(c.x).floor() as i32;
    let y0 = a.y.min(b.y).min(c.y).floor() as i32;
    let x1 = a.x.max(b.x).max(c.x).ceil() as i32;
    let y1 = a.y.max(b.y).max(c.y).ceil() as i32;
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let edge = |p: Pt, q: Pt, px: f32, py: f32| -> f32 { (q.x - p.x) * (py - p.y) - (q.y - p.y) * (px - p.x) };
    for yy in y0.max(0)..y1.min(ih) {
        for xx in x0.max(0)..x1.min(iw) {
            let px = xx as f32 + 0.5;
            let py = yy as f32 + 0.5;
            let e0 = edge(a, b, px, py);
            let e1 = edge(b, c, px, py);
            let e2 = edge(c, a, px, py);
            let inside = (e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0) || (e0 <= 0.0 && e1 <= 0.0 && e2 <= 0.0);
            if inside {
                blend(img, xx, yy, rgb, alpha);
            }
        }
    }
}

/// 抗锯齿多边形填充（4×4 超采样 + 奇偶规则，支持凹多边形，用于箭头头部）
pub fn fill_polygon_aa(img: &mut RgbaImage, pts: &[Pt], rgb: [u8; 3], alpha: f32) {
    if pts.len() < 3 {
        return;
    }
    let mut minx = f32::MAX;
    let mut miny = f32::MAX;
    let mut maxx = f32::MIN;
    let mut maxy = f32::MIN;
    for p in pts {
        minx = minx.min(p.x);
        miny = miny.min(p.y);
        maxx = maxx.max(p.x);
        maxy = maxy.max(p.y);
    }
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let x0 = (minx.floor() as i32 - 1).max(0);
    let y0 = (miny.floor() as i32 - 1).max(0);
    let x1 = (maxx.ceil() as i32 + 1).min(iw);
    let y1 = (maxy.ceil() as i32 + 1).min(ih);
    let n = pts.len();
    for yy in y0..y1 {
        for xx in x0..x1 {
            let mut hits = 0u32;
            for sy in 0..4 {
                let py = yy as f32 + (sy as f32 + 0.5) / 4.0;
                for sx in 0..4 {
                    let px = xx as f32 + (sx as f32 + 0.5) / 4.0;
                    let mut inside = false;
                    let mut j = n - 1;
                    for i in 0..n {
                        let pi = pts[i];
                        let pj = pts[j];
                        if ((pi.y > py) != (pj.y > py)) && (px < (pj.x - pi.x) * (py - pi.y) / (pj.y - pi.y) + pi.x) {
                            inside = !inside;
                        }
                        j = i;
                    }
                    if inside {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                blend_cov(img, xx, yy, rgb, hits as f32 / 16.0, alpha);
            }
        }
    }
}

pub fn arrow(img: &mut RgbaImage, p0: Pt, p1: Pt, rgb: [u8; 3], width: f32, alpha: f32) {
    let dx = p1.x - p0.x;
    let dy = p1.y - p0.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 2.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let head_len = (width * 4.2).max(14.0).min(len * 0.6);
    let head_half = (width * 2.1).max(7.0);
    let base = Pt::new(p1.x - ux * head_len, p1.y - uy * head_len);
    line(img, p0, base, rgb, width, alpha);
    let nx = -uy;
    let ny = ux;
    let a = Pt::new(base.x + nx * head_half, base.y + ny * head_half);
    let b = Pt::new(base.x - nx * head_half, base.y - ny * head_half);
    triangle_fill(img, p1, a, b, rgb, alpha);
}

pub fn pixelate_region(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, block: i32) {
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(iw);
    let y1 = (y + h).min(ih);
    let b = block.max(2);
    let mut by = y0;
    while by < y1 {
        let mut bx = x0;
        while bx < x1 {
            let ex = (bx + b).min(x1);
            let ey = (by + b).min(y1);
            let mut sum = [0u64; 4];
            let mut n = 0u64;
            for yy in by..ey {
                for xx in bx..ex {
                    let p = img.get_pixel(xx as u32, yy as u32);
                    sum[0] += p[0] as u64;
                    sum[1] += p[1] as u64;
                    sum[2] += p[2] as u64;
                    sum[3] += p[3] as u64;
                    n += 1;
                }
            }
            if n > 0 {
                let c = [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, (sum[3] / n) as u8];
                for yy in by..ey {
                    for xx in bx..ex {
                        img.put_pixel(xx as u32, yy as u32, image::Rgba(c));
                    }
                }
            }
            bx += b;
        }
        by += b;
    }
}

pub fn blur_region(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, radius: i32) {
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(iw);
    let y1 = (y + h).min(ih);
    let rw = (x1 - x0) as usize;
    let rh = (y1 - y0) as usize;
    if rw == 0 || rh == 0 {
        return;
    }
    let r = radius.max(2) as i32;
    let mut src = vec![[0f32; 4]; rw * rh];
    for yy in 0..rh {
        for xx in 0..rw {
            let p = img.get_pixel((x0 as usize + xx) as u32, (y0 as usize + yy) as u32);
            src[yy * rw + xx] = [p[0] as f32, p[1] as f32, p[2] as f32, p[3] as f32];
        }
    }
    let mut tmp = vec![[0f32; 4]; rw * rh];
    // 横向积分图
    for yy in 0..rh {
        for xx in 0..rw {
            let a = (xx as i32 - r).max(0) as usize;
            let b = (xx as i32 + r).min(rw as i32 - 1) as usize;
            let mut s = [0f32; 4];
            for k in a..=b {
                for c in 0..4 {
                    s[c] += src[yy * rw + k][c];
                }
            }
            let n = (b - a + 1) as f32;
            for c in 0..4 {
                tmp[yy * rw + xx][c] = s[c] / n;
            }
        }
    }
    // 纵向
    for yy in 0..rh {
        let a = (yy as i32 - r).max(0) as usize;
        let b = (yy as i32 + r).min(rh as i32 - 1) as usize;
        for xx in 0..rw {
            let mut s = [0f32; 4];
            for k in a..=b {
                for c in 0..4 {
                    s[c] += tmp[k * rw + xx][c];
                }
            }
            let n = (b - a + 1) as f32;
            let px = img.get_pixel_mut((x0 as usize + xx) as u32, (y0 as usize + yy) as u32);
            px[0] = (s[0] / n).round().clamp(0.0, 255.0) as u8;
            px[1] = (s[1] / n).round().clamp(0.0, 255.0) as u8;
            px[2] = (s[2] / n).round().clamp(0.0, 255.0) as u8;
            px[3] = (s[3] / n).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// 椭圆外部压暗（聚光灯）。edge 为羽化宽度
pub fn dim_outside_ellipse(img: &mut RgbaImage, cx: f32, cy: f32, rx: f32, ry: f32, dim: f32, feather: f32) {
    if rx <= 0.0 || ry <= 0.0 {
        return;
    }
    let (w, h) = (img.width() as i32, img.height() as i32);
    for yy in 0..h {
        for xx in 0..w {
            let dx = (xx as f32 + 0.5 - cx) / rx;
            let dy = (yy as f32 + 0.5 - cy) / ry;
            let d = (dx * dx + dy * dy).sqrt();
            // 归一化距离转成近似像素距离
            let pixel_d = (d - 1.0) * rx.min(ry);
            let k = if feather <= 0.0 { if pixel_d > 0.0 { 1.0 } else { 0.0 } } else { (pixel_d / feather).clamp(0.0, 1.0) };
            if k > 0.0 {
                blend(img, xx, yy, [0, 0, 0], dim * k);
            }
        }
    }
}

pub fn resize(src: &RgbaImage, w: u32, h: u32, filter: FilterType) -> RgbaImage {
    image::imageops::resize(src, w.max(1), h.max(1), filter)
}

/// 最近邻取像素（越界取透明）
pub fn sample_nearest(src: &RgbaImage, x: f32, y: f32) -> [u8; 4] {
    let xi = x.floor() as i32;
    let yi = y.floor() as i32;
    if xi < 0 || yi < 0 || xi >= src.width() as i32 || yi >= src.height() as i32 {
        return [0, 0, 0, 0];
    }
    let p = src.get_pixel(xi as u32, yi as u32);
    [p[0], p[1], p[2], p[3]]
}

fn sample_bilinear(src: &RgbaImage, x: f32, y: f32) -> [u8; 4] {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let get = |xx: i32, yy: i32| -> [f32; 4] {
        if xx < 0 || yy < 0 || xx >= src.width() as i32 || yy >= src.height() as i32 {
            [0.0; 4]
        } else {
            let p = src.get_pixel(xx as u32, yy as u32);
            [p[0] as f32, p[1] as f32, p[2] as f32, p[3] as f32]
        }
    };
    let p00 = get(x0, y0);
    let p10 = get(x0 + 1, y0);
    let p01 = get(x0, y0 + 1);
    let p11 = get(x0 + 1, y0 + 1);
    let mut out = [0u8; 4];
    for c in 0..4 {
        let v = p00[c] * (1.0 - fx) * (1.0 - fy) + p10[c] * fx * (1.0 - fy) + p01[c] * (1.0 - fx) * fy + p11[c] * fx * fy;
        out[c] = v.round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// 绕中心旋转（角度为正=顺时针，单位：度），输出包围盒，透明背景
pub fn rotate(src: &RgbaImage, angle_deg: f32) -> RgbaImage {
    let (w, h) = (src.width() as f32, src.height() as f32);
    let a = angle_deg.to_radians();
    let (s, c) = (a.sin(), a.cos());
    let nw = (w * c.abs() + h * s.abs()).ceil().max(1.0) as u32;
    let nh = (w * s.abs() + h * c.abs()).ceil().max(1.0) as u32;
    let mut out = RgbaImage::new(nw, nh);
    if nw as f32 * nh as f32 > 120_000_000.0 {
        return out;
    }
    let scx = w / 2.0;
    let scy = h / 2.0;
    let dcx = nw as f32 / 2.0;
    let dcy = nh as f32 / 2.0;
    for yy in 0..nh {
        for xx in 0..nw {
            let dx = xx as f32 + 0.5 - dcx;
            let dy = yy as f32 + 0.5 - dcy;
            // 逆变换（屏幕坐标 y 向下，正角度顺时针）
            let sx = dx * c + dy * s + scx - 0.5;
            let sy = -dx * s + dy * c + scy - 0.5;
            let p = sample_bilinear(src, sx, sy);
            if p[3] > 0 {
                out.put_pixel(xx, yy, image::Rgba(p));
            }
        }
    }
    out
}

/// RGBA -> BGRA 写入复用缓冲区（避免每帧重新分配大块内存；按 32 位整体换字节，快于逐通道拷贝）
pub fn to_bgra_into(img: &RgbaImage, out: &mut Vec<u8>) {
    let src = img.as_raw();
    let n = src.len() / 4;
    out.clear();
    out.reserve(n * 4);
    unsafe {
        out.set_len(n * 4);
        let s = src.as_ptr();
        let d = out.as_mut_ptr();
        // 用未对齐读写：Vec<u8> 只保证 1 字节对齐，按 *const u32 直接解引用是未定义行为
        for i in 0..n {
            let v = core::ptr::read_unaligned(s.add(i * 4) as *const u32);
            let swapped = (v & 0xFF00_FF00) | ((v & 0x0000_00FF) << 16) | ((v >> 16) & 0x0000_00FF);
            core::ptr::write_unaligned(d.add(i * 4) as *mut u32, swapped);
        }
    }
}

/// RGBA -> BGRA（32 位位图用，alpha 原样）
pub fn to_bgra(img: &RgbaImage) -> Vec<u8> {
    let mut buf = img.as_raw().clone();
    for px in buf.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    buf
}

/// 生成圆角裁切（给贴图窗口装饰用：四角透明）
pub fn round_corners(img: &mut RgbaImage, radius: f32) {
    if radius <= 0.0 {
        return;
    }
    let (w, h) = (img.width() as f32, img.height() as f32);
    for yy in 0..img.height() {
        for xx in 0..img.width() {
            let px = xx as f32 + 0.5;
            let py = yy as f32 + 0.5;
            let hx = (w / 2.0 - radius).max(0.0);
            let hy = (h / 2.0 - radius).max(0.0);
            let dx = (px - w / 2.0).abs() - hx;
            let dy = (py - h / 2.0).abs() - hy;
            let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - radius;
            if d > 0.0 {
                let a = (1.0 - d).clamp(0.0, 1.0);
                let p = img.get_pixel_mut(xx, yy);
                p[3] = (p[3] as f32 * a) as u8;
            }
        }
    }
}

/// 裁剪（不越界），空则返回 None
pub fn crop_clamped(img: &RgbaImage, x: i32, y: i32, w: i32, h: i32) -> Option<RgbaImage> {
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(img.width() as i32);
    let y1 = (y + h).min(img.height() as i32);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(image::imageops::crop_imm(img, x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32).to_image())
}

/// 简单脏矩形/空实现占位（保持模块稳定）
pub fn srgb_luma(c: [u8; 3]) -> f32 {
    0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32
}