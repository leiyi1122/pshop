//! 轻量自绘提示气泡：屏幕顶部居中的半透明深色小胶囊（淡入 → 短暂停留 → 淡出），
//! 替代 Windows 托盘右下角的原生气泡通知（不弹系统 toast、不抢焦点、可鼠标穿透）。
#![allow(non_snake_case)]
use crate::imgutil::{self, Pt};
use crate::text;
use crate::ui;
use crate::win;
use image::RgbaImage;
use std::time::Instant;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CLASS_TOAST: &str = "PShopToast";
const TIMER_ID: usize = 1;
const FADE_IN_MS: f32 = 120.0;
const FADE_OUT_MS: f32 = 280.0;
/// 停留时的整体透明度（≈87%，半透明不挡视线）
const MAX_ALPHA: u8 = 222;

const FAM: &str = "微软雅黑";

struct ToastState {
    bgra: Vec<u8>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    start: Instant,
    hold_ms: f32,
    last_alpha: u8,
}

pub fn register() {
    unsafe {
        win::register_class(CLASS_TOAST, toast_proc, core::ptr::null_mut());
    }
}

unsafe extern "system" fn toast_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::app::guard_proc("toast", move || unsafe { toast_proc_inner(hwnd, msg, wp, lp) })
}

unsafe extern "system" fn toast_proc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ToastState;
        match msg {
            WM_TIMER if wp as usize == TIMER_ID && !ptr.is_null() => {
                let st = &mut *ptr;
                let e = st.start.elapsed().as_secs_f32() * 1000.0;
                let total = FADE_IN_MS + st.hold_ms + FADE_OUT_MS;
                let alpha = if e < FADE_IN_MS {
                    let t = e / FADE_IN_MS;
                    let t = 1.0 - (1.0 - t) * (1.0 - t); // ease-out
                    (MAX_ALPHA as f32 * t).round() as u8
                } else if e < FADE_IN_MS + st.hold_ms {
                    MAX_ALPHA
                } else if e < total {
                    let t = 1.0 - (e - FADE_IN_MS - st.hold_ms) / FADE_OUT_MS;
                    (MAX_ALPHA as f32 * t.clamp(0.0, 1.0)).round() as u8
                } else {
                    KillTimer(hwnd, TIMER_ID);
                    DestroyWindow(hwnd);
                    return 0;
                };
                if alpha != st.last_alpha {
                    st.last_alpha = alpha;
                    if alpha > 0 {
                        let _ = win::update_layered(hwnd, st.x, st.y, st.w, st.h, &st.bgra, alpha);
                    } else if IsWindowVisible(hwnd) != 0 {
                        ShowWindow(hwnd, SW_HIDE);
                    }
                }
                0
            }
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_NCDESTROY => {
                if !ptr.is_null() {
                    drop(Box::from_raw(ptr));
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// 拆词：连续的 ASCII 可打印字符（英文单词 / 路径片段）保持整体，CJK 逐字
fn tokenize(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        if c.is_ascii_graphic() {
            cur.push(c);
        } else {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            out.push(c.to_string());
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// 把整行折行后的文字按行绘制到卡片上，返回 (卡片宽, 卡片高)（不含投影）
fn build_card(title: &str, msg: &str, sc: f32, max_text_w: f32) -> RgbaImage {
    let sz = 14.5 * sc;
    let t = title.trim();
    let m = msg.trim();
    let full = if t.is_empty() {
        m.to_string()
    } else if m.is_empty() {
        t.to_string()
    } else {
        format!("{}  {}", t, m)
    };
    // 贪心折行（按完整词/字测量，保留真实字距，不再逐词拆画）
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0.0f32;
    let sp_w = text::measure_advance(FAM, sz, " ");
    let mut pending_space = false;
    for tok in tokenize(&full) {
        if tok == " " || tok == "\t" || tok == "　" {
            if !cur.is_empty() {
                pending_space = true;
            }
            continue;
        }
        let tw = text::measure_advance(FAM, sz, &tok);
        let extra = if pending_space { sp_w } else { 0.0 };
        if !cur.is_empty() && cur_w + extra + tw > max_text_w {
            lines.push(std::mem::take(&mut cur));
            cur_w = 0.0;
            pending_space = false;
        }
        if !cur.is_empty() && pending_space {
            cur.push(' ');
            cur_w += sp_w;
        }
        pending_space = false;
        cur.push_str(&tok);
        cur_w += tw;
    }
    if !cur.is_empty() || lines.is_empty() {
        lines.push(cur);
    }

    let pad_x = 16.0 * sc;
    let pad_y = 11.0 * sc;
    let dot_d = 8.0 * sc;
    let dot_gap = 10.0 * sc;
    let line_h = 22.0 * sc;
    let mut content_w = 0.0f32;
    for l in &lines {
        content_w = content_w.max(text::measure_advance(FAM, sz, l));
    }
    let cw = (pad_x * 2.0 + dot_d + dot_gap + content_w).ceil().max(120.0 * sc);
    let ch = (pad_y * 2.0 + line_h * lines.len() as f32).ceil();
    let rad = (ch / 2.0).min(22.0 * sc).max(10.0 * sc);
    let sh = (13.0 * sc).round();

    let fx = sh;
    let fy = sh;
    let total_w = (cw + sh * 2.0) as i32;
    let total_h = (ch + sh * 2.0) as i32;
    let mut img = RgbaImage::from_pixel(total_w as u32, total_h as u32, image::Rgba([16, 20, 30, 255]));

    // 深色半透明玻璃底：上亮下暗
    imgutil::fill_round_rect_v(&mut img, fx, fy, cw, ch, rad, [46, 54, 74], 1.0, [18, 22, 33], 1.0);
    // 顶部柔光
    imgutil::fill_round_rect_v(&mut img, fx + 0.5, fy + 0.5, cw - 1.0, (ch * 0.5).max(rad + 1.0).min(ch), rad - 0.5, [255, 255, 255], 0.10, [255, 255, 255], 0.0);
    // 亮边（上强下弱）
    imgutil::stroke_round_rect_v(&mut img, fx + 0.5, fy + 0.5, cw - 1.0, ch - 1.0, rad - 0.5, [255, 255, 255], 1.0, 0.24, 0.10);
    // 左侧小蓝点 + 柔光
    let dcx = fx + pad_x + dot_d / 2.0;
    let dcy = fy + ch / 2.0;
    imgutil::dot(&mut img, Pt::new(dcx, dcy), dot_d / 2.0 + 2.2 * sc, ui::ACCENT_LIGHT, 0.22);
    imgutil::dot(&mut img, Pt::new(dcx, dcy), dot_d / 2.0, [92, 168, 255], 1.0);

    // 文字：整块在卡片内垂直居中，每行一次性整行绘制（字距自然）
    let block_top = fy + (ch - line_h * lines.len() as f32) / 2.0;
    let text_x0 = (fx + pad_x + dot_d + dot_gap).round() as i32;
    for (i, l) in lines.iter().enumerate() {
        let cy = block_top + line_h * (i as f32 + 0.5);
        ui::draw_text_l(&mut img, text_x0, cy, l, FAM, sz, [247, 249, 252], 1.0);
    }
    img
}

/// 常驻提示：不自动消失，用于长截图等待用户操作；用 `close_sticky` 关闭
pub fn show_sticky(title: &str, msg: &str) -> HWND {
    if title.is_empty() && msg.is_empty() {
        return core::ptr::null_mut();
    }
    unsafe {
        let old = FindWindowW(win::wide(CLASS_TOAST).as_ptr(), core::ptr::null());
        if !old.is_null() {
            DestroyWindow(old);
        }
        let sc = crate::app::try_with_app(|a| a.settings.scale()).unwrap_or(1.3).clamp(0.85, 1.75);
        let (cx, cy) = win::cursor_pos();
        let mon = win::monitor_at_point(cx, cy);
        let work_w = (mon.work.right - mon.work.left) as f32;
        let max_text_w = (work_w * 0.58).min(900.0 * sc).max(220.0 * sc);
        let img = build_card(title, msg, sc, max_text_w);
        let total_w = img.width() as i32;
        let total_h = img.height() as i32;
        let sh = (13.0 * sc).round() as i32;
        let card_w = total_w - sh * 2;
        let card_h = total_h - sh * 2;
        let rad = (card_h as f32 / 2.0).min(22.0 * sc).max(10.0 * sc);
        let bgra = ui::card_to_bgra(&img, sh as f32, sh as f32, card_w as f32, card_h as f32, rad, sh as f32);
        let wx = mon.work.left + (work_w as i32 - total_w) / 2;
        let wy = mon.work.top + ((34.0 * sc).round() as i32) - sh;
        let cls = win::wide(CLASS_TOAST);
        let ttl = win::wide("PShop 提示");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            cls.as_ptr(),
            ttl.as_ptr(),
            WS_POPUP,
            wx,
            wy,
            total_w,
            total_h,
            core::ptr::null_mut(),
            core::ptr::null_mut(),
            win::hinstance(),
            core::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return core::ptr::null_mut();
        }
        let st = Box::new(ToastState { bgra, x: wx, y: wy, w: total_w, h: total_h, start: Instant::now(), hold_ms: 0.0, last_alpha: MAX_ALPHA });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const ToastState;
        let _ = win::update_layered(hwnd, wx, wy, total_w, total_h, &(*p).bgra, MAX_ALPHA);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        hwnd
    }
}

pub fn close_sticky(hwnd: isize) {
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
        }
    }
}

/// 弹出提示：屏幕（光标所在显示器）顶部居中，半透明淡入淡出，很快自动消失
pub fn show(title: &str, msg: &str) {
    if title.is_empty() && msg.is_empty() {
        return;
    }
    unsafe {
        // 关闭上一条提示
        let old = FindWindowW(win::wide(CLASS_TOAST).as_ptr(), core::ptr::null());
        if !old.is_null() {
            DestroyWindow(old);
        }
        let sc = crate::app::try_with_app(|a| a.settings.scale()).unwrap_or(1.3).clamp(0.85, 1.75);
        let (cx, cy) = win::cursor_pos();
        let mon = win::monitor_at_point(cx, cy);
        let work_w = (mon.work.right - mon.work.left) as f32;
        let max_text_w = (work_w * 0.58).min(900.0 * sc).max(220.0 * sc);

        let img = build_card(title, msg, sc, max_text_w);
        let total_w = img.width() as i32;
        let total_h = img.height() as i32;
        let sh = (13.0 * sc).round() as i32;
        let card_w = total_w - sh * 2;
        let card_h = total_h - sh * 2;
        let rad = (card_h as f32 / 2.0).min(22.0 * sc).max(10.0 * sc);
        let bgra = ui::card_to_bgra(&img, sh as f32, sh as f32, card_w as f32, card_h as f32, rad, sh as f32);

        let wx = mon.work.left + (work_w as i32 - total_w) / 2;
        let wy = mon.work.top + ((34.0 * sc).round() as i32) - sh;

        let cls = win::wide(CLASS_TOAST);
        let ttl = win::wide("PShop 提示");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            cls.as_ptr(),
            ttl.as_ptr(),
            WS_POPUP,
            wx,
            wy,
            total_w,
            total_h,
            core::ptr::null_mut(),
            core::ptr::null_mut(),
            win::hinstance(),
            core::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return;
        }
        // 停留时长：短消息约 1.0s，长消息按字数略增，上限 1.9s（"很快消失"）
        let chars = title.chars().count() + msg.chars().count();
        let hold_ms = (1000.0 + chars as f32 * 12.0).clamp(1000.0, 1900.0);
        let st = Box::new(ToastState { bgra, x: wx, y: wy, w: total_w, h: total_h, start: Instant::now(), hold_ms, last_alpha: 0 });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const ToastState;
        let _ = win::update_layered(hwnd, wx, wy, total_w, total_h, &(*p).bgra, 1);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(hwnd, TIMER_ID, 16, None);
    }
}