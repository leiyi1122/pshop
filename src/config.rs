//! 配置与持久化：便携优先（exe 同目录），不可写时退回 %APPDATA%\PShop
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum WmMode {
    Both,
    DateTime,
    Unix,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum WmPos {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    TopCenter,
    BottomCenter,
    Center,
}

impl WmPos {
    pub const ALL: [WmPos; 7] = [
        WmPos::TopLeft,
        WmPos::TopRight,
        WmPos::BottomLeft,
        WmPos::BottomRight,
        WmPos::TopCenter,
        WmPos::BottomCenter,
        WmPos::Center,
    ];
    pub fn label(&self) -> &'static str {
        match self {
            WmPos::TopLeft => "左上角",
            WmPos::TopRight => "右上角",
            WmPos::BottomLeft => "左下角",
            WmPos::BottomRight => "右下角",
            WmPos::TopCenter => "顶部居中",
            WmPos::BottomCenter => "底部居中",
            WmPos::Center => "正中央",
        }
    }
    pub fn index(&self) -> usize {
        Self::ALL.iter().position(|p| p == self).unwrap_or(3)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct WatermarkConfig {
    /// 总开关：关闭后截图画面不带任何水印
    pub enabled: bool,
    /// 截图时自动添加（开启后每张截图自动打上时间，无需手动操作）
    pub auto: bool,
    /// 排版模式：上下两行 / 仅日期时间 / 仅 Unix 时间戳
    pub mode: WmMode,
    /// 日期时间格式模板，支持 {yyyy} {yy} {MM} {dd} {HH} {mm} {ss} {SSS}
    pub date_format: String,
    /// Unix 时间戳使用毫秒级（默认秒级）
    pub unix_millis: bool,
    /// 自定义前缀 / 后缀文字
    pub prefix: String,
    pub suffix: String,
    /// 预设位置
    pub position: WmPos,
    /// 自定义偏移量（相对对应边角的像素偏移）
    pub offset_x: i32,
    pub offset_y: i32,
    /// 平铺模式（斜向重复覆盖整个画面）
    pub tiled: bool,
    /// 字体家族名（微软雅黑 / 宋体 / 黑体 / Consolas / Segoe UI / Arial）
    pub font_family: String,
    /// 字号（像素）
    pub font_size: f32,
    /// 文字颜色 RGB
    pub color: [u8; 3],
    /// 透明度 0.0~1.0
    pub opacity: f32,
    /// 描边开关（自动配色描边）
    pub stroke: bool,
    /// 两行模式下的行间距（像素）
    pub line_spacing: f32,
}

impl Default for WatermarkConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto: true,
            mode: WmMode::Both,
            date_format: "{yyyy}-{MM}-{dd} {HH}:{mm}:{ss}".into(),
            unix_millis: false,
            prefix: String::new(),
            suffix: String::new(),
            position: WmPos::BottomRight,
            offset_x: 18,
            offset_y: 18,
            tiled: false,
            font_family: crate::text::DEFAULT_WM_FONT.into(),
            font_size: 26.0,
            color: [255, 255, 255],
            opacity: 0.88,
            stroke: true,
            line_spacing: 6.0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum AfterCapture {
    Editor,
    Copy,
    Pin,
    Save,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub hotkey_screenshot: String,
    pub hotkey_color: String,
    pub hotkey_ruler: String,
    pub hotkey_scroll: String,
    pub hotkey_pin_clipboard: String,
    pub after_capture: AfterCapture,
    /// 截图完成后（编辑器点“完成”/直接模式）是否自动复制到剪贴板
    pub copy_after_finish: bool,
    /// 截图完成后是否自动在保存目录里落一份 PNG 副本
    pub auto_save_copy: bool,
    pub save_dir: String,
    pub filename_template: String,
    pub last_region: Option<[i32; 4]>,
    pub watermark: WatermarkConfig,
    pub magnifier_zoom: f32,
    /// 界面缩放：托盘菜单 / 设置窗口 / 截图工具栏与确认取消按钮的图标和控件大小（1.0 = 标准）
    pub ui_scale: f32,
    /// 截图编辑器悬浮工具栏 / 确认取消卡的背景色（RGB，固定半透明叠加）
    pub toolbar_bg: [u8; 3],
    /// 标注默认线条粗细档位（0..4 对应 2 / 3 / 5 / 8 / 12 px），每次进入编辑器都从这里开始
    pub default_stroke_idx: usize,
}

/// 界面缩放预设
pub const UI_SCALES: [(&str, f32); 5] = [("紧凑 85%", 0.85), ("标准 100%", 1.0), ("放大 115%", 1.15), ("标准 130%", 1.30), ("特大 150%", 1.50)];

impl Settings {
    /// 夹取后的界面缩放，防止手改配置写出离谱数值
    pub fn scale(&self) -> f32 {
        let s = if self.ui_scale.is_finite() { self.ui_scale } else { 1.3 };
        s.clamp(0.5, 2.5)
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey_screenshot: "F1".into(),
            hotkey_color: "F3".into(),
            hotkey_ruler: "F4".into(),
            hotkey_scroll: "F5".into(),
            hotkey_pin_clipboard: "F6".into(),
            after_capture: AfterCapture::Editor,
            copy_after_finish: true,
            auto_save_copy: false,
            save_dir: String::new(),
            filename_template: "PShop_{yyyy}{MM}{dd}_{HH}{mm}{ss}{SSS}".into(),
            last_region: None,
            watermark: WatermarkConfig::default(),
            magnifier_zoom: 8.0,
            ui_scale: 1.3,
            toolbar_bg: [248, 250, 253],
            default_stroke_idx: 1,
        }
    }
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())).unwrap_or_else(|| PathBuf::from("."))
}

fn portable_dir() -> Option<PathBuf> {
    let d = exe_dir();
    // 便携判定：目录可写即视为便携（解压即用，不写注册表）
    let probe = d.join(".pshop_write_test");
    match std::fs::write(&probe, b"1") {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            Some(d)
        }
        Err(_) => None,
    }
}

pub fn config_dir() -> PathBuf {
    if let Some(d) = portable_dir() {
        return d;
    }
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    appdata.join("PShop")
}

pub fn config_path() -> PathBuf {
    config_dir().join("pshop.json")
}

pub fn models_dir() -> PathBuf {
    let exe_models = exe_dir().join("models");
    if exe_models.exists() {
        return exe_models;
    }
    let cwd_models = PathBuf::from("models");
    if cwd_models.exists() {
        return cwd_models;
    }
    config_dir().join("models")
}

impl Settings {
    pub fn load() -> Self {
        let p = config_path();
        match std::fs::read_to_string(&p) {
            Ok(s) => {
                let mut st: Settings = serde_json::from_str(&s).unwrap_or_default();
                st.migrate_watermark_font();
                st.migrate_theme();
                st
            }
            Err(_) => Self::default(),
        }
    }
    /// 老版本存的是“常见字体”（微软雅黑/Bahnschrift…），升级后自动切到艺术字，
    /// 否则用户看到的还是原来那个丑的时间戳
    pub fn migrate_watermark_font(&mut self) {
        let cur = self.watermark.font_family.trim().to_string();
        if cur.is_empty() || crate::text::LEGACY_WM_FONTS.iter().any(|f| *f == cur) {
            self.watermark.font_family = crate::text::DEFAULT_WM_FONT.to_string();
            // 艺术字笔画细，原来的 24px 显得更小，顺手抬到 28px 保证“看得见”
            if self.watermark.font_size < 28.0 {
                self.watermark.font_size = 28.0;
            }
        }
    }
    /// 界面从深色主题切到明亮主题：旧版默认的深色工具栏底色（#141722）自动迁移为浅色默认，避免残留“黑条”
    pub fn migrate_theme(&mut self) {
        if self.toolbar_bg == [20, 23, 34] {
            self.toolbar_bg = [248, 250, 253];
        }
    }
    pub fn save(&self) -> std::io::Result<()> {
        let p = config_path();
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let s = serde_json::to_string_pretty(self).unwrap_or_default();
        std::fs::write(p, s)
    }
    pub fn save_dir_path(&self) -> PathBuf {
        if !self.save_dir.trim().is_empty() {
            return PathBuf::from(&self.save_dir);
        }
        // 默认：图片\PShop截图（OneDrive 重定向也适用）
        let pics = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .map(|p| p.join("Pictures"))
            .unwrap_or_else(|| PathBuf::from("."));
        pics.join("PShop截图")
    }
    pub fn is_portable() -> bool {
        portable_dir().is_some()
    }
}

pub fn ensure_parent(p: &Path) {
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
}