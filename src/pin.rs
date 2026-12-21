//! 贴图（Pin to Screen）：置顶参考浮窗，支持缩放、旋转、透明度、文字划选复制；关闭即释放内存
use crate::imgutil::{self, Pt};
use crate::text;
use crate::win;
use image::RgbaImage;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CLASS_PIN: &str = "PShopPin";

pub struct Pin {
    pub hwnd: HWND,
    pub src: RgbaImage,
    pub zoom: f32,
    pub angle: f32,
    pub opacity: u8,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub dragging: bool,
    pub drag_off: (i32, i32),
    pub text_select: bool,
    pub ocr: Option<Vec<crate::ocr::OcrLine>>,
    pub sel_anchor: Option<usize>,
    pub sel_words: Option<(usize, usize)>,
    pub group: u32,
    pub title: String,
}

impl Pin {
    pub fn new(src: RgbaImage, x: i32, y: i32, title: &str, group: u32) -> Option<Pin> {
        let w = src.width() as i32;
        let h = src.height() as i32;
        if w <= 0 || h <= 0 {
            return None;
        }
        let hwnd = unsafe { win::create_layered_window(CLASS_PIN, "PShop 贴图", x, y, w, h, 0) };
        if hwnd.is_null() {
            return None;
        }
        let mut pin = Pin {
            hwnd,
            src,
            zoom: 1.0,
            angle: 0.0,
            opacity: 245,
            x,
            y,
            w,
            h,
            dragging: false,
            drag_off: (0, 0),
            text_select: false,
            ocr: None,
            sel_anchor: None,
            sel_words: None,
            group,
            title: title.to_string(),
        };
        pin.rebuild(false);
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Some(pin)
    }

    fn scaled_dims(&self) -> (i32, i32) {
        ((self.src.width() as f32 * self.zoom).round().max(1.0) as i32, (self.src.height() as f32 * self.zoom).round().max(1.0) as i32)
    }

    /// 重新生成显示图像并推送到分层窗口
    pub fn rebuild(&mut self, keep_center: bool) {
        let (sw, sh) = self.scaled_dims();
        let mut img = if (self.zoom - 1.0).abs() < 0.001 {
            self.src.clone()
        } else {
            imgutil::resize(&self.src, sw as u32, sh as u32, image::imageops::FilterType::Triangle)
        };
        if (self.angle % 360.0).abs() > 0.01 {
            img = imgutil::rotate(&img, self.angle);
        }
        let nw = img.width() as i32;
        let nh = img.height() as i32;
        // 文字选区高亮（仅未旋转时）
        if self.angle.abs() < 0.01 {
            if let (Some(lines), Some((a, b))) = (&self.ocr, self.sel_words) {
                if !lines.is_empty() {
                    let mut idx = 0usize;
                    let (lo, hi) = (a.min(b), a.max(b));
                    for line in lines {
                        for wd in &line.words {
                            if idx >= lo && idx <= hi {
                                let r = wd.rect;
                                imgutil::fill_rect(&mut img, r[0] as f32 * self.zoom, r[1] as f32 * self.zoom, r[2] as f32 * self.zoom, r[3] as f32 * self.zoom, [37, 99, 235], 0.45);
                            }
                            idx += 1;
                        }
                    }
                }
            }
        }
        if keep_center {
            let ocx = self.x + self.w / 2;
            let ocy = self.y + self.h / 2;
            self.x = ocx - nw / 2;
            self.y = ocy - nh / 2;
        }
        self.w = nw;
        self.h = nh;
        let bgra = imgutil::to_bgra(&img);
        unsafe {
            win::update_layered(self.hwnd, self.x, self.y, self.w, self.h, &bgra, self.opacity);
        }
    }

    fn all_words(&self) -> Vec<(usize, usize, [i32; 4], String)> {
        let mut out = Vec::new();
        if let Some(lines) = &self.ocr {
            let mut idx = 0usize;
            for (li, line) in lines.iter().enumerate() {
                for (wi, wd) in line.words.iter().enumerate() {
                    out.push((li, wi, wd.rect, wd.text.clone()));
                    let _ = idx;
                    idx += 1;
                }
            }
        }
        out
    }

    fn flat_count(&self) -> usize {
        self.ocr.as_ref().map(|l| l.iter().map(|x| x.words.len()).sum()).unwrap_or(0)
    }

    fn flat_word(&self, idx: usize) -> Option<(String, [i32; 4])> {
        let mut i = 0usize;
        if let Some(lines) = &self.ocr {
            for line in lines {
                for wd in &line.words {
                    if i == idx {
                        return Some((wd.text.clone(), wd.rect));
                    }
                    i += 1;
                }
            }
            for line in lines {
                for wd in &line.words {
                    if i == idx {
                        return Some((wd.text.clone(), wd.rect));
                    }
                    i += 1;
                }
            }
        }
        None
    }

    fn word_at_src(&self, p: Pt) -> Option<usize> {
        let mut best: Option<(f32, usize)> = None;
        let mut idx = 0usize;
        if let Some(lines) = &self.ocr {
            for line in lines {
                for wd in &line.words {
                    let r = wd.rect;
                    let (x0, y0, x1, y1) = (r[0] as f32, r[1] as f32, (r[0] + r[2]) as f32, (r[1] + r[3]) as f32);
                    let cx = (x0 + x1) / 2.0;
                    let cy = (y0 + y1) / 2.0;
                    let dx = if p.x < x0 { x0 - p.x } else if p.x > x1 { p.x - x1 } else { 0.0 };
                    let dy = if p.y < y0 { y0 - p.y } else if p.y > y1 { p.y - y1 } else { 0.0 };
                    let d = dx * dx + dy * dy + ((p.x - cx).abs() + (p.y - cy).abs()) * 0.001;
                    if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                        best = Some((d, idx));
                    }
                    idx += 1;
                }
            }
        }
        best.map(|(_, i)| i)
    }

    fn selected_text(&self) -> String {
        let Some((a, b)) = self.sel_words else { return String::new() };
        let (lo, hi) = (a.min(b), a.max(b));
        let mut out = String::new();
        let mut idx = 0usize;
        if let Some(lines) = &self.ocr {
            for line in lines {
                let line_start = idx;
                let mut line_txt = String::new();
                let mut any = false;
                for wd in &line.words {
                    if idx >= lo && idx <= hi {
                        line_txt.push_str(&wd.text);
                        any = true;
                    }
                    idx += 1;
                }
                if any {
                    let _ = line_start;
                    out.push_str(&line_txt);
                    out.push('\n');
                }
            }
        }
        out.trim_end().to_string()
    }

    pub fn ocr_ready(&mut self, lines: Vec<crate::ocr::OcrLine>) {
        self.ocr = Some(lines);
        self.text_select = true;
        self.rebuild(false);
    }

    fn copy_image(&self) {
        // 复制当前显示效果（缩放/旋转后的合成图）
        let (sw, sh) = self.scaled_dims();
        let mut img = if (self.zoom - 1.0).abs() < 0.001 { self.src.clone() } else { imgutil::resize(&self.src, sw as u32, sh as u32, image::imageops::FilterType::Triangle) };
        if self.angle.abs() > 0.01 {
            img = imgutil::rotate(&img, self.angle);
        }
        let _ = win::clipboard_set_image(&img);
    }
}

// ---------------- 窗口过程 ----------------
unsafe extern "system" fn pin_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::app::guard_proc("pin", move || unsafe { pin_proc_inner(hwnd, msg, wp, lp) })
}

unsafe extern "system" fn pin_proc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let key = hwnd as isize;
        match msg {
            WM_LBUTTONDOWN => {
                let alt = win::alt_down();
                crate::app::with_app(|a| {
                    if let Some(p) = a.pins.get_mut(&key) {
                        SetForegroundWindow(hwnd);
                        let (cx, cy) = win::cursor_pos();
                        if p.text_select && !alt && p.ocr.is_some() && p.angle.abs() < 0.01 {
                            let lx = cx - p.x;
                            let ly = cy - p.y;
                            let src_p = Pt::new(lx as f32 / p.zoom, ly as f32 / p.zoom);
                            if let Some(i) = p.word_at_src(src_p) {
                                p.sel_anchor = Some(i);
                                p.sel_words = Some((i, i));
                                p.rebuild(false);
                            }
                            SetCapture(hwnd);
                        } else {
                            p.dragging = true;
                            p.drag_off = (cx - p.x, cy - p.y);
                            SetCapture(hwnd);
                        }
                    }
                });
                0
            }
            WM_MOUSEMOVE => {
                let (cx, cy) = win::cursor_pos();
                let mut need_move: Option<(i32, i32)> = None;
                crate::app::with_app(|a| {
                    if let Some(p) = a.pins.get_mut(&key) {
                        if p.dragging {
                            p.x = cx - p.drag_off.0;
                            p.y = cy - p.drag_off.1;
                            need_move = Some((p.x, p.y));
                        } else if let Some(anchor) = p.sel_anchor {
                            let lx = cx - p.x;
                            let ly = cy - p.y;
                            let src_p = Pt::new(lx as f32 / p.zoom, ly as f32 / p.zoom);
                            if let Some(i) = p.word_at_src(src_p) {
                                if p.sel_words != Some((anchor, i)) {
                                    p.sel_words = Some((anchor, i));
                                    p.rebuild(false);
                                }
                            }
                        }
                    }
                });
                if let Some((x, y)) = need_move {
                    SetWindowPos(hwnd, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                }
                0
            }
            WM_LBUTTONUP => {
                let mut copied: Option<String> = None;
                crate::app::with_app(|a| {
                    if let Some(p) = a.pins.get_mut(&key) {
                        if p.dragging {
                            p.dragging = false;
                        }
                        if p.sel_anchor.is_some() {
                            p.sel_anchor = None;
                            let t = p.selected_text();
                            if !t.is_empty() {
                                copied = Some(t);
                            }
                        }
                        ReleaseCapture();
                    }
                });
                if let Some(t) = copied {
                    let _ = win::clipboard_set_text(&t);
                    crate::app::toast("PShop 贴图", &format!("已复制选中文字（{} 字）", t.chars().count()));
                }
                0
            }
            WM_LBUTTONDBLCLK => {
                crate::app::close_pin(hwnd);
                0
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp >> 16) & 0xffff) as i16 as i32;
                let ctrl = win::ctrl_down();
                let alt = win::alt_down();
                crate::app::with_app(|a| {
                    if let Some(p) = a.pins.get_mut(&key) {
                        if ctrl {
                            // 透明度
                            let step = if delta > 0 { 20 } else { -20 };
                            p.opacity = (p.opacity as i32 + step).clamp(30, 255) as u8;
                            p.rebuild(false);
                        } else if alt {
                            // 旋转
                            p.angle += if delta > 0 { 5.0 } else { -5.0 };
                            p.rebuild(true);
                        } else {
                            // 缩放
                            let f = if delta > 0 { 1.1 } else { 1.0 / 1.1 };
                            let nz = (p.zoom * f).clamp(0.1, 8.0);
                            let (sw, sh) = (p.src.width() as f32 * nz, p.src.height() as f32 * nz);
                            if sw * sh <= 60_000_000.0 {
                                p.zoom = nz;
                                p.rebuild(true);
                            }
                        }
                    }
                });
                0
            }
            WM_RBUTTONDOWN => {
                // 右键拖动移动贴图（配合选字模式更顺手）
                crate::app::with_app(|a| {
                    if let Some(p) = a.pins.get_mut(&key) {
                        let (cx, cy) = win::cursor_pos();
                        p.drag_off = (cx - p.x, cy - p.y);
                    }
                });
                0
            }
            WM_RBUTTONUP => {
                let cmd = show_pin_menu(hwnd);
                if cmd != 0 {
                    crate::app::handle_pin_cmd(hwnd, cmd);
                }
                0
            }
            WM_KEYDOWN => {
                let vk = wp as u16 as i32;
                if vk == VK_ESCAPE as i32 {
                    crate::app::close_pin(hwnd);
                }
                0
            }
            WM_SETCURSOR => {
                win::set_cursor(win::cursor_size_all());
                1
            }
            WM_DESTROY => 0,
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub fn register() {
    unsafe {
        win::register_class(CLASS_PIN, pin_proc, null_mut());
    }
}

const ID_COPY: u32 = 1;
const ID_SAVE: u32 = 2;
const ID_OCR: u32 = 3;
const ID_SELECT_MODE: u32 = 4;
const ID_CLOSE: u32 = 5;
const ID_OPACITY_BASE: u32 = 10; // 10:100 11:85 12:60 13:35
const ID_ROT_BASE: u32 = 20; // 20:0 21:90 22:180 23:270
const ID_ZOOM_RESET: u32 = 30;
const ID_ZOOM_IN: u32 = 31;
const ID_ZOOM_OUT: u32 = 32;

fn show_pin_menu(hwnd: HWND) -> u32 {
    unsafe {
        let menu = CreatePopupMenu();
        let item = |m: HMENU, flags: u32, id: usize, text: &str| {
            let w = win::wide(text);
            AppendMenuW(m, flags, id, w.as_ptr());
        };
        let mf = MF_STRING;
        item(menu, mf, ID_COPY as usize, "复制图片");
        item(menu, mf, ID_SAVE as usize, "保存为图片到默认目录");
        item(menu, mf, ID_OCR as usize, "识别文字（OCR）");
        let mut sel_label = "划选文字：开（Alt+左键拖动可移动）".to_string();
        let sel_on = crate::app::with_app(|a| a.pins.get(&(hwnd as isize)).map(|p| p.text_select && p.ocr.is_some()).unwrap_or(false));
        if !sel_on {
            sel_label = "开启文字划选（需先 OCR）".into();
        }
        item(menu, mf, ID_SELECT_MODE as usize, &sel_label);
        item(menu, MF_SEPARATOR, 0, "");
        item(menu, mf | MF_GRAYED, 0, "── 透明度 ──");
        item(menu, mf, (ID_OPACITY_BASE + 0) as usize, "100%");
        item(menu, mf, (ID_OPACITY_BASE + 1) as usize, "85%");
        item(menu, mf, (ID_OPACITY_BASE + 2) as usize, "60%");
        item(menu, mf, (ID_OPACITY_BASE + 3) as usize, "35%");
        item(menu, mf | MF_GRAYED, 0, "── 旋转 ──");
        item(menu, mf, (ID_ROT_BASE + 0) as usize, "0°");
        item(menu, mf, (ID_ROT_BASE + 1) as usize, "90°");
        item(menu, mf, (ID_ROT_BASE + 2) as usize, "180°");
        item(menu, mf, (ID_ROT_BASE + 3) as usize, "270°");
        item(menu, mf | MF_GRAYED, 0, "── 缩放 ──");
        item(menu, mf, ID_ZOOM_RESET as usize, "100%");
        item(menu, mf, ID_ZOOM_IN as usize, "放大");
        item(menu, mf, ID_ZOOM_OUT as usize, "缩小");
        item(menu, MF_SEPARATOR, 0, "");
        item(menu, mf, ID_CLOSE as usize, "关闭贴图（释放内存）");
        let (x, y) = win::cursor_pos();
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_TOPALIGN, x, y, 0, hwnd, null_mut()) as u32;
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        cmd
    }
}

/// 由 app::handle_pin_cmd 调用
pub fn handle_cmd(hwnd: HWND, cmd: u32) -> Option<u32> {
    let key = hwnd as isize;
    match cmd {
        ID_COPY => {
            crate::app::with_app(|a| {
                if let Some(p) = a.pins.get(&key) {
                    p.copy_image();
                }
            });
            crate::app::toast("PShop 贴图", "贴图已复制到剪贴板");
            None
        }
        ID_SAVE => {
            let img = crate::app::with_app(|a| {
                a.pins.get_mut(&key).map(|p| {
                    let (sw, sh) = p.scaled_dims();
                    let mut img = if (p.zoom - 1.0).abs() < 0.001 { p.src.clone() } else { imgutil::resize(&p.src, sw as u32, sh as u32, image::imageops::FilterType::Triangle) };
                    if p.angle.abs() > 0.01 {
                        img = imgutil::rotate(&img, p.angle);
                    }
                    img
                })
            });
            if let Some(img) = img {
                let ts = crate::win::now_timestamp();
                crate::app::save_image_default(&img, &ts);
            }
            None
        }
        ID_OCR => {
            let img = crate::app::with_app(|a| a.pins.get(&key).map(|p| p.src.clone()));
            if let Some(img) = img {
                crate::app::request_ocr_for_pin(hwnd, img);
            }
            None
        }
        ID_SELECT_MODE => {
            crate::app::with_app(|a| {
                if let Some(p) = a.pins.get_mut(&key) {
                    if p.ocr.is_some() {
                        p.text_select = !p.text_select;
                        p.sel_words = None;
                        p.rebuild(false);
                    } else {
                        p.title = "请先执行 OCR".into();
                    }
                }
            });
            None
        }
        ID_CLOSE => Some(cmd),
        _ => {
            crate::app::with_app(|a| {
                if let Some(p) = a.pins.get_mut(&key) {
                    match cmd {
                        x if x >= ID_OPACITY_BASE && x <= ID_OPACITY_BASE + 3 => {
                            p.opacity = [255u8, 217, 153, 90][(x - ID_OPACITY_BASE) as usize];
                            p.rebuild(false);
                        }
                        x if x >= ID_ROT_BASE && x <= ID_ROT_BASE + 3 => {
                            p.angle = [0.0f32, 90.0, 180.0, 270.0][(x - ID_ROT_BASE) as usize];
                            p.rebuild(true);
                        }
                        ID_ZOOM_RESET => {
                            p.zoom = 1.0;
                            p.rebuild(true);
                        }
                        ID_ZOOM_IN => {
                            p.zoom = (p.zoom * 1.25).min(8.0);
                            p.rebuild(true);
                        }
                        ID_ZOOM_OUT => {
                            p.zoom = (p.zoom / 1.25).max(0.1);
                            p.rebuild(true);
                        }
                        _ => {}
                    }
                }
            });
            None
        }
    }
}

/// 剪贴板文字 -> 贴图卡片
pub fn render_text_card(text: &str) -> RgbaImage {
    let size = 18.0f32;
    let mask = text::text_mask("微软雅黑", size, text);
    let pad = 16i32;
    let w = (mask.w as i32 + pad * 2).clamp(120, 640) as u32;
    let h = (mask.h as i32 + pad * 2).max(44) as u32;
    let mut img = RgbaImage::from_pixel(w, h, image::Rgba([250, 250, 252, 255]));
    // 左侧色条
    imgutil::fill_rect(&mut img, 0.0, 0.0, 5.0, h as f32, [37, 99, 235], 1.0);
    text::blend_mask(&mut img, pad, pad, &mask, [24, 24, 28], 1.0);
    imgutil::round_corners(&mut img, 10.0);
    img
}

/// 剪贴板颜色值 -> 贴图卡片
pub fn render_color_card(rgb: [u8; 3]) -> RgbaImage {
    let hex = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
    let rgb_txt = format!("RGB({}, {}, {})", rgb[0], rgb[1], rgb[2]);
    let w = 220u32;
    let h = 120u32;
    let mut img = RgbaImage::from_pixel(w, h, image::Rgba([250, 251, 253, 255]));
    imgutil::fill_rect(&mut img, 12.0, 12.0, 72.0, 72.0, rgb, 1.0);
    imgutil::rect_outline(&mut img, 12.0, 12.0, 72.0, 72.0, [15, 23, 42], 1.5, 0.35);
    text::draw_text(&mut img, 92, 16, &hex, "Consolas", 19.0, [29, 33, 41], 1.0, false);
    text::draw_text(&mut img, 92, 54, &rgb_txt, "Consolas", 15.0, [90, 100, 116], 1.0, false);
    imgutil::round_corners(&mut img, 10.0);
    img
}