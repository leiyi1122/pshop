//! 全屏选区浮层：框选 / 窗口识别 / 放大镜 / 十字准星 / 尺寸提示 / 上次选区 / 取色 / 标尺
use crate::config::Settings;
use crate::imgutil::{self, Pt};
use crate::text;
use crate::win::{self, Timestamp};
use image::RgbaImage;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CLASS_OVERLAY: &str = "PShopOverlay";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum OverlayKind {
    Region,
    Window,
    ColorPicker,
    Ruler,
    Scroll,
}

pub struct Selection {
    pub image: RgbaImage,
    pub screen_x: i32,
    pub screen_y: i32,
    pub ts: Timestamp,
    /// 整个显示器的原始截图（就地编辑器需要；非编辑模式为 None）
    pub full: Option<RgbaImage>,
    /// 选区在显示器内的局部坐标 [x, y, w, h]（就地编辑器用）
    pub local: Option<[i32; 4]>,
    /// 显示器左上角屏幕坐标
    pub mx: i32,
    pub my: i32,
}

pub enum OverlayResult {
    Selected(Selection),
    Color([u8; 3]),
    Scroll(RECT),
    Cancel,
}

pub struct Overlay {
    pub hwnd: HWND,
    pub kind: OverlayKind,
    pub mx: i32,
    pub my: i32,
    pub mw: i32,
    pub mh: i32,
    pub base: RgbaImage,
    pub base_bgra: Vec<u8>,
    pub dim: RgbaImage,
    pub work: RgbaImage,
    pub cursor: (i32, i32),
    pub dragging: bool,
    pub start: (i32, i32),
    pub cur: (i32, i32),
    pub hover: Option<RECT>,
    pub last_region: Option<RECT>, // 屏幕坐标
    pub ts: Timestamp,
    pub zoom: f32,
    pub color: Option<[u8; 3]>,
    pub last_hover_pt: (i32, i32),
    pub last_redraw_ok: bool,
    // 性能相关：常驻分层表面、复用 BGRA 缓冲、节流窗口探测、缓存顶部提示条
    surface: win::LayeredSurface,
    bgra_buf: Vec<u8>,
    hint_patch: Option<RgbaImage>,
    hint_patch_h: i32,
    hover_check: Instant,
    hover_check_pos: (i32, i32),
    last_move: (i32, i32),
    /// 选区确认后是否交给就地编辑器（需要整屏底图）
    want_full: bool,
}

fn to_screen(ov: &Overlay, x: i32, y: i32) -> (i32, i32) {
    (ov.mx + x, ov.my + y)
}
fn to_local(ov: &Overlay, x: i32, y: i32) -> (i32, i32) {
    (x - ov.mx, y - ov.my)
}

fn norm_rect(x0: i32, y0: i32, x1: i32, y1: i32) -> RECT {
    RECT { left: x0.min(x1), top: y0.min(y1), right: x0.max(x1), bottom: y0.max(y1) }
}

/// 当前光标下最上层的可见顶层窗口（排除本进程窗口）
pub fn window_at_point(px: i32, py: i32, exclude_hwnd: HWND) -> Option<(HWND, RECT)> {
    unsafe {
        let mut pid: u32 = 0;
        let cur_pid = windows_sys::Win32::System::Threading::GetCurrentProcessId();
        let mut h = GetTopWindow(null_mut());
        let mut guard = 0;
        while !h.is_null() && guard < 2000 {
            guard += 1;
            let next = GetWindow(h, GW_HWNDNEXT);
            if h == exclude_hwnd {
                h = next;
                continue;
            }
            if IsWindowVisible(h) == 0 || IsIconic(h) != 0 {
                h = next;
                continue;
            }
            let mut cloaked: u32 = 0;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, &mut cloaked as *mut u32 as *mut c_void, 4);
            if cloaked != 0 {
                h = next;
                continue;
            }
            windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(h, &mut pid);
            if pid == cur_pid {
                h = next;
                continue;
            }
            let mut r: RECT = std::mem::zeroed();
            let ok = DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut r as *mut RECT as *mut c_void, std::mem::size_of::<RECT>() as u32);
            if ok != 0 {
                if GetWindowRect(h, &mut r) == 0 {
                    h = next;
                    continue;
                }
            }
            if r.right - r.left < 12 || r.bottom - r.top < 12 {
                h = next;
                continue;
            }
            if px >= r.left && px < r.right && py >= r.top && py < r.bottom {
                // 跳过桌面/任务栏等外壳窗口（除非没有别的）
                let mut cls = [0u16; 64];
                GetClassNameW(h, cls.as_mut_ptr(), 64);
                let s = String::from_utf16_lossy(&cls[..cls.iter().position(|&c| c == 0).unwrap_or(0)]);
                if matches!(s.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow" | "MultitaskingViewFrame") {
                    h = next;
                    continue;
                }
                return Some((h, r));
            }
            h = next;
        }
        None
    }
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::app::guard_proc("overlay", move || unsafe { overlay_proc_inner(hwnd, msg, wp, lp) })
}

unsafe extern "system" fn overlay_proc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEMOVE => {
                let _ = (wp, lp);
                crate::app::with_app(|a| {
                    if let Some(ov) = a.overlay.as_mut() {
                        let (px, py) = win::cursor_pos();
                        ov.on_mouse_move(px, py);
                    }
                });
                0
            }
            WM_LBUTTONDOWN => {
                crate::app::with_app(|a| {
                    if let Some(ov) = a.overlay.as_mut() {
                        let (px, py) = win::cursor_pos();
                        ov.on_mouse_down(px, py);
                    }
                });
                0
            }
            WM_LBUTTONUP => {
                let res = crate::app::with_app(|a| a.overlay.as_mut().and_then(|ov| ov.on_mouse_up()));
                if let Some(r) = res {
                    if let OverlayResult::Selected(ref s) = r {
                        crate::app::remember_region(s.screen_x, s.screen_y, s.image.width() as i32, s.image.height() as i32);
                    }
                    crate::app::complete_overlay(r);
                }
                0
            }
            WM_RBUTTONDOWN => {
                crate::app::complete_overlay(OverlayResult::Cancel);
                0
            }
            WM_KEYDOWN => {
                let vk = wp as i32;
                let res = crate::app::with_app(|a| a.overlay.as_mut().and_then(|ov| ov.on_key(vk)));
                if let Some(r) = res {
                    if let OverlayResult::Selected(ref s) = r {
                        crate::app::remember_region(s.screen_x, s.screen_y, s.image.width() as i32, s.image.height() as i32);
                    }
                    crate::app::complete_overlay(r);
                }
                0
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp >> 16) & 0xffff) as i16 as i32;
                crate::app::with_app(|a| {
                    if let Some(ov) = a.overlay.as_mut() {
                        if win::ctrl_down() {
                            ov.zoom = (ov.zoom * if delta > 0 { 1.25 } else { 0.8 }).clamp(2.0, 24.0);
                            ov.redraw();
                        }
                    }
                });
                0
            }
            WM_SETCURSOR => {
                let kind = crate::app::with_app(|a| a.overlay.as_ref().map(|o| o.kind));
                match kind {
                    Some(OverlayKind::Window) => {
                        let h = win::cursor_hand();
                        win::set_cursor(h);
                        1
                    }
                    Some(OverlayKind::Ruler) => {
                        win::set_cursor(win::cursor_cross());
                        1
                    }
                    _ => {
                        win::set_cursor(win::cursor_cross());
                        1
                    }
                }
            }
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                BeginPaint(hwnd, &mut ps);
                EndPaint(hwnd, &ps);
                0
            }
            WM_ERASEBKGND => 1,
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub fn register() {
    unsafe {
        win::register_class(CLASS_OVERLAY, overlay_proc, null_mut());
    }
}

impl Overlay {
    pub fn open(kind: OverlayKind, monitor: win::MonitorInfo, settings: &Settings) -> Option<Overlay> {
        let (cx, cy) = win::cursor_pos();
        let mw = monitor.rect.right - monitor.rect.left;
        let mh = monitor.rect.bottom - monitor.rect.top;
        let base = win::capture_rect(monitor.rect.left, monitor.rect.top, mw, mh)?;
        let ts = win::now_timestamp();
        // 预计算压暗图与 BGRA
        let mut dim = base.clone();
        for px in dim.as_mut().chunks_exact_mut(4) {
            px[0] = (px[0] as f32 * 0.52) as u8;
            px[1] = (px[1] as f32 * 0.52) as u8;
            px[2] = (px[2] as f32 * 0.52) as u8;
            px[3] = 255;
        }
        let work = dim.clone();
        let base_bgra = imgutil::to_bgra(&base);
        let hwnd = unsafe { win::create_layered_window(CLASS_OVERLAY, "PShop 选区", monitor.rect.left, monitor.rect.top, mw, mh, 0) };
        if hwnd.is_null() {
            return None;
        }
        let last_region = settings.last_region.map(|r| RECT { left: r[0], top: r[1], right: r[0] + r[2], bottom: r[1] + r[3] });
        let mut ov = Overlay {
            hwnd,
            kind,
            mx: monitor.rect.left,
            my: monitor.rect.top,
            mw,
            mh,
            base,
            base_bgra,
            dim,
            work,
            cursor: (cx, cy),
            dragging: false,
            start: (cx, cy),
            cur: (cx, cy),
            hover: None,
            last_region,
            ts,
            zoom: settings.magnifier_zoom.clamp(2.0, 24.0),
            color: None,
            last_hover_pt: (i32::MIN, i32::MIN),
            last_redraw_ok: false,
            surface: win::LayeredSurface::new(),
            bgra_buf: vec![0u8; (mw as usize) * (mh as usize) * 4],
            hint_patch: None,
            hint_patch_h: 0,
            hover_check: Instant::now() - Duration::from_secs(1),
            hover_check_pos: (i32::MIN, i32::MIN),
            last_move: (i32::MIN, i32::MIN),
            want_full: kind == OverlayKind::Region && settings.after_capture == crate::config::AfterCapture::Editor,
        };
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            SetFocus(hwnd);
        }
        ov.on_mouse_move(cx, cy);
        Some(ov)
    }

    fn local_pos(&self, sx: i32, sy: i32) -> (i32, i32) {
        ((sx - self.mx).clamp(0, self.mw - 1), (sy - self.my).clamp(0, self.mh - 1))
    }

    /// 当前选区（本地坐标）
    fn selection_local(&self) -> RECT {
        if self.dragging {
            let (sx, sy) = self.local_pos(self.start.0, self.start.1);
            let (cx, cy) = self.local_pos(self.cur.0, self.cur.1);
            norm_rect(sx, sy, cx, cy)
        } else {
            RECT { left: 0, top: 0, right: 0, bottom: 0 }
        }
    }

    pub fn on_mouse_move(&mut self, px: i32, py: i32) {
        // 同一坐标重复消息直接忽略
        if self.last_move == (px, py) && (self.dragging || self.kind != OverlayKind::Window) {
            return;
        }
        self.last_move = (px, py);
        self.cursor = (px, py);
        self.cur = (px, py);
        if self.dragging {
            self.redraw();
            return;
        }
        if self.kind == OverlayKind::Window || self.kind == OverlayKind::Region {
            // 节流：窗口探测需要枚举顶层窗口 + DWM 查询，每帧都做会明显拖慢鼠标跟手
            let now = Instant::now();
            let moved = (px - self.hover_check_pos.0).abs().max((py - self.hover_check_pos.1).abs());
            if moved >= 6 || now.duration_since(self.hover_check) >= Duration::from_millis(70) {
                self.hover_check = now;
                self.hover_check_pos = (px, py);
                let hit = window_at_point(px, py, self.hwnd).map(|(_, r)| r);
                // 限制在显示器内
                let clipped = hit.map(|r| RECT {
                    left: r.left.max(self.mx),
                    top: r.top.max(self.my),
                    right: r.right.min(self.mx + self.mw),
                    bottom: r.bottom.min(self.my + self.mh),
                });
                self.hover = clipped;
            }
        }
        self.redraw();
    }

    pub fn on_mouse_down(&mut self, px: i32, py: i32) {
        crate::app::dbg_log(&format!("ov down {} {}", px, py));
        // 单击选窗口需要精确的悬停窗口；移动过程做了节流，这里按下时再刷新一次
        if self.kind == OverlayKind::Region || self.kind == OverlayKind::Window {
            self.hover = window_at_point(px, py, self.hwnd).map(|(_, r)| RECT {
                left: r.left.max(self.mx),
                top: r.top.max(self.my),
                right: r.right.min(self.mx + self.mw),
                bottom: r.bottom.min(self.my + self.mh),
            });
            self.hover_check = Instant::now();
            self.hover_check_pos = (px, py);
        }
        self.start = (px, py);
        self.cur = (px, py);
        self.cursor = (px, py);
        self.dragging = true;
        unsafe {
            SetCapture(self.hwnd);
        }
        self.redraw();
    }

    pub fn on_mouse_up(&mut self) -> Option<OverlayResult> {
        if !self.dragging {
            return None;
        }
        let (px, py) = win::cursor_pos();
        self.cur = (px, py);
        let r = {
            let (sx, sy) = self.local_pos(self.start.0, self.start.1);
            let (cx, cy) = self.local_pos(self.cur.0, self.cur.1);
            norm_rect(sx, sy, cx, cy)
        };
        self.dragging = false;
        unsafe {
            ReleaseCapture();
        }
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        crate::app::dbg_log(&format!("ov up {} {} start={:?} r={}x{} kind={:?} hover={:?}", px, py, self.start, w, h, self.kind, self.hover.map(|h| (h.left, h.top, h.right, h.bottom))));
        match self.kind {
            OverlayKind::Region | OverlayKind::Scroll | OverlayKind::Window => {
                if w >= 8 && h >= 8 {
                    let (sx, sy) = to_screen(self, r.left, r.top);
                    if self.kind == OverlayKind::Scroll {
                        return Some(OverlayResult::Scroll(RECT { left: sx, top: sy, right: sx + w, bottom: sy + h }));
                    }
                    return Some(self.finish_selection(RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }));
                }
                // 单击：取悬停窗口
                if let Some(hw) = self.hover {
                    let r = RECT {
                        left: (hw.left - self.mx).max(0),
                        top: (hw.top - self.my).max(0),
                        right: (hw.right - self.mx).min(self.mw),
                        bottom: (hw.bottom - self.my).min(self.mh),
                    };
                    if r.right - r.left >= 8 && r.bottom - r.top >= 8 {
                        return Some(self.finish_selection(r));
                    }
                }
                self.redraw();
                None
            }
            OverlayKind::ColorPicker => {
                let (lx, ly) = self.local_pos(px, py);
                let p = self.base.get_pixel(lx as u32, ly as u32);
                let rgb = [p[0], p[1], p[2]];
                self.color = Some(rgb);
                Some(OverlayResult::Color(rgb))
            }
            OverlayKind::Ruler => {
                // 结束测量浮层
                Some(OverlayResult::Cancel)
            }
        }
    }

    fn finish_selection(&mut self, r_local: RECT) -> OverlayResult {
        let w = (r_local.right - r_local.left).max(1);
        let h = (r_local.bottom - r_local.top).max(1);
        let (sx, sy) = to_screen(self, r_local.left, r_local.top);
        let img = imgutil::crop_clamped(&self.base, r_local.left, r_local.top, w, h).unwrap_or_else(|| self.base.clone());
        // 交给就地编辑器时直接把整屏底图“搬走”（避免 16MB 克隆），浮层随即销毁
        let (full, local) = if self.want_full {
            (Some(std::mem::take(&mut self.base)), Some([r_local.left, r_local.top, w, h]))
        } else {
            (None, None)
        };
        OverlayResult::Selected(Selection { image: img, screen_x: sx, screen_y: sy, ts: self.ts, full, local, mx: self.mx, my: self.my })
    }

    pub fn on_key(&mut self, vk: i32) -> Option<OverlayResult> {
        unsafe {
            if vk == VK_ESCAPE as i32 {
                return Some(OverlayResult::Cancel);
            }
            // 应用内快捷键：截图选区过程中按 L / F5 直接切到长截图
            if (vk == 0x4C || vk == VK_F5 as i32) && self.kind == OverlayKind::Region {
                if self.dragging {
                    let sel = self.selection_local();
                    let w = sel.right - sel.left;
                    let h = sel.bottom - sel.top;
                    if w >= 8 && h >= 8 {
                        let (sx, sy) = to_screen(self, sel.left, sel.top);
                        self.dragging = false;
                        ReleaseCapture();
                        return Some(OverlayResult::Scroll(RECT { left: sx, top: sy, right: sx + w, bottom: sy + h }));
                    }
                }
                self.kind = OverlayKind::Scroll;
                self.dragging = false;
                self.hover = None;
                self.hint_patch = None;
                self.redraw();
                return None;
            }
            if (vk == VK_RETURN as i32 || vk == VK_SPACE as i32) && self.kind == OverlayKind::Region {
                // 复用上次选区
                if let Some(lr) = self.last_region {
                    let r = RECT {
                        left: (lr.left - self.mx).max(0),
                        top: (lr.top - self.my).max(0),
                        right: (lr.right - self.mx).min(self.mw),
                        bottom: (lr.bottom - self.my).min(self.mh),
                    };
                    if r.right - r.left >= 4 && r.bottom - r.top >= 4 {
                        return Some(self.finish_selection(r));
                    }
                }
            }
            if vk == VK_F1 as i32 || vk == VK_A as i32 {
                if self.kind == OverlayKind::Region {
                    // 全屏当前显示器
                    let r = RECT { left: 0, top: 0, right: self.mw, bottom: self.mh };
                    return Some(self.finish_selection(r));
                }
            }
        }
        None
    }

    /// 重新合成工作图并推送到分层窗口
    pub fn redraw(&mut self) {
        let t_start = Instant::now();
        let (mw, mh) = (self.mw, self.mh);
        // 1) 背景：压暗
        if self.work.len() == self.dim.len() {
            self.work.copy_from_slice(&self.dim);
        } else {
            self.work = self.dim.clone();
        }
        let sel = self.selection_local();
        let mut hover_local: Option<RECT> = None;

        match self.kind {
            OverlayKind::Region | OverlayKind::Window | OverlayKind::Scroll => {
                if self.dragging && sel.right - sel.left > 0 && sel.bottom - sel.top > 0 {
                    // 选区恢复原亮度
                    copy_region(&mut self.work, &self.base, sel);
                } else if !self.dragging {
                    if let Some(h) = self.hover {
                        let hr = RECT { left: h.left - self.mx, top: h.top - self.my, right: h.right - self.mx, bottom: h.bottom - self.my };
                        let hr = RECT { left: hr.left.max(0), top: hr.top.max(0), right: hr.right.min(mw), bottom: hr.bottom.min(mh) };
                        if hr.right > hr.left && hr.bottom > hr.top {
                            hover_local = Some(hr);
                        }
                    }
                    if let Some(hr) = hover_local {
                        // 高亮窗口直接恢复原始亮度（与窗口模式一致）：比整窗半透明铺色快一个数量级，也更通透
                        if self.kind == OverlayKind::Window || self.kind == OverlayKind::Region {
                            copy_region(&mut self.work, &self.base, hr);
                        }
                    }
                }
            }
            _ => {}
        }

        // 2) 叠加图形
        let accent = crate::ui::ACCENT_CYAN;
        match self.kind {
            OverlayKind::Region | OverlayKind::Scroll | OverlayKind::Window => {
                if self.dragging {
                    draw_sel_frame(&mut self.work, sel, accent);
                    // 尺寸徽章：优先放选区上方，贴边则放内侧
                    let label = format!("{} × {}", sel.right - sel.left, sel.bottom - sel.top);
                    let (tw, th) = crate::ui::text_size(&label, "微软雅黑", 16.0);
                    let bw = tw + 10.0 + 14.0 + 8.0;
                    let tip_x = (sel.left).clamp(6, (mw - bw as i32 - 6).max(6));
                    let tip_y = if sel.top > (th as i32 + 22) { sel.top - (th as i32 + 18) } else { (sel.top + 10).min(mh - 44) };
                    crate::ui::draw_pill_label(&mut self.work, tip_x, tip_y, &label, 16.0, Some(accent), crate::ui::TEXT);
                } else {
                    if let Some(hr) = hover_local {
                        draw_hover_frame(&mut self.work, hr, accent);
                        let label = format!("{} × {}", hr.right - hr.left, hr.bottom - hr.top);
                        let (tw, th) = crate::ui::text_size(&label, "微软雅黑", 16.0);
                        let bw = tw + 10.0 + 14.0 + 8.0;
                        let tip_x = hr.left.clamp(6, (mw - bw as i32 - 6).max(6));
                        let tip_y = if hr.top > (th as i32 + 22) { hr.top - (th as i32 + 18) } else { (hr.top + 10).min(mh - 44) };
                        crate::ui::draw_pill_label(&mut self.work, tip_x, tip_y, &label, 16.0, Some(accent), crate::ui::TEXT);
                    }
                    // 上次选区提示（未拖动且存在）：细虚线 + 半透明，和本次选区的粗实线框明显区分
                    if let Some(lr) = self.last_region {
                        let r = RECT { left: (lr.left - self.mx).max(0), top: (lr.top - self.my).max(0), right: (lr.right - self.mx).min(mw), bottom: (lr.bottom - self.my).min(mh) };
                        if r.right - r.left > 8 && r.bottom - r.top > 8 {
                            let amber = [250, 204, 21];
                            dashed_rect(&mut self.work, r, amber, 1.2, 0.58);
                            crate::ui::draw_pill_label(&mut self.work, r.left.max(6), (r.top - 36).max(6), "上次选区 · Enter 复用", 13.5, Some(amber), [120, 53, 15]);
                        }
                    }
                    // 十字准星
                    let (lx, ly) = self.local_pos(self.cursor.0, self.cursor.1);
                    draw_crosshair(&mut self.work, lx, ly, self.mw, self.mh);
                }
            }
            OverlayKind::ColorPicker => {
                let (lx, ly) = self.local_pos(self.cursor.0, self.cursor.1);
                draw_crosshair(&mut self.work, lx, ly, self.mw, self.mh);
            }
            OverlayKind::Ruler => {
                if self.dragging {
                    let (sx, sy) = self.local_pos(self.start.0, self.start.1);
                    let (cx, cy) = self.local_pos(self.cur.0, self.cur.1);
                    let amber = [250, 204, 21];
                    let p0 = Pt::new(sx as f32, sy as f32);
                    let p1 = Pt::new(cx as f32, cy as f32);
                    imgutil::line(&mut self.work, Pt::new(p0.x + 1.0, p0.y + 2.0), Pt::new(p1.x + 1.0, p1.y + 2.0), [0, 0, 0], 5.0, 0.25);
                    imgutil::line(&mut self.work, p0, p1, [10, 12, 20], 4.4, 0.85);
                    imgutil::line(&mut self.work, p0, p1, amber, 2.2, 1.0);
                    for p in [p0, p1] {
                        imgutil::dot(&mut self.work, p, 5.5, [255, 255, 255], 0.95);
                        imgutil::dot(&mut self.work, p, 3.2, amber, 1.0);
                    }
                    let dx = (cx - sx).abs();
                    let dy = (cy - sy).abs();
                    let dist = ((dx * dx + dy * dy) as f32).sqrt();
                    let label = format!("{} × {}  |  {:.0} px", dx, dy, dist);
                    let tx = ((sx + cx) / 2 + 16).clamp(6, mw - 240);
                    let ty = ((sy + cy) / 2 + 16).clamp(6, mh - 44);
                    crate::ui::draw_pill_label(&mut self.work, tx, ty, &label, 15.0, Some(amber), crate::ui::TEXT);
                }
            }
        }

        // 3) 放大镜 + 信息（选区/取色/标尺时）
        if matches!(self.kind, OverlayKind::Region | OverlayKind::Window | OverlayKind::ColorPicker | OverlayKind::Ruler) {
            self.draw_magnifier();
        }

        // 4) 顶部操作提示（首帧渲染到缓存条带，之后整行 memcpy 覆盖，避免每帧重排文字/阴影）
        self.apply_hint_patch();
        let t_push = Instant::now();
        // 5) 推送到分层窗口（复用 BGRA 缓冲与常驻 DIB 表面）
        imgutil::to_bgra_into(&self.work, &mut self.bgra_buf);
        self.last_redraw_ok = unsafe { self.surface.update(self.hwnd, self.mx, self.my, self.mw, self.mh, &self.bgra_buf, 255) };
        self.last_hover_pt = self.cursor;
        if std::env::var_os("PSHOP_PROFILE").is_some() {
            let total = t_push.duration_since(t_start);
            let push = Instant::now().duration_since(t_push);
            crate::app::dbg_log(&format!("redraw composite={:.2}ms push={:.2}ms", total.as_secs_f64() * 1000.0, push.as_secs_f64() * 1000.0));
        }
    }

    fn apply_hint_patch(&mut self) {
        let hint = match self.kind {
            OverlayKind::Region => "拖拽框选 · 单击选窗口 · L/F5 长截图 · Enter 复用选区 · F1 全屏 · Ctrl+滚轮 放大倍率 · Esc 取消",
            OverlayKind::Window => "移动鼠标高亮窗口 · 单击截取 · Esc 取消",
            OverlayKind::ColorPicker => "单击复制颜色值（HEX / RGB） · Esc 取消",
            OverlayKind::Ruler => "按住拖拽测量像素距离 · Esc 退出",
            OverlayKind::Scroll => "拖拽选择长截图区域 · 松手开始滚动拼接 · Esc 取消",
        };
        if self.hint_patch.as_ref().map_or(true, |p| p.width() as i32 != self.mw) {
            self.hint_patch = None;
        }
        if self.hint_patch.is_none() {
            let h = 56.min(self.mh);
            if let Some(mut patch) = imgutil::crop_clamped(&self.dim, 0, 0, self.mw, h) {
                draw_hint(&mut patch, hint, self.mw as u32);
                self.hint_patch = Some(patch);
                self.hint_patch_h = h;
            }
        }
        if let Some(p) = &self.hint_patch {
            let row_bytes = self.mw as usize * 4;
            let hh = self.hint_patch_h as usize;
            let dst = self.work.as_mut();
            let src = p.as_raw();
            let total = row_bytes * hh;
            if dst.len() >= total && src.len() >= total {
                dst[..total].copy_from_slice(&src[..total]);
            }
        }
    }

    fn draw_magnifier(&mut self) {
        // 现代玻璃放大镜卡片：像素放大 + 中心取色点 + 下方信息胶囊
        let (cw, ch) = (150i32, 104i32);
        let (gx, gy) = self.local_pos(self.cursor.0, self.cursor.1);
        let mx_local = self.cursor.0 - self.mx;
        let my_local = self.cursor.1 - self.my;
        let card_w = cw;
        let card_h = ch + 50;
        let mut bx = mx_local + 26;
        let mut by = my_local + 26;
        if bx + card_w + 12 > self.mw {
            bx = mx_local - card_w - 26;
        }
        if by + card_h + 12 > self.mh {
            by = my_local - card_h - 26;
        }
        bx = bx.clamp(6, (self.mw - card_w - 6).max(6));
        by = by.clamp(6, (self.mh - card_h - 6).max(6));
        let accent = crate::ui::ACCENT_CYAN;
        // 投影 + 面板
        imgutil::shadow_round(&mut self.work, bx as f32, by as f32, cw as f32, card_h as f32, 12.0, 5.0, 4.0, 0.24);
        imgutil::fill_round_rect(&mut self.work, bx as f32, by as f32, cw as f32, card_h as f32, 12.0, [255, 255, 255], 0.96);
        // 像素放大区
        let z = self.zoom.max(1.0);
        let src_w = (cw as f32 / z).max(1.0);
        let src_h = (ch as f32 / z).max(1.0);
        let src_x0 = gx as f32 + 0.5 - src_w / 2.0;
        let src_y0 = gy as f32 + 0.5 - src_h / 2.0;
        let (bw, bh) = (self.base.width() as i32, self.base.height() as i32);
        for dy in 0..ch {
            let sy = src_y0 + (dy as f32 + 0.5) / z;
            let iy = sy.floor() as i32;
            for dx in 0..cw {
                let sx = src_x0 + (dx as f32 + 0.5) / z;
                let ix = sx.floor() as i32;
                let (r, g, b) = if ix >= 0 && iy >= 0 && ix < bw && iy < bh {
                    let p = self.base.get_pixel(ix as u32, iy as u32);
                    (p[0], p[1], p[2])
                } else {
                    (0, 0, 0)
                };
                let px = self.work.get_pixel_mut((bx + dx) as u32, (by + dy) as u32);
                let grid = if z >= 6.0 && ((sx.fract() < 1.0 / z) || (sy.fract() < 1.0 / z)) { 0.78 } else { 1.0 };
                px[0] = (r as f32 * grid) as u8;
                px[1] = (g as f32 * grid) as u8;
                px[2] = (b as f32 * grid) as u8;
                px[3] = 255;
            }
        }
        // 中心取色点
        let ccx = bx + cw / 2;
        let ccy = by + ch / 2;
        imgutil::stroke_round_circle(&mut self.work, ccx as f32 + 0.5, ccy as f32 + 0.5, 6.0, [10, 12, 20], 2.6, 0.8);
        imgutil::stroke_round_circle(&mut self.work, ccx as f32 + 0.5, ccy as f32 + 0.5, 6.0, [255, 255, 255], 1.4, 1.0);
        // 卡片边框（覆盖放大区四周，避免破坏圆角）
        imgutil::stroke_round_rect(&mut self.work, bx as f32, by as f32, cw as f32, card_h as f32, 12.0, crate::ui::INK, 2.6, 0.18);
        imgutil::stroke_round_rect(&mut self.work, bx as f32, by as f32, cw as f32, card_h as f32, 12.0, accent, 1.6, 0.95);
        // 信息
        let rgb = if gx >= 0 && gy >= 0 && gx < bw && gy < bh {
            let p = self.base.get_pixel(gx as u32, gy as u32);
            [p[0], p[1], p[2]]
        } else {
            [0, 0, 0]
        };
        let hex = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
        let pos = format!("{},{}  ·  {}x", self.cursor.0, self.cursor.1, z.round() as i32);
        let ly = by + ch + 4;
        // 色块
        imgutil::fill_round_rect(&mut self.work, (bx + 8) as f32, (ly + 5) as f32, 32.0, 32.0, 7.0, rgb, 1.0);
        imgutil::stroke_round_rect(&mut self.work, (bx + 8) as f32, (ly + 5) as f32, 32.0, 32.0, 7.0, crate::ui::INK, 1.2, 0.32);
        crate::ui::draw_text_l(&mut self.work, bx + 48, (ly + 12) as f32, &hex, "Consolas", 14.0, crate::ui::TEXT, 1.0);
        crate::ui::draw_text_l(&mut self.work, bx + 48, (ly + 30) as f32, &pos, "Consolas", 12.0, crate::ui::TEXT_DIM, 1.0);
    }
}

/// 选区边框：粗线条（3px 强调色 + 1px 深色衬边），线体完全位于选区外侧，不遮画面
fn thick_frame(img: &mut RgbaImage, r: RECT, accent: [u8; 3], t: f32) {
    let (x0, y0, x1, y1) = (r.left as f32, r.top as f32, r.right as f32, r.bottom as f32);
    let (w, h) = ((x1 - x0).max(0.0), (y1 - y0).max(0.0));
    let d = 1.0;
    // 外侧 1px 深色衬边（亮背景上也看得清）
    for (x, y, ww, hh) in [
        (x0 - t - d, y0 - t - d, w + 2.0 * (t + d), d),
        (x0 - t - d, y1 + t, w + 2.0 * (t + d), d),
        (x0 - t - d, y0 - t, d, h + 2.0 * t),
        (x1 + t, y0 - t, d, h + 2.0 * t),
    ] {
        imgutil::fill_rect(img, x, y, ww, hh, [6, 8, 14], 0.55);
    }
    // 粗线
    for (x, y, ww, hh) in [
        (x0 - t, y0 - t, w + 2.0 * t, t),
        (x0 - t, y1, w + 2.0 * t, t),
        (x0 - t, y0, t, h),
        (x1, y0, t, h),
    ] {
        imgutil::fill_rect(img, x, y, ww, hh, accent, 1.0);
    }
}

/// 选区主框：简洁粗线条
fn draw_sel_frame(img: &mut RgbaImage, r: RECT, accent: [u8; 3]) {
    thick_frame(img, r, accent, 4.5);
}

#[allow(dead_code)]
fn draw_handle_dots(img: &mut RgbaImage, r: RECT, accent: [u8; 3]) {
    for (cx, cy) in [(r.left as f32, r.top as f32), (r.right as f32, r.top as f32), (r.left as f32, r.bottom as f32), (r.right as f32, r.bottom as f32)] {
        imgutil::dot(img, Pt::new(cx, cy), 7.0, [6, 8, 14], 0.55);
        imgutil::dot(img, Pt::new(cx, cy), 5.0, [255, 255, 255], 1.0);
        imgutil::stroke_round_circle(img, cx, cy, 5.0, accent, 1.6, 1.0);
    }
}

/// 悬停窗口高亮框：同款粗线条（窗口内部直接恢复原亮度）
fn draw_hover_frame(img: &mut RgbaImage, r: RECT, accent: [u8; 3]) {
    thick_frame(img, r, accent, 3.5);
}

fn copy_region(dst: &mut RgbaImage, src: &RgbaImage, r: RECT) {
    let x0 = r.left.max(0);
    let y0 = r.top.max(0);
    // 双保险：分辨率/显示器变化时 base 与 work 尺寸可能不一致，越界会直接 panic 崩进程
    let x1 = r.right.min(dst.width() as i32).min(src.width() as i32);
    let y1 = r.bottom.min(dst.height() as i32).min(src.height() as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let w = (x1 - x0) as usize;
    let stride_d = dst.width() as usize * 4;
    let stride_s = src.width() as usize * 4;
    let d = dst.as_mut();
    let s = src.as_raw();
    for y in y0..y1 {
        let di = y as usize * stride_d + x0 as usize * 4;
        let si = y as usize * stride_s + x0 as usize * 4;
        if di + w * 4 <= d.len() && si + w * 4 <= s.len() {
            d[di..di + w * 4].copy_from_slice(&s[si..si + w * 4]);
        }
    }
}

fn draw_crosshair(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32) {
    // 细虚线十字：不抢画面，但能看清精确落点
    let c = [255, 255, 255];
    let a = 0.34;
    let seg = 6;
    let mut xx = 0;
    while xx < x {
        imgutil::fill_rect(img, xx as f32, y as f32, seg.min(x - xx) as f32, 1.0, c, a);
        xx += seg * 2;
    }
    xx = x + 1;
    while xx < w {
        imgutil::fill_rect(img, xx as f32, y as f32, seg.min(w - xx) as f32, 1.0, c, a);
        xx += seg * 2;
    }
    let mut yy = 0;
    while yy < y {
        imgutil::fill_rect(img, x as f32, yy as f32, 1.0, seg.min(y - yy) as f32, c, a);
        yy += seg * 2;
    }
    yy = y + 1;
    while yy < h {
        imgutil::fill_rect(img, x as f32, yy as f32, 1.0, seg.min(h - yy) as f32, c, a);
        yy += seg * 2;
    }
    imgutil::stroke_round_circle(img, x as f32 + 0.5, y as f32 + 0.5, 3.0, [10, 12, 20], 2.0, 0.5);
    imgutil::stroke_round_circle(img, x as f32 + 0.5, y as f32 + 0.5, 3.0, [255, 255, 255], 1.2, 0.9);
}

fn dashed_rect(img: &mut RgbaImage, r: RECT, rgb: [u8; 3], width: f32, alpha: f32) {
    let dash = 7.0;
    let gap = 6.0;
    let step = dash + gap;
    let mut x = r.left as f32;
    while x < r.right as f32 {
        let e = (x + dash).min(r.right as f32);
        imgutil::fill_rect(img, x, r.top as f32 - width / 2.0, e - x, width, rgb, alpha);
        imgutil::fill_rect(img, x, r.bottom as f32 - width / 2.0, e - x, width, rgb, alpha);
        x += step;
    }
    let mut y = r.top as f32;
    while y < r.bottom as f32 {
        let e = (y + dash).min(r.bottom as f32);
        imgutil::fill_rect(img, r.left as f32 - width / 2.0, y, width, e - y, rgb, alpha);
        imgutil::fill_rect(img, r.right as f32 - width / 2.0, y, width, e - y, rgb, alpha);
        y += step;
    }
}

#[allow(dead_code)]
fn draw_label(img: &mut RgbaImage, x: i32, y: i32, text: &str, size: f32) {
    crate::ui::draw_pill_label(img, x, y, text, size, Some(crate::ui::ACCENT_CYAN), crate::ui::TEXT);
}

fn draw_hint(img: &mut RgbaImage, text: &str, mw: u32) {
    let mask = text::text_mask("微软雅黑", 14.5, text);
    if mask.is_empty() {
        return;
    }
    let bw = mask.w as f32 + 24.0 + 14.0;
    let bh = 34.0f32;
    let x = ((mw as f32 - bw) / 2.0).max(6.0);
    let y = 14.0;
    crate::ui::draw_pill_label(img, x as i32, y as i32, text, 14.5, Some(crate::ui::ACCENT_CYAN), crate::ui::TEXT);
}

/// 打开浮层（由 app 调用）
pub fn open_overlay(kind: OverlayKind) -> Option<Overlay> {
    let (cx, cy) = win::cursor_pos();
    let mon = win::monitor_at_point(cx, cy);
    let settings = crate::app::with_app(|a| a.settings.clone());
    Overlay::open(kind, mon, &settings)
}