//! 标注图形模型与光栅化
use crate::imgutil::{self, Pt};
use crate::text;
use image::RgbaImage;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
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
}

impl Tool {
    pub fn label(&self) -> &'static str {
        match self {
            Tool::Select => "选择",
            Tool::Rect => "矩形",
            Tool::Ellipse => "椭圆",
            Tool::Arrow => "箭头",
            Tool::Pen => "画笔",
            Tool::Highlighter => "荧光",
            Tool::Text => "文字",
            Tool::Mosaic => "马赛克",
            Tool::Number => "序号",
            Tool::Spotlight => "聚光",
            Tool::Magnifier => "放大",
        }
    }
    /// 悬停提示里的一句话说明（“这个是干嘛的”）
    pub fn tip(&self) -> &'static str {
        match self {
            Tool::Select => "选择 / 拖动标注、时间戳或整块选区",
            Tool::Rect => "拖拽画矩形框",
            Tool::Ellipse => "拖拽画椭圆框",
            Tool::Arrow => "拖拽画箭头",
            Tool::Pen => "按住自由绘制",
            Tool::Highlighter => "半透明荧光笔涂抹",
            Tool::Text => "点击画面输入文字（Enter 确认）",
            Tool::Mosaic => "拖拽打码，右侧切换 像素/模糊/纯色",
            Tool::Number => "点击放置递增序号",
            Tool::Spotlight => "拖拽高亮区域，其余压暗",
            Tool::Magnifier => "拖拽框出要放大的区域",
        }
    }
    pub const ALL: [Tool; 11] = [
        Tool::Select,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Arrow,
        Tool::Pen,
        Tool::Highlighter,
        Tool::Text,
        Tool::Mosaic,
        Tool::Number,
        Tool::Spotlight,
        Tool::Magnifier,
    ];
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MosaicMode {
    Pixelate,
    Blur,
    Solid,
}

impl MosaicMode {
    pub fn label(&self) -> &'static str {
        match self {
            MosaicMode::Pixelate => "像素化",
            MosaicMode::Blur => "模糊",
            MosaicMode::Solid => "纯色",
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl RectI {
    pub fn from_pts(a: Pt, b: Pt) -> Self {
        let x0 = a.x.min(b.x).round() as i32;
        let y0 = a.y.min(b.y).round() as i32;
        let x1 = a.x.max(b.x).round() as i32;
        let y1 = a.y.max(b.y).round() as i32;
        Self { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
    }
    pub fn cx(&self) -> f32 {
        self.x as f32 + self.w as f32 / 2.0
    }
    pub fn cy(&self) -> f32 {
        self.y as f32 + self.h as f32 / 2.0
    }
    pub fn contains(&self, p: Pt) -> bool {
        p.x >= self.x as f32 && p.y >= self.y as f32 && p.x <= (self.x + self.w) as f32 && p.y <= (self.y + self.h) as f32
    }
}

#[derive(Clone, Debug)]
pub enum Shape {
    Rect { r: RectI, color: [u8; 3], width: f32 },
    Ellipse { r: RectI, color: [u8; 3], width: f32 },
    Arrow { p0: Pt, p1: Pt, color: [u8; 3], width: f32 },
    Pen { pts: Vec<Pt>, color: [u8; 3], width: f32 },
    Highlighter { pts: Vec<Pt>, color: [u8; 3], width: f32 },
    Text { pos: Pt, text: String, color: [u8; 3], size: f32 },
    Mosaic { r: RectI, mode: MosaicMode },
    MosaicStroke { pts: Vec<Pt>, radius: f32, mode: MosaicMode },
    Number { pos: Pt, num: u32, color: [u8; 3] },
    Spotlight { r: RectI },
    Magnifier { r: RectI, zoom: f32 },
}

pub const NUM_RADIUS: f32 = 16.0;
/// 马赛克涂抹笔刷直径（对应 5 档粗细）
pub const MOSAIC_BRUSH: [f32; 5] = [24.0, 36.0, 52.0, 72.0, 96.0];

/// 马赛克/模糊涂抹笔刷：对路径覆盖的圆形区域做一次统一效果，再按笔刷形状写回
fn draw_mosaic_stroke(img: &mut RgbaImage, pts: &[Pt], radius: f32, mode: MosaicMode) {
    if pts.is_empty() || radius <= 0.5 {
        return;
    }
    let mut x0 = f32::MAX;
    let mut y0 = f32::MAX;
    let mut x1 = f32::MIN;
    let mut y1 = f32::MIN;
    for p in pts {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    let pad = radius.ceil() as i32 + 2;
    let bx0 = (x0.floor() as i32 - pad).max(0);
    let by0 = (y0.floor() as i32 - pad).max(0);
    let bx1 = (x1.ceil() as i32 + pad).min(img.width() as i32);
    let by1 = (y1.ceil() as i32 + pad).min(img.height() as i32);
    let bw = bx1 - bx0;
    let bh = by1 - by0;
    if bw <= 0 || bh <= 0 {
        return;
    }
    let Some(mut region) = imgutil::crop_clamped(img, bx0, by0, bw, bh) else { return };
    match mode {
        MosaicMode::Pixelate => imgutil::pixelate_region(&mut region, 0, 0, bw, bh, 14),
        MosaicMode::Blur => imgutil::blur_region(&mut region, 0, 0, bw, bh, 8),
        MosaicMode::Solid => imgutil::fill_rect(&mut region, 0.0, 0.0, bw as f32, bh as f32, [128, 128, 128], 1.0),
    }
    let mut stamp = |cx: f32, cy: f32| {
        let lx = cx - bx0 as f32;
        let ly = cy - by0 as f32;
        let ix0 = ((lx - radius).floor() as i32).max(0);
        let iy0 = ((ly - radius).floor() as i32).max(0);
        let ix1 = ((lx + radius).ceil() as i32).min(bw);
        let iy1 = ((ly + radius).ceil() as i32).min(bh);
        for yy in iy0..iy1 {
            for xx in ix0..ix1 {
                let dx = xx as f32 + 0.5 - lx;
                let dy = yy as f32 + 0.5 - ly;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist > radius + 0.5 {
                    continue;
                }
                let cov = (radius + 0.5 - dist).clamp(0.0, 1.0);
                let sp = region.get_pixel(xx as u32, yy as u32);
                let dp = img.get_pixel_mut((bx0 + xx) as u32, (by0 + yy) as u32);
                if cov >= 0.999 {
                    dp[0] = sp[0];
                    dp[1] = sp[1];
                    dp[2] = sp[2];
                    dp[3] = 255;
                } else {
                    dp[0] = (dp[0] as f32 + (sp[0] as f32 - dp[0] as f32) * cov).round().clamp(0.0, 255.0) as u8;
                    dp[1] = (dp[1] as f32 + (sp[1] as f32 - dp[1] as f32) * cov).round().clamp(0.0, 255.0) as u8;
                    dp[2] = (dp[2] as f32 + (sp[2] as f32 - dp[2] as f32) * cov).round().clamp(0.0, 255.0) as u8;
                    dp[3] = 255;
                }
            }
        }
    };
    let step = (radius * 0.35).max(1.5);
    if pts.len() == 1 {
        stamp(pts[0].x, pts[0].y);
    }
    for w in pts.windows(2) {
        let dx = w[1].x - w[0].x;
        let dy = w[1].y - w[0].y;
        let len = (dx * dx + dy * dy).sqrt();
        let n = ((len / step).ceil() as i32).max(1);
        for k in 0..=n {
            let t = k as f32 / n as f32;
            stamp(w[0].x + dx * t, w[0].y + dy * t);
        }
    }
}

/// 文字：纯色绘制（无投影/描边）
fn draw_text_styled(img: &mut RgbaImage, ox: i32, oy: i32, text: &str, color: [u8; 3], size: f32) {
    let mask = text::text_mask("微软雅黑", size, text);
    if mask.is_empty() {
        return;
    }
    text::blend_mask(img, ox, oy, &mask, color, 1.0);
}

impl Shape {
    pub fn draw(&self, img: &mut RgbaImage) {
        match self {
            Shape::Rect { r, color, width } => {
                let (x, y, w, h) = (r.x as f32, r.y as f32, r.w as f32, r.h as f32);
                let rad = (w.min(h) * 0.10).clamp(2.0, 12.0);
                // 纯色线条，无阴影/描边
                imgutil::stroke_round_rect(img, x, y, w, h, rad, *color, *width, 1.0);
            }
            Shape::Ellipse { r, color, width } => {
                let (x, y, w, h) = (r.x as f32, r.y as f32, r.w as f32, r.h as f32);
                imgutil::ellipse_outline(img, x, y, w, h, *color, *width, 1.0);
            }
            Shape::Arrow { p0, p1, color, width } => {
                draw_arrow_styled(img, *p0, *p1, *color, *width);
            }
            Shape::Pen { pts, color, width } => {
                imgutil::polyline(img, pts, *color, *width, 1.0);
            }
            Shape::Highlighter { pts, color, width } => {
                imgutil::polyline(img, pts, *color, *width, 0.36);
            }
            Shape::Text { pos, text, color, size } => {
                draw_text_styled(img, pos.x.round() as i32, pos.y.round() as i32, text, *color, *size);
            }
            Shape::Mosaic { r, mode } => {
                if r.w <= 0 || r.h <= 0 {
                    return;
                }
                match mode {
                    MosaicMode::Pixelate => imgutil::pixelate_region(img, r.x, r.y, r.w, r.h, 14),
                    MosaicMode::Blur => imgutil::blur_region(img, r.x, r.y, r.w, r.h, 8),
                    MosaicMode::Solid => imgutil::fill_rect(img, r.x as f32, r.y as f32, r.w as f32, r.h as f32, [128, 128, 128], 1.0),
                }
            }
            Shape::MosaicStroke { pts, radius, mode } => {
                draw_mosaic_stroke(img, pts, *radius, *mode);
            }
            Shape::Number { pos, num, color } => {
                let r = NUM_RADIUS;
                // 纯色圆点 + 白色细环（不加投影）
                imgutil::dot(img, *pos, r + 2.4, [255, 255, 255], 0.95);
                imgutil::dot(img, *pos, r + 0.6, *color, 1.0);
                // 内部高光
                imgutil::dot(img, Pt::new(pos.x - r * 0.22, pos.y - r * 0.26), r * 0.62, [255, 255, 255], 0.16);
                let s = num.to_string();
                let size = if s.len() > 1 { 16.0 } else { 19.0 };
                let mask = text::text_mask("Segoe UI", size, &s);
                if !mask.is_empty() {
                    let ox = (pos.x - mask.w as f32 / 2.0).round() as i32;
                    let oy = (pos.y - mask.h as f32 / 2.0).round() as i32;
                    text::blend_mask(img, ox, oy, &mask, [255, 255, 255], 1.0);
                }
            }
            Shape::Spotlight { r } => {
                if r.w <= 0 || r.h <= 0 {
                    return;
                }
                imgutil::dim_outside_ellipse(img, r.cx(), r.cy(), (r.w as f32 / 2.0).max(1.0), (r.h as f32 / 2.0).max(1.0), 0.58, 18.0);
                imgutil::ellipse_outline(img, r.x as f32, r.y as f32, r.w as f32, r.h as f32, [10, 12, 20], 4.4, 0.55);
                imgutil::ellipse_outline(img, r.x as f32, r.y as f32, r.w as f32, r.h as f32, [255, 255, 255], 2.2, 0.95);
            }
            Shape::Magnifier { r, zoom } => {
                draw_magnifier(img, *r, *zoom);
            }
        }
    }

    pub fn bbox(&self) -> (f32, f32, f32, f32) {
        match self {
            Shape::Rect { r, .. } | Shape::Ellipse { r, .. } | Shape::Mosaic { r, .. } | Shape::Spotlight { r } => (r.x as f32, r.y as f32, (r.x + r.w) as f32, (r.y + r.h) as f32),
            Shape::Magnifier { r, .. } => (r.x as f32, r.y as f32, (r.x + r.w) as f32, (r.y + r.h) as f32),
            Shape::Arrow { p0, p1, width, .. } => {
                let pad = (width * 5.0 + 8.0).max(18.0);
                (p0.x.min(p1.x) - pad, p0.y.min(p1.y) - pad, p0.x.max(p1.x) + pad, p0.y.max(p1.y) + pad)
            }
            Shape::Pen { pts, width, .. } | Shape::Highlighter { pts, width, .. } => {
                let mut x0 = f32::MAX;
                let mut y0 = f32::MAX;
                let mut x1 = f32::MIN;
                let mut y1 = f32::MIN;
                for p in pts {
                    x0 = x0.min(p.x);
                    y0 = y0.min(p.y);
                    x1 = x1.max(p.x);
                    y1 = y1.max(p.y);
                }
                if pts.is_empty() {
                    (0.0, 0.0, 0.0, 0.0)
                } else {
                    (x0 - width, y0 - width, x1 + width, y1 + width)
                }
            }
            Shape::MosaicStroke { pts, radius, .. } => {
                let mut x0 = f32::MAX;
                let mut y0 = f32::MAX;
                let mut x1 = f32::MIN;
                let mut y1 = f32::MIN;
                for p in pts {
                    x0 = x0.min(p.x);
                    y0 = y0.min(p.y);
                    x1 = x1.max(p.x);
                    y1 = y1.max(p.y);
                }
                if pts.is_empty() {
                    (0.0, 0.0, 0.0, 0.0)
                } else {
                    (x0 - radius, y0 - radius, x1 + radius, y1 + radius)
                }
            }
            Shape::Text { pos, text, size, .. } => {
                let mask = text::text_mask("微软雅黑", *size, text);
                (pos.x, pos.y, pos.x + mask.w as f32, pos.y + mask.h as f32)
            }
            Shape::Number { pos, .. } => (pos.x - NUM_RADIUS, pos.y - NUM_RADIUS, pos.x + NUM_RADIUS, pos.y + NUM_RADIUS),
        }
    }

    pub fn hit(&self, p: Pt) -> bool {
        let (x0, y0, x1, y1) = self.bbox();
        p.x >= x0 - 4.0 && p.y >= y0 - 4.0 && p.x <= x1 + 4.0 && p.y <= y1 + 4.0
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        match self {
            Shape::Rect { r, .. } | Shape::Ellipse { r, .. } | Shape::Mosaic { r, .. } | Shape::Spotlight { r } | Shape::Magnifier { r, .. } => {
                r.x += dx.round() as i32;
                r.y += dy.round() as i32;
            }
            Shape::Arrow { p0, p1, .. } => {
                p0.x += dx;
                p0.y += dy;
                p1.x += dx;
                p1.y += dy;
            }
            Shape::Pen { pts, .. } | Shape::Highlighter { pts, .. } | Shape::MosaicStroke { pts, .. } => {
                for p in pts {
                    p.x += dx;
                    p.y += dy;
                }
            }
            Shape::Text { pos, .. } => {
                pos.x += dx;
                pos.y += dy;
            }
            Shape::Number { pos, .. } => {
                pos.x += dx;
                pos.y += dy;
            }
        }
    }

    /// 按比例缩放整个图形（整图缩放显示时，把画布坐标下的预览图形映射到显示坐标）
    pub fn scale(&mut self, s: f32) {
        if (s - 1.0).abs() < 0.0001 {
            return;
        }
        match self {
            Shape::Rect { r, .. } | Shape::Ellipse { r, .. } | Shape::Mosaic { r, .. } | Shape::Spotlight { r } | Shape::Magnifier { r, .. } => {
                r.x = (r.x as f32 * s).round() as i32;
                r.y = (r.y as f32 * s).round() as i32;
                r.w = (r.w as f32 * s).round().max(1.0) as i32;
                r.h = (r.h as f32 * s).round().max(1.0) as i32;
            }
            Shape::Arrow { p0, p1, width, .. } => {
                p0.x *= s;
                p0.y *= s;
                p1.x *= s;
                p1.y *= s;
                *width = (*width * s).max(1.0);
            }
            Shape::Pen { pts, width, .. } | Shape::Highlighter { pts, width, .. } => {
                for p in pts.iter_mut() {
                    p.x *= s;
                    p.y *= s;
                }
                *width = (*width * s).max(1.0);
            }
            Shape::MosaicStroke { pts, radius, .. } => {
                for p in pts.iter_mut() {
                    p.x *= s;
                    p.y *= s;
                }
                *radius = (*radius * s).max(2.0);
            }
            Shape::Text { pos, size, .. } => {
                pos.x *= s;
                pos.y *= s;
                *size = (*size * s).max(6.0);
            }
            Shape::Number { pos, .. } => {
                pos.x *= s;
                pos.y *= s;
            }
        }
    }

    /// 文本右下角缩放句柄位置
    pub fn text_handle(&self) -> Option<(f32, f32)> {
        if let Shape::Text { text, size, .. } = self {
            let (_, _, x1, y1) = self.bbox();
            let _ = (text, size);
            Some((x1, y1))
        } else {
            None
        }
    }
}

/// 箭头：纯色、抗锯齿；杆为圆头粗线，头部是实心飞镖形（后掠两翼 + 内凹缺口），轮廓利落
/// grow：轮廓整体外扩的像素数（0 = 本体；>0 用于选中时画贴边描边）
fn draw_arrow_geom(img: &mut RgbaImage, p0: Pt, p1: Pt, color: [u8; 3], width: f32, grow: f32) {
    let dx = p1.x - p0.x;
    let dy = p1.y - p0.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 2.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let nx = -uy;
    let ny = ux;
    // 外扩时尖端沿方向再伸出 grow，头和杆同步加粗
    let tip = Pt::new(p1.x + ux * grow, p1.y + uy * grow);
    let w = width + grow * 2.0;
    let len_e = len + grow;
    let head_len = (w * 5.0 + 4.0).max(17.0).min(len_e * 0.94);
    let head_half = head_len * (0.44 + if grow > 0.0 { 0.055 } else { 0.0 });
    let notch = head_len * 0.68;
    let shaft_w = (w * 1.05).max(1.4);
    // 杆画到缺口内侧一点，保证与头部无缝衔接
    let shaft_end = Pt::new(tip.x - ux * (head_len * 0.64), tip.y - uy * (head_len * 0.64));
    imgutil::line(img, p0, shaft_end, color, shaft_w, 1.0);
    // 头部：尖端 → 右翼 → 内凹缺口 → 左翼
    let barb_r = Pt::new(tip.x - ux * head_len + nx * head_half, tip.y - uy * head_len + ny * head_half);
    let back = Pt::new(tip.x - ux * notch, tip.y - uy * notch);
    let barb_l = Pt::new(tip.x - ux * head_len - nx * head_half, tip.y - uy * head_len - ny * head_half);
    imgutil::fill_polygon_aa(img, &[tip, barb_r, back, barb_l], color, 1.0);
}

fn draw_arrow_styled(img: &mut RgbaImage, p0: Pt, p1: Pt, color: [u8; 3], width: f32) {
    draw_arrow_geom(img, p0, p1, color, width, 0.0);
}

/// 选中箭头时的贴边描边：外白内蓝两圈贴着箭头轮廓，不画矩形框
/// 坐标均为显示坐标；width 为显示线宽，grow 基础宽度随显示缩放传入
pub fn draw_arrow_halo(img: &mut RgbaImage, p0: Pt, p1: Pt, color: [u8; 3], width: f32, sc: f32) {
    let outer = (4.0 * sc).max(2.2);
    let inner = (2.0 * sc).max(1.1);
    draw_arrow_geom(img, p0, p1, [255, 255, 255], width, outer);
    draw_arrow_geom(img, p0, p1, crate::ui::ACCENT, width, inner);
    draw_arrow_geom(img, p0, p1, color, width, 0.0);
}

fn draw_magnifier(img: &mut RgbaImage, r: RectI, zoom: f32) {
    if r.w < 4 || r.h < 4 {
        return;
    }
    let src = imgutil::crop_clamped(img, r.x, r.y, r.w, r.h);
    let Some(src) = src else { return };
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let nw = (r.w as f32 * zoom).round().max(1.0) as i32;
    let nh = (r.h as f32 * zoom).round().max(1.0) as i32;
    // 目标位置：优先放到选区右侧，放不下则放到左侧，再不行放下面
    let gap = 12;
    let (mut dx, mut dy) = (r.x + r.w + gap, r.y);
    if dx + nw > iw {
        dx = r.x - gap - nw;
    }
    if dx < 0 {
        dx = (r.x + r.w + gap).min(iw - nw).max(0);
        dy = r.y + r.h + gap;
        if dy + nh > ih {
            dy = r.y - gap - nh;
        }
    }
    if dy < 0 {
        dy = 0;
    }
    if dx < 0 {
        dx = 0;
    }
    let zoomed = imgutil::resize(&src, nw as u32, nh as u32, image::imageops::FilterType::Triangle);
    // 项目投影
    imgutil::shadow_round(img, dx as f32, dy as f32, nw as f32, nh as f32, 12.0, 6.0, 3.0, 0.55);
    let (x0, y0) = (dx.max(0), dy.max(0));
    let (x1, y1) = ((dx + nw).min(iw), (dy + nh).min(ih));
    for yy in y0..y1 {
        for xx in x0..x1 {
            let sx = (xx - dx) as u32;
            let sy = (yy - dy) as u32;
            if sx < zoomed.width() && sy < zoomed.height() {
                let p = zoomed.get_pixel(sx, sy);
                let d = img.get_pixel_mut(xx as u32, yy as u32);
                d[0] = p[0];
                d[1] = p[1];
                d[2] = p[2];
                d[3] = 255;
            }
        }
    }
    // 圆角投影卡片边框 + 源区域框
    imgutil::stroke_round_rect(img, dx as f32, dy as f32, nw as f32, nh as f32, 12.0, [10, 12, 20], 4.5, 0.6);
    imgutil::stroke_round_rect(img, dx as f32, dy as f32, nw as f32, nh as f32, 12.0, [255, 255, 255], 2.0, 0.98);
    imgutil::stroke_round_rect(img, r.x as f32, r.y as f32, r.w as f32, r.h as f32, 4.0, [10, 12, 20], 3.6, 0.5);
    imgutil::stroke_round_rect(img, r.x as f32, r.y as f32, r.w as f32, r.h as f32, 4.0, [56, 189, 248], 1.8, 0.95);
}