//! Win32 底层辅助：窗口类注册、分层窗口、显示器枚举、屏幕采集、剪贴板、GDI 绘制
#![allow(non_snake_case)]
use image::RgbaImage;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;

use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn hinstance() -> HINSTANCE {
    unsafe { GetModuleHandleW(null()) as HINSTANCE }
}

// ---------------- 应用图标（内嵌 AI 生成的 ICO，运行时解析为 HICON，用于托盘与窗口） ----------------
static ICO_BYTES: &[u8] = include_bytes!("../assets/pshop.ico");
// 标题栏线稿图标（无填充黑色线稿，浅色标题栏上显示；浅色版在 assets/pshop_line_light.ico）
static ICO_LINE_BYTES: &[u8] = include_bytes!("../assets/pshop_line.ico");

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// 彩色应用图标（exe / 托盘 / 大图标用）
pub fn app_icon(px: i32) -> HICON {
    icon_from_ico(ICO_BYTES, px)
}

/// 标题栏用的无填充黑色线稿图标
pub fn app_icon_line(px: i32) -> HICON {
    icon_from_ico(ICO_LINE_BYTES, px)
}

fn icon_from_ico(ico: &[u8], px: i32) -> HICON {
    unsafe {
        let b = ico;
        if b.len() < 6 || u16le(b, 2) != 1 {
            return LoadIconW(null_mut(), IDI_APPLICATION);
        }
        let n = u16le(b, 4) as usize;
        let mut best: Option<(usize, usize, usize)> = None; // (diff, offset, len)
        for i in 0..n {
            let e = 6 + i * 16;
            if e + 16 > b.len() {
                break;
            }
            let w = if b[e] == 0 { 256 } else { b[e] as usize };
            let len = u32le(b, e + 8) as usize;
            let off = u32le(b, e + 12) as usize;
            if off + len > b.len() {
                continue;
            }
            let diff = (w as i32 - px as i32).abs() as usize;
            if best.map(|(d, _, _)| diff < d).unwrap_or(true) {
                best = Some((diff, off, len));
            }
        }
        if let Some((_, off, len)) = best {
            let h = CreateIconFromResourceEx(b[off..off + len].as_ptr(), len as u32, 1, 0x0003_0000, px, px, 0);
            if !h.is_null() {
                return h;
            }
        }
        LoadIconW(null_mut(), IDI_APPLICATION)
    }
}

pub fn set_window_icon(hwnd: HWND) {
    unsafe {
        // 标题栏（小图标）用无填充黑色线稿，Alt+Tab 大图标也用线稿（标题栏风格）
        let small = app_icon_line(16);
        let big = app_icon_line(32);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, small as LPARAM);
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, big as LPARAM);
    }
}

/// Win11 现代深色窗体：圆角 + 深色标题栏 + 标题栏配色（旧系统静默忽略）
pub fn style_dark_window(hwnd: HWND) {
    type DwmSet = unsafe extern "system" fn(isize, u32, *const core::ffi::c_void, u32) -> i32;
    unsafe {
        let lib = windows_sys::Win32::System::LibraryLoader::LoadLibraryW(wide("dwmapi.dll").as_ptr());
        if lib.is_null() {
            return;
        }
        let fp = windows_sys::Win32::System::LibraryLoader::GetProcAddress(lib, b"DwmSetWindowAttribute\0".as_ptr());
        if fp.is_none() {
            return;
        }
        let set: DwmSet = std::mem::transmute(fp.unwrap());
        let off: i32 = 0;
        let _ = set(hwnd as isize, 20, &off as *const i32 as *const core::ffi::c_void, 4); // USE_IMMERSIVE_DARK_MODE = 0（浅色标题栏）
        let corner: i32 = 2; // DWMWCP_ROUND
        let _ = set(hwnd as isize, 33, &corner as *const i32 as *const core::ffi::c_void, 4);
        // COLORREF: 0x00BBGGRR -> 标题栏 #F3F5F9，边框 #D3D9E4，标题文字 #1D2129
        let caption: u32 = 0x00F9_F5F3;
        let border: u32 = 0x00E4_D9D3;
        let text_col: u32 = 0x0029_211D;
        let _ = set(hwnd as isize, 35, &caption as *const u32 as *const core::ffi::c_void, 4);
        let _ = set(hwnd as isize, 34, &border as *const u32 as *const core::ffi::c_void, 4);
        let _ = set(hwnd as isize, 36, &text_col as *const u32 as *const core::ffi::c_void, 4);
    }
}

pub fn set_dpi_aware() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

#[derive(Clone, Copy)]
pub struct MonitorInfo {
    pub rect: RECT,
    pub work: RECT,
    pub primary: bool,
}

pub fn monitor_list() -> Vec<MonitorInfo> {
    unsafe extern "system" fn cb(hmon: HMONITOR, _: HDC, _: *mut RECT, lparam: LPARAM) -> BOOL {
        let v = &mut *(lparam as *mut Vec<MonitorInfo>);
        let mut mi: MONITORINFOEXW = zeroed();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut mi.monitorInfo as *mut _ as *mut MONITORINFO) != 0 {
            v.push(MonitorInfo {
                rect: mi.monitorInfo.rcMonitor,
                work: mi.monitorInfo.rcWork,
                primary: (mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
            });
        }
        1
    }
    let mut v: Vec<MonitorInfo> = Vec::new();
    unsafe {
        EnumDisplayMonitors(null_mut(), null(), Some(cb), &mut v as *mut _ as LPARAM);
    }
    if v.is_empty() {
        // 兜底：主屏
        let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        v.push(MonitorInfo {
            rect: RECT { left: 0, top: 0, right: sw, bottom: sh },
            work: RECT { left: 0, top: 0, right: sw, bottom: sh },
            primary: true,
        });
    }
    v
}

pub fn monitor_at_point(x: i32, y: i32) -> MonitorInfo {
    let list = monitor_list();
    for m in &list {
        if x >= m.rect.left && x < m.rect.right && y >= m.rect.top && y < m.rect.bottom {
            return *m;
        }
    }
    list.into_iter().find(|m| m.primary).unwrap_or(MonitorInfo {
        rect: RECT { left: 0, top: 0, right: 1920, bottom: 1080 },
        work: RECT { left: 0, top: 0, right: 1920, bottom: 1080 },
        primary: true,
    })
}

pub fn virtual_screen() -> RECT {
    unsafe {
        RECT {
            left: GetSystemMetrics(SM_XVIRTUALSCREEN),
            top: GetSystemMetrics(SM_YVIRTUALSCREEN),
            right: GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN),
            bottom: GetSystemMetrics(SM_YVIRTUALSCREEN) + GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

pub fn cursor_pos() -> (i32, i32) {
    unsafe {
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        (p.x, p.y)
    }
}

pub fn set_cursor(cur: HCURSOR) {
    unsafe {
        SetCursor(cur);
    }
}

pub fn cursor_cross() -> HCURSOR {
    unsafe { LoadCursorW(null_mut(), IDC_CROSS) }
}
pub fn cursor_arrow() -> HCURSOR {
    unsafe { LoadCursorW(null_mut(), IDC_ARROW) }
}
pub fn cursor_size_all() -> HCURSOR {
    unsafe { LoadCursorW(null_mut(), IDC_SIZEALL) }
}
pub fn cursor_hand() -> HCURSOR {
    unsafe { LoadCursorW(null_mut(), IDC_HAND) }
}
pub fn cursor_sizewe() -> HCURSOR {
    unsafe { LoadCursorW(null_mut(), IDC_SIZEWE) }
}
pub fn cursor_sizens() -> HCURSOR {
    unsafe { LoadCursorW(null_mut(), IDC_SIZENS) }
}
pub fn cursor_sizenwse() -> HCURSOR {
    unsafe { LoadCursorW(null_mut(), IDC_SIZENWSE) }
}
pub fn cursor_sizenesw() -> HCURSOR {
    unsafe { LoadCursorW(null_mut(), IDC_SIZENESW) }
}

/// 屏幕采集：返回 RGBA 图像（alpha=255）
pub fn capture_rect(x: i32, y: i32, w: i32, h: i32) -> Option<RgbaImage> {
    if w <= 0 || h <= 0 {
        return None;
    }
    unsafe {
        let hdc_screen = GetDC(null_mut());
        if hdc_screen.is_null() {
            return None;
        }
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        let hbmp = CreateCompatibleBitmap(hdc_screen, w, h);
        let old = SelectObject(hdc_mem, hbmp);
        let ok = BitBlt(hdc_mem, 0, 0, w, h, hdc_screen, x, y, SRCCOPY | CAPTUREBLT);
        let _ = ok;
        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        let lines = GetDIBits(hdc_mem, hbmp, 0, h as u32, buf.as_mut_ptr() as *mut c_void, &mut bmi, DIB_RGB_COLORS);
        SelectObject(hdc_mem, old);
        DeleteObject(hbmp);
        DeleteDC(hdc_mem);
        ReleaseDC(null_mut(), hdc_screen);
        if lines == 0 {
            return None;
        }
        // BGRA -> RGBA 并置 alpha=255
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        RgbaImage::from_raw(w as u32, h as u32, buf)
    }
}

pub fn capture_virtual() -> Option<(RgbaImage, RECT)> {
    let r = virtual_screen();
    capture_rect(r.left, r.top, r.right - r.left, r.bottom - r.top).map(|i| (i, r))
}

pub unsafe fn register_class(name: &str, wndproc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT, hbr: HBRUSH) -> u16 {
    let wname = wide(name);
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: Some(wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance(),
        hIcon: app_icon(32),
        hCursor: cursor_arrow(),
        hbrBackground: hbr,
        lpszMenuName: null(),
        lpszClassName: wname.as_ptr(),
        hIconSm: app_icon_line(16),
    };
    RegisterClassExW(&wc)
}

pub unsafe fn create_layered_window(class: &str, title: &str, x: i32, y: i32, w: i32, h: i32, userdata: isize) -> HWND {
    let cls = wide(class);
    let ttl = wide(title);
    let ex = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
    let hwnd = CreateWindowExW(
        ex,
        cls.as_ptr(),
        ttl.as_ptr(),
        WS_POPUP,
        x,
        y,
        w,
        h,
        null_mut(),
        null_mut(),
        hinstance(),
        null_mut(),
    );
    if !hwnd.is_null() && userdata != 0 {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, userdata);
    }
    hwnd
}

pub unsafe fn create_popup_window(class: &str, title: &str, x: i32, y: i32, w: i32, h: i32, ex_extra: u32, userdata: isize) -> HWND {
    let cls = wide(class);
    let ttl = wide(title);
    let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | ex_extra;
    let hwnd = CreateWindowExW(
        ex,
        cls.as_ptr(),
        ttl.as_ptr(),
        WS_POPUP,
        x,
        y,
        w,
        h,
        null_mut(),
        null_mut(),
        hinstance(),
        null_mut(),
    );
    if !hwnd.is_null() && userdata != 0 {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, userdata);
    }
    hwnd
}

/// 更新分层窗口内容（BGRA，非预乘，全局透明度 constant_alpha）
pub unsafe fn update_layered(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, bgra: &[u8], constant_alpha: u8) -> bool {
    if w <= 0 || h <= 0 || bgra.len() < (w as usize) * (h as usize) * 4 {
        return false;
    }
    let hdc_screen = GetDC(null_mut());
    let hdc_mem = CreateCompatibleDC(hdc_screen);
    let mut bmi: BITMAPINFO = zeroed();
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut c_void = null_mut();
    let hbmp = CreateDIBSection(hdc_mem, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if hbmp.is_null() {
        DeleteDC(hdc_mem);
        ReleaseDC(null_mut(), hdc_screen);
        return false;
    }
    std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, (w as usize) * (h as usize) * 4);
    let old = SelectObject(hdc_mem, hbmp);
    let pt_dst = POINT { x, y };
    let sz = SIZE { cx: w, cy: h };
    let pt_src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: constant_alpha,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let ok = UpdateLayeredWindow(hwnd, hdc_screen, &pt_dst, &sz, hdc_mem, &pt_src, 0, &blend, ULW_ALPHA) != 0;
    SelectObject(hdc_mem, old);
    DeleteObject(hbmp);
    DeleteDC(hdc_mem);
    ReleaseDC(null_mut(), hdc_screen);
    ok
}

/// 可复用的分层窗口表面：常驻内存 DC + DIB 段，避免每帧新建/销毁 16MB 位图
pub struct LayeredSurface {
    w: i32,
    h: i32,
    hdc: HDC,
    hbmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut c_void,
}

impl LayeredSurface {
    pub fn new() -> Self {
        Self { w: 0, h: 0, hdc: null_mut(), hbmp: null_mut(), old: null_mut(), bits: null_mut() }
    }
    unsafe fn release(&mut self) {
        if !self.hdc.is_null() {
            if !self.old.is_null() {
                SelectObject(self.hdc, self.old);
            }
            if !self.hbmp.is_null() {
                DeleteObject(self.hbmp);
            }
            DeleteDC(self.hdc);
        }
        self.hdc = null_mut();
        self.hbmp = null_mut();
        self.old = null_mut();
        self.bits = null_mut();
        self.w = 0;
        self.h = 0;
    }
    /// 把 BGRA 像素写入常驻 DIB 并调用 UpdateLayeredWindow；尺寸变化时自动重建
    pub unsafe fn update(&mut self, hwnd: HWND, x: i32, y: i32, w: i32, h: i32, bgra: &[u8], constant_alpha: u8) -> bool {
        if w <= 0 || h <= 0 || bgra.len() < (w as usize) * (h as usize) * 4 {
            return false;
        }
        if self.hdc.is_null() || self.w != w || self.h != h {
            self.release();
            let hdc_screen = GetDC(null_mut());
            self.hdc = CreateCompatibleDC(hdc_screen);
            let mut bmi: BITMAPINFO = zeroed();
            bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;
            let mut bits: *mut c_void = null_mut();
            self.hbmp = CreateDIBSection(hdc_screen, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            ReleaseDC(null_mut(), hdc_screen);
            if self.hbmp.is_null() || self.hdc.is_null() || bits.is_null() {
                self.release();
                return false;
            }
            self.bits = bits;
            self.old = SelectObject(self.hdc, self.hbmp);
            self.w = w;
            self.h = h;
        }
        std::ptr::copy_nonoverlapping(bgra.as_ptr(), self.bits as *mut u8, (w as usize) * (h as usize) * 4);
        let hdc_screen = GetDC(null_mut());
        let pt_dst = POINT { x, y };
        let sz = SIZE { cx: w, cy: h };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: constant_alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let ok = UpdateLayeredWindow(hwnd, hdc_screen, &pt_dst, &sz, self.hdc, &pt_src, 0, &blend, ULW_ALPHA) != 0;
        ReleaseDC(null_mut(), hdc_screen);
        ok
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        unsafe { self.release() };
    }
}

/// 更新分层窗口内容但不移动窗口（Size/pos 用原窗口位置）
pub unsafe fn update_layered_at(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, bgra: &[u8], constant_alpha: u8) -> bool {
    update_layered(hwnd, x, y, w, h, bgra, constant_alpha)
}

/// GDI 位图绘制到 HDC（Editor 画布）
pub unsafe fn blit_bgra(hdc: HDC, dx: i32, dy: i32, dw: i32, dh: i32, bgra: &[u8], w: i32, h: i32, sx: i32, sy: i32, sw: i32, sh: i32) {
    let mut bmi: BITMAPINFO = zeroed();
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    SetStretchBltMode(hdc, HALFTONE);
    SetBrushOrgEx(hdc, 0, 0, null_mut());
    StretchDIBits(hdc, dx, dy, dw, dh, sx, sy, sw, sh, bgra.as_ptr() as *const c_void, &bmi, DIB_RGB_COLORS, SRCCOPY);
}

pub struct GdiFont(pub HFONT);
impl Drop for GdiFont {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_null() {
                DeleteObject(self.0);
            }
        }
    }
}

pub fn create_font(name: &str, px: i32, bold: bool) -> GdiFont {
    let wname = wide(name);
    unsafe {
        GdiFont(CreateFontW(
            -px,
            0,
            0,
            0,
            if bold { FW_SEMIBOLD } else { FW_NORMAL } as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            wname.as_ptr(),
        ))
    }
}

/// 用 GDI 在 hdc 上绘制单行文字，返回文字宽度
pub unsafe fn gdi_text(hdc: HDC, x: i32, y: i32, text: &str, font: &GdiFont, rgb: [u8; 3]) -> i32 {
    let wt = wide(text);
    let old = SelectObject(hdc, font.0 as HGDIOBJ);
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, (rgb[0] as u32) | ((rgb[1] as u32) << 8) | ((rgb[2] as u32) << 16));
    let mut sz = SIZE { cx: 0, cy: 0 };
    GetTextExtentPoint32W(hdc, wt.as_ptr(), (wt.len() - 1) as i32, &mut sz);
    TextOutW(hdc, x, y, wt.as_ptr(), (wt.len() - 1) as i32);
    SelectObject(hdc, old);
    sz.cx
}

pub unsafe fn gdi_text_width(hdc: HDC, text: &str, font: &GdiFont) -> i32 {
    let wt = wide(text);
    let old = SelectObject(hdc, font.0 as HGDIOBJ);
    let mut sz = SIZE { cx: 0, cy: 0 };
    GetTextExtentPoint32W(hdc, wt.as_ptr(), (wt.len() - 1) as i32, &mut sz);
    SelectObject(hdc, old);
    sz.cx
}

/// 屏幕取色（返回 RGB）
pub fn pixel_at(x: i32, y: i32) -> [u8; 3] {
    unsafe {
        let hdc = GetDC(null_mut());
        let c = GetPixel(hdc, x, y);
        ReleaseDC(null_mut(), hdc);
        if c == CLR_INVALID {
            [0, 0, 0]
        } else {
            [(c & 0xff) as u8, ((c >> 8) & 0xff) as u8, ((c >> 16) & 0xff) as u8]
        }
    }
}

// ---------------- 剪贴板 ----------------
pub fn clipboard_set_image(img: &RgbaImage) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    let data = arboard::ImageData {
        width: img.width() as usize,
        height: img.height() as usize,
        bytes: std::borrow::Cow::Borrowed(img.as_raw()),
    };
    cb.set_image(data).map_err(|e| e.to_string())
}

pub fn clipboard_get_image() -> Option<RgbaImage> {
    let mut cb = arboard::Clipboard::new().ok()?;
    let d = cb.get_image().ok()?;
    RgbaImage::from_raw(d.width as u32, d.height as u32, d.bytes.into_owned())
}

pub fn clipboard_set_text(s: &str) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_text(s.to_string()).map_err(|e| e.to_string())
}

pub fn clipboard_get_text() -> Option<String> {
    let mut cb = arboard::Clipboard::new().ok()?;
    cb.get_text().ok()
}

// ---------------- 键盘 ----------------
pub fn vk_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

pub fn shift_down() -> bool {
    vk_down(VK_SHIFT as i32)
}
pub fn ctrl_down() -> bool {
    vk_down(VK_CONTROL as i32)
}
pub fn alt_down() -> bool {
    vk_down(VK_MENU as i32)
}

// ---------------- 时间 ----------------
#[derive(Clone, Copy, Debug)]
pub struct Timestamp {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub weekday: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub ms: u16,
    pub unix_secs: i64,
    pub unix_millis: i64,
}

pub fn now_timestamp() -> Timestamp {
    unsafe {
        let mut st: SYSTEMTIME = zeroed();
        GetLocalTime(&mut st);
        let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        Timestamp {
            year: st.wYear,
            month: st.wMonth,
            day: st.wDay,
            weekday: st.wDayOfWeek,
            hour: st.wHour,
            minute: st.wMinute,
            second: st.wSecond,
            ms: st.wMilliseconds,
            unix_secs: d.as_secs() as i64,
            unix_millis: d.as_millis() as i64,
        }
    }
}

// ---------------- 消息框 ----------------
pub fn message_box(title: &str, text: &str, flags: u32) -> i32 {
    unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide(title).as_ptr(), flags) }
}

pub fn system_metrics_cx_screen() -> i32 {
    unsafe { GetSystemMetrics(SM_CXSCREEN) }
}

#[allow(dead_code)]
pub fn screen_info() -> String {
    unsafe {
        let mut si: SYSTEM_INFO = zeroed();
        GetSystemInfo(&mut si);
        format!("屏幕: {}x{}, 虚拟屏 {}x{}", GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN))
    }
}



/// 读取 Windows 个性化主题色（DWM AccentColor：0xAABBGGRR），用于给界面加一点点系统色调（类似 Mica 的自适应染色）
pub fn accent_color() -> Option<[u8; 3]> {
    unsafe {
        use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
        let sub = wide("Software\\Microsoft\\Windows\\DWM");
        let val = wide("AccentColor");
        let mut v: u32 = 0;
        let mut sz: u32 = 4;
        let rc = RegGetValueW(HKEY_CURRENT_USER, sub.as_ptr(), val.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut v as *mut u32 as *mut core::ffi::c_void, &mut sz);
        if rc == 0 {
            Some([(v & 0xff) as u8, ((v >> 8) & 0xff) as u8, ((v >> 16) & 0xff) as u8])
        } else {
            None
        }
    }
}