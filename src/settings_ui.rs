//! 设置窗口：现代明亮自绘 UI（浅色卡片 / 拨动开关 / 胶囊下拉 / 实时预览 / 可缩放自适应布局），仅文本输入使用原生 EDIT
#![allow(non_snake_case)]
use crate::config::*;
use crate::imgutil;
use crate::ui::{self, Icon};
use crate::win::{self, GdiFont};
use image::RgbaImage;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, GetKeyState, ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::Shell::{SHBrowseForFolderW, SHGetPathFromIDListW, BROWSEINFOW, BIF_RETURNONLYFSDIRS, BIF_NEWDIALOGSTYLE, BIF_EDITBOX};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CLASS_SETTINGS: &str = "PShopSettings";
pub const CLASS_PREVIEW: &str = "PShopWmPreview";
const CLASS_CHOICE_POP: &str = "PShopChoicePop";
pub const WM_SET_CHOICE: u32 = WM_APP + 30;

// 以下均为逻辑坐标（1.0 缩放时），实际窗口按 ui_scale 等比放大
const CLIENT_W: i32 = 780;
const CLIENT_H: i32 = 908;
const CARD_L: i32 = 24;
const IN_L: i32 = 40;
const C1: i32 = 72;
const C2: i32 = 416;
const C3: i32 = 568;
const C4: i32 = 744;
const CTRL_H: i32 = 32;

/// 窗口比最小高度多出来的逻辑高度（全部分配给第一张卡片的预览区，其余卡片等距下移）
fn lay_extra(ch: i32, sc: f32) -> f32 {
    (ch as f32 / sc - CLIENT_H as f32).max(0.0)
}

fn sc_i(v: f32, sc: f32) -> i32 {
    (v * sc).round() as i32
}

fn sc_r(r: RECT, sc: f32) -> RECT {
    RECT { left: sc_i(r.left as f32, sc), top: sc_i(r.top as f32, sc), right: sc_i(r.right as f32, sc), bottom: sc_i(r.bottom as f32, sc) }
}

#[repr(i32)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Fid {
    WmEnabled = 1,
    WmAuto,
    WmStroke,
    WmMillis,
    WmTiled,
    WmMode,
    WmFmt,
    WmPrefix,
    WmSuffix,
    WmPos,
    WmOffX,
    WmOffY,
    WmFont,
    WmSize,
    WmColor,
    WmOpacity,
    WmSpacing,
    HkShot,
    HkColor,
    HkRuler,
    HkScroll,
    HkPin,
    Filename,
    After,
    SaveDir,
    Browse,
    CopyFinish,
    AutoSave,
    Reset,
    Apply,
    Cancel,
    UiScale,
    TbBg,
    StrokeWidth,
}

impl Fid {
    /// 是否为快捷键录制输入框
    fn is_hotkey(self) -> bool {
        matches!(self, Fid::HkShot | Fid::HkColor | Fid::HkRuler | Fid::HkScroll | Fid::HkPin)
    }
}

/// 把虚拟键码翻成写入配置的键名（与 app::parse_hotkey 对应）
fn vk_display_name(vk: u32) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some((vk as u8 as char).to_string()),
        0x70..=0x87 => Some(format!("F{}", vk - 0x70 + 1)),
        0x2C => Some("PrintScreen".into()),
        0x91 => Some("ScrollLock".into()),
        0x13 => Some("Pause".into()),
        0x2D => Some("Insert".into()),
        0x24 => Some("Home".into()),
        0x23 => Some("End".into()),
        0x21 => Some("PageUp".into()),
        0x22 => Some("PageDown".into()),
        0x20 => Some("Space".into()),
        0x09 => Some("Tab".into()),
        0xC0 => Some("`".into()),
        0xBD => Some("-".into()),
        0xBB => Some("=".into()),
        0xDB => Some("[".into()),
        0xDD => Some("]".into()),
        0xBC => Some(",".into()),
        0xBE => Some(".".into()),
        0xBF => Some("/".into()),
        0xBA => Some(";".into()),
        0xDE => Some("'".into()),
        0xDC => Some("\\".into()),
        _ => None,
    }
}

/// 快捷键录制输入框子类过程：只读 EDIT，按下组合键直接写入「Ctrl+Alt+A」这类文本；
/// Backspace / Delete / Esc 清空 = 禁用该热键。
unsafe extern "system" fn hk_edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let old = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as isize;
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wp as u32;
            // 纯修饰键：等待后面的主键
            if matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5) {
                return 0;
            }
            if vk == 0x08 || vk == 0x2E || vk == 0x1B {
                let empty = win::wide("");
                SetWindowTextW(hwnd, empty.as_ptr());
                return 0;
            }
            let down = |k: i32| -> bool { ((GetKeyState(k) as u16) & 0x8000) != 0 };
            let ctrl = down(0x11);
            let alt = down(0x12);
            let shift = down(0x10);
            let win_key = down(0x5B) || down(0x5C);
            let Some(name) = vk_display_name(vk) else {
                return 0;
            };
            let letter_or_digit = name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric();
            if letter_or_digit && !(ctrl || alt || shift || win_key) {
                return 0; // 字母 / 数字必须搭配修饰键，避免误设成单键
            }
            let mut parts: Vec<String> = Vec::new();
            if ctrl {
                parts.push("Ctrl".into());
            }
            if alt {
                parts.push("Alt".into());
            }
            if shift {
                parts.push("Shift".into());
            }
            if win_key {
                parts.push("Win".into());
            }
            parts.push(name);
            let text = win::wide(&parts.join("+"));
            SetWindowTextW(hwnd, text.as_ptr());
            return 0;
        }
        _ => {}
    }
    if old == 0 {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    CallWindowProcW(std::mem::transmute::<isize, WNDPROC>(old), hwnd, msg, wp, lp)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum FKind {
    Toggle,
    Edit,
    Choice,
    Button,
}

#[derive(Clone)]
struct Field {
    id: Fid,
    kind: FKind,
    rect: RECT,
    label: String,
}

pub enum SettingAction {
    PickColor,
    PickToolbarColor,
    Browse,
    Apply,
    Cancel,
    Close,
}

struct ChoicePop {
    hwnd: HWND,
    items: Vec<String>,
    sel: usize,
    target: Fid,
    hover: Option<usize>,
    rects: Vec<RECT>,
    card_w: i32,
    card_h: i32,
    sc: f32,
    /// 字体下拉：每一项用字体本身的样子渲染，直接看出是不是艺术字
    preview_font: bool,
}

struct EditCtl {
    id: Fid,
    hwnd: HWND,
}

pub struct SettingsUi {
    pub hwnd: HWND,
    pub draft: Settings,
    fields: Vec<Field>,
    edits: Vec<EditCtl>,
    hover: Option<Fid>,
    hover_btn: u8, // 0 无 / 1 保存 / 2 取消 / 3 恢复默认
    base: Option<RgbaImage>,
    bgra: Vec<u8>,
    back_dc: HDC,
    back_bmp: HBITMAP,
    back_old: HGDIOBJ,
    edit_font: GdiFont,
    edit_brush: HBRUSH,
    dirty: bool,
    /// 按下时命中的下拉框，等鼠标抬起再弹（按下就弹会被随后的抬起消息立刻关掉）
    pending_choice: Option<Field>,
    /// 界面缩放与缩放后的客户区尺寸
    sc: f32,
    cw: i32,
    ch: i32,
    /// 重建输入框期间忽略 EN_CHANGE，防止重入
    relayouting: bool,
}

impl SettingsUi {
    fn extra_v(&self) -> f32 {
        lay_extra(self.ch, self.sc)
    }
    /// 底部按钮：1 保存并应用 / 2 取消 / 3 恢复默认（贴底、右侧锚定）
    fn btn_rect(&self, idx: u8) -> RECT {
        let sc = self.sc;
        let bh = sc_i(36.0, sc);
        let bottom = self.ch - sc_i(22.0, sc);
        let top = bottom - bh;
        match idx {
            1 => RECT { left: sc_i(CARD_L as f32, sc), top, right: sc_i((CARD_L + 124) as f32, sc), bottom },
            2 => RECT { left: sc_i((CARD_L + 136) as f32, sc), top, right: sc_i((CARD_L + 220) as f32, sc), bottom },
            _ => RECT { left: self.cw - sc_i(124.0, sc), top, right: self.cw - sc_i(24.0, sc), bottom },
        }
    }
    /// 实时预览区：宽度随窗口拉伸，高度吸收窗口多出来的纵向空间
    fn preview_rect(&self) -> RECT {
        let sc = self.sc;
        let top = sc_i(C1 as f32 + 226.0, sc);
        let h = sc_i(84.0 + self.extra_v(), sc);
        RECT { left: sc_i(IN_L as f32, sc), top, right: self.cw - sc_i(IN_L as f32, sc), bottom: top + h }
    }
    /// 四张卡片的顶部 y（逻辑坐标）
    fn card_tops(&self) -> [f32; 4] {
        let e = self.extra_v();
        [C1 as f32, C2 as f32 + e, C3 as f32 + e, C4 as f32 + e]
    }
    /// 重新布局：收集当前输入 → 重建字段与 EDIT → 重绘
    fn on_resize(&mut self, cw: i32, ch: i32) {
        if cw <= 0 || ch <= 0 || (cw == self.cw && ch == self.ch) {
            return;
        }
        self.relayouting = true;
        self.collect_edits();
        for e in self.edits.drain(..) {
            unsafe {
                DestroyWindow(e.hwnd);
            }
        }
        self.cw = cw;
        self.ch = ch;
        self.fields = build_fields(self.sc, cw, ch);
        unsafe {
            if !self.back_bmp.is_null() {
                SelectObject(self.back_dc, self.back_old);
                DeleteObject(self.back_bmp);
                DeleteDC(self.back_dc);
                self.back_dc = null_mut();
                self.back_bmp = null_mut();
                self.back_old = null_mut();
            }
            self.create_edits();
        }
        self.apply_controls();
        self.relayouting = false;
        self.mark_dirty();
    }
}

fn rgbc(c: [u8; 3]) -> COLORREF {
    (c[0] as u32) | ((c[1] as u32) << 8) | ((c[2] as u32) << 16)
}

fn get_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 2];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 2);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

fn set_text(hwnd: HWND, s: &str) {
    unsafe {
        let w = win::wide(s);
        SetWindowTextW(hwnd, w.as_ptr());
    }
}

fn get_num<T: std::str::FromStr>(h: HWND, default: T) -> T {
    get_text(h).trim().parse::<T>().unwrap_or(default)
}

/// 按当前客户区尺寸生成字段布局（可随窗口拉伸 / 最大化自适应）
fn build_fields(sc: f32, cw: i32, ch: i32) -> Vec<Field> {
    let mut v: Vec<Field> = Vec::new();
    let mut add = |id: Fid, kind: FKind, x: f32, y: f32, w: f32, h: f32, label: &str| {
        let x0 = sc_i(x, sc);
        let y0 = sc_i(y, sc);
        v.push(Field { id, kind, rect: RECT { left: x0, top: y0, right: x0 + sc_i(w, sc), bottom: y0 + sc_i(h, sc) }, label: label.to_string() });
    };
    let e = lay_extra(ch, sc);
    let rw = cw as f32 / sc; // 逻辑宽度
    // 右侧字段贴右边缘：返回逻辑 x
    let rx = |margin: f32, w: f32| rw - margin - w;
    let cf = CTRL_H as f32;
    // ---- 卡片 1：时间戳水印 ----
    let ty = C1 as f32 + 42.0;
    add(Fid::WmEnabled, FKind::Toggle, 44.0, ty, 112.0, 24.0, "启用水印");
    add(Fid::WmAuto, FKind::Toggle, 168.0, ty, 140.0, 24.0, "截图自动添加");
    add(Fid::WmStroke, FKind::Toggle, 320.0, ty, 112.0, 24.0, "自动描边");
    add(Fid::WmMillis, FKind::Toggle, 444.0, ty, 128.0, 24.0, "Unix 毫秒级");
    add(Fid::WmTiled, FKind::Toggle, rx(80.0, 116.0), ty, 116.0, 24.0, "斜向平铺");
    let y_a = C1 as f32 + 98.0;
    add(Fid::WmMode, FKind::Choice, IN_L as f32, y_a, 124.0, cf, "排版");
    add(Fid::WmFmt, FKind::Edit, 178.0, y_a, 254.0, cf, "日期格式（支持 {yyyy} {MM} {dd} {HH} {mm} {ss} {SSS}）");
    let suffix_x = rx(88.0, 116.0);
    add(Fid::WmPrefix, FKind::Edit, suffix_x - 130.0, y_a, 116.0, cf, "前缀");
    add(Fid::WmSuffix, FKind::Edit, suffix_x, y_a, 116.0, cf, "后缀");
    let y_b = C1 as f32 + 158.0;
    add(Fid::WmPos, FKind::Choice, IN_L as f32, y_b, 110.0, cf, "位置");
    add(Fid::WmOffX, FKind::Edit, 164.0, y_b, 54.0, cf, "偏移X");
    add(Fid::WmOffY, FKind::Edit, 230.0, y_b, 54.0, cf, "偏移Y");
    add(Fid::WmFont, FKind::Choice, 296.0, y_b, 110.0, cf, "字体");
    add(Fid::WmSize, FKind::Edit, 418.0, y_b, 50.0, cf, "字号");
    add(Fid::WmSpacing, FKind::Edit, 480.0, y_b, 50.0, cf, "行距");
    add(Fid::WmColor, FKind::Button, 542.0, y_b, 96.0, cf, "文字颜色");
    add(Fid::WmOpacity, FKind::Edit, rx(56.0, 74.0), y_b, 74.0, cf, "不透明度%");
    // ---- 卡片 2：快捷键 ----
    let hy = C2 as f32 + e + 58.0;
    add(Fid::HkShot, FKind::Edit, IN_L as f32, hy, 124.0, cf, "截图");
    add(Fid::HkColor, FKind::Edit, 176.0, hy, 124.0, cf, "取色");
    add(Fid::HkRuler, FKind::Edit, 312.0, hy, 124.0, cf, "标尺");
    add(Fid::HkScroll, FKind::Edit, 448.0, hy, 124.0, cf, "长截图");
    add(Fid::HkPin, FKind::Edit, rx(72.0, 124.0), hy, 124.0, cf, "剪贴板贴图");
    // ---- 卡片 3：输出 ----
    let oy = C3 as f32 + e + 58.0;
    add(Fid::Filename, FKind::Edit, IN_L as f32, oy, 420.0, cf, "文件名模板");
    add(Fid::After, FKind::Choice, 474.0, oy, 124.0, cf, "截图后");
    add(Fid::CopyFinish, FKind::Toggle, rx(32.0, 136.0), oy, 136.0, cf, "完成后自动复制");
    let oy2 = C3 as f32 + e + 108.0;
    add(Fid::SaveDir, FKind::Edit, IN_L as f32, oy2, 430.0, cf, "保存目录（留空 = 图片\\PShop截图）");
    add(Fid::Browse, FKind::Button, 480.0, oy2, 76.0, cf, "");
    add(Fid::AutoSave, FKind::Toggle, rx(28.0, 176.0), oy2 + 4.0, 176.0, 24.0, "完成后自动存一份");
    // ---- 卡片 4：界面外观 ----
    let uy = C4 as f32 + e + 56.0;
    add(Fid::UiScale, FKind::Edit, IN_L as f32, uy, 72.0, cf, "界面缩放 %");
    add(Fid::TbBg, FKind::Button, 150.0, uy, 150.0, cf, "工具栏背景色");
    add(Fid::StrokeWidth, FKind::Choice, 352.0, uy, 150.0, cf, "默认线条粗细");
    v
}
pub fn register() {
    unsafe {
        win::register_class(CLASS_SETTINGS, settings_proc, null_mut());
        win::register_class(CLASS_CHOICE_POP, choice_proc, null_mut());
    }
}

// ---------------- 胶囊下拉弹窗 ----------------
unsafe extern "system" fn choice_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::app::guard_proc("choice-pop", move || unsafe { choice_proc_inner(hwnd, msg, wp, lp) })
}

unsafe extern "system" fn choice_proc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ChoicePop;
        match msg {
            WM_MOUSEMOVE if !ptr.is_null() => {
                let st = &mut *ptr;
                let mm = sc_i(8.0, st.sc);
                let lx = (lp & 0xffff) as i16 as i32 - mm;
                let ly = ((lp >> 16) & 0xffff) as i16 as i32 - mm;
                let mut hit = None;
                for (i, r) in st.rects.iter().enumerate() {
                    if lx >= r.left && lx < r.right && ly >= r.top && ly < r.bottom {
                        hit = Some(i);
                        break;
                    }
                }
                if hit != st.hover {
                    st.hover = hit;
                    push_choice(hwnd, st);
                }
                0
            }
            WM_LBUTTONUP if !ptr.is_null() => {
                let mm = sc_i(8.0, ptr.as_ref().unwrap().sc);
                let lx = (lp & 0xffff) as i16 as i32 - mm;
                let ly = ((lp >> 16) & 0xffff) as i16 as i32 - mm;
                let mut pick = None;
                {
                    let st = &*ptr;
                    for (i, r) in st.rects.iter().enumerate() {
                        if lx >= r.left && lx < r.right && ly >= r.top && ly < r.bottom {
                            pick = Some((st.target, i));
                            break;
                        }
                    }
                }
                let parent = GetParent(hwnd);
                close_choice(hwnd);
                if let Some((target, idx)) = pick {
                    if !parent.is_null() {
                        PostMessageW(parent, WM_SET_CHOICE, target as usize as WPARAM, idx as LPARAM);
                    }
                }
                0
            }
            WM_KEYDOWN => {
                if wp as u16 == 27 {
                    close_choice(hwnd);
                }
                0
            }
            WM_CAPTURECHANGED => {
                close_choice(hwnd);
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

fn close_choice(hwnd: HWND) {
    unsafe {
        if GetCapture() == hwnd {
            ReleaseCapture();
        }
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
    }
}

fn push_choice(hwnd: HWND, st: &ChoicePop) {
    let sc = st.sc;
    let mrg = sc_i(8.0, sc);
    let (cw, ch) = (st.card_w, st.card_h);
    let mut img = RgbaImage::from_pixel((cw + mrg * 2) as u32, (ch + mrg * 2) as u32, image::Rgba([242, 244, 249, 255]));
    let fx = mrg as f32;
    imgutil::shadow_round(&mut img, fx, fx, cw as f32, ch as f32, 10.0 * sc, 4.0 * sc, 2.0 * sc, 0.18);
    imgutil::fill_round_rect_v(&mut img, fx, fx, cw as f32, ch as f32, 10.0 * sc, [255, 255, 255], 1.0, [248, 250, 253], 1.0);
    imgutil::fill_round_rect_v(&mut img, fx + 0.5, fx + 0.5, cw as f32 - 1.0, (ch as f32 * 0.4).min(90.0 * sc), 9.5 * sc, [255, 255, 255], 0.0, [255, 255, 255], 0.0);
    for (i, it) in st.items.iter().enumerate() {
        let r = st.rects[i];
        let ry = r.top + mrg;
        let rh = r.bottom - r.top;
        if st.hover == Some(i) {
            imgutil::fill_round_rect_v(&mut img, (r.left + mrg) as f32, ry as f32 + 1.0, (r.right - r.left) as f32, rh as f32 - 2.0, 7.0 * sc, ui::ACCENT, 0.11, ui::ACCENT, 0.055);
        }
        let col = if i == st.sel { ui::ACCENT_LIGHT } else { ui::TEXT };
        let fam = if st.preview_font { it.as_str() } else { "微软雅黑" };
        let fs = if st.preview_font { 16.5 * sc } else { 13.5 * sc };
        ui::draw_text_l(&mut img, r.left + mrg + sc_i(10.0, sc), ry as f32 + rh as f32 / 2.0, it, fam, fs, col, 1.0);
        if i == st.sel {
            ui::draw_icon(&mut img, Icon::Check, (r.right + mrg - sc_i(14.0, sc)) as f32, ry as f32 + rh as f32 / 2.0, 13.0 * sc, ui::ACCENT_LIGHT, 1.0);
        }
    }
    imgutil::stroke_round_rect_v(&mut img, mrg as f32 + 0.5, mrg as f32 + 0.5, cw as f32 - 1.0, ch as f32 - 1.0, 10.0 * sc - 0.5, ui::INK, 1.0, 0.16, 0.09);
    let bgra = ui::card_to_bgra(&img, mrg as f32, mrg as f32, cw as f32, ch as f32, 10.0 * sc, mrg as f32);
    let (wx, wy) = unsafe {
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut r);
        (r.left, r.top)
    };
    unsafe {
        win::update_layered(hwnd, wx, wy, cw + mrg * 2, ch + mrg * 2, &bgra, 255);
    }
}

fn open_choice(parent: HWND, field: &Field, items: Vec<String>, sel: usize, sc: f32) {
    unsafe {
        let old = FindWindowW(win::wide(CLASS_CHOICE_POP).as_ptr(), null());
        if !old.is_null() {
            close_choice(old);
        }
        let mrg = sc_i(8.0, sc);
        let preview_font = field.id == Fid::WmFont;
        let item_h = sc_i(if preview_font { 38.0 } else { 32.0 }, sc);
        let cw = (field.rect.right - field.rect.left).max(sc_i(if preview_font { 210.0 } else { 132.0 }, sc));
        let ch = sc_i(8.0, sc) + items.len() as i32 * item_h;
        let mut pt = POINT { x: field.rect.left, y: field.rect.bottom + sc_i(4.0, sc) };
        ClientToScreen(parent, &mut pt);
        let mon = win::monitor_at_point(pt.x, pt.y);
        let mut wx = pt.x - mrg;
        let mut wy = pt.y - mrg;
        if wy + ch + mrg * 2 > mon.work.bottom {
            wy = pt.y - (field.rect.bottom - field.rect.top) - sc_i(8.0, sc) - ch - mrg * 2 - mrg;
        }
        let mut rects = Vec::new();
        for i in 0..items.len() {
            let y = sc_i(4.0, sc) + i as i32 * item_h;
            rects.push(RECT { left: 0, top: y, right: cw, bottom: y + item_h });
        }
        let st = Box::new(ChoicePop { hwnd: null_mut(), items, sel, target: field.id, hover: None, rects, card_w: cw, card_h: ch, sc, preview_font });
        let cls = win::wide(CLASS_CHOICE_POP);
        let title = win::wide("PShop Choice");
        let hwnd = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, cls.as_ptr(), title.as_ptr(), WS_POPUP, wx, wy, cw + mrg * 2, ch + mrg * 2, parent, null_mut(), win::hinstance(), null_mut());
        if hwnd.is_null() {
            return;
        }
        let mut st = st;
        st.hwnd = hwnd;
        let raw = Box::into_raw(st);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
        push_choice(hwnd, &*raw);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetForegroundWindow(hwnd);
        SetCapture(hwnd);
    }
}
// ---------------- 设置窗口过程 ----------------
unsafe extern "system" fn settings_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::app::guard_proc("settings", move || unsafe { settings_proc_inner(hwnd, msg, wp, lp) })
}

unsafe extern "system" fn settings_proc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                crate::app::with_app(|a| {
                    if let Some(ui) = a.settings_ui.as_mut() {
                        if ui.hwnd == hwnd {
                            ui.on_paint();
                        }
                    }
                });
                0
            }
            WM_ERASEBKGND => 1,
            WM_CTLCOLOREDIT => {
                let hdc = wp as HDC;
                let brush = crate::app::try_with_app(|a| a.settings_ui.as_ref().map(|u| u.edit_brush as isize).unwrap_or(0)).unwrap_or(0);
                SetTextColor(hdc, rgbc(ui::TEXT));
                SetBkColor(hdc, rgbc([255, 255, 255]));
                brush
            }
            WM_MOUSEMOVE => {
                let lx = (lp & 0xffff) as i16 as i32;
                let ly = ((lp >> 16) & 0xffff) as i16 as i32;
                crate::app::with_app(|a| {
                    if let Some(ui) = a.settings_ui.as_mut() {
                        if ui.hwnd == hwnd {
                            ui.on_mouse_move(lx, ly);
                        }
                    }
                });
                0
            }
            WM_SIZE => {
                let cw = (lp & 0xffff) as i32;
                let ch = ((lp >> 16) & 0xffff) as i32;
                if cw > 0 && ch > 0 {
                    // try_with_app：on_resize 里重建 EDIT 会同步回调 WM_COMMAND，避免重入 panic
                    crate::app::try_with_app(|a| {
                        if let Some(ui) = a.settings_ui.as_mut() {
                            if ui.hwnd == hwnd {
                                ui.on_resize(cw, ch);
                            }
                        }
                    });
                }
                0
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lp as *mut MINMAXINFO);
                let sc = crate::app::try_with_app(|a| a.settings_ui.as_ref().map(|u| u.sc).unwrap_or_else(|| a.settings.scale())).unwrap_or(1.0);
                let mut rc = RECT { left: 0, top: 0, right: sc_i(CLIENT_W as f32, sc), bottom: sc_i(CLIENT_H as f32, sc) };
                AdjustWindowRectEx(&mut rc, WS_OVERLAPPEDWINDOW, 0, WS_EX_TOPMOST);
                mmi.ptMinTrackSize.x = rc.right - rc.left;
                mmi.ptMinTrackSize.y = rc.bottom - rc.top;
                0
            }
            WM_LBUTTONDOWN => {
                let lx = (lp & 0xffff) as i16 as i32;
                let ly = ((lp >> 16) & 0xffff) as i16 as i32;
                let act = crate::app::with_app(|a| {
                    if let Some(ui) = a.settings_ui.as_mut() {
                        if ui.hwnd == hwnd {
                            return ui.on_click(lx, ly);
                        }
                    }
                    None
                });
                if let Some(act) = act {
                    handle_action(hwnd, act);
                }
                0
            }
            WM_LBUTTONUP => {
                // 下拉框在鼠标抬起时才弹，避免刚创建就被随后的抬起消息关掉
                let pending = crate::app::with_app(|a| {
                    a.settings_ui.as_mut().and_then(|ui| {
                        if ui.hwnd == hwnd {
                            ui.pending_choice.take()
                        } else {
                            None
                        }
                    })
                });
                if let Some(f) = pending {
                    let (items, sel, sc) = crate::app::with_app(|a| {
                        a.settings_ui
                            .as_ref()
                            .map(|ui| (ui.choice_items(f.id), ui.choice_sel(f.id), ui.sc))
                            .unwrap_or((Vec::new(), 0, 1.0))
                    });
                    open_choice(hwnd, &f, items, sel, sc);
                }
                0
            }
            WM_COMMAND => {
                let id = (wp & 0xffff) as i32;
                let code = ((wp >> 16) & 0xffff) as u32;
                if code == EN_CHANGE {
                    crate::app::try_with_app(|a| {
                        if let Some(ui) = a.settings_ui.as_mut() {
                            if ui.hwnd == hwnd && !ui.relayouting && ui.edits.iter().any(|e| e.id as i32 == id) {
                                ui.collect_edits();
                                ui.mark_dirty();
                            }
                        }
                    });
                }
                let _ = lp;
                0
            }
            WM_SET_CHOICE => {
                crate::app::with_app(|a| {
                    if let Some(ui) = a.settings_ui.as_mut() {
                        if ui.hwnd == hwnd {
                            ui.on_choice(wp as usize as i32, lp as usize);
                        }
                    }
                });
                0
            }
            WM_CLOSE => {
                close_settings();
                0
            }
            WM_DESTROY => {
                crate::app::with_app(|a| {
                    if a.settings_ui.as_ref().map(|u| u.hwnd == hwnd).unwrap_or(false) {
                        a.settings_ui = None;
                    }
                });
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn handle_action(hwnd: HWND, act: SettingAction) {
    match act {
        SettingAction::PickColor => {
            let cur = crate::app::with_app(|a| a.settings_ui.as_ref().map(|u| u.draft.watermark.color)).unwrap_or([29, 33, 41]);
            let picked = choose_color(hwnd, cur);
            if let Some(rgb) = picked {
                crate::app::with_app(|a| {
                    if let Some(ui) = a.settings_ui.as_mut() {
                        ui.draft.watermark.color = rgb;
                        ui.mark_dirty();
                    }
                });
            }
        }
        SettingAction::PickToolbarColor => {
            let cur = crate::app::with_app(|a| a.settings_ui.as_ref().map(|u| u.draft.toolbar_bg)).unwrap_or([248, 250, 253]);
            let picked = choose_color(hwnd, cur);
            if let Some(rgb) = picked {
                crate::app::with_app(|a| {
                    if let Some(ui) = a.settings_ui.as_mut() {
                        ui.draft.toolbar_bg = rgb;
                        ui.mark_dirty();
                    }
                });
            }
        }
        SettingAction::Browse => {
            let cur = crate::app::with_app(|a| a.settings_ui.as_ref().map(|u| u.draft.save_dir.clone())).unwrap_or_default();
            if let Some(dir) = pick_folder(hwnd, &cur) {
                crate::app::with_app(|a| {
                    if let Some(ui) = a.settings_ui.as_mut() {
                        ui.draft.save_dir = dir.clone();
                        if let Some(e) = ui.edits.iter().find(|e| e.id == Fid::SaveDir) {
                            set_text(e.hwnd, &dir);
                        }
                        ui.mark_dirty();
                    }
                });
            }
        }
        SettingAction::Apply => {
            let data = crate::app::with_app(|a| {
                let last_region = a.settings.last_region;
                a.settings_ui.as_mut().map(|u| {
                    u.collect_all();
                    (u.draft.clone(), last_region)
                })
            });
            if let Some((mut ns, last_region)) = data {
                ns.last_region = last_region;

                // 留空 = 禁用该热键（允许）；非空则校验格式与重复
                let hk_names = ["截图", "取色", "标尺", "长截图", "剪贴板贴图"];
                let hks = [
                    &mut ns.hotkey_screenshot,
                    &mut ns.hotkey_color,
                    &mut ns.hotkey_ruler,
                    &mut ns.hotkey_scroll,
                    &mut ns.hotkey_pin_clipboard,
                ];
                let mut used: Vec<((u32, u32), &str)> = Vec::new();
                for (i, hk) in hks.into_iter().enumerate() {
                    *hk = hk.trim().to_string();
                    if hk.is_empty() {
                        continue;
                    }
                    match crate::app::parse_hotkey(hk) {
                        None => {
                            crate::app::toast("PShop 设置", &format!("快捷键格式无效：{}（示例：F1 / Ctrl+Alt+A / PrintScreen）", hk));
                            return;
                        }
                        Some(p) => {
                            if let Some((_, other)) = used.iter().find(|(q, _)| *q == p) {
                                crate::app::toast("PShop 设置", &format!("快捷键 {} 重复分配给「{}」和「{}」", hk, other, hk_names[i]));
                                return;
                            }
                            used.push((p, hk_names[i]));
                        }
                    }
                }
                crate::app::apply_settings(ns);
                close_settings();
            }
        }
        SettingAction::Cancel | SettingAction::Close => close_settings(),
    }
}

fn choose_color(owner: HWND, cur: [u8; 3]) -> Option<[u8; 3]> {
    unsafe {
        static mut CUST: [u32; 16] = [0xFFFFFF; 16];
        let mut cc: CHOOSECOLORW = std::mem::zeroed();
        cc.lStructSize = std::mem::size_of::<CHOOSECOLORW>() as u32;
        cc.hwndOwner = owner;
        cc.rgbResult = (cur[0] as u32) | ((cur[1] as u32) << 8) | ((cur[2] as u32) << 16);
        cc.lpCustColors = std::ptr::addr_of_mut!(CUST) as *mut u32;
        cc.Flags = CC_FULLOPEN | CC_RGBINIT | CC_ANYCOLOR;
        if ChooseColorW(&mut cc) != 0 {
            let c = cc.rgbResult;
            Some([(c & 0xff) as u8, ((c >> 8) & 0xff) as u8, ((c >> 16) & 0xff) as u8])
        } else {
            None
        }
    }
}

fn pick_folder(owner: HWND, cur: &str) -> Option<String> {
    unsafe {
        let mut disp = vec![0u16; 260];
        let title = win::wide("选择截图保存目录");
        let _ = cur;
        let mut bi: BROWSEINFOW = std::mem::zeroed();
        bi.hwndOwner = owner;
        bi.pszDisplayName = disp.as_mut_ptr();
        bi.lpszTitle = title.as_ptr();
        bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_EDITBOX;
        let pidl = SHBrowseForFolderW(&bi);
        if pidl.is_null() {
            return None;
        }
        let mut path = vec![0u16; 520];
        let ok = SHGetPathFromIDListW(pidl, path.as_mut_ptr());
        windows_sys::Win32::UI::Shell::ILFree(pidl);
        if ok != 0 {
            let len = path.iter().position(|&c| c == 0).unwrap_or(0);
            Some(String::from_utf16_lossy(&path[..len]))
        } else {
            None
        }
    }
}

fn close_settings() {
    if let Some(ui) = crate::app::with_app(|a| a.settings_ui.take()) {
        unsafe {
            DestroyWindow(ui.hwnd);
        }
        drop(ui);
        // 设置窗口关闭后按当前保存的配置重新注册全局热键
        crate::app::register_hotkeys();
    }
}

impl SettingsUi {
    pub fn open() -> bool {
        let existing = crate::app::with_app(|a| a.settings_ui.as_ref().map(|u| u.hwnd));
        if let Some(h) = existing {
            unsafe {
                ShowWindow(h, SW_SHOW);
                SetForegroundWindow(h);
            }
            return true;
        }
        let settings = crate::app::with_app(|a| a.settings.clone());
        let (cx, cy) = win::cursor_pos();
        let mon = win::monitor_at_point(cx, cy);
        let work_w = (mon.work.right - mon.work.left) as f32;
        let work_h = (mon.work.bottom - mon.work.top) as f32;
        // 按用户设定的缩放比例（标准 130%，可自由填写 50–250%）；窗口超出屏幕时自动等比缩小到能放下
        let want = settings.scale();
        let fit_w = (work_w - 80.0) / (CLIENT_W as f32 * want);
        let fit_h = (work_h - 80.0) / (CLIENT_H as f32 * want);
        let sc = (want * fit_w.min(fit_h).min(1.0)).max(0.8);
        let cw = sc_i(CLIENT_W as f32, sc);
        let ch = sc_i(CLIENT_H as f32, sc);
        unsafe {
            let cls = win::wide(CLASS_SETTINGS);
            let title = win::wide("PShop 设置");
            // 可拖动改大小、可最大化：布局按客户区尺寸自适应
            let style = WS_OVERLAPPEDWINDOW;
            let ex = WS_EX_TOPMOST; // 不用 WS_EX_TOOLWINDOW：工具窗口不画标题栏图标
            let mut rc = RECT { left: 0, top: 0, right: cw, bottom: ch };
            let _ = AdjustWindowRectEx(&mut rc, style, 0, ex);
            let ww = rc.right - rc.left;
            let wh = rc.bottom - rc.top;
            let wx = mon.work.left + ((mon.work.right - mon.work.left - ww) / 2).max(0);
            let wy = mon.work.top + ((mon.work.bottom - mon.work.top - wh) / 2).max(0);
            let hwnd = CreateWindowExW(ex, cls.as_ptr(), title.as_ptr(), style, wx, wy, ww, wh, null_mut(), null_mut(), win::hinstance(), null_mut());
            if hwnd.is_null() {
                return false;
            }
            win::style_dark_window(hwnd);
            win::set_window_icon(hwnd);
            let edit_font = win::create_font("微软雅黑", ((14.5 * sc).round() as i32).max(11), false);
            let edit_brush = CreateSolidBrush(rgbc([255, 255, 255]));
            let fields = build_fields(sc, cw, ch);
            let mut ui = SettingsUi {
                hwnd,
                draft: settings.clone(),
                fields,
                edits: Vec::new(),
                hover: None,
                hover_btn: 0,
                base: None,
                bgra: Vec::new(),
                back_dc: null_mut(),
                back_bmp: null_mut(),
                back_old: null_mut(),
                edit_font,
                edit_brush,
                dirty: true,
                pending_choice: None,
                sc,
                cw,
                ch,
                relayouting: false,
            };
            ui.create_edits();
            ui.apply_controls();
            crate::app::with_app(|a| {
                a.settings_ui = Some(ui);
            });
            // 设置窗口打开期间暂停全局热键，否则录制/输入时按 F1 等会直接触发截图
            crate::app::unregister_hotkeys();
            ShowWindow(hwnd, SW_SHOW);
            UpdateWindow(hwnd);
            SetForegroundWindow(hwnd);
            // 首帧内容已在 settings_ui 就绪后由 WM_PAINT 绘制
            InvalidateRect(hwnd, null(), 0);
            true
        }
    }

    unsafe fn create_edits(&mut self) {
        let cls = win::wide("EDIT");
        let empty = win::wide("");
        for f in &self.fields {
            if f.kind != FKind::Edit {
                continue;
            }
            let h = sc_i(22.0, self.sc);
            let padx = sc_i(10.0, self.sc);
            let y = f.rect.top + (f.rect.bottom - f.rect.top - h) / 2;
            let is_hk = f.id.is_hotkey();
            let mut style = WS_CHILD | WS_VISIBLE | WS_TABSTOP | (ES_LEFT | ES_AUTOHSCROLL) as u32;
            if is_hk {
                style |= ES_READONLY as u32; // 快捷键框只读：点进去直接按组合键录制
            }
            let hwnd = CreateWindowExW(
                0,
                cls.as_ptr(),
                empty.as_ptr(),
                style,
                f.rect.left + padx,
                y,
                f.rect.right - f.rect.left - padx * 2,
                h,
                self.hwnd,
                f.id as i32 as HMENU,
                win::hinstance(),
                null_mut(),
            );
            if !hwnd.is_null() {
                SendMessageW(hwnd, WM_SETFONT, self.edit_font.0 as WPARAM, 1);
                if is_hk {
                    let old = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, hk_edit_proc as *const () as isize);
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, old);
                }
                self.edits.push(EditCtl { id: f.id, hwnd });
            }
        }
    }

    fn edit_hwnd(&self, id: Fid) -> Option<HWND> {
        self.edits.iter().find(|e| e.id == id).map(|e| e.hwnd)
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.invalidate();
    }

    fn invalidate(&self) {
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }

    fn choice_items(&self, id: Fid) -> Vec<String> {
        match id {
            Fid::WmMode => vec!["上下两行".into(), "仅日期时间".into(), "仅 Unix 时间戳".into()],
            Fid::WmPos => WmPos::ALL.iter().map(|p| p.label().to_string()).collect(),
            Fid::WmFont => crate::text::FONT_FAMILIES.iter().map(|s| s.to_string()).collect(),
            Fid::After => vec!["打开标注编辑器".into(), "直接复制到剪贴板".into(), "直接贴到屏幕".into(), "直接保存为文件".into()],
            Fid::StrokeWidth => ["2 px", "3 px", "5 px", "8 px", "12 px"].iter().map(|s| s.to_string()).collect(),
            _ => Vec::new(),
        }
    }

    fn choice_sel(&self, id: Fid) -> usize {
        match id {
            Fid::WmMode => match self.draft.watermark.mode {
                WmMode::Both => 0,
                WmMode::DateTime => 1,
                WmMode::Unix => 2,
            },
            Fid::WmPos => self.draft.watermark.position.index(),
            Fid::WmFont => crate::text::FONT_FAMILIES.iter().position(|f| *f == self.draft.watermark.font_family).unwrap_or(0),
            Fid::After => match self.draft.after_capture {
                AfterCapture::Editor => 0,
                AfterCapture::Copy => 1,
                AfterCapture::Pin => 2,
                AfterCapture::Save => 3,
            },
            Fid::StrokeWidth => self.draft.default_stroke_idx.min(4),
            _ => 0,
        }
    }

    fn choice_label(&self, id: Fid) -> String {
        match id {
            Fid::After => match self.draft.after_capture {
                AfterCapture::Editor => "标注编辑器",
                AfterCapture::Copy => "直接复制",
                AfterCapture::Pin => "直接贴图",
                AfterCapture::Save => "直接保存",
            }
            .to_string(),
            _ => {
                let items = self.choice_items(id);
                items.get(self.choice_sel(id)).cloned().unwrap_or_default()
            }
        }
    }

    pub fn on_choice(&mut self, id: i32, idx: usize) {
        let id = match field_from_i32(id) {
            Some(x) => x,
            None => return,
        };
        match id {
            Fid::WmMode => {
                self.draft.watermark.mode = match idx {
                    0 => WmMode::Both,
                    1 => WmMode::DateTime,
                    _ => WmMode::Unix,
                }
            }
            Fid::WmPos => {
                if let Some(p) = WmPos::ALL.get(idx) {
                    self.draft.watermark.position = *p;
                }
            }
            Fid::WmFont => {
                if let Some(f) = crate::text::FONT_FAMILIES.get(idx) {
                    self.draft.watermark.font_family = f.to_string();
                }
            }
            Fid::After => {
                self.draft.after_capture = match idx {
                    0 => AfterCapture::Editor,
                    1 => AfterCapture::Copy,
                    2 => AfterCapture::Pin,
                    _ => AfterCapture::Save,
                }
            }
            Fid::StrokeWidth => {
                self.draft.default_stroke_idx = idx.min(4);
            }
            _ => {}
        }
        self.mark_dirty();
    }

    fn on_mouse_move(&mut self, lx: i32, ly: i32) {
        let inside = |r: RECT| lx >= r.left && lx < r.right && ly >= r.top && ly < r.bottom;
        let mut hov = None;
        for f in &self.fields {
            if f.kind == FKind::Toggle || f.kind == FKind::Choice || f.kind == FKind::Button {
                if inside(f.rect) {
                    hov = Some(f.id);
                    break;
                }
            }
        }
        let (ba, bc, br) = (self.btn_rect(1), self.btn_rect(2), self.btn_rect(3));
        let hb = if inside(ba) {
            1
        } else if inside(bc) {
            2
        } else if inside(br) {
            3
        } else {
            0
        };
        if hov != self.hover || hb != self.hover_btn {
            self.hover = hov;
            self.hover_btn = hb;
            self.compose();
            self.invalidate();
        }
    }

    fn on_click(&mut self, lx: i32, ly: i32) -> Option<SettingAction> {
        let inside = |r: RECT| lx >= r.left && lx < r.right && ly >= r.top && ly < r.bottom;
        if inside(self.btn_rect(1)) {
            return Some(SettingAction::Apply);
        }
        if inside(self.btn_rect(2)) {
            return Some(SettingAction::Cancel);
        }
        if inside(self.btn_rect(3)) {
            self.draft = Settings::default();
            self.apply_controls();
            self.mark_dirty();
            return None;
        }
        let mut hit: Option<Field> = None;
        for f in &self.fields {
            if inside(f.rect) {
                hit = Some(f.clone());
                break;
            }
        }
        let f = hit?;
        match f.id {
            Fid::WmEnabled => self.draft.watermark.enabled = !self.draft.watermark.enabled,
            Fid::WmAuto => self.draft.watermark.auto = !self.draft.watermark.auto,
            Fid::WmStroke => self.draft.watermark.stroke = !self.draft.watermark.stroke,
            Fid::WmMillis => self.draft.watermark.unix_millis = !self.draft.watermark.unix_millis,
            Fid::WmTiled => self.draft.watermark.tiled = !self.draft.watermark.tiled,
            Fid::CopyFinish => self.draft.copy_after_finish = !self.draft.copy_after_finish,
            Fid::AutoSave => self.draft.auto_save_copy = !self.draft.auto_save_copy,
            Fid::WmColor => return Some(SettingAction::PickColor),
            Fid::TbBg => return Some(SettingAction::PickToolbarColor),
            Fid::Browse => return Some(SettingAction::Browse),
            Fid::WmMode | Fid::WmPos | Fid::WmFont | Fid::After | Fid::StrokeWidth => {
                self.collect_edits();
                self.pending_choice = Some(f.clone());
                return None;
            }
            _ => {}
        }
        self.mark_dirty();
        None
    }

    pub fn apply_controls(&mut self) {
        unsafe {
            let s = self.draft.clone();
            let set = |id: Fid, v: &str| {
                if let Some(h) = self.edit_hwnd(id) {
                    set_text(h, v);
                }
            };
            set(Fid::WmFmt, &s.watermark.date_format);
            set(Fid::WmPrefix, &s.watermark.prefix);
            set(Fid::WmSuffix, &s.watermark.suffix);
            set(Fid::WmOffX, &s.watermark.offset_x.max(0).to_string());
            set(Fid::WmOffY, &s.watermark.offset_y.max(0).to_string());
            set(Fid::WmSize, &format!("{:.0}", s.watermark.font_size));
            set(Fid::WmOpacity, &format!("{:.0}", (s.watermark.opacity * 100.0).round()));
            set(Fid::WmSpacing, &format!("{:.0}", s.watermark.line_spacing));
            set(Fid::HkShot, &s.hotkey_screenshot);
            set(Fid::HkColor, &s.hotkey_color);
            set(Fid::HkRuler, &s.hotkey_ruler);
            set(Fid::HkScroll, &s.hotkey_scroll);
            set(Fid::HkPin, &s.hotkey_pin_clipboard);
            set(Fid::Filename, &s.filename_template);
            set(Fid::SaveDir, &s.save_dir);
            set(Fid::UiScale, &format!("{:.0}", s.scale() * 100.0));
        }
        self.mark_dirty();
    }

    /// 从 EDIT 控件读取文本字段到 draft
    pub fn collect_edits(&mut self) {
        if let Some(h) = self.edit_hwnd(Fid::WmFmt) { self.draft.watermark.date_format = get_text(h); }
        if let Some(h) = self.edit_hwnd(Fid::WmPrefix) { self.draft.watermark.prefix = get_text(h); }
        if let Some(h) = self.edit_hwnd(Fid::WmSuffix) { self.draft.watermark.suffix = get_text(h); }
        if let Some(h) = self.edit_hwnd(Fid::WmOffX) { let v = self.draft.watermark.offset_x; self.draft.watermark.offset_x = get_num::<i32>(h, v).clamp(0, 4000); }
        if let Some(h) = self.edit_hwnd(Fid::WmOffY) { let v = self.draft.watermark.offset_y; self.draft.watermark.offset_y = get_num::<i32>(h, v).clamp(0, 4000); }
        if let Some(h) = self.edit_hwnd(Fid::WmSize) { let v = self.draft.watermark.font_size; self.draft.watermark.font_size = get_num::<f32>(h, v).clamp(8.0, 200.0); }
        if let Some(h) = self.edit_hwnd(Fid::WmOpacity) { let v = self.draft.watermark.opacity * 100.0; let op = get_num::<f32>(h, v).clamp(0.0, 100.0); self.draft.watermark.opacity = op / 100.0; }
        if let Some(h) = self.edit_hwnd(Fid::WmSpacing) { let v = self.draft.watermark.line_spacing; self.draft.watermark.line_spacing = get_num::<f32>(h, v).clamp(0.0, 200.0); }
        if let Some(h) = self.edit_hwnd(Fid::HkShot) { self.draft.hotkey_screenshot = get_text(h).trim().to_string(); }
        if let Some(h) = self.edit_hwnd(Fid::HkColor) { self.draft.hotkey_color = get_text(h).trim().to_string(); }
        if let Some(h) = self.edit_hwnd(Fid::HkRuler) { self.draft.hotkey_ruler = get_text(h).trim().to_string(); }
        if let Some(h) = self.edit_hwnd(Fid::HkScroll) { self.draft.hotkey_scroll = get_text(h).trim().to_string(); }
        if let Some(h) = self.edit_hwnd(Fid::HkPin) { self.draft.hotkey_pin_clipboard = get_text(h).trim().to_string(); }
        if let Some(h) = self.edit_hwnd(Fid::Filename) { self.draft.filename_template = get_text(h).trim().to_string(); }
        if let Some(h) = self.edit_hwnd(Fid::SaveDir) { self.draft.save_dir = get_text(h).trim().to_string(); }
        if let Some(h) = self.edit_hwnd(Fid::UiScale) {
            let cur = self.draft.scale() * 100.0;
            let p = get_num::<f32>(h, cur);
            self.draft.ui_scale = (p / 100.0).clamp(0.5, 2.5);
        }
    }
    pub fn collect_all(&mut self) {
        self.collect_edits();
    }

    fn sync_draft_hotkeys(&mut self, s: &Settings) {
        self.draft.watermark = s.watermark.clone();
        self.apply_controls();
    }

    pub fn sync_from_settings(&mut self, s: &Settings) {
        self.sync_draft_hotkeys(s);
    }

    // ---------------- 渲染 ----------------
    fn render_base(&mut self) -> RgbaImage {
        let sc = self.sc;
        let (w, h) = (self.cw, self.ch);
        let mut img = RgbaImage::from_pixel(w as u32, h as u32, image::Rgba([241, 244, 249, 255]));
        // 浅色背景（#F3F5FA → #E7EBF2）+ 顶部很淡的系统主题色晕染
        let accent = ui::accent_or_default();
        imgutil::fill_round_rect_v(&mut img, 0.0, 0.0, w as f32, h as f32, 0.0, [243, 245, 250], 1.0, [231, 235, 242], 1.0);
        imgutil::fill_round_rect_v(&mut img, 0.0, 0.0, w as f32, 220.0 * sc, 0.0, accent, 0.065, accent, 0.0);
        // 顶部标题
        ui::draw_text_l(&mut img, sc_i(28.0, sc), 34.0 * sc, "PShop 设置", "微软雅黑", 21.0 * sc, ui::TEXT, 1.0);
        ui::draw_text_l(&mut img, sc_i(29.0, sc), 57.0 * sc, "现代截图工具 · 全部数据仅保存在本机", "微软雅黑", 12.0 * sc, ui::TEXT_MUTED, 1.0);
        // 四张卡片：宽度随窗口拉伸；多出来的纵向空间分配给第一张卡片（预览区拉高），其余卡片等距下移
        let e = self.extra_v();
        let c2 = C2 as f32 + e;
        let c3 = C3 as f32 + e;
        let c4 = C4 as f32 + e;
        let cards = [(C1 as f32, 332.0 + e), (c2, 140.0), (c3, 164.0), (c4, 104.0)];
        for (y0, ch) in cards {
            let (rx, ry) = (sc_i(CARD_L as f32, sc) as f32, sc_i(y0, sc) as f32);
            let rw = w as f32 - 2.0 * rx;
            let rh = ch * sc;
            imgutil::shadow_round(&mut img, rx, ry, rw, rh, 14.0 * sc, 4.0 * sc, 2.0 * sc, 0.10);
            imgutil::fill_round_rect_v(&mut img, rx, ry, rw, rh, 14.0 * sc, [255, 255, 255], 1.0, [250, 252, 255], 1.0);
            imgutil::stroke_round_rect_v(&mut img, rx + 0.5, ry + 0.5, rw - 1.0, rh - 1.0, 13.5 * sc, ui::INK, 1.0, 0.10, 0.06);
        }
        // 卡片标题
        let title_fs = 15.5 * sc;
        let note_fs = 11.5 * sc;
        ui::draw_text_l(&mut img, sc_i((IN_L + 4) as f32, sc), (C1 as f32 + 24.0) * sc, "时间戳水印", "微软雅黑", title_fs, ui::TEXT, 1.0);
        ui::draw_text_l(&mut img, sc_i((IN_L + 4) as f32, sc), (c2 + 26.0) * sc, "快捷键", "微软雅黑", title_fs, ui::TEXT, 1.0);
        ui::draw_text_l(&mut img, sc_i((IN_L + 4) as f32, sc), (c3 + 26.0) * sc, "输出", "微软雅黑", title_fs, ui::TEXT, 1.0);
        ui::draw_text_l(&mut img, sc_i((IN_L + 4) as f32, sc), (c4 + 26.0) * sc, "界面外观", "微软雅黑", title_fs, ui::TEXT, 1.0);
        ui::draw_text_l(&mut img, sc_i((IN_L + 82) as f32, sc), (c2 + 27.0) * sc, "点输入框后按组合键录制（如 Ctrl+Alt+A），Backspace 清空 = 禁用", "微软雅黑", note_fs, ui::TEXT_MUTED, 1.0);
        ui::draw_text_l(&mut img, sc_i((IN_L + 58) as f32, sc), (c3 + 27.0) * sc, "文件名模板支持 {yyyy}{MM}{dd}{HH}{mm}{ss}{SSS} / {unix}", "微软雅黑", note_fs, ui::TEXT_MUTED, 1.0);
        ui::draw_text_l(&mut img, sc_i(200.0, sc), (c4 + 27.0) * sc, "改完保存后对菜单 / 设置 / 截图工具栏生效（50–250）", "微软雅黑", note_fs, ui::TEXT_MUTED, 1.0);
        // 字段
        for f in &self.fields {
            match f.kind {
                FKind::Toggle => {
                    let on = self.toggle_value(f.id);
                    let sx = f.rect.left as f32;
                    let sy = f.rect.top as f32 + 8.0 * sc;
                    fill_switch_sc(&mut img, sx, sy, on, sc);
                    ui::draw_text_l(&mut img, f.rect.left + sc_i(44.0, sc), f.rect.top as f32 + 13.0 * sc, &f.label, "微软雅黑", 13.5 * sc, if on { ui::TEXT } else { ui::TEXT_DIM }, 1.0);
                }
                FKind::Edit => {
                    ui::draw_text_l(&mut img, f.rect.left, f.rect.top as f32 - 13.0 * sc, &f.label, "微软雅黑", 11.5 * sc, ui::TEXT_DIM, 1.0);
                    draw_field_bg_sc(&mut img, &f.rect, false, sc);
                }
                FKind::Choice => {
                    ui::draw_text_l(&mut img, f.rect.left, f.rect.top as f32 - 13.0 * sc, &f.label, "微软雅黑", 11.5 * sc, ui::TEXT_DIM, 1.0);
                    draw_field_bg_sc(&mut img, &f.rect, false, sc);
                    let label = self.choice_label(f.id);
                    let cy = f.rect.top as f32 + (f.rect.bottom - f.rect.top) as f32 / 2.0;
                    ui::draw_text_l(&mut img, f.rect.left + sc_i(12.0, sc), cy, &label, "微软雅黑", 13.5 * sc, ui::TEXT, 1.0);
                    ui::draw_icon(&mut img, Icon::Chevron, f.rect.right as f32 - 15.0 * sc, cy, 12.0 * sc, ui::TEXT_DIM, 1.0);
                }
                FKind::Button => {
                    if f.id == Fid::Browse {
                        draw_button_sc(&mut img, &f.rect, "浏览…", false, false, sc);
                    } else {
                        ui::draw_text_l(&mut img, f.rect.left, f.rect.top as f32 - 13.0 * sc, &f.label, "微软雅黑", 11.5 * sc, ui::TEXT_DIM, 1.0);
                        let c = if f.id == Fid::TbBg { self.draft.toolbar_bg } else { self.draft.watermark.color };
                        draw_field_bg_sc(&mut img, &f.rect, false, sc);
                        let cy = f.rect.top as f32 + (f.rect.bottom - f.rect.top) as f32 / 2.0;
                        imgutil::dot(&mut img, imgutil::Pt::new(f.rect.left as f32 + 17.0 * sc, cy), 8.0 * sc, c, 1.0);
                        imgutil::stroke_round_circle(&mut img, f.rect.left as f32 + 17.0 * sc, cy, 8.0 * sc, ui::INK, 1.0, 0.30);
                        let hex = format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]);
                        ui::draw_text_l(&mut img, f.rect.left + sc_i(30.0, sc), cy, &hex, "Consolas", 13.0 * sc, ui::TEXT, 1.0);
                    }
                }
            }
        }
        // 实时预览
        let pr = self.preview_rect();
        ui::draw_text_l(&mut img, pr.left, pr.top as f32 - 13.0 * sc, "实时预览", "微软雅黑", 11.5 * sc, ui::TEXT_DIM, 1.0);
        let pw = pr.right - pr.left;
        let ph = pr.bottom - pr.top;
        let pv = crate::watermark::preview(&self.draft.watermark, &win::now_timestamp(), pw as u32, ph as u32);
        imgutil::blend_layer(&mut img, &pv, pr.left, pr.top, 1.0);
        imgutil::stroke_round_rect(&mut img, pr.left as f32, pr.top as f32, pw as f32, ph as f32, 10.0 * sc, ui::BORDER, 1.0, 0.9);
        // 底部按钮
        draw_button_sc(&mut img, &self.btn_rect(1), "保存并应用", true, self.hover_btn == 1, sc);
        draw_button_sc(&mut img, &self.btn_rect(2), "取消", false, self.hover_btn == 2, sc);
        draw_button_sc(&mut img, &self.btn_rect(3), "恢复默认", false, self.hover_btn == 3, sc);
        img
    }
    fn toggle_value(&self, id: Fid) -> bool {
        match id {
            Fid::WmEnabled => self.draft.watermark.enabled,
            Fid::WmAuto => self.draft.watermark.auto,
            Fid::WmStroke => self.draft.watermark.stroke,
            Fid::WmMillis => self.draft.watermark.unix_millis,
            Fid::WmTiled => self.draft.watermark.tiled,
            Fid::CopyFinish => self.draft.copy_after_finish,
            Fid::AutoSave => self.draft.auto_save_copy,
            _ => false,
        }
    }

    fn compose(&mut self) {
        if self.dirty || self.base.is_none() {
            self.base = Some(self.render_base());
            self.dirty = false;
        }
        let sc = self.sc;
        let mut img = self.base.clone().unwrap();
        // hover 高亮叠加
        if let Some(hid) = self.hover {
            if let Some(f) = self.fields.iter().find(|f| f.id == hid) {
                match f.kind {
                    FKind::Toggle | FKind::Choice | FKind::Button => {
                        if f.kind == FKind::Toggle {
                            let r = f.rect;
                            imgutil::fill_round_rect(&mut img, r.left as f32 - 6.0 * sc, r.top as f32 - sc, (r.right - r.left) as f32 + 8.0 * sc, (r.bottom - r.top) as f32 + 2.0 * sc, 8.0 * sc, ui::ACCENT, 0.055);
                        } else {
                            imgutil::stroke_round_rect(&mut img, f.rect.left as f32, f.rect.top as f32, (f.rect.right - f.rect.left) as f32, (f.rect.bottom - f.rect.top) as f32, 8.0 * sc, ui::ACCENT, 1.4, 0.9);
                        }
                    }
                    _ => {}
                }
            }
        }
        if self.hover_btn == 1 {
            draw_button_sc(&mut img, &self.btn_rect(1), "保存并应用", true, true, sc);
        } else if self.hover_btn == 2 {
            draw_button_sc(&mut img, &self.btn_rect(2), "取消", false, true, sc);
        } else if self.hover_btn == 3 {
            draw_button_sc(&mut img, &self.btn_rect(3), "恢复默认", false, true, sc);
        }
        self.bgra = imgutil::to_bgra(&img);
    }

    fn on_paint(&mut self) {
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(self.hwnd, &mut ps);
            if self.dirty || self.base.is_none() || self.bgra.is_empty() {
                self.compose();
            }
            let (cw, ch) = (self.cw, self.ch);
            if self.back_dc.is_null() {
                self.back_dc = CreateCompatibleDC(hdc);
                self.back_bmp = CreateCompatibleBitmap(hdc, cw, ch);
                self.back_old = SelectObject(self.back_dc, self.back_bmp);
            }
            let mdc = self.back_dc;
            win::blit_bgra(mdc, 0, 0, cw, ch, &self.bgra, cw, ch, 0, 0, cw, ch);
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(self.hwnd, &mut rc);
            BitBlt(hdc, 0, 0, rc.right - rc.left, rc.bottom - rc.top, mdc, 0, 0, SRCCOPY);
            EndPaint(self.hwnd, &ps);
        }
    }
}
impl Drop for SettingsUi {
    fn drop(&mut self) {
        unsafe {
            if !self.back_bmp.is_null() {
                SelectObject(self.back_dc, self.back_old);
                DeleteObject(self.back_bmp);
                DeleteDC(self.back_dc);
            }
            if !self.edit_brush.is_null() {
                DeleteObject(self.edit_brush);
            }
        }
    }
}

fn field_from_i32(v: i32) -> Option<Fid> {
    use Fid::*;
    let all = [
        WmEnabled, WmAuto, WmStroke, WmMillis, WmTiled, WmMode, WmFmt, WmPrefix, WmSuffix, WmPos, WmOffX, WmOffY, WmFont, WmSize, WmColor, WmOpacity, WmSpacing, HkShot, HkColor, HkRuler, HkScroll, HkPin, Filename, After, SaveDir, Browse, CopyFinish, AutoSave, Reset, Apply, Cancel, UiScale, TbBg, StrokeWidth,
    ];
    all.iter().copied().find(|x| *x as i32 == v)
}

fn fill_switch_sc(img: &mut RgbaImage, x: f32, y: f32, on: bool, sc: f32) {
    let (w, h) = (34.0f32 * sc, 20.0f32 * sc);
    let r = h / 2.0;
    if on {
        imgutil::glow_round(img, x, y, w, h, r, ui::ACCENT, 3.0 * sc, 0.30);
        imgutil::fill_round_rect_v(img, x, y, w, h, r, [64, 150, 255], 1.0, [22, 119, 255], 1.0);
        imgutil::fill_round_rect_v(img, x + 1.0, y + 1.0, w - 2.0, h * 0.45, (r - 1.0).max(0.0), [255, 255, 255], 0.22, [255, 255, 255], 0.0);
    } else {
        imgutil::fill_round_rect_v(img, x, y, w, h, r, [214, 221, 232], 1.0, [196, 204, 218], 1.0);
        imgutil::stroke_round_rect(img, x + 0.5, y + 0.5, w - 1.0, h - 1.0, r, ui::INK, 1.0, 0.16);
    }
    let kx = if on { x + w - 10.0 * sc } else { x + 10.0 * sc };
    let ky = y + h / 2.0;
    imgutil::dot(img, imgutil::Pt::new(kx, ky + 1.0 * sc), 7.4 * sc, ui::INK, 0.22);
    imgutil::fill_round_circle_v(img, kx, ky, 7.0 * sc, [255, 255, 255], [255, 255, 255], [240, 243, 249]);
}

fn draw_field_bg_sc(img: &mut RgbaImage, r: &RECT, hover: bool, sc: f32) {
    let (x, y, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
    if hover {
        imgutil::fill_round_rect_v(img, x, y, w, h, 8.0 * sc, [245, 249, 255], 1.0, [240, 246, 255], 1.0);
    } else {
        imgutil::fill_round_rect_v(img, x, y, w, h, 8.0 * sc, [255, 255, 255], 1.0, [250, 252, 255], 1.0);
    }
    imgutil::stroke_round_rect_v(img, x + 0.5, y + 0.5, w - 1.0, h - 1.0, 8.0 * sc, if hover { ui::ACCENT } else { ui::INK }, 1.0, if hover { 0.9 } else { 0.22 }, if hover { 0.75 } else { 0.14 });
}

fn draw_button_sc(img: &mut RgbaImage, r: &RECT, label: &str, primary: bool, hover: bool, sc: f32) {
    let (x, y, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
    let rad = 9.0 * sc;
    if primary {
        let (top, bot) = if hover { ([74, 158, 255], [14, 104, 232]) } else { ([46, 136, 255], [22, 119, 255]) };
        imgutil::glow_round(img, x, y, w, h, rad, ui::ACCENT, (if hover { 6.0 } else { 4.0 }) * sc, if hover { 0.42 } else { 0.30 });
        imgutil::shadow_round(img, x, y, w, h, rad, 3.0 * sc, 2.0 * sc, 0.18);
        imgutil::fill_round_rect_v(img, x, y, w, h, rad, top, 1.0, bot, 1.0);
        imgutil::fill_round_rect_v(img, x + 1.0, y + 1.0, w - 2.0, h * 0.46, (rad - 1.0).max(0.0), [255, 255, 255], 0.22, [255, 255, 255], 0.0);
        imgutil::stroke_round_rect_v(img, x + 0.5, y + 0.5, w - 1.0, h - 1.0, rad, ui::INK, 1.0, 0.22, 0.10);
        ui::draw_text_c(img, x + w / 2.0, y + h / 2.0 + 0.5 * sc, label, "微软雅黑", 14.0 * sc, [255, 255, 255], 1.0);
    } else {
        let (top, bot) = if hover { ([241, 246, 255], [230, 239, 255]) } else { ([255, 255, 255], [244, 247, 252]) };
        imgutil::shadow_round(img, x, y, w, h, rad, 2.0 * sc, 1.5 * sc, 0.10);
        imgutil::fill_round_rect_v(img, x, y, w, h, rad, top, 1.0, bot, 1.0);
        imgutil::fill_round_rect_v(img, x + 0.5, y + 0.5, w - 1.0, h * 0.5, (rad - 0.5).max(0.0), [255, 255, 255], 0.30, [255, 255, 255], 0.0);
        imgutil::stroke_round_rect_v(img, x + 0.5, y + 0.5, w - 1.0, h - 1.0, rad, if hover { ui::ACCENT } else { ui::INK }, 1.0, if hover { 0.75 } else { 0.24 }, if hover { 0.45 } else { 0.14 });
        ui::draw_text_c(img, x + w / 2.0, y + h / 2.0 + 0.5 * sc, label, "微软雅黑", 13.5 * sc, if hover { ui::ACCENT } else { ui::TEXT }, 1.0);
    }
}
pub fn open() -> bool {
    SettingsUi::open()
}
