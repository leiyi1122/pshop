//! 现代深色托盘菜单：自绘分层弹窗（圆角卡片 / 矢量图标 / 开关），替代 Win32 原生菜单
#![allow(non_snake_case)]
use crate::ui::{self, Icon};
use crate::win;
use image::RgbaImage;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CLASS_TRAY_MENU: &str = "PShopTrayMenu";

// 逻辑尺寸（1.0 缩放时），实际菜单按 ui_scale 等比放大
const MENU_W: i32 = 312;
const SHADOW: i32 = 10;
const PAD_X: i32 = 8;
const ITEM_H: i32 = 36;
const HEADER_H: i32 = 28;
const SEP_H: i32 = 9;

/// 托盘菜单尺寸参数（随界面缩放变化）
#[derive(Clone, Copy)]
struct MenuMetrics {
    sc: f32,
    menu_w: i32,
    shadow: i32,
    pad_x: i32,
    item_h: i32,
    header_h: i32,
    sep_h: i32,
}

impl MenuMetrics {
    fn new(sc: f32) -> Self {
        let s = sc.clamp(0.8, 1.6);
        let px = |v: i32| ((v as f32) * s).round() as i32;
        Self { sc: s, menu_w: px(MENU_W), shadow: px(SHADOW), pad_x: px(PAD_X), item_h: px(ITEM_H), header_h: px(HEADER_H), sep_h: px(SEP_H) }
    }
    fn f(&self, v: f32) -> f32 {
        v * self.sc
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum MenuKind {
    Header,
    Item,
    Sep,
}

#[derive(Clone)]
pub struct MenuItem {
    pub kind: MenuKind,
    pub label: String,
    pub hint: String,
    pub icon: Icon,
    pub checked: Option<bool>,
    pub enabled: bool,
    pub cmd: u32,
}

impl MenuItem {
    pub fn header(label: &str) -> Self {
        Self { kind: MenuKind::Header, label: label.into(), hint: String::new(), icon: Icon::Shot, checked: None, enabled: true, cmd: 0 }
    }
    pub fn item(label: &str, hint: &str, icon: Icon, cmd: u32) -> Self {
        Self { kind: MenuKind::Item, label: label.into(), hint: hint.into(), icon, checked: None, enabled: true, cmd }
    }
    pub fn toggle(label: &str, on: bool, icon: Icon, cmd: u32) -> Self {
        Self { kind: MenuKind::Item, label: label.into(), hint: String::new(), icon, checked: Some(on), enabled: true, cmd }
    }
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
    pub fn sep() -> Self {
        Self { kind: MenuKind::Sep, label: String::new(), hint: String::new(), icon: Icon::Shot, checked: None, enabled: true, cmd: 0 }
    }
}

struct TrayMenuState {
    items: Vec<MenuItem>,
    rects: Vec<RECT>,
    hover: Option<usize>,
    card_x: i32,
    card_y: i32,
    card_w: i32,
    card_h: i32,
    m: MenuMetrics,
    base: Vec<u8>,
}

unsafe extern "system" fn tray_menu_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::app::guard_proc("tray-menu", move || unsafe { tray_menu_proc_inner(hwnd, msg, wp, lp) })
}

unsafe extern "system" fn tray_menu_proc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayMenuState;
        match msg {
            WM_MOUSEMOVE if !ptr.is_null() => {
                let st = &mut *ptr;
                let lx = (lp & 0xffff) as i16 as i32 - st.m.shadow;
                let ly = ((lp >> 16) & 0xffff) as i16 as i32 - st.m.shadow;
                let mut hit = None;
                for (i, r) in st.rects.iter().enumerate() {
                    if lx >= r.left && lx < r.right && ly >= r.top && ly < r.bottom && st.items[i].kind == MenuKind::Item && st.items[i].enabled {
                        hit = Some(i);
                        break;
                    }
                }
                if hit != st.hover {
                    st.hover = hit;
                    push_menu(hwnd, st);
                }
                0
            }
            WM_LBUTTONUP if !ptr.is_null() => {
                let st = &*ptr;
                let lx = (lp & 0xffff) as i16 as i32 - st.m.shadow;
                let ly = ((lp >> 16) & 0xffff) as i16 as i32 - st.m.shadow;
                let mut cmd = 0u32;
                for (i, r) in st.rects.iter().enumerate() {
                    if lx >= r.left && lx < r.right && ly >= r.top && ly < r.bottom && st.items[i].kind == MenuKind::Item && st.items[i].enabled {
                        cmd = st.items[i].cmd;
                        break;
                    }
                }
                let main = crate::app::main_hwnd();
                close_menu(hwnd);
                if cmd != 0 && !main.is_null() {
                    PostMessageW(main, crate::app::WM_APP_CMD, cmd as WPARAM, 0);
                }
                0
            }
            WM_RBUTTONUP => {
                close_menu(hwnd);
                0
            }
            WM_KEYDOWN => {
                if wp as u16 == VK_ESCAPE {
                    close_menu(hwnd);
                }
                let _ = (hwnd, msg, wp, lp);
                0
            }
            WM_CAPTURECHANGED => {
                // 点击到菜单外部：关闭
                close_menu(hwnd);
                0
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

fn close_menu(hwnd: HWND) {
    unsafe {
        if GetCapture() == hwnd {
            ReleaseCapture();
        }
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
    }
}

pub fn register() {
    unsafe {
        win::register_class(CLASS_TRAY_MENU, tray_menu_proc, core::ptr::null_mut());
    }
}

fn item_height(it: &MenuItem, m: &MenuMetrics) -> i32 {
    match it.kind {
        MenuKind::Header => m.header_h,
        MenuKind::Item => m.item_h,
        MenuKind::Sep => m.sep_h,
    }
}

fn render_canvas(st: &TrayMenuState, hover: Option<usize>) -> RgbaImage {
    let m = &st.m;
    let (cw, ch) = (st.card_w, st.card_h);
    let sh = m.shadow;
    let mut img = RgbaImage::from_pixel((cw + sh * 2) as u32, (ch + sh * 2) as u32, image::Rgba([243, 246, 251, 255]));
    // 玻璃卡片底：上亮下暗渐变 + 顶部主题色淡染 + 顶部柔光（card_to_bgra 会按 SDF 抠出圆角与投影）
    let accent = ui::accent_or_default();
    let fx = sh as f32;
    crate::imgutil::fill_round_rect_v(&mut img, fx, fx, cw as f32, ch as f32, m.f(14.0), [255, 255, 255], 1.0, [243, 246, 251], 1.0);
    crate::imgutil::fill_round_rect_v(&mut img, fx, fx, cw as f32, m.f(110.0).min(ch as f32), m.f(14.0), accent, 0.075, accent, 0.0);
    crate::imgutil::fill_round_rect_v(&mut img, fx + 0.5, fx + 0.5, cw as f32 - 1.0, m.f(120.0).min(ch as f32 * 0.4), m.f(13.5), [255, 255, 255], 0.0, [255, 255, 255], 0.0);
    // hover 高亮（上亮下淡的玻璃按钮感）
    if let Some(i) = hover {
        if let Some(r) = st.rects.get(i) {
            let rr = RECT { left: r.left + sh, top: r.top + sh, right: r.right + sh, bottom: r.bottom + sh };
            crate::imgutil::fill_round_rect_v(&mut img, rr.left as f32, rr.top as f32 + 1.0, (rr.right - rr.left) as f32, (rr.bottom - rr.top) as f32 - 2.0, m.f(8.0), [22, 119, 255], 0.11, [22, 119, 255], 0.055);
        }
    }
    for (i, it) in st.items.iter().enumerate() {
        let r = st.rects[i];
        let cy = (r.top + r.bottom) as f32 / 2.0 + sh as f32;
        match it.kind {
            MenuKind::Header => {
                ui::draw_text_l(&mut img, m.pad_x + m.f(12.0) as i32 + sh, cy + 1.0, &it.label, "微软雅黑", m.f(12.0), ui::TEXT_MUTED, 1.0);
            }
            MenuKind::Sep => {
                crate::imgutil::fill_rect(&mut img, (m.pad_x + m.f(8.0) as i32 + sh) as f32, cy - 0.5, (cw - m.pad_x * 2) as f32 - m.f(16.0), 1.0, ui::BORDER, 0.8);
            }
            MenuKind::Item => {
                let dim = !it.enabled;
                let col = if dim { ui::TEXT_MUTED } else { ui::TEXT };
                let ic_col = if dim { ui::TEXT_MUTED } else { [71, 85, 105] };
                ui::draw_icon(&mut img, it.icon, (m.pad_x + m.f(22.0) as i32 + sh) as f32, cy, m.f(17.0), ic_col, 1.0);
                ui::draw_text_l(&mut img, m.pad_x + m.f(44.0) as i32 + sh, cy, &it.label, "微软雅黑", m.f(14.5), col, 1.0);
                if let Some(on) = it.checked {
                    // 现代拨动开关
                    let sw_w = m.f(32.0);
                    let sw_h = m.f(18.0);
                    let sx = (cw - m.pad_x - m.f(12.0) as i32 - sw_w as i32 + sh) as f32;
                    let sy = cy - sw_h / 2.0;
                    if on {
                        crate::imgutil::fill_round_rect(&mut img, sx, sy, sw_w, sw_h, sw_h / 2.0, ui::ACCENT, 1.0);
                    } else {
                        crate::imgutil::fill_round_rect(&mut img, sx, sy, sw_w, sw_h, sw_h / 2.0, [203, 211, 224], 1.0);
                    }
                    let kx = if on { sx + sw_w - m.f(9.0) } else { sx + m.f(9.0) };
                    crate::imgutil::dot(&mut img, crate::imgutil::Pt::new(kx, cy), m.f(6.5), [255, 255, 255], 1.0);
                } else if !it.hint.is_empty() {
                    // 右侧快捷键小胶囊
                    let (tw, th) = ui::text_size(&it.hint, "Segoe UI", m.f(12.0));
                    let pw = tw + m.f(4.0);
                    let px = (cw - m.pad_x - m.f(10.0) as i32) as f32 + sh as f32 - pw;
                    crate::imgutil::fill_round_rect(&mut img, px, cy - (th + m.f(4.0)) / 2.0, pw, th + m.f(4.0), m.f(5.0), [232, 237, 245], 1.0);
                    ui::draw_text_c(&mut img, px + pw / 2.0, cy, &it.hint, "Segoe UI", m.f(12.0), ui::TEXT_DIM, 1.0);
                }
            }
        }
    }
    // 玻璃边缘：上沿亮、下沿隐（圆角）
    crate::imgutil::stroke_round_rect_v(&mut img, fx + 0.5, fx + 0.5, cw as f32 - 1.0, ch as f32 - 1.0, m.f(14.0) - 0.5, [15, 23, 42], 1.0, 0.16, 0.09);
    img
}

fn push_menu(hwnd: HWND, st: &TrayMenuState) {
    let canvas = render_canvas(st, st.hover);
    let sh = st.m.shadow as f32;
    let bgra = ui::card_to_bgra(&canvas, sh, sh, st.card_w as f32, st.card_h as f32, st.m.f(14.0), sh);
    let (w, h) = (canvas.width() as i32, canvas.height() as i32);
    let (wx, wy) = unsafe {
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut r);
        (r.left, r.top)
    };
    unsafe {
        let _ = win::update_layered(hwnd, wx, wy, w, h, &bgra, 255);
    }
}

fn rect_of(index: usize, items: &[MenuItem], m: &MenuMetrics) -> RECT {
    let mut y = ((6.0 * m.sc).round()) as i32;
    for (i, it) in items.iter().enumerate() {
        let h = item_height(it, m);
        if i == index {
            return RECT { left: m.pad_x, top: y, right: m.menu_w - m.pad_x, bottom: y + h };
        }
        y += h;
    }
    RECT { left: 0, top: 0, right: 0, bottom: 0 }
}

/// 在光标位置弹出托盘菜单（scale = 界面缩放）
pub fn show(items: Vec<MenuItem>, scale: f32) {
    let m = MenuMetrics::new(scale);
    let sh = m.shadow;
    unsafe {
        // 关闭已有菜单
        let old = FindWindowW(win::wide(CLASS_TRAY_MENU).as_ptr(), core::ptr::null());
        if !old.is_null() {
            close_menu(old);
        }
        let mut card_h = ((12.0 * m.sc).round()) as i32;
        for it in &items {
            card_h += item_height(it, &m);
        }
        let card_w = m.menu_w;
        let mut rects = Vec::with_capacity(items.len());
        for i in 0..items.len() {
            rects.push(rect_of(i, &items, &m));
        }
        let (cx, cy) = win::cursor_pos();
        let mon = win::monitor_at_point(cx, cy);
        // 菜单整体（含投影）尺寸
        let total_w = card_w + sh * 2;
        let total_h = card_h + sh * 2;
        let mut wx = cx - card_w / 2 - sh;
        let mut wy = cy - card_h - sh;
        if wy < mon.work.top - sh {
            wy = mon.work.top - sh;
        }
        if wy + total_h > mon.work.bottom + sh {
            wy = mon.work.bottom + sh - total_h;
        }
        if wx < mon.work.left - sh {
            wx = mon.work.left - sh;
        }
        if wx + total_w > mon.work.right + sh {
            wx = mon.work.right + sh - total_w;
        }
        let st = Box::new(TrayMenuState { items, rects, hover: None, card_x: wx + sh, card_y: wy + sh, card_w, card_h, m, base: Vec::new() });
        let cls = win::wide(CLASS_TRAY_MENU);
        let title = win::wide("PShop Menu");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            cls.as_ptr(),
            title.as_ptr(),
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
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);
        push_menu(hwnd, &*(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayMenuState));
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetForegroundWindow(hwnd);
        SetCapture(hwnd);
    }
}