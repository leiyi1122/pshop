//! OCR 识别结果窗口：现代深色风格，可编辑文本 + 一键复制
#![allow(non_snake_case)]
use crate::ui;
use crate::win::{self, GdiFont};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CLASS_OCR: &str = "PShopOcrWin";
const ID_EDIT: usize = 201;
const ID_COPY: usize = 202;
const ID_CLOSE: usize = 203;
const ID_HINT: usize = 204;
const EM_SETSEL: u32 = 0x00B1;
const ES_NOHIDESEL_C: i32 = 0x0100;

pub struct OcrWin {
    pub hwnd: HWND,
    pub edit: HWND,
    pub font: GdiFont,
    pub font_title: GdiFont,
    bg_brush: HBRUSH,
    edit_brush: HBRUSH,
    hover_copy: bool,
    hover_close: bool,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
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

unsafe fn layout(hwnd: HWND) {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        let edit = GetDlgItem(hwnd, ID_EDIT as i32);
        let copy = GetDlgItem(hwnd, ID_COPY as i32);
        let close = GetDlgItem(hwnd, ID_CLOSE as i32);
        let hint = GetDlgItem(hwnd, ID_HINT as i32);
        if !hint.is_null() {
            MoveWindow(hint, 20, 14, w - 40, 22, 1);
        }
        if !edit.is_null() {
            MoveWindow(edit, 20, 44, (w - 40).max(60), (h - 44 - 64).max(60), 1);
        }
        if !copy.is_null() {
            MoveWindow(copy, w - 232, h - 48, 112, 34, 1);
        }
        if !close.is_null() {
            MoveWindow(close, w - 112, h - 48, 92, 34, 1);
        }
    }
}

unsafe extern "system" fn ocr_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::app::guard_proc("ocr", move || unsafe { ocr_proc_inner(hwnd, msg, wp, lp) })
}

unsafe extern "system" fn ocr_proc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COMMAND => {
                let id = (wp & 0xffff) as usize;
                let code = ((wp >> 16) & 0xffff) as u32;
                if id == ID_COPY && code == BN_CLICKED {
                    let text = crate::app::with_app(|a| {
                        a.ocr_win.as_ref().and_then(|w| {
                            if w.hwnd == hwnd {
                                Some(get_text(w.edit))
                            } else {
                                None
                            }
                        })
                    });
                    if let Some(t) = text {
                        match win::clipboard_set_text(&t) {
                            Ok(_) => crate::app::toast("PShop OCR", "识别结果已复制到剪贴板"),
                            Err(e) => crate::app::toast("PShop OCR", &format!("复制失败：{}", e)),
                        }
                    }
                } else if id == ID_CLOSE || id == IDCANCEL as usize {
                    DestroyWindow(hwnd);
                } else if id == IDOK as usize {
                    PostMessageW(hwnd, WM_COMMAND, ID_COPY as WPARAM, 0);
                }
                0
            }
            WM_ERASEBKGND => {
                let hdc = wp as HDC;
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let brush = crate::app::with_app(|a| a.ocr_win.as_ref().map(|w| w.bg_brush as isize).unwrap_or(0)) as HBRUSH;
                if !brush.is_null() {
                    FillRect(hdc, &rc, brush);
                }
                1
            }
            WM_SIZE => {
                layout(hwnd);
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_CTLCOLOREDIT => {
                let hdc = wp as HDC;
                SetTextColor(hdc, rgb(236, 239, 247));
                SetBkColor(hdc, rgb(22, 25, 36));
                let b = crate::app::with_app(|a| a.ocr_win.as_ref().map(|w| w.edit_brush as isize).unwrap_or(0)) as HBRUSH;
                if !b.is_null() {
                    b as LRESULT
                } else {
                    GetStockObject(NULL_BRUSH) as isize as LRESULT
                }
            }
            WM_CTLCOLORSTATIC => {
                let hdc = wp as HDC;
                SetTextColor(hdc, rgb(ui::TEXT_DIM[0], ui::TEXT_DIM[1], ui::TEXT_DIM[2]));
                SetBkColor(hdc, rgb(ui::BG[0], ui::BG[1], ui::BG[2]));
                let b = crate::app::with_app(|a| a.ocr_win.as_ref().map(|w| w.bg_brush as isize).unwrap_or(0)) as HBRUSH;
                if !b.is_null() {
                    b as LRESULT
                } else {
                    GetStockObject(NULL_BRUSH) as isize as LRESULT
                }
            }
            WM_MOUSEMOVE => {
                let lx = (lp & 0xffff) as i16 as i32;
                let ly = ((lp >> 16) & 0xffff) as i16 as i32;
                let (mut hc, mut hx) = (false, false);
                let mut rc_c: RECT = std::mem::zeroed();
                let mut rc_x: RECT = std::mem::zeroed();
                let bc = GetDlgItem(hwnd, ID_COPY as i32);
                let bx = GetDlgItem(hwnd, ID_CLOSE as i32);
                if !bc.is_null() {
                    GetWindowRect(bc, &mut rc_c);
                    MapWindowPoints(HWND_DESKTOP, hwnd, &mut rc_c as *mut RECT as *mut POINT, 2);
                    hc = lx >= rc_c.left && lx < rc_c.right && ly >= rc_c.top && ly < rc_c.bottom;
                }
                if !bx.is_null() {
                    GetWindowRect(bx, &mut rc_x);
                    MapWindowPoints(HWND_DESKTOP, hwnd, &mut rc_x as *mut RECT as *mut POINT, 2);
                    hx = lx >= rc_x.left && lx < rc_x.right && ly >= rc_x.top && ly < rc_x.bottom;
                }
                crate::app::with_app(|a| {
                    if let Some(w) = a.ocr_win.as_mut() {
                        if w.hwnd == hwnd && (w.hover_copy != hc || w.hover_close != hx) {
                            w.hover_copy = hc;
                            w.hover_close = hx;
                            let _ = bc;
                            if !bc.is_null() {
                                InvalidateRect(bc, null(), 0);
                            }
                            if !bx.is_null() {
                                InvalidateRect(bx, null(), 0);
                            }
                        }
                    }
                });
                0
            }
            WM_DRAWITEM => {
                let dis = &*(lp as *const DRAWITEMSTRUCT);
                draw_button(hwnd, dis);
                TRUE as LRESULT
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                crate::app::with_app(|a| {
                    if a.ocr_win.as_ref().map(|w| w.hwnd == hwnd).unwrap_or(false) {
                        if let Some(w) = a.ocr_win.take() {
                            if !w.bg_brush.is_null() {
                                DeleteObject(w.bg_brush);
                            }
                            if !w.edit_brush.is_null() {
                                DeleteObject(w.edit_brush);
                            }
                            if w.edit.is_null() {
                                let _ = &w;
                            }
                        }
                    }
                });
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

unsafe fn draw_button(hwnd: HWND, dis: &DRAWITEMSTRUCT) {
    unsafe {
        let hdc = dis.hDC;
        let rc = dis.rcItem;
        let id = dis.CtlID as usize;
        let (hover, primary) = crate::app::with_app(|a| {
            a.ocr_win
                .as_ref()
                .filter(|w| w.hwnd == hwnd)
                .map(|w| if id == ID_COPY { (w.hover_copy, true) } else { (w.hover_close, false) })
                .unwrap_or((false, false))
        });
        let (x, y, w, h) = (rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top);
        // 圆角路径
        let rgn = CreateRoundRectRgn(x, y, x + w + 1, y + h + 1, 12, 12);
        let old_rgn = SelectObject(hdc, rgn as HGDIOBJ);
        let (bg, border, fg) = if primary {
            let bg = if hover { rgb(92, 152, 255) } else { rgb(ui::ACCENT[0], ui::ACCENT[1], ui::ACCENT[2]) };
            let bg = if (dis.itemState & (ODS_SELECTED | ODS_FOCUS)) != 0 && (dis.itemState & ODS_SELECTED) != 0 { rgb(70, 132, 246) } else { bg };
            (bg, bg, rgb(255, 255, 255))
        } else {
            let bg = if hover { rgb(48, 53, 70) } else { rgb(33, 36, 49) };
            (bg, rgb(ui::BORDER[0], ui::BORDER[1], ui::BORDER[2]), if hover { rgb(255, 255, 255) } else { rgb(216, 221, 236) })
        };
        let fill_brush = CreateSolidBrush(bg);
        let pen = CreatePen(PS_SOLID, 1, border);
        let old_brush = SelectObject(hdc, fill_brush as HGDIOBJ);
        let old_pen = SelectObject(hdc, pen as HGDIOBJ);
        RoundRect(hdc, x, y, x + w, y + h, 11, 11);
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_rgn);
        DeleteObject(fill_brush as HGDIOBJ);
        DeleteObject(pen as HGDIOBJ);
        DeleteObject(rgn as HGDIOBJ);
        // 文本
        let text = crate::app::with_app(|a| {
            a.ocr_win.as_ref().filter(|w| w.hwnd == hwnd).map(|w| {
                let mut buf = [0u16; 32];
                let n = GetWindowTextW(dis.hwndItem, buf.as_mut_ptr(), 32) as usize;
                if n == 0 {
                    if id == ID_COPY { "复制全部".to_string() } else { "关闭".to_string() }
                } else {
                    String::from_utf16_lossy(&buf[..n.min(32)])
                }
            })
        });
        let text = text.unwrap_or_else(|| if id == ID_COPY { "复制全部".to_string() } else { "关闭".to_string() });
        let wt = win::wide(&text);
        SetBkMode(hdc, 1);
        SetTextColor(hdc, fg);
        let font = crate::app::with_app(|a| a.ocr_win.as_ref().filter(|w| w.hwnd == hwnd).map(|w| w.font_title.0 as isize).unwrap_or(0));
        let old_font = if font != 0 { SelectObject(hdc, font as HGDIOBJ) } else { null_mut() } as HGDIOBJ;
        let mut tr = rc;
        DrawTextW(hdc, wt.as_ptr(), wt.len() as i32 - 1, &mut tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        if !old_font.is_null() {
            SelectObject(hdc, old_font);
        }
    }
}

pub fn register() {
    unsafe {
        win::register_class(CLASS_OCR, ocr_proc, null_mut());
    }
}

impl OcrWin {
    pub fn open(text: &str) -> bool {
        // 已存在则直接更新文本
        let existing = crate::app::with_app(|a| a.ocr_win.as_ref().map(|w| (w.hwnd, w.edit)));
        if let Some((hwnd, edit)) = existing {
            unsafe {
                SetWindowTextW(edit, win::wide(text).as_ptr());
                ShowWindow(hwnd, SW_SHOW);
                SetForegroundWindow(hwnd);
                SendMessageW(edit, EM_SETSEL, 0, -1);
            }
            return true;
        }
        unsafe {
            let cls = win::wide(CLASS_OCR);
            let title = win::wide("PShop OCR 识别结果");
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME;
            let mut rc = RECT { left: 0, top: 0, right: 600, bottom: 480 };
            let _ = AdjustWindowRectEx(&mut rc, style, 0, 0);
            let (cx, cy) = win::cursor_pos();
            let mon = win::monitor_at_point(cx, cy);
            let ww = rc.right - rc.left;
            let wh = rc.bottom - rc.top;
            let wx = mon.work.left + ((mon.work.right - mon.work.left - ww) / 2).max(0);
            let wy = mon.work.top + ((mon.work.bottom - mon.work.top - wh) / 2).max(0);
            let hwnd = CreateWindowExW(0, cls.as_ptr(), title.as_ptr(), style | WS_VISIBLE, wx, wy, ww, wh, null_mut(), null_mut(), win::hinstance(), null_mut());
            if hwnd.is_null() {
                return false;
            }
            win::style_dark_window(hwnd);
            win::set_window_icon(hwnd);
            let font = win::create_font("微软雅黑", 16, false);
            let font_title = win::create_font("微软雅黑", 13, false);
            let static_cls = win::wide("STATIC");
            let edit_cls = win::wide("EDIT");
            let btn_cls = win::wide("BUTTON");
            let hint_txt = win::wide("识别结果（可直接修改，Ctrl+C 复制所选）：");
            let hint = CreateWindowExW(0, static_cls.as_ptr(), hint_txt.as_ptr(), WS_CHILD | WS_VISIBLE, 20, 14, 420, 22, hwnd, ID_HINT as HMENU, win::hinstance(), null_mut());
            let empty = win::wide("");
            let edit = CreateWindowExW(
                0,
                edit_cls.as_ptr(),
                empty.as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN | ES_NOHIDESEL_C) as u32,
                20,
                44,
                520,
                360,
                hwnd,
                ID_EDIT as HMENU,
                win::hinstance(),
                null_mut(),
            );
            let copy_txt = win::wide("复制全部");
            let close_txt = win::wide("关闭");
            let copy_btn = CreateWindowExW(0, btn_cls.as_ptr(), copy_txt.as_ptr(), WS_CHILD | WS_VISIBLE | BS_OWNERDRAW as u32, 340, 0, 112, 34, hwnd, ID_COPY as HMENU, win::hinstance(), null_mut());
            let close_btn = CreateWindowExW(0, btn_cls.as_ptr(), close_txt.as_ptr(), WS_CHILD | WS_VISIBLE | BS_OWNERDRAW as u32, 440, 0, 92, 34, hwnd, ID_CLOSE as HMENU, win::hinstance(), null_mut());
            SendMessageW(hint, WM_SETFONT, font_title.0 as WPARAM, 1);
            SendMessageW(edit, WM_SETFONT, font.0 as WPARAM, 1);
            SendMessageW(copy_btn, WM_SETFONT, font_title.0 as WPARAM, 1);
            SendMessageW(close_btn, WM_SETFONT, font_title.0 as WPARAM, 1);
            SetWindowTextW(edit, win::wide(text).as_ptr());
            let bg_brush = CreateSolidBrush(rgb(ui::BG[0], ui::BG[1], ui::BG[2]));
            let edit_brush = CreateSolidBrush(rgb(22, 25, 36));
            layout(hwnd);
            crate::app::with_app(|a| {
                a.ocr_win = Some(OcrWin { hwnd, edit, font, font_title, bg_brush, edit_brush, hover_copy: false, hover_close: false });
            });
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            SetFocus(edit);
            SendMessageW(edit, EM_SETSEL, 0, -1);
            InvalidateRect(hwnd, null(), 0);
            true
        }
    }
}