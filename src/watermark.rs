//! 时间戳水印：把时间“烧”进截图像素，作为最终合成的一部分，不可后期撤销/篡改
use crate::config::{WmMode, WatermarkConfig};
use crate::imgutil;
use crate::text;
use crate::win::Timestamp;
use image::RgbaImage;

/// 支持 token：{yyyy} {yy} {MM} {dd} {HH} {mm} {ss} {SSS}；{unix} {unix_ms}
pub fn format_tokens(tpl: &str, ts: &Timestamp) -> String {
    let mut out = tpl.to_string();
    let reps: [(&str, String); 11] = [
        ("{yyyy}", format!("{:04}", ts.year)),
        ("{yy}", format!("{:02}", ts.year % 100)),
        ("{MM}", format!("{:02}", ts.month)),
        ("{dd}", format!("{:02}", ts.day)),
        ("{HH}", format!("{:02}", ts.hour)),
        ("{mm}", format!("{:02}", ts.minute)),
        ("{ss}", format!("{:02}", ts.second)),
        ("{SSS}", format!("{:03}", ts.ms)),
        ("{unix}", format!("{}", ts.unix_secs)),
        ("{unix_ms}", format!("{}", ts.unix_millis)),
        ("{dow}", "一二三四五六日".chars().nth((ts.weekday % 7) as usize).unwrap_or('一').to_string()),
    ];
    for (k, v) in reps {
        if out.contains(k) {
            out = out.replace(k, &v);
        }
    }
    out
}

pub fn datetime_text(cfg: &WatermarkConfig, ts: &Timestamp) -> String {
    format_tokens(&cfg.date_format, ts)
}

pub fn unix_text(cfg: &WatermarkConfig, ts: &Timestamp) -> String {
    if cfg.unix_millis {
        format!("{}", ts.unix_millis)
    } else {
        format!("{}", ts.unix_secs)
    }
}

/// 按排版模式生成要显示的行（已附加前后缀）
pub fn watermark_lines(cfg: &WatermarkConfig, ts: &Timestamp) -> Vec<String> {
    let mut lines: Vec<String> = match cfg.mode {
        WmMode::DateTime => vec![datetime_text(cfg, ts)],
        WmMode::Unix => vec![unix_text(cfg, ts)],
        WmMode::Both => vec![datetime_text(cfg, ts), unix_text(cfg, ts)],
    };
    let prefix = cfg.prefix.trim();
    let suffix = cfg.suffix.trim();
    if let Some(first) = lines.first_mut() {
        if !prefix.is_empty() {
            *first = format!("{} {}", prefix, first);
        }
    }
    if let Some(last) = lines.last_mut() {
        if !suffix.is_empty() {
            *last = format!("{} {}", last, suffix);
        }
    }
    lines
}

struct Rendered {
    mask: text::TextMask,
}
impl Rendered {
    fn w(&self) -> f32 {
        self.mask.w as f32
    }
    fn h(&self) -> f32 {
        self.mask.h as f32
    }
}

fn render_internal(img: &mut RgbaImage, cfg: &WatermarkConfig, ts: &Timestamp) {
    let lines = watermark_lines(cfg, ts);
    if lines.is_empty() {
        return;
    }
    let family = cfg.font_family.as_str();
    let size = cfg.font_size.clamp(6.0, 400.0);
    let rendered: Vec<Rendered> = lines
        .iter()
        .map(|l| Rendered { mask: text::text_mask(family, size, l) })
        .filter(|r| !r.mask.is_empty())
        .collect();
    if rendered.is_empty() {
        return;
    }
    let spacing = cfg.line_spacing.max(0.0);
    let block_w = rendered.iter().map(|r| r.w()).fold(0.0, f32::max);
    let block_h: f32 = rendered.iter().map(|r| r.h()).sum::<f32>() + spacing * (rendered.len() as f32 - 1.0);
    let opacity = cfg.opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return;
    }
    let iw = img.width() as i32;
    let ih = img.height() as i32;
    let stroke_r = ((size * 0.085).round() as i32).clamp(1, 4);
    let stroke_rgb = text::auto_stroke_color(cfg.color);

    let draw_one = |img: &mut RgbaImage, ox: i32, oy: i32, r: &Rendered| {
        if cfg.stroke {
            let dm = text::dilate_mask(&r.mask, stroke_r);
            text::blend_mask(img, ox, oy, &dm, stroke_rgb, (opacity * 0.85).min(1.0));
        }
        text::blend_mask(img, ox, oy, &r.mask, cfg.color, opacity);
    };

    if cfg.tiled {
        // 斜向平铺：逐行向下排列，每行整体向右斜移 slant
        let dx = (block_w + size * 6.0).max(120.0);
        let dy = (block_h + size * 4.0).max(80.0);
        let slant = dy * 0.65;
        let tw = block_w.ceil() as i32;
        let th = block_h.ceil() as i32;
        let dx_i = dx as i32;
        let max_rows = (ih as f32 / dy).ceil() as i32 + 2;
        for row in 0..max_rows {
            let row_y = (row as f32 * dy) as i32 - th;
            let shift = (row as f32 * slant) as i32;
            let c_min = ((-tw - shift) as f32 / dx_i as f32).ceil() as i32;
            let c_max = ((iw - shift) as f32 / dx_i as f32).floor() as i32;
            for col in c_min..=c_max {
                let col_x = col * dx_i + shift;
                let mut ly = row_y;
                for r in &rendered {
                    let lx = col_x + ((block_w - r.w()) / 2.0) as i32;
                    if lx + r.mask.w as i32 > 0 && lx < iw && ly + r.mask.h as i32 > 0 && ly < ih {
                        draw_one(img, lx, ly, r);
                    }
                    ly += (r.h() + spacing) as i32;
                }
            }
        }
    } else {
        // 现代徽章样式
        let (iw, ih) = (img.width() as i32, img.height() as i32);
        if let Some(layer) = badge_layer(cfg, ts) {
            let (bx, by) = badge_origin(cfg, iw, ih, layer.width() as i32, layer.height() as i32);
            imgutil::blend_layer(img, &layer, bx, by, opacity);
        } else {
            // 兜底：旧位置分支（不会走到这里，因为 rendered 非空，但没有可用 mask 时）
        }
        let _ = (iw, ih);
    }
}

fn base_y_correction() -> i32 {
    0
}

// ---------------- 现代徽章样式时间戳（预乘 alpha 图层，支持编辑器内拖动重定位） ----------------

/// 徽章图层四周留给投影的边距
pub const BADGE_MARGIN: i32 = 8;

struct Layer {
    w: i32,
    h: i32,
    buf: Vec<[f32; 4]>, // 预乘 RGB(0..255) + alpha(0..1)
}

impl Layer {
    fn new(w: i32, h: i32) -> Self {
        Self { w, h, buf: vec![[0.0; 4]; (w.max(1) * h.max(1)) as usize] }
    }
    #[inline]
    fn over(&mut self, x: i32, y: i32, rgb: [u8; 3], a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        let a = a.min(1.0);
        let inv = 1.0 - a;
        let d = &mut self.buf[(y * self.w + x) as usize];
        d[0] = d[0] * inv + rgb[0] as f32 * a;
        d[1] = d[1] * inv + rgb[1] as f32 * a;
        d[2] = d[2] * inv + rgb[2] as f32 * a;
        d[3] = d[3] * inv + a;
    }
    fn mask(&mut self, ox: i32, oy: i32, m: &text::TextMask, rgb: [u8; 3], alpha: f32) {
        for y in 0..m.h as i32 {
            for x in 0..m.w as i32 {
                let c = m.data[(y as u32 * m.w + x as u32) as usize];
                if c > 0.0 {
                    self.over(ox + x, oy + y, rgb, c * alpha);
                }
            }
        }
    }
    fn to_rgba(&self) -> RgbaImage {
        let mut data = vec![0u8; (self.w.max(1) * self.h.max(1) * 4) as usize];
        for (i, p) in self.buf.iter().enumerate() {
            let a = p[3].clamp(0.0, 1.0);
            if a <= 0.001 {
                continue;
            }
            data[i * 4] = (p[0] / a).round().clamp(0.0, 255.0) as u8;
            data[i * 4 + 1] = (p[1] / a).round().clamp(0.0, 255.0) as u8;
            data[i * 4 + 2] = (p[2] / a).round().clamp(0.0, 255.0) as u8;
            data[i * 4 + 3] = (a * 255.0).round() as u8;
        }
        RgbaImage::from_raw(self.w.max(1) as u32, self.h.max(1) as u32, data).unwrap_or_else(|| RgbaImage::new(1, 1))
    }
}

/// 生成时间戳图层（RGBA，统一透明度 = 1.0；调用方按 cfg.opacity 混合）。
/// 风格：无背景板、无边框——纯文字烧录，像相机原生时间戳直接“烙”在画面上：
/// 深色描边 + 柔和落影保证亮/暗背景都能读清，主行使用配置颜色，次行（Unix 时间）用强调色小字。
/// 返回 None 表示无内容可绘制。
pub fn badge_layer(cfg: &WatermarkConfig, ts: &Timestamp) -> Option<RgbaImage> {
    let lines = watermark_lines(cfg, ts);
    if lines.is_empty() {
        return None;
    }
    let family = cfg.font_family.as_str();
    let size = cfg.font_size.clamp(6.0, 400.0);
    struct LineMask {
        mask: text::TextMask,
        fs: f32,
        primary: bool,
    }
    let mut masks: Vec<LineMask> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let fs = if i == 0 { size } else { (size * 0.62).max(11.0) };
        let m = text::text_mask(family, fs, l);
        if !m.is_empty() {
            masks.push(LineMask { mask: m, fs, primary: i == 0 });
        }
    }
    if masks.is_empty() {
        return None;
    }
    // text_mask 自带上下 0.22*fs 留白，两行之间扣掉留白再加一点点间隙，避免两行分得太开
    let pad_of = |fs: f32| (fs * 0.22).ceil().max(4.0);
    let spacing = if masks.len() > 1 {
        let p_sum: f32 = (0..masks.len() - 1).map(|i| pad_of(masks[i].fs) + pad_of(masks[i + 1].fs)).sum::<f32>() / (masks.len() - 1) as f32;
        (cfg.line_spacing * 0.5 + size * 0.10 - p_sum).max(-size * 0.42)
    } else {
        0.0
    };
    let block_w = masks.iter().map(|r| r.mask.w as f32).fold(0.0f32, f32::max);
    let block_h: f32 = masks.iter().map(|r| r.mask.h as f32).sum::<f32>() + spacing * (masks.len() as f32 - 1.0);
    let m = BADGE_MARGIN;
    let lw = block_w.ceil() as i32 + m * 2;
    let lh = block_h.ceil().max(8.0) as i32 + m * 2;
    let mut layer = Layer::new(lw, lh);
    let accent = {
        // 次行沿用摄像机/相机时间戳的暖橙色，和主行形成主次关系
        let c = cfg.color;
        if imgutil::srgb_luma(c) > 140.0 {
            [255, 176, 46]
        } else {
            [56, 130, 246]
        }
    };
    let mut ly = m as f32;
    for lm in &masks {
        let rgb = if lm.primary { cfg.color } else { accent };
        // 居中排版（单行自然靠左）
        let lx = (m as f32 + ((block_w - lm.mask.w as f32) / 2.0).round()).round() as i32;
        let oy = ly.round() as i32;
        let out_r = ((lm.fs * 0.042).round() as i32).clamp(1, 3);
        // 0) 极淡的宽晕（让字体看起来“烙”在照片里，而不是浮在上面）
        let glow_r = ((lm.fs * 0.12).round() as i32).clamp(2, 6);
        if glow_r > out_r {
            let gm = text::dilate_mask(&lm.mask, glow_r);
            layer.mask(lx, oy + 1, &gm, [7, 9, 14], 0.20);
        }
        // 1) 极轻的落影（只下移 1px，避免出现“灰边光晕”）
        layer.mask(lx, oy + 1, &lm.mask, [0, 0, 0], 0.22);
        // 2) 细描边——像相机烧录字的墨线，保证亮背景上也能读清
        let dil = text::dilate_mask(&lm.mask, out_r);
        layer.mask(lx, oy, &dil, [4, 6, 10], 0.92);
        // 3) 字形主体：先薄薄一层 1px 扩张做“加粗”，艺术字（行楷/手写体）笔画细，
        //    没有这一步小字号会显得发灰、像描边空心字
        if lm.fs >= 18.0 {
            let bold = text::dilate_mask(&lm.mask, 1);
            layer.mask(lx, oy, &bold, rgb, 0.5);
        }
        layer.mask(lx, oy, &lm.mask, rgb, 1.0);
        ly += lm.mask.h as f32 + spacing;
    }
    Some(layer.to_rgba())
}

fn badge_pill_origin(cfg: &WatermarkConfig, iw: i32, ih: i32, pill_w: i32, pill_h: i32) -> (i32, i32) {
    let ox = cfg.offset_x.max(0);
    let oy = cfg.offset_y.max(0);
    let (mut bx, mut by) = match cfg.position {
        crate::config::WmPos::TopLeft => (ox, oy),
        crate::config::WmPos::TopRight => (iw - ox - pill_w, oy),
        crate::config::WmPos::BottomLeft => (ox, ih - oy - pill_h),
        crate::config::WmPos::BottomRight => (iw - ox - pill_w, ih - oy - pill_h),
        crate::config::WmPos::TopCenter => ((iw - pill_w) / 2, oy),
        crate::config::WmPos::BottomCenter => ((iw - pill_w) / 2, ih - oy - pill_h),
        crate::config::WmPos::Center => ((iw - pill_w) / 2, (ih - pill_h) / 2),
    };
    if bx < 0 {
        bx = 0;
    }
    if by < 0 {
        by = 0;
    }
    (bx, by)
}

/// 徽章图层左上角在图像内的坐标（图层含 BADGE_MARGIN 边距）
pub fn badge_origin(cfg: &WatermarkConfig, iw: i32, ih: i32, layer_w: i32, layer_h: i32) -> (i32, i32) {
    let (px, py) = badge_pill_origin(cfg, iw, ih, layer_w - BADGE_MARGIN * 2, layer_h - BADGE_MARGIN * 2);
    (px - BADGE_MARGIN, py - BADGE_MARGIN)
}

/// 把徽章图层合成到目标图像（编辑器/导出共用）
pub fn composite_badge(img: &mut RgbaImage, layer: &RgbaImage, ox: i32, oy: i32, opacity: f32) {
    imgutil::blend_layer(img, layer, ox, oy, opacity.clamp(0.0, 1.0));
}

/// 按配置把水印合成进图像（直接修改像素）。总开关关闭时不做任何事。
pub fn apply_watermark(img: &mut RgbaImage, cfg: &WatermarkConfig, ts: &Timestamp) {
    if !cfg.enabled || img.width() == 0 || img.height() == 0 {
        return;
    }
    render_internal(img, cfg, ts);
}

/// 生成设置界面用的预览图（渐变示例背景 + 水印）
pub fn preview(cfg: &WatermarkConfig, ts: &Timestamp, w: u32, h: u32) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let fx = x as f32 / w as f32;
            let fy = y as f32 / h as f32;
            // 左上亮、右下暗的渐变，同时检验亮暗背景可读性
            let l = ((1.0 - fx) * 0.75 + (1.0 - fy) * 0.25) * 255.0;
            let r = (l * 0.92 + 20.0 * fy).clamp(0.0, 255.0) as u8;
            let g = (l * 0.95).clamp(0.0, 255.0) as u8;
            let b = (l + fy * 30.0).clamp(0.0, 255.0) as u8;
            img.put_pixel(x, y, image::Rgba([r, g, b, 255]));
        }
    }
    // 几条示例内容线
    for i in 0..5 {
        imgutil::fill_rect(&mut img, 20.0, 24.0 + i as f32 * 22.0, (w as f32 * 0.45).min(220.0), 8.0, [90, 110, 140], 0.5);
    }
    // 预览区域较小：按区域高度自动缩放徽章字体，保证完整可见
    let mut c = cfg.clone();
    c.font_size = cfg.font_size.clamp(8.0, 20.0);
    for _ in 0..6 {
        if let Some(l) = badge_layer(&c, ts) {
            if l.width() as i32 <= w as i32 - 4 && l.height() as i32 <= h as i32 - 2 {
                break;
            }
        }
        c.font_size = (c.font_size * 0.84).max(7.0);
    }
    apply_watermark(&mut img, &c, ts);
    img
}