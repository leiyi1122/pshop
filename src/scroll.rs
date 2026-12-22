//! 手动滚动长截图：用户自己滚动页面，程序定时抓取选区并逐帧拼接
//! 操作：滚到底后按 Enter 完成；Esc 取消（键盘用低级钩子全局监听，不抢目标窗口焦点）
#![allow(non_snake_case)]
use image::RgbaImage;
use std::sync::atomic::{AtomicI32, AtomicIsize, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub struct ScrollMsg {
    pub result: Result<RgbaImage, String>,
    pub cancelled: bool,
}

/// 0 = 进行中，1 = 用户按 Enter 完成，-1 = 用户按 Esc 取消
static STOP: AtomicI32 = AtomicI32::new(0);
/// 长截图期间临时注册的全局热键 ID（主窗口 WM_HOTKEY 分发）
pub const HK_FINISH: i32 = 91;
pub const HK_CANCEL: i32 = 92;
/// 长截图期间显示在选区外围的取景框窗口（鼠标穿透，不干扰滚动）
static FRAME: AtomicIsize = AtomicIsize::new(0);
/// 长截图期间顶部可点击控制栏（自行滚动提示 + 完成/取消按钮）
static BAR: AtomicIsize = AtomicIsize::new(0);
const CLASS_SCROLL_FRAME: &str = "PShopScrollFrame";
const CLASS_SCROLL_BAR: &str = "PShopScrollBar";

struct ScrollBarState {
    sc: f32,
    wx: i32,
    wy: i32,
    w: i32,
    h: i32,
    bgra: Vec<u8>,
    hover: i32, // 1 = 完成，2 = 取消
    r_finish: RECT,
    r_cancel: RECT,
}

unsafe extern "system" fn frame_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn bar_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ScrollBarState;
        match msg {
            WM_MOUSEMOVE if !ptr.is_null() => {
                let lx = (lp & 0xffff) as i16 as i32;
                let ly = ((lp >> 16) & 0xffff) as i16 as i32;
                let st = &mut *ptr;
                let inside = |r: RECT| lx >= r.left && lx < r.right && ly >= r.top && ly < r.bottom;
                let hov = if inside(st.r_finish) {
                    1
                } else if inside(st.r_cancel) {
                    2
                } else {
                    0
                };
                if hov != st.hover {
                    st.hover = hov;
                    let (bgra, w, h, rf, rc) = render_scroll_bar(st.sc, st.hover);
                    st.bgra = bgra;
                    st.w = w;
                    st.h = h;
                    st.r_finish = rf;
                    st.r_cancel = rc;
                    let _ = crate::win::update_layered(hwnd, st.wx, st.wy, st.w, st.h, &st.bgra, 255);
                }
                0
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if !ptr.is_null() => {
                let lx = (lp & 0xffff) as i16 as i32;
                let ly = ((lp >> 16) & 0xffff) as i16 as i32;
                let st = &*ptr;
                let inside = |r: RECT| lx >= r.left && lx < r.right && ly >= r.top && ly < r.bottom;
                if inside(st.r_finish) {
                    stop(1);
                } else if inside(st.r_cancel) {
                    stop(-1);
                }
                0
            }
            WM_MOUSEACTIVATE => 3, // MA_NOACTIVATE：点击按钮不抢目标窗口焦点，滚轮继续作用在原窗口
            WM_SETCURSOR => {
                if !ptr.is_null() && (*ptr).hover != 0 {
                    let hc = LoadCursorW(core::ptr::null_mut(), IDC_HAND);
                    SetCursor(hc);
                    return 1;
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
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

pub fn register() {
    unsafe {
        crate::win::register_class(CLASS_SCROLL_FRAME, frame_proc, core::ptr::null_mut());
        crate::win::register_class(CLASS_SCROLL_BAR, bar_proc, core::ptr::null_mut());
    }
}

/// 主窗口收到 Enter / Esc 热键时调用
pub fn stop(code: i32) {
    STOP.store(code, Ordering::SeqCst);
}

/// 注销长截图临时热键（主线程调用）
pub fn cleanup_hotkeys() {
    unsafe {
        let hwnd = crate::app::main_hwnd();
        UnregisterHotKey(hwnd, HK_FINISH);
        UnregisterHotKey(hwnd, HK_CANCEL);
    }
}

/// 关闭选区外框与顶部控制栏（主线程调用）
pub fn close_frame() {
    let h = FRAME.swap(0, Ordering::SeqCst);
    if h != 0 {
        unsafe {
            DestroyWindow(h as HWND);
        }
    }
    let b = BAR.swap(0, Ordering::SeqCst);
    if b != 0 {
        unsafe {
            DestroyWindow(b as HWND);
        }
    }
}

/// 渲染顶部控制栏：深色半透明胶囊 + 蓝点提示文字 + 绿色✓完成(Enter) / 红色✕取消(Esc)
/// 返回 (预乘 BGRA, 宽, 高, 完成按钮命中矩形, 取消按钮命中矩形)
fn render_scroll_bar(sc: f32, hover: i32) -> (Vec<u8>, i32, i32, RECT, RECT) {
    use crate::imgutil::{self, Pt};
    let fam = "微软雅黑";
    let fs = 13.5 * sc;
    let fs_hint = 10.5 * sc;
    let pad_x = 18.0 * sc;
    let pad_y = 10.0 * sc;
    let icon_d = 26.0 * sc;
    let dot_d = 8.0 * sc;
    let dot_gap = 9.0 * sc;
    let igap = 6.0 * sc;
    let hgap = 5.0 * sc;
    let btn_gap = 8.0 * sc;
    let sep_gap = 16.0 * sc;
    let label = "长截图中 · 自行滚动页面";
    let f_txt = "完成";
    let f_hint = "Enter";
    let c_txt = "取消";
    let c_hint = "Esc";
    let lw = crate::text::measure_advance(fam, fs, label);
    let fw = icon_d + igap + crate::text::measure_advance(fam, fs, f_txt) + hgap + crate::text::measure_advance(fam, fs_hint, f_hint);
    let cw_btn = icon_d + igap + crate::text::measure_advance(fam, fs, c_txt) + hgap + crate::text::measure_advance(fam, fs_hint, c_hint);
    let ch = icon_d + pad_y * 2.0;
    let cw = pad_x * 2.0 + dot_d + dot_gap + lw + sep_gap + fw + btn_gap + cw_btn;
    let rad = ch / 2.0;
    let sh = (12.0 * sc).round();
    let total_w = (cw + sh * 2.0).ceil() as i32;
    let total_h = (ch + sh * 2.0).ceil() as i32;
    let (fx, fy) = (sh, sh);
    let mut img = RgbaImage::from_pixel(total_w as u32, total_h as u32, image::Rgba([16, 20, 30, 255]));
    // 深色半透明玻璃底
    imgutil::fill_round_rect_v(&mut img, fx, fy, cw, ch, rad, [46, 54, 74], 1.0, [18, 22, 33], 1.0);
    imgutil::fill_round_rect_v(&mut img, fx + 0.5, fy + 0.5, cw - 1.0, (ch * 0.5).max(rad + 1.0).min(ch), rad - 0.5, [255, 255, 255], 0.10, [255, 255, 255], 0.0);
    imgutil::stroke_round_rect_v(&mut img, fx + 0.5, fy + 0.5, cw - 1.0, ch - 1.0, rad - 0.5, [255, 255, 255], 1.0, 0.24, 0.10);
    let cy = fy + ch / 2.0;
    // 左侧蓝点 + 文字
    let dcx = fx + pad_x + dot_d / 2.0;
    imgutil::dot(&mut img, Pt::new(dcx, cy), dot_d / 2.0 + 2.2 * sc, crate::ui::ACCENT_LIGHT, 0.22);
    imgutil::dot(&mut img, Pt::new(dcx, cy), dot_d / 2.0, [92, 168, 255], 1.0);
    let label_x = (fx + pad_x + dot_d + dot_gap).round();
    crate::ui::draw_text_l(&mut img, label_x as i32, cy, label, fam, fs, [247, 249, 252], 1.0);
    let green = [46, 204, 113];
    let red = [239, 82, 82];
    let white = [247, 249, 252];
    let muted = [176, 186, 204];
    // 完成按钮
    let btn_y = cy - icon_d / 2.0;
    let mut bx = label_x + lw + sep_gap;
    let f_icon_cx = bx + icon_d / 2.0;
    if hover == 1 {
        imgutil::fill_round_rect(&mut img, bx - 6.0 * sc, btn_y - 3.0 * sc, fw + 12.0 * sc, icon_d + 6.0 * sc, (icon_d + 6.0 * sc) / 2.0, green, 0.20);
    }
    imgutil::stroke_round_circle(&mut img, f_icon_cx, cy, icon_d / 2.0 - 1.2 * sc, green, (2.1 * sc).max(1.4), 0.98);
    let k = icon_d * 0.11;
    imgutil::polyline(
        &mut img,
        &[Pt::new(f_icon_cx - k * 2.2, cy + k * 0.15), Pt::new(f_icon_cx - k * 0.55, cy + k * 1.75), Pt::new(f_icon_cx + k * 2.3, cy - k * 1.8)],
        green,
        (2.5 * sc).max(1.8),
        1.0,
    );
    let ftx = (bx + icon_d + igap).round() as i32;
    crate::ui::draw_text_l(&mut img, ftx, cy, f_txt, fam, fs, white, 1.0);
    let ftx_end = ftx as f32 + crate::text::measure_advance(fam, fs, f_txt) + hgap;
    crate::ui::draw_text_l(&mut img, ftx_end.round() as i32, cy + 1.0 * sc, f_hint, fam, fs_hint, muted, 1.0);
    let r_finish = RECT { left: (bx - 6.0 * sc) as i32, top: (btn_y - 3.0 * sc) as i32, right: (bx + fw + 6.0 * sc) as i32, bottom: (btn_y + icon_d + 3.0 * sc) as i32 };
    // 取消按钮
    bx += fw + btn_gap;
    let c_icon_cx = bx + icon_d / 2.0;
    if hover == 2 {
        imgutil::fill_round_rect(&mut img, bx - 6.0 * sc, btn_y - 3.0 * sc, cw_btn + 12.0 * sc, icon_d + 6.0 * sc, (icon_d + 6.0 * sc) / 2.0, red, 0.20);
    }
    imgutil::stroke_round_circle(&mut img, c_icon_cx, cy, icon_d / 2.0 - 1.2 * sc, red, (2.1 * sc).max(1.4), 0.98);
    let xk = icon_d * 0.21;
    let xw = (2.5 * sc).max(1.8);
    imgutil::line(&mut img, Pt::new(c_icon_cx - xk, cy - xk), Pt::new(c_icon_cx + xk, cy + xk), red, xw, 1.0);
    imgutil::line(&mut img, Pt::new(c_icon_cx + xk, cy - xk), Pt::new(c_icon_cx - xk, cy + xk), red, xw, 1.0);
    let ctx = (bx + icon_d + igap).round() as i32;
    crate::ui::draw_text_l(&mut img, ctx, cy, c_txt, fam, fs, white, 1.0);
    let ctx_end = ctx as f32 + crate::text::measure_advance(fam, fs, c_txt) + hgap;
    crate::ui::draw_text_l(&mut img, ctx_end.round() as i32, cy + 1.0 * sc, c_hint, fam, fs_hint, muted, 1.0);
    let r_cancel = RECT { left: (bx - 6.0 * sc) as i32, top: (btn_y - 3.0 * sc) as i32, right: (bx + cw_btn + 6.0 * sc) as i32, bottom: (btn_y + icon_d + 3.0 * sc) as i32 };
    let bgra = crate::ui::card_to_bgra(&img, fx, fy, cw, ch, rad, sh);
    (bgra, total_w, total_h, r_finish, r_cancel)
}

/// 创建顶部常驻控制栏（可点击完成/取消，不抢焦点）
fn create_scroll_bar(rect: RECT) -> isize {
    unsafe {
        let sc = crate::app::try_with_app(|a| a.settings.scale()).unwrap_or(1.3).clamp(0.85, 1.75);
        let mon = crate::win::monitor_at_point((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
        let work_w = (mon.work.right - mon.work.left) as f32;
        let sh = (12.0 * sc).round() as i32;
        let (bgra, total_w, total_h, r_finish, r_cancel) = render_scroll_bar(sc, 0);
        let wx = mon.work.left + (work_w as i32 - total_w) / 2;
        let wy = mon.work.top + ((34.0 * sc).round() as i32) - sh;
        let cls = crate::win::wide(CLASS_SCROLL_BAR);
        let ttl = crate::win::wide("PShop 长截图控制栏");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            cls.as_ptr(),
            ttl.as_ptr(),
            WS_POPUP,
            wx,
            wy,
            total_w,
            total_h,
            core::ptr::null_mut(),
            core::ptr::null_mut(),
            crate::win::hinstance(),
            core::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return 0;
        }
        let st = Box::new(ScrollBarState { sc, wx, wy, w: total_w, h: total_h, bgra, hover: 0, r_finish, r_cancel });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const ScrollBarState;
        let _ = crate::win::update_layered(hwnd, wx, wy, total_w, total_h, &(*p).bgra, 255);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        hwnd as isize
    }
}

#[inline]
fn blend_px(buf: &mut [u8], stride: usize, x: i32, y: i32, rgb: [u8; 3], a: f32) {
    if a <= 0.0 {
        return;
    }
    let i = y as usize * stride + x as usize * 4;
    if i + 3 >= buf.len() {
        return;
    }
    let a = a.min(1.0);
    let inv = 1.0 - a;
    // buf 为预乘 BGRA
    let sb = (rgb[2] as f32 * a).round() as u8;
    let sg = (rgb[1] as f32 * a).round() as u8;
    let sr = (rgb[0] as f32 * a).round() as u8;
    buf[i] = (sb as f32 + buf[i] as f32 * inv).min(255.0) as u8;
    buf[i + 1] = (sg as f32 + buf[i + 1] as f32 * inv).min(255.0) as u8;
    buf[i + 2] = (sr as f32 + buf[i + 2] as f32 * inv).min(255.0) as u8;
    buf[i + 3] = ((a * 255.0) + buf[i + 3] as f32 * inv).min(255.0) as u8;
}

#[allow(clippy::too_many_arguments)]
fn fill_band(buf: &mut [u8], ww: i32, hh: i32, x0: i32, y0: i32, x1: i32, y1: i32, rgb: [u8; 3], a: f32) {
    let x0 = x0.max(0);
    let y0 = y0.max(0);
    let x1 = x1.min(ww);
    let y1 = y1.min(hh);
    for y in y0..y1 {
        for x in x0..x1 {
            blend_px(buf, ww as usize * 4, x, y, rgb, a);
        }
    }
}

/// 在选区外围创建鼠标穿透的取景框：暗色描边 + 青色亮线 + 外发光，选区内部完全不遮挡
fn create_region_frame(rect: RECT) -> isize {
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w < 8 || h < 8 {
        return 0;
    }
    let pad = 16i32;
    let ww = w + pad * 2;
    let hh = h + pad * 2;
    let wx = rect.left - pad;
    let wy = rect.top - pad;
    let mut buf = vec![0u8; (ww as usize) * (hh as usize) * 4];
    let (sx0, sy0, sx1, sy1) = (pad, pad, pad + w, pad + h);
    let accent = crate::ui::ACCENT_CYAN;
    let dark = [6, 8, 14];
    // 外发光（渐隐，不压暗画面）
    for i in 0..6 {
        let a = 0.20 * (1.0 - i as f32 / 6.0);
        let d0 = 9 + i;
        let d1 = d0 + 1;
        fill_band(&mut buf, ww, hh, sx0 - d1, sy0 - d1, sx1 + d1, sy0 - d0, accent, a);
        fill_band(&mut buf, ww, hh, sx0 - d1, sy1 + d0, sx1 + d1, sy1 + d1, accent, a);
        fill_band(&mut buf, ww, hh, sx0 - d1, sy0 - d1, sx0 - d0, sy1 + d1, accent, a);
        fill_band(&mut buf, ww, hh, sx1 + d0, sy0 - d1, sx1 + d1, sy1 + d1, accent, a);
    }
    // 暗色衬边（亮背景上也醒目）
    fill_band(&mut buf, ww, hh, sx0 - 8, sy0 - 8, sx1 + 8, sy0 - 6, dark, 0.62);
    fill_band(&mut buf, ww, hh, sx0 - 8, sy1 + 6, sx1 + 8, sy1 + 8, dark, 0.62);
    fill_band(&mut buf, ww, hh, sx0 - 8, sy0 - 8, sx0 - 6, sy1 + 8, dark, 0.62);
    fill_band(&mut buf, ww, hh, sx1 + 6, sy0 - 8, sx1 + 8, sy1 + 8, dark, 0.62);
    // 青色主线（4px，距选区 2px）
    fill_band(&mut buf, ww, hh, sx0 - 6, sy0 - 6, sx1 + 6, sy0 - 2, accent, 1.0);
    fill_band(&mut buf, ww, hh, sx0 - 6, sy1 + 2, sx1 + 6, sy1 + 6, accent, 1.0);
    fill_band(&mut buf, ww, hh, sx0 - 6, sy0 - 6, sx0 - 2, sy1 + 6, accent, 1.0);
    fill_band(&mut buf, ww, hh, sx1 + 2, sy0 - 6, sx1 + 6, sy1 + 6, accent, 1.0);
    // 四角白色短角标，边界更明确
    let l = 18i32.min(w / 2).min(h / 2);
    let t = 6i32;
    for (cx, cy, dx, dy) in [(sx0 - 6, sy0 - 6, 1, 1), (sx1 + 6, sy0 - 6, -1, 1), (sx0 - 6, sy1 + 6, 1, -1), (sx1 + 6, sy1 + 6, -1, -1)] {
        let hx0 = cx.min(cx + dx * l);
        let hx1 = cx.max(cx + dx * l);
        let hy0 = cy.min(cy + dy * t);
        let hy1 = cy.max(cy + dy * t);
        fill_band(&mut buf, ww, hh, hx0, hy0, hx1, hy1, [255, 255, 255], 0.95);
        let vx0 = cx.min(cx + dx * t);
        let vx1 = cx.max(cx + dx * t);
        let vy0 = cy.min(cy + dy * l);
        let vy1 = cy.max(cy + dy * l);
        fill_band(&mut buf, ww, hh, vx0, vy0, vx1, vy1, [255, 255, 255], 0.95);
    }
    unsafe {
        let cls = crate::win::wide(CLASS_SCROLL_FRAME);
        let ttl = crate::win::wide("");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            cls.as_ptr(),
            ttl.as_ptr(),
            WS_POPUP,
            wx,
            wy,
            ww,
            hh,
            core::ptr::null_mut(),
            core::ptr::null_mut(),
            crate::win::hinstance(),
            core::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return 0;
        }
        let _ = crate::win::update_layered(hwnd, wx, wy, ww, hh, &buf, 255);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        hwnd as isize
    }
}

pub fn start(rect: RECT) {
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w < 16 || h < 16 {
        crate::app::toast("PShop 长截图", "选区太小");
        return;
    }
    crate::app::with_app(|a| a.scrolling = true);
    let hwnd_main = crate::app::main_hwnd() as isize;
    // 用临时全局热键监听 Enter（完成）/ Esc（取消）：不需要键盘钩子、不抢焦点、不在目标窗口输入
    STOP.store(0, Ordering::SeqCst);
    let ok_enter = unsafe { RegisterHotKey(hwnd_main as _, HK_FINISH, 0, VK_RETURN as u32) } != 0;
    let ok_esc = unsafe { RegisterHotKey(hwnd_main as _, HK_CANCEL, 0, VK_ESCAPE as u32) } != 0;
    crate::app::dbg_log(&format!("scroll hotkeys enter={} esc={}", ok_enter, ok_esc));
    if !ok_enter || !ok_esc {
        cleanup_hotkeys();
        crate::app::with_app(|a| a.scrolling = false);
        crate::app::toast("PShop 长截图", "无法注册 Enter/Esc 热键（可能被其他程序占用），长截图已取消");
        return;
    }
    // 选区外围显示鼠标穿透取景框，滚动过程中清楚看到截取范围
    let frame_raw = create_region_frame(rect);
    FRAME.store(frame_raw, Ordering::SeqCst);
    // 顶部显示可点击控制栏：长截图中 · 自行滚动页面 + 完成(Enter) / 取消(Esc) 按钮
    let bar_raw = create_scroll_bar(rect);
    BAR.store(bar_raw, Ordering::SeqCst);
    std::thread::spawn(move || {
        let (result, cancelled) = run_manual(rect, w, h);
        let m = Box::new(ScrollMsg { result, cancelled });
        unsafe {
            PostMessageW(hwnd_main as _, crate::app::WM_SCROLL_DONE, 0, Box::into_raw(m) as isize);
        }
    });
}

fn frames_same(a: &RgbaImage, b: &RgbaImage) -> bool {
    if a.dimensions() != b.dimensions() {
        return false;
    }
    let x = a.as_raw();
    let y = b.as_raw();
    let len = x.len().min(y.len());
    let mut i = 0usize;
    while i + 3 < len {
        if (x[i] as i32 - y[i] as i32).abs() > 4
            || (x[i + 1] as i32 - y[i + 1] as i32).abs() > 4
            || (x[i + 2] as i32 - y[i + 2] as i32).abs() > 4
        {
            return false;
        }
        i += 4;
    }
    true
}

/// 行采样签名：每行在等距列上取亮度 + 是否属于“有内容”的行（有文字/图像起伏）
struct RowSig {
    cols: usize,
    lum: Vec<u8>,
    detail: Vec<bool>,
}

fn build_rowsig(img: &RgbaImage) -> RowSig {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let cols = 40usize.min(w).max(8);
    let raw = img.as_raw();
    let mut lum = vec![0u8; h * cols];
    let mut detail = vec![false; h];
    for y in 0..h {
        let base = y * w * 4;
        let mut mn = 255u8;
        let mut mx = 0u8;
        for c in 0..cols {
            let x = (c * (w - 1)) / (cols - 1);
            let p = base + x * 4;
            let l = ((raw[p] as u32 * 77 + raw[p + 1] as u32 * 150 + raw[p + 2] as u32 * 29) >> 8) as u8;
            lum[y * cols + c] = l;
            mn = mn.min(l);
            mx = mx.max(l);
        }
        detail[y] = mx.saturating_sub(mn) > 24;
    }
    RowSig { cols, lum, detail }
}

/// 通过整段重叠区域对齐求“向下滚动了多少行（delta）”。
/// 关键点：
/// - 不再拿固定 90 行底部带做匹配（底部常是空白，空白对空白会误匹配导致大面积重复/错位）；
/// - 对每个候选位移比较整个重叠区域里所有“有内容”的行；
/// - 评分以“对齐上的有内容行数”为主（而不是比例优先）：页面里的固定标题栏/输入框/滚动条
///   会让真实位移的比例略低于 1，如果按比例优先，某个只重叠几十行的错误大位移反而能拿到
///   100% 比例并胜出，进而把整屏旧内容重复拼进去；
/// - 只做纯像素对齐，不做任何自动滚动/猜测；delta=0 胜出或没把握时返回 None（宁可不拼也不重复）。
fn find_scroll_delta(prev: &RgbaImage, new: &RgbaImage) -> Option<u32> {
    let (w, h) = (prev.width() as usize, prev.height() as usize);
    if new.width() as usize != w || new.height() as usize != h {
        return None;
    }
    if w < 16 || h < 32 {
        return None;
    }
    let sp = build_rowsig(prev);
    let sn = build_rowsig(new);
    let cols = sp.cols;
    // 找出“固定在屏幕同一位置没动”的有内容行（固定顶栏/底栏/悬浮按钮等）：
    // 它们在任意非零候选位移下都会造成失配，需要从对齐评分里剔除，否则真实位移会被误判。
    let mut fixed = vec![false; h];
    for y in 0..h {
        if !sp.detail[y] && !sn.detail[y] {
            continue;
        }
        let mut e = 0u32;
        let b = y * cols;
        for c in 0..cols {
            e += (sp.lum[b + c] as i32 - sn.lum[b + c] as i32).unsigned_abs();
        }
        if e as f32 / cols as f32 <= 4.0 {
            fixed[y] = true;
        }
    }
    let min_overlap = 24usize.min(h / 2);
    let max_delta = h.saturating_sub(min_overlap);
    // (matched, mean_err, delta, ratio)
    let mut best: Option<(usize, f32, u32, f32)> = None;
    for delta in 0..=max_delta {
        let overlap = h - delta;
        let mut total = 0usize;
        let mut matched = 0usize;
        let mut err_sum = 0.0f32;
        for y in 0..overlap {
            let py = y + delta;
            // 固定栏行不参与匹配；纯空白行也不参与，避免“空白对空白”误判
            if fixed[y] || fixed[py] {
                continue;
            }
            if !sn.detail[y] && !sp.detail[py] {
                continue;
            }
            total += 1;
            let mut e = 0u32;
            let nb = y * cols;
            let pb = py * cols;
            for c in 0..cols {
                e += (sp.lum[pb + c] as i32 - sn.lum[nb + c] as i32).unsigned_abs();
            }
            let avg = e as f32 / cols as f32;
            if avg <= 9.0 {
                matched += 1;
                err_sum += avg;
            }
        }
        // 有效性校验：重叠区域内要真的有足够多内容行，且绝大多数都对齐，
        // 否则滚动太快/内容尚未加载时会把完全无关的两帧硬凑在一起，造成接缝文字叠一块。
        let min_total = 10usize.max(overlap / 20);
        if total < min_total || matched < 8 {
            continue;
        }
        let ratio = matched as f32 / total as f32;
        if ratio < 0.60 {
            continue;
        }
        let mean = err_sum / matched as f32;
        let better = match best {
            None => true,
            Some((bm, bmean, _, _)) => {
                matched > bm || (matched == bm && mean < bmean)
            }
        };
        if better {
            best = Some((matched, mean, delta as u32, ratio));
        }
    }
    let (_, _, d, _) = best?;
    if d == 0 {
        // 页面没有真正滚动（只是光标/悬停/滚动条变化），不追加
        return None;
    }
    // 在候选位移附近做 ±4 行精细校正：文本行抗锯齿时差 1~2 行也可能被粗采样判为“对齐”，
    // 但接缝会切在字中间导致看起来像文字叠在一块；用更细的平均误差选最准的那一行。
    let lo = d.saturating_sub(4);
    let hi = (d + 4).min(max_delta as u32);
    let mut best_d = d;
    let mut best_cost = f32::INFINITY;
    for dd in lo..=hi {
        let delta = dd as usize;
        let overlap = h - delta;
        let mut cost_sum = 0.0f32;
        let mut cnt = 0usize;
        for y in 0..overlap {
            let py = y + delta;
            if fixed[y] || fixed[py] {
                continue;
            }
            if !sn.detail[y] && !sp.detail[py] {
                continue;
            }
            let mut e = 0u32;
            let nb = y * cols;
            let pb = py * cols;
            for c in 0..cols {
                e += (sp.lum[pb + c] as i32 - sn.lum[nb + c] as i32).unsigned_abs();
            }
            cost_sum += e as f32 / cols as f32;
            cnt += 1;
        }
        if cnt < 6 {
            continue;
        }
        let avg = cost_sum / cnt as f32;
        if avg < best_cost {
            best_cost = avg;
            best_d = dd;
        }
    }
    Some(best_d)
}

/// 手动模式主循环：不移动鼠标、不注入滚轮，只定时抓帧并把新露出的内容拼到下方
fn run_manual(rect: RECT, w: i32, h: i32) -> (Result<RgbaImage, String>, bool) {
    let first = match crate::win::capture_rect(rect.left, rect.top, w, h) {
        Some(f) => f,
        None => return (Err("首帧采集失败".into()), false),
    };
    let mut stitched = first.clone();
    let mut last = first;
    let max_total_h: u32 = 20000;
    let mut progress = 0usize;
    let mut partial_note = false;
    let started = Instant::now();
    let mut last_poll = Instant::now() - Duration::from_millis(200);
    let mut cancel = false;
    loop {
        let st = STOP.load(Ordering::SeqCst);
            if st == -1 {
                cancel = true;
                break;
            }
            if st == 1 {
                break;
            }
            if started.elapsed() > Duration::from_secs(600) {
                partial_note = true;
                break;
            }
            if last_poll.elapsed() >= Duration::from_millis(90) {
                last_poll = Instant::now();
                if stitched.height() >= max_total_h {
                    partial_note = true;
                    break;
                }
                let Some(frame) = crate::win::capture_rect(rect.left, rect.top, w, h) else {
                    continue;
                };
                if frames_same(&last, &frame) {
                    continue;
                }
                if let Some(delta) = find_scroll_delta(&last, &frame) {
                    let fh = frame.height();
                    crate::app::dbg_log(&format!("scroll delta={} frame_h={}", delta, fh));
                    // 向下滚动 delta 行：new 顶部 (fh - delta) 行与 prev 底部重合，只追加 new 最底部 delta 行
                    let start_row = fh.saturating_sub(delta);
                    if start_row >= fh || delta == 0 {
                        continue;
                    }
                    let add_h = fh - start_row;
                    if stitched.height() + add_h > max_total_h {
                        partial_note = true;
                        break;
                    }
                    let new_h = stitched.height() + add_h;
                    let mut merged = RgbaImage::new(stitched.width(), new_h);
                    image::imageops::replace(&mut merged, &stitched, 0, 0);
                    let piece = image::imageops::crop_imm(&frame, 0, start_row, frame.width(), add_h).to_image();
                    image::imageops::replace(&mut merged, &piece, 0, stitched.height() as i64);
                    stitched = merged;
                    last = frame;
                    progress += 1;
                } else {
                    // 没匹配上（滚得太快/懒加载/局部动画）：这一帧不能乱拼，否则会截断卡片或文字叠一起。
                    // 但必须把基准帧更新到当前画面，否则后续帧和旧基准永远没有重叠，长截图会直接停止拼接。
                    crate::app::dbg_log("scroll skip frame: no confident match");
                    partial_note = true;
                    last = frame;
                }
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        if cancel {
            return (Err(String::new()), true);
        }
        if progress == 0 {
            return (Err("没有检测到新的滚动内容：请先滚动页面，再按 Enter 完成".into()), false);
        }
        let _ = partial_note;
        (Ok(stitched), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// 造一页"文字+空白"的假页面：灰度条带模拟文字行，空白段模拟段落间距
    fn fake_page(w: u32, total_h: u32) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(w, total_h, Rgba([250, 250, 252, 255]));
        let mut y = 20u32;
        let mut seed = 12345u32;
        while y + 20 < total_h {
            let lines = 4 + (seed % 7);
            for _ in 0..lines {
                if y + 4 >= total_h {
                    break;
                }
                let mut x = 16u32 + (seed % 23);
                while x + 8 < w - 16 {
                    let len = 12 + (seed % 37);
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    for dx in 0..len.min(w - 16 - x) {
                        for dy in 0..3 {
                            img.put_pixel(x + dx, y + dy, Rgba([40 + (seed % 60) as u8, 45, 60, 255]));
                        }
                    }
                    x += len + 6 + (seed % 9);
                }
                y += 7;
            }
            y += 25 + (seed % 60);
        }
        img
    }

    fn crop(img: &RgbaImage, y0: u32, h: u32) -> RgbaImage {
        let mut out = RgbaImage::new(img.width(), h);
        for y in 0..h {
            for x in 0..img.width() {
                out.put_pixel(x, y, *img.get_pixel(x, (y0 + y).min(img.height() - 1)));
            }
        }
        out
    }

    #[test]
    fn detects_scroll_deltas_including_blank_bottom() {
        let page = fake_page(600, 4000);
        let h = 800u32;
        let prev = crop(&page, 300, h);
        for delta in [12u32, 60, 137, 400, 650] {
            let next = crop(&page, 300 + delta, h);
            let got = find_scroll_delta(&prev, &next);
            assert_eq!(got, Some(delta), "delta={}", delta);
        }
    }

    #[test]
    fn ignores_non_scroll_small_change() {
        let page = fake_page(600, 2000);
        let prev = crop(&page, 200, 800);
        let mut next = prev.clone();
        for y in 300..304 {
            for x in 100..104 {
                next.put_pixel(x, y, Rgba([255, 0, 0, 255]));
            }
        }
        assert_eq!(find_scroll_delta(&prev, &next), None);
    }

    #[test]
    fn two_scroll_steps_do_not_duplicate() {
        let page = fake_page(600, 4000);
        let h = 800u32;
        let f0 = crop(&page, 300, h);
        let f1 = crop(&page, 420, h);
        let f2 = crop(&page, 510, h);
        assert_eq!(find_scroll_delta(&f0, &f1), Some(120));
        assert_eq!(find_scroll_delta(&f1, &f2), Some(90));
    }

    /// 模拟带固定顶栏/底栏的页面：长截图选区里包含不随滚动移动的固定区域
    fn crop_fixed(img: &RgbaImage, y0: u32, h: u32, fixed_top: u32, fixed_bottom: u32) -> RgbaImage {
        let mut out = crop(img, y0, h);
        // 固定顶栏：顶部 60 行画一条横跨全宽的色带+文字块（每帧相同）
        for y in 0..fixed_top.min(h) {
            for x in 0..out.width() {
                let c = if y % 9 < 3 && x % 11 < 6 { Rgba([30, 40, 60, 255]) } else { Rgba([235, 238, 245, 255]) };
                out.put_pixel(x, y, c);
            }
        }
        // 固定底栏：底部 80 行输入框样式（每帧相同）
        for yy in 0..fixed_bottom.min(h) {
            let y = h - 1 - yy;
            for x in 0..out.width() {
                let c = if yy % 10 < 4 && x % 13 < 7 { Rgba([50, 70, 90, 255]) } else { Rgba([245, 245, 248, 255]) };
                out.put_pixel(x, y, c);
            }
        }
        out
    }

    #[test]
    fn detects_scroll_with_fixed_header_footer() {
        let page = fake_page(600, 4000);
        let h = 800u32;
        let prev = crop_fixed(&page, 300, h, 60, 80);
        for delta in [15u32, 120, 333, 600] {
            let next = crop_fixed(&page, 300 + delta, h, 60, 80);
            assert_eq!(find_scroll_delta(&prev, &next), Some(delta), "delta={}", delta);
        }
    }

    #[test]
    fn fixed_header_footer_change_alone_is_ignored() {
        let page = fake_page(600, 2000);
        let h = 800u32;
        let prev = crop_fixed(&page, 200, h, 60, 80);
        // 页面没滚动，只让固定栏里的一个小图标闪烁变化
        let mut next = prev.clone();
        for y in 20..26 {
            for x in 200..206 {
                next.put_pixel(x, y, Rgba([255, 120, 0, 255]));
            }
        }
        assert_eq!(find_scroll_delta(&prev, &next), None);
    }

    fn draw_card(img: &mut RgbaImage, y0: u32) {
        let w = img.width();
        for y in y0..y0 + 64 {
            for x in 60..w.min(420) {
                let c = if y % 8 < 3 && x % 12 < 6 { Rgba([30, 35, 50, 255]) } else { Rgba([235, 236, 240, 255]) };
                img.put_pixel(x, y, c);
            }
        }
    }

    #[test]
    fn rejects_unrelated_frames_with_repeated_card() {
        // 两帧内容完全不同，但都有一张相同的 pshop.exe 卡片：不能因为卡片恰好对齐就误当成滚动
        let p1 = fake_page(600, 2000);
        let p2 = fake_page(600, 2500);
        let mut prev = crop(&p1, 100, 800);
        let mut next = crop(&p2, 900, 800);
        draw_card(&mut prev, 450);
        draw_card(&mut next, 100);
        assert_eq!(find_scroll_delta(&prev, &next), None);
    }

    #[test]
    fn rejects_jump_without_overlap() {
        let page = fake_page(600, 6000);
        let prev = crop(&page, 200, 800);
        let next = crop(&page, 200 + 1100, 800); // 一次滚过一屏多，没有重叠
        assert_eq!(find_scroll_delta(&prev, &next), None);
    }
}