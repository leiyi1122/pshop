//! 文字光栅化（ab_glyph）：支持任意 Windows 系统字体、中文、自动描边
use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use image::RgbaImage;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

thread_local! {
    static FONT_CACHE: RefCell<HashMap<String, Option<Rc<FontVec>>>> = RefCell::new(HashMap::new());
    static MASK_CACHE: RefCell<HashMap<(String, u32, String), TextMask>> = RefCell::new(HashMap::new());
}

pub fn font_files(family: &str) -> Vec<PathBuf> {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let fonts = PathBuf::from(windir).join("Fonts");
    let f = match family {
        // ---- 手写 / 花体 / 装饰（艺术字） ----
        "Segoe Script" | "Segoe Script 手写" => vec!["segoesc.ttf", "segoescb.ttf", "msyh.ttc"],
        "Ink Free" | "墨水手写" => vec!["inkfree.ttf", "segoesc.ttf", "msyh.ttc"],
        "MV Boli" => vec!["mvboli.ttf", "segoesc.ttf", "msyh.ttc"],
        "Bradley Hand" | "Bradley Hand ITC" => vec!["BRADHITC.TTF", "bradhitc.ttf", "segoesc.ttf", "msyh.ttc"],
        "Lucida Handwriting" => vec!["LHANDW.TTF", "lhandw.ttf", "segoesc.ttf", "msyh.ttc"],
        "Mistral" => vec!["MISTRAL.TTF", "mistral.ttf", "segoesc.ttf", "msyh.ttc"],
        "Freestyle Script" => vec!["FRSCRIPT.TTF", "frscript.ttf", "segoesc.ttf", "msyh.ttc"],
        "Gabriola" => vec!["gabriola.ttf", "georgia.ttf", "msyh.ttc"],
        "华文行楷" | "STXingkai" => vec!["STXINGKA.TTF", "stxingka.ttf", "STKAITI.TTF", "simkai.ttf", "msyh.ttc"],
        "华文新魏" | "STXinwei" => vec!["STXINWEI.TTF", "stxinwei.ttf", "STXINGKA.TTF", "msyh.ttc"],
        "方正舒体" | "FZShuTi" => vec!["FZSTK.TTF", "fzstk.ttf", "STXINGKA.TTF", "msyh.ttc"],
        "隶书" | "LiSu" => vec!["SIMLI.TTF", "simli.ttf", "msyh.ttc"],
        // ---- 常规字体（仍是老配置的兼容项） ----
        "微软雅黑" | "Microsoft YaHei" | "Microsoft YaHei UI" => vec!["msyh.ttc", "msyh.ttf", "simsun.ttc"],
        "宋体" | "SimSun" => vec!["simsun.ttc", "simsun.ttf", "msyh.ttc"],
        "黑体" | "SimHei" => vec!["simhei.ttf", "msyh.ttc", "simsun.ttc"],
        "楷体" | "KaiTi" => vec!["simkai.ttf", "simsun.ttc", "msyh.ttc"],
        "Consolas" => vec!["consola.ttf", "consolab.ttf", "msyh.ttc"],
        "Bahnschrift" => vec!["bahnschrift.ttf", "segoeui.ttf", "msyh.ttc"],
        "Segoe UI" => vec!["segoeui.ttf", "msyh.ttc"],
        "Georgia" => vec!["georgia.ttf", "msyh.ttc"],
        "Arial" => vec!["arial.ttf", "msyh.ttc"],
        other => vec![other, "msyh.ttc", "simsun.ttc"],
    };
    let mut out = Vec::new();
    for n in f {
        let p = fonts.join(n);
        if p.exists() {
            out.push(p);
        }
    }
    out
}

fn load_font(family: &str) -> Option<Rc<FontVec>> {
    let key = family.to_string();
    if let Some(hit) = FONT_CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return hit;
    }
    let mut loaded: Option<Rc<FontVec>> = None;
    for p in font_files(family) {
        if let Ok(data) = std::fs::read(&p) {
            // ttc 取第 0 个字面；ttf 可直接解析
            if let Ok(f) = FontVec::try_from_vec_and_index(data.clone(), 0) {
                loaded = Some(Rc::new(f));
                break;
            }
            if let Ok(f) = FontVec::try_from_vec(data) {
                loaded = Some(Rc::new(f));
                break;
            }
        }
    }
    FONT_CACHE.with(|c| c.borrow_mut().insert(key, loaded.clone()));
    loaded
}

#[derive(Clone)]
pub struct TextMask {
    pub w: u32,
    pub h: u32,
    pub data: Vec<f32>,
}

impl TextMask {
    pub fn empty() -> Self {
        Self { w: 0, h: 0, data: Vec::new() }
    }
    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }
}

/// 渲染文字覆盖度蒙版（0~1）。空串返回空蒙版。带小容量缓存，避免浮层每帧重复光栅化同一条提示/标签。
pub fn text_mask(family: &str, size: f32, text: &str) -> TextMask {
    if text.is_empty() || size <= 0.0 {
        return TextMask::empty();
    }
    // 字号取整像素：ab_glyph 无字体微调，分数像素尺寸会让界面文字发虚
    let size = if size >= 9.0 { size.round() } else { size };
    let key = (family.to_string(), size.to_bits(), text.to_string());
    if let Some(m) = MASK_CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return m;
    }
    let m = text_mask_uncached(family, size, text);
    MASK_CACHE.with(|c| {
        let mut map = c.borrow_mut();
        if map.len() >= 32 {
            map.clear();
        }
        map.insert(key, m.clone());
    });
    m
}

fn text_mask_uncached(family: &str, size: f32, text: &str) -> TextMask {
    let Some(font) = load_font(family) else { return TextMask::empty() };
    let scale = PxScale::from(size);
    let scaled = font.as_scaled(scale);
    let ascent = scaled.ascent();
    let descent = -scaled.descent();
    let pad = (size * 0.22).ceil().max(4.0) as i32;
    // 逐字排版
    let mut glyphs = Vec::new();
    let mut pen_x = 0.0f32;
    let mut prev: Option<ab_glyph::GlyphId> = None;
    for ch in text.chars() {
        let gid = font.glyph_id(ch);
        if let Some(p) = prev {
            pen_x += scaled.kern(p, gid);
        }
        let adv = scaled.h_advance(gid);
        glyphs.push((gid, pen_x));
        pen_x += adv;
        prev = Some(gid);
    }
    let text_w = pen_x.ceil().max(1.0) as i32;
    let line_h = (ascent + descent).ceil().max(1.0) as i32;
    let w = (text_w + pad * 2) as u32;
    let h = (line_h + pad * 2) as u32;
    if (w as u64) * (h as u64) > 64_000_000 {
        return TextMask::empty();
    }
    let mut data = vec![0.0f32; (w * h) as usize];
    let baseline = pad as f32 + ascent;
    for (gid, gx) in glyphs {
        let glyph = gid.with_scale_and_position(scale, ab_glyph::point(gx + pad as f32, baseline));
        if let Some(og) = font.outline_glyph(glyph) {
            let b = og.px_bounds();
            og.draw(|x, y, c| {
                let px = b.min.x as i32 + x as i32;
                let py = b.min.y as i32 + y as i32;
                if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                    let idx = (py as u32 * w + px as u32) as usize;
                    let v = data[idx] + c;
                    data[idx] = v.min(1.0);
                }
            });
        }
    }
    TextMask { w, h, data }
}

/// 文字宽度（不含两侧留白），用于平铺间距等
pub fn measure_advance(family: &str, size: f32, text: &str) -> f32 {
    let m = text_mask(family, size, text);
    if m.is_empty() {
        return 0.0;
    }
    let pad = (size * 0.22).ceil().max(4.0) * 2.0;
    (m.w as f32 - pad).max(0.0)
}

pub fn dilate_mask(mask: &TextMask, r: i32) -> TextMask {
    if mask.is_empty() || r <= 0 {
        return mask.clone();
    }
    let (w, h) = (mask.w as i32, mask.h as i32);
    let r = r.min(8);
    let mut tmp = vec![0.0f32; mask.data.len()];
    // 横向最大值
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let a = (x - r).max(0);
            let b = (x + r).min(w - 1);
            let mut m = 0.0f32;
            for k in a..=b {
                let v = mask.data[(row + k) as usize];
                if v > m {
                    m = v;
                }
            }
            tmp[(row + x) as usize] = m;
        }
    }
    let mut out = vec![0.0f32; mask.data.len()];
    for y in 0..h {
        let a = (y - r).max(0);
        let b = (y + r).min(h - 1);
        for x in 0..w {
            let mut m = 0.0f32;
            for k in a..=b {
                let v = tmp[(k * w + x) as usize];
                if v > m {
                    m = v;
                }
            }
            out[(y * w + x) as usize] = m;
        }
    }
    TextMask { w: mask.w, h: mask.h, data: out }
}

pub fn blend_mask(img: &mut RgbaImage, ox: i32, oy: i32, mask: &TextMask, rgb: [u8; 3], alpha: f32) {
    if mask.is_empty() || alpha <= 0.0 {
        return;
    }
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    for y in 0..mask.h as i32 {
        let dy = oy + y;
        if dy < 0 || dy >= ih {
            continue;
        }
        for x in 0..mask.w as i32 {
            let dx = ox + x;
            if dx < 0 || dx >= iw {
                continue;
            }
            let cov = mask.data[(y as u32 * mask.w + x as u32) as usize];
            if cov <= 0.0 {
                continue;
            }
            let a = (cov * alpha).min(1.0);
            let p = img.get_pixel_mut(dx as u32, dy as u32);
            let inv = 1.0 - a;
            p[0] = (p[0] as f32 * inv + rgb[0] as f32 * a).round() as u8;
            p[1] = (p[1] as f32 * inv + rgb[1] as f32 * a).round() as u8;
            p[2] = (p[2] as f32 * inv + rgb[2] as f32 * a).round() as u8;
            p[3] = 255;
        }
    }
}

/// 自动描边颜色：亮字用深描边，暗字用浅描边
pub fn auto_stroke_color(fill: [u8; 3]) -> [u8; 3] {
    let l = 0.299 * fill[0] as f32 + 0.587 * fill[1] as f32 + 0.114 * fill[2] as f32;
    if l > 128.0 {
        [0, 0, 0]
    } else {
        [255, 255, 255]
    }
}

/// 在 RGBA 图像上绘制一行文字（左上角为 ox, oy，含内边距）。返回占用尺寸 (宽, 高)。
pub fn draw_text(img: &mut RgbaImage, ox: i32, oy: i32, text: &str, family: &str, size: f32, color: [u8; 3], alpha: f32, stroke: bool) -> (u32, u32) {
    let mask = text_mask(family, size, text);
    if mask.is_empty() {
        return (0, 0);
    }
    if stroke {
        let r = ((size * 0.085).round() as i32).clamp(1, 4);
        let dm = dilate_mask(&mask, r);
        blend_mask(img, ox, oy, &dm, auto_stroke_color(color), (alpha * 0.85).min(1.0));
    }
    blend_mask(img, ox, oy, &mask, color, alpha);
    (mask.w, mask.h)
}

/// 文字蒙版可绘制区域（去掉内边距后的内容宽高，用于布局测量）
pub fn mask_content_size(size: f32, mask: &TextMask) -> (f32, f32) {
    let pad2 = (size * 0.22).ceil().max(4.0) * 2.0;
    ((mask.w as f32 - pad2).max(0.0), (mask.h as f32 - pad2).max(0.0))
}

/// 字体显示名列表（设置界面用）
pub const FONT_FAMILIES: &[&str] = &[
    "华文行楷",
    "Segoe Script",
    "Ink Free",
    "MV Boli",
    "Bradley Hand",
    "Lucida Handwriting",
    "Mistral",
    "Freestyle Script",
    "华文新魏",
    "方正舒体",
    "隶书",
    "Gabriola",
    "微软雅黑",
    "楷体",
    "Consolas",
    "Segoe UI",
    "Georgia",
    "Arial",
];

/// 时间戳默认字体：真正的艺术字（行楷手写），不是系统无衬线
pub const DEFAULT_WM_FONT: &str = "华文行楷";

/// 旧版本默认字体（读到这些值时迁移到 DEFAULT_WM_FONT，否则用户升级后看到的还是“常见字体”）
pub const LEGACY_WM_FONTS: &[&str] = &["微软雅黑", "Microsoft YaHei", "Bahnschrift", "Segoe UI", "Arial"];