//! 离线 OCR：本地 PaddleOCR(PP-OCRv6 small) ONNX 模型 + RapidOCR 风格管线（rapidocr-core）
//! 仅在启用 `ocr` 特性时编译推理代码；模型文件放在程序目录 models/ 下，全程不联网。
use image::RgbaImage;

#[derive(Clone, Debug, Default)]
pub struct OcrWord {
    pub text: String,
    /// 源图坐标 x, y, w, h
    pub rect: [i32; 4],
}

#[derive(Clone, Debug, Default)]
pub struct OcrLine {
    pub text: String,
    pub rect: [i32; 4],
    pub score: f32,
    pub words: Vec<OcrWord>,
}

#[cfg(feature = "ocr")]
pub fn fetch_models() -> Result<String, String> {
    use rapidocr_core::config::PipelineConfig;
    use rapidocr_core::model::{model_set_by_name, ModelCache, ModelDownloadMode, DEFAULT_MODEL_SET_NAME};
    let dir = crate::config::models_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let cache = ModelCache::new(&dir);
    let ms = model_set_by_name(DEFAULT_MODEL_SET_NAME).ok_or_else(|| "未知模型集".to_string())?;
    let pipeline = PipelineConfig::full();
    cache.ensure_model_set_for_pipeline(ms, pipeline, ModelDownloadMode::Missing).map_err(|e| format!("{}", e))?;
    Ok(dir.display().to_string())
}

#[cfg(not(feature = "ocr"))]
pub fn fetch_models() -> Result<String, String> {
    Err("当前构建未启用 OCR 特性（请使用 cargo build --release --features ocr 构建）".into())
}

/// 释放已加载的 OCR 模型会话，回收内存
pub fn unload() {
    #[cfg(feature = "ocr")]
    {
        imp::unload();
    }
}

pub fn recognize(img: &RgbaImage) -> Result<Vec<OcrLine>, String> {
    #[cfg(feature = "ocr")]
    {
        imp::recognize(img)
    }
    #[cfg(not(feature = "ocr"))]
    {
        let _ = img;
        Err("当前构建未启用 OCR 特性：请使用 cargo build --release --features ocr 构建，并确保 models/ 与 onnxruntime.dll 位于程序目录".into())
    }
}

/// 自检入口：识别指定图片文件
pub fn recognize_path(path: &str) -> Result<Vec<OcrLine>, String> {
    if path.trim().is_empty() {
        return Err("用法：pshop --ocr-selftest <图片路径>".into());
    }
    let img = image::open(path).map_err(|e| format!("打开图片失败：{}", e))?.to_rgba8();
    recognize(&img)
}

#[cfg(feature = "ocr")]
mod imp {
    use super::{OcrLine, OcrWord};
    use image::RgbaImage;
    use rapidocr_core::config::PipelineConfig;
    use rapidocr_core::model::{model_set_by_name, ModelCache, ModelDownloadMode, DEFAULT_MODEL_SET_NAME};
    use rapidocr_core::types::{OcrOutput, Quad};
    use rapidocr_core::RapidOcr;
    use std::sync::Mutex;

    static ENGINE: Mutex<Option<RapidOcr>> = Mutex::new(None);

    fn init_engine() -> Result<RapidOcr, String> {
        let dir = crate::config::models_dir();
        if !dir.exists() {
            return Err(format!("未找到本地 OCR 模型目录：{}\n请将模型文件放入该目录（首次可运行 pshop --fetch-models）", dir.display()));
        }
        let cache = ModelCache::new(&dir);
        let ms = model_set_by_name(DEFAULT_MODEL_SET_NAME).ok_or_else(|| "未知 OCR 模型集".to_string())?;
        let pipeline = PipelineConfig::full();
        // 纯离线：只用本地模型，缺失时绝不联网
        cache.ensure_model_set_for_pipeline(ms, pipeline, ModelDownloadMode::Never).map_err(|e| format!("本地 OCR 模型不完整：{}", e))?;
        let mut cfg = cache.config_for(ms).with_pipeline(pipeline);
        if let Some(rec) = cfg.rec.as_mut() {
            rec.return_tokens = true; // 输出字符级坐标，供贴图划选使用
        }
        RapidOcr::from_config(cfg).map_err(|e| format!("OCR 引擎初始化失败：{}", e))
    }

    pub fn unload() {
        if let Ok(mut g) = ENGINE.lock() {
            *g = None;
        }
    }

    fn quad_rect(q: &Quad) -> [i32; 4] {
        let mut x0 = f32::MAX;
        let mut y0 = f32::MAX;
        let mut x1 = f32::MIN;
        let mut y1 = f32::MIN;
        for p in q.points {
            x0 = x0.min(p[0]);
            y0 = y0.min(p[1]);
            x1 = x1.max(p[0]);
            y1 = y1.max(p[1]);
        }
        if x1 < x0 {
            return [0, 0, 0, 0];
        }
        [x0.floor() as i32, y0.floor() as i32, (x1 - x0).ceil().max(1.0) as i32, (y1 - y0).ceil().max(1.0) as i32]
    }

    fn convert(out: OcrOutput) -> Vec<OcrLine> {
        let mut lines = Vec::new();
        for line in out.lines {
            if line.text.trim().is_empty() {
                continue;
            }
            let rect = quad_rect(&line.bbox);
            let mut words: Vec<OcrWord> = Vec::new();
            if let Some(align) = &line.text_alignment {
                for tok in &align.tokens {
                    let s = line.text.get(tok.text_range.clone()).unwrap_or("");
                    if s.is_empty() {
                        continue;
                    }
                    let r = quad_rect(&tok.bbox);
                    if r[2] <= 0 || r[3] <= 0 {
                        continue;
                    }
                    let chars: Vec<char> = s.chars().collect();
                    let n = chars.len() as i32;
                    for (i, ch) in chars.into_iter().enumerate() {
                        let cw = (r[2] / n).max(1);
                        words.push(OcrWord { text: ch.to_string(), rect: [r[0] + i as i32 * cw, r[1], cw, r[3]] });
                    }
                }
            }
            if words.is_empty() {
                // 退化：按字符均分整行框
                let chars: Vec<char> = line.text.chars().collect();
                let n = chars.len().max(1) as i32;
                let cw = (rect[2] / n).max(1);
                for (i, ch) in chars.into_iter().enumerate() {
                    words.push(OcrWord { text: ch.to_string(), rect: [rect[0] + i as i32 * cw, rect[1], cw, rect[3]] });
                }
            }
            lines.push(OcrLine { text: line.text, rect, score: line.score, words });
        }
        lines
    }

    pub fn recognize(img: &RgbaImage) -> Result<Vec<OcrLine>, String> {
        // 转 RGB（白底合成透明像素）
        let (w, h) = (img.width(), img.height());
        if w == 0 || h == 0 {
            return Err("空图像".into());
        }
        let mut rgb = image::RgbImage::new(w, h);
        for (x, y, p) in img.enumerate_pixels() {
            let a = p[3] as u32;
            let r = (p[0] as u32 * a + 255 * (255 - a)) / 255;
            let g = (p[1] as u32 * a + 255 * (255 - a)) / 255;
            let b = (p[2] as u32 * a + 255 * (255 - a)) / 255;
            rgb.put_pixel(x, y, image::Rgb([r as u8, g as u8, b as u8]));
        }
        let mut guard = ENGINE.lock().map_err(|_| "OCR 引擎锁异常".to_string())?;
        if guard.is_none() {
            *guard = Some(init_engine()?);
        }
        let engine = guard.as_mut().unwrap();
        let out = engine.run_image(&rgb).map_err(|e| format!("OCR 识别失败：{}", e))?;
        Ok(convert(out))
    }
}