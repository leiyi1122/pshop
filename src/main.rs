#![windows_subsystem = "windows"]
mod annotate;
mod app;
mod config;
mod editor;
mod imgutil;
mod ocr;
mod ocrwin;
mod overlay;
mod pin;
mod scroll;
mod settings_ui;
mod text;
mod toast;
mod tray_menu;
mod ui;
mod watermark;
mod win;

/// 崩溃/异常日志：无论是否开启 PSHOP_LOG，都写到 exe 同目录的 pshop_crash.log
/// （release 用 panic=abort，控制台不可见，没有这个文件时闪退完全查不到原因）
fn install_crash_logger() {
    let dir = config::exe_dir();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<unknown>".into());
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "<non-string panic payload>".to_string()
        };
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("pshop_crash.log")) {
            let _ = writeln!(f, "[{}] PANIC at {} :: {}", ms, loc, msg);
            let _ = f.flush();
        }
    }));
}

fn main() {
    install_crash_logger();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--fonttest") {
        win::set_dpi_aware();
        let ts = win::now_timestamp();
        let mut sheet = image::RgbaImage::new(1180, 62 * text::FONT_FAMILIES.len() as u32 + 16);
        for y in 0..sheet.height() {
            let t = y as f32 / sheet.height() as f32;
            let (r, g, b) = ((60.0 + 120.0 * t) as u8, (70.0 + 90.0 * t) as u8, (95.0 + 60.0 * t) as u8);
            for x in 0..sheet.width() {
                sheet.put_pixel(x, y, image::Rgba([r, g, b, 255]));
            }
        }
        for (i, fam) in text::FONT_FAMILIES.iter().enumerate() {
            let mut cfg = config::WatermarkConfig::default();
            cfg.font_family = fam.to_string();
            cfg.font_size = 26.0;
            cfg.mode = config::WmMode::DateTime;
            if let Some(layer) = watermark::badge_layer(&cfg, &ts) {
                let oy = 10 + i as i32 * 62;
                watermark::composite_badge(&mut sheet, &layer, 300, oy, 1.0);
                let _ = oy;
            }
            crate::ui::draw_text_l(&mut sheet, 12, 10.0 + i as f32 * 62.0 + 14.0, fam, "微软雅黑", 14.0, [235, 238, 248], 1.0);
        }
        let _ = sheet.save("fonttest.png");
        return;
    }
    if args.iter().any(|a| a == "--selftest") {
        win::set_dpi_aware();
        let ts = win::now_timestamp();
        let cfg = config::WatermarkConfig::default();
        let lines = watermark::watermark_lines(&cfg, &ts);
        if let Some((mut img, _)) = win::capture_virtual() {
            watermark::apply_watermark(&mut img, &cfg, &ts);
            let _ = img.save("selftest_watermark.png");
        }
        let out = format!("lines={:?}\nmonitors={}\n", lines, win::monitor_list().len());
        std::fs::write("selftest.txt", out).ok();
        return;
    }
    if args.iter().any(|a| a == "--ocr-selftest") {
        let out = match ocr::recognize_path(&args.last().cloned().unwrap_or_default()) {
            Ok(lines) => format!("OK\n{}", lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>().join("\n")),
            Err(e) => format!("ERR\n{}", e),
        };
        std::fs::write("ocr_selftest.txt", out).ok();
        return;
    }
    if args.iter().any(|a| a == "--fetch-models") {
        let out = match ocr::fetch_models() {
            Ok(p) => format!("OK\n{}", p),
            Err(e) => format!("ERR\n{}", e),
        };
        std::fs::write("fetch_models.txt", out).ok();
        return;
    }
    app::run();
}