//! 就地标注编辑器（0.4.0）：全屏分层窗口 = 压暗背板 + 原亮度选区 + 粗线选框 + 玻璃悬浮工具栏 + 大号确认/取消
//!
//! 框选松手后不会立即完成截屏：窗口原地变成“可编辑选区”：
//! - 拖选区边框 / 四角可调整截图范围（内部内容与已画标注随之移动/保留）
//! - 「选择」工具下，拖选区内部空白处可整体移动选区，拖时间戳可移动时间戳
//! - 选区外空白处按住拖动 = 重新框选
//! - 工具栏与确认/取消自动定位：选区有小空间就放在外侧，占满屏幕则浮在选区右下角
use crate::annotate::{MosaicMode, RectI, Shape, Tool, MOSAIC_BRUSH};
use crate::config::{Settings, WatermarkConfig, WmPos};
use crate::imgutil::{self, Pt};
use crate::ui::{self, Icon};
use crate::win::{self, GdiFont};
use image::RgbaImage;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CLASS_EDITOR: &str = "PShopEditor";
const EDIT_ID: usize = 101;
const EM_SETLIMITTEXT: u32 = 0x00C5;

pub const PALETTE: [[u8; 3]; 8] = [
    [255, 59, 48],
    [255, 149, 0],
    [255, 204, 0],
    [52, 199, 89],
    [10, 132, 255],
    [175, 82, 222],
    [255, 255, 255],
    [20, 22, 30],
];
const WIDTHS: [f32; 5] = [2.0, 3.0, 5.0, 8.0, 12.0];

// 玻璃悬浮工具栏尺寸见 Metrics（基准值 38/3/30/46/10/8/14/22，随界面缩放变化）
/// 悬浮卡片底色的半透明度（底色 RGB 可在设置里调）
const TB_BG_ALPHA: f32 = 0.94;
/// 选区边缘可拖动热区半宽
const EDGE: i32 = 7;
/// 调整选区时的最小尺寸
const MIN_SEL: i32 = 24;
/// 选区外压暗比例
const SCRIM: f32 = 0.52;

/// 工具栏 / 确认卡的尺寸参数（随设置里的界面缩放 ui_scale 变化）
#[derive(Clone, Copy)]
struct Metrics {
    sc: f32,
    btn: i32,
    bgap: i32,
    col_w: i32,
    row_h: i32,
    pad_x: i32,
    pad_y: i32,
    radius: f32,
    icon: f32,
    w_ctl: i32,
    mode_ctl: i32,
    grip_w: i32,
    cfm_w: i32,
    cfm_h: i32,
    cfm_pad: i32,
    cfm_btn: i32,
    gap: i32,
    inset: i32,
}

impl Metrics {
    fn new(scale: f32) -> Self {
        let s = if scale.is_finite() { scale.clamp(0.8, 1.6) } else { 1.0 };
        let px = |v: f32| (v * s).round() as i32;
        Self {
            sc: s,
            btn: px(38.0),
            bgap: px(3.0),
            col_w: px(30.0),
            row_h: px(46.0),
            pad_x: px(10.0),
            pad_y: px(8.0),
            radius: 14.0 * s,
            icon: 22.0 * s,
            w_ctl: px(46.0),
            mode_ctl: px(62.0),
            grip_w: px(24.0),
            cfm_w: px(112.0),
            cfm_h: px(58.0),
            cfm_pad: px(8.0),
            cfm_btn: px(42.0),
            gap: px(10.0),
            inset: px(14.0),
        }
    }
    /// 按缩放折算一个长度（字体、圆角、细部间距用）
    fn f(&self, v: f32) -> f32 {
        v * self.sc
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum EditorAction {
    Copy,
    Save,
    Pin,
    Ocr,
    LongShot,
    ToggleWm,
    Done,
    Close,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    Grip,
    Tool(Tool),
    Color(usize),
    Width,
    Mode,
    MosaicKind,
    Undo,
    Redo,
    Copy,
    Save,
    Pin,
    Ocr,
    Long,
    Wm,
    Done,
    Cancel,
}

struct TextEdit {
    hwnd: HWND,
    _font: GdiFont,
}

#[derive(Clone, Copy)]
struct DragState {
    /// 图形拖动时为画布坐标；选区移动/缩放时为窗口局部坐标
    start: Pt,
    kind: DragKind,
}

#[derive(Clone, Copy)]
enum DragKind {
    Shape,
    Move(usize),
    ResizeText(usize, f32),
    Wm,
    SelMove,
    SelResize(u8),
    NewSel,
    TbDrag,
}

pub struct Editor {
    pub hwnd: HWND,
    /// 底图：正常模式 = 整屏原始截图（含选区外内容）；长截图模式 = 拼接后的整张图
    pub base: RgbaImage,
    /// 捕获区域（base 坐标）：画布像素 = base 的这块区域
    src: RECT,
    /// 选区在窗口客户区坐标中的显示位置
    sel: RECT,
    /// 画布尺寸 → 选区显示尺寸 的比例（正常模式 1.0；长截图按屏幕适配缩小）
    zoom: f32,
    mx: i32,
    my: i32,
    mw: i32,
    mh: i32,
    /// 窗口尺寸的压暗背板
    dim: RgbaImage,
    work: RgbaImage,
    surface: win::LayeredSurface,
    bgra_buf: Vec<u8>,
    // 画布（只含选区内容 + 时间戳 + 标注）
    pub shapes: Vec<Shape>,
    pub history: Vec<Vec<Shape>>,
    pub hist_pos: usize,
    full_canvas: RgbaImage,
    canvas_dirty: bool,
    canvas_sel: RECT,
    // 时间戳水印（可拖动图层）
    pub wm_cfg: WatermarkConfig,
    pub wm_layer: Option<RgbaImage>,
    pub wm_visible: bool,
    pub wm_pos: (i32, i32),
    /// 水印锚定信息：锚角 + 距锚角的像素偏移，选区移动/缩放时据此重算 wm_pos，保证水印始终留在选区内
    wm_anchor_mode: WmPos,
    wm_anchor: (i32, i32),
    // 工具状态
    tool: Tool,
    color: [u8; 3],
    color_idx: usize,
    width_idx: usize,
    mosaic_mode: MosaicMode,
    /// 马赛克绘制方式：true = 直接涂抹（笔刷），false = 框选
    mosaic_brush: bool,
    text_size: f32,
    number_next: u32,
    preview: Option<Shape>,
    preview_sel: Option<RECT>,
    drag: Option<DragState>,
    selected: Option<usize>,
    // 悬浮控件
    tb_hits: Vec<(RECT, Hit)>,
    tb_x: i32,
    tb_y: i32,
    tb_w: i32,
    tb_h: i32,
    cfm_x: i32,
    cfm_y: i32,
    /// 工具栏被用户手动拖动后的偏移（相对自动定位位置）
    tb_off: (i32, i32),
    ok_hit: RECT,
    cancel_hit: RECT,
    hover_hit: Option<Hit>,
    hover_confirm: u8,
    hover_edge: u8,
    // 线条粗细预设弹出面板
    width_pop_open: bool,
    width_pop_rect: RECT,
    width_pop_hits: Vec<(RECT, usize)>,
    width_pop_hover: Option<usize>,
    /// 界面缩放尺寸与工具栏背景色（来自设置）
    m: Metrics,
    tb_bg: [u8; 3],
    allow_resize: bool,
    // 文字输入
    edit: Option<TextEdit>,
    text_anchor: Pt,
    pub ts: win::Timestamp,
    pub source_rect: [i32; 4],
    pub copy_on_done: bool,
}

#[derive(Clone)]
pub struct EditorInit {
    pub wm_cfg: WatermarkConfig,
    pub ts: win::Timestamp,
    pub copy_on_done: bool,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

fn tool_icon(t: Tool) -> Icon {
    match t {
        Tool::Select => Icon::Select,
        Tool::Rect => Icon::Rect,
        Tool::Ellipse => Icon::Ellipse,
        Tool::Arrow => Icon::Arrow,
        Tool::Pen => Icon::Pen,
        Tool::Highlighter => Icon::Highlighter,
        Tool::Text => Icon::Text,
        Tool::Mosaic => Icon::Mosaic,
        Tool::Number => Icon::Number,
        Tool::Spotlight => Icon::Spotlight,
        Tool::Magnifier => Icon::Magnifier,
    }
}

fn resize_cursor(mask: u8) -> HCURSOR {
    match mask {
        1 | 2 => win::cursor_sizewe(),
        4 | 8 => win::cursor_sizens(),
        5 | 10 => win::cursor_sizenwse(),
        _ => win::cursor_sizenesw(),
    }
}

fn empty_rect() -> RECT {
    RECT { left: 0, top: 0, right: 0, bottom: 0 }
}

/// 由图形的 line width 推算最接近的粗细档位（无粗细概念的图形返回 None）
fn shape_width_index(sh: &Shape) -> Option<usize> {
    let w = match sh {
        Shape::Rect { width, .. } | Shape::Ellipse { width, .. } | Shape::Arrow { width, .. } | Shape::Pen { width, .. } => *width,
        Shape::Highlighter { width, .. } => (*width / 4.0).max(3.0),
        Shape::MosaicStroke { radius, .. } => {
            // 笔刷按直径映射到 5 档
            let d = *radius * 2.0;
            let mut best = 0usize;
            let mut bd = f32::MAX;
            for (i, v) in MOSAIC_BRUSH.iter().enumerate() {
                let dd = (v - d).abs();
                if dd < bd {
                    bd = dd;
                    best = i;
                }
            }
            return Some(best);
        }
        _ => return None,
    };
    let mut best = 0usize;
    let mut bd = f32::MAX;
    for (i, v) in WIDTHS.iter().enumerate() {
        let d = (v - w).abs();
        if d < bd {
            bd = d;
            best = i;
        }
    }
    Some(best)
}

fn rect_eq(a: RECT, b: RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

/// 由水印位置反推「距锚角偏移」：pos_from_anchor 的逆运算
fn anchor_from_mode(mode: WmPos, iw: i32, ih: i32, lw: i32, lh: i32, x: i32, y: i32) -> (i32, i32) {
    match mode {
        WmPos::TopLeft => (x, y),
        WmPos::TopRight => (iw - lw - x, y),
        WmPos::BottomLeft => (x, ih - lh - y),
        WmPos::BottomRight => (iw - lw - x, ih - lh - y),
        WmPos::TopCenter => (0, y),
        WmPos::BottomCenter => (0, ih - lh - y),
        WmPos::Center => (0, 0),
    }
}

/// 按锚角 + 偏移计算水印在画布内的左上角；结果夹在画布内，保证不会跑出选区
fn pos_from_anchor(mode: WmPos, iw: i32, ih: i32, lw: i32, lh: i32, ax: i32, ay: i32) -> (i32, i32) {
    let (mut x, mut y) = match mode {
        WmPos::TopLeft => (ax, ay),
        WmPos::TopRight => (iw - lw - ax, ay),
        WmPos::BottomLeft => (ax, ih - lh - ay),
        WmPos::BottomRight => (iw - lw - ax, ih - lh - ay),
        WmPos::TopCenter => ((iw - lw) / 2, ay),
        WmPos::BottomCenter => ((iw - lw) / 2, ih - lh - ay),
        WmPos::Center => ((iw - lw) / 2, (ih - lh) / 2),
    };
    x = x.clamp(0, (iw - lw).max(0));
    y = y.clamp(0, (ih - lh).max(0));
    (x, y)
}

fn norm_rect(x0: i32, y0: i32, x1: i32, y1: i32) -> RECT {
    RECT { left: x0.min(x1), top: y0.min(y1), right: x0.max(x1), bottom: y0.max(y1) }
}

unsafe extern "system" fn editor_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::app::guard_proc("editor", move || unsafe { editor_proc_inner(hwnd, msg, wp, lp) })
}

unsafe extern "system" fn editor_proc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                BeginPaint(hwnd, &mut ps);
                EndPaint(hwnd, &ps);
                0
            }
            WM_ERASEBKGND => 1,
            WM_CTLCOLOREDIT => {
                // 文字输入框：深色主题
                let hdc = wp as HDC;
                let brush = GetStockObject(DC_BRUSH);
                SetDCBrushColor(hdc, rgb(26, 29, 42));
                SetTextColor(hdc, rgb(235, 238, 246));
                SetBkColor(hdc, rgb(26, 29, 42));
                brush as isize
            }
            WM_MOUSEMOVE => {
                let lx = (lp & 0xffff) as i16 as i32;
                let ly = ((lp >> 16) & 0xffff) as i16 as i32;
                crate::app::try_with_app(|a| {
                    if let Some(ed) = a.editor.as_mut() {
                        if ed.hwnd == hwnd {
                            ed.on_mouse_move(lx, ly);
                        }
                    }
                });
                0
            }
            WM_LBUTTONDOWN => {
                let lx = (lp & 0xffff) as i16 as i32;
                let ly = ((lp >> 16) & 0xffff) as i16 as i32;
                let act = crate::app::try_with_app(|a| {
                    if let Some(ed) = a.editor.as_mut() {
                        if ed.hwnd == hwnd {
                            ed.on_lbutton_down(lx, ly)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                });
                let act: Option<EditorAction> = act.flatten();
                if let Some(act) = act {
                    crate::app::editor_action(act);
                }
                0
            }
            WM_LBUTTONUP => {
                let lx = (lp & 0xffff) as i16 as i32;
                let ly = ((lp >> 16) & 0xffff) as i16 as i32;
                crate::app::try_with_app(|a| {
                    if let Some(ed) = a.editor.as_mut() {
                        if ed.hwnd == hwnd {
                            ed.on_lbutton_up(lx, ly);
                        }
                    }
                });
                0
            }
            WM_RBUTTONDOWN => {
                let lx = (lp & 0xffff) as i16 as i32;
                let ly = ((lp >> 16) & 0xffff) as i16 as i32;
                let act = crate::app::try_with_app(|a| {
                    if let Some(ed) = a.editor.as_mut() {
                        if ed.hwnd == hwnd {
                            ed.on_rbutton_down(lx, ly)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                });
                let act: Option<EditorAction> = act.flatten();
                if let Some(act) = act {
                    crate::app::editor_action(act);
                }
                0
            }
            WM_KEYDOWN => {
                let vk = wp as u16 as i32;
                crate::app::dbg_log(&format!("editor key {}", vk));
                let act = crate::app::try_with_app(|a| {
                    if let Some(ed) = a.editor.as_mut() {
                        if ed.hwnd == hwnd {
                            ed.on_key(vk)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                });
                let act: Option<EditorAction> = act.flatten();
                if let Some(act) = act {
                    crate::app::editor_action(act);
                }
                0
            }
            WM_CAPTURECHANGED => {
                // ReleaseCapture 会同步回调这里，此时可能正处在 with_app 闭包内 → 用可重入安全版本
                crate::app::try_with_app(|a| {
                    if let Some(ed) = a.editor.as_mut() {
                        if ed.hwnd == hwnd {
                            ed.on_capture_lost();
                        }
                    }
                });
                0
            }
            WM_NCHITTEST => HTCLIENT as LRESULT,
            WM_SETCURSOR => {
                let mut cur = win::cursor_arrow();
                crate::app::try_with_app(|a| {
                    if let Some(ed) = a.editor.as_ref() {
                        if ed.hwnd == hwnd {
                            cur = ed.cursor_for_state();
                        }
                    }
                });
                win::set_cursor(cur);
                1
            }
            WM_DESTROY => {
                crate::app::dbg_log("editor_proc WM_DESTROY");
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub fn register() {
    unsafe {
        win::register_class(CLASS_EDITOR, editor_proc, null_mut());
    }
}

// ---------------- 文字输入（独立置顶 EDIT 弹出窗，分层窗口不能承载子控件） ----------------
static EDIT_OLD_PROC: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn edit_sub_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::app::guard_proc("edit-sub", move || unsafe { edit_sub_proc_inner(hwnd, msg, wp, lp) })
}

unsafe extern "system" fn edit_sub_proc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let old = EDIT_OLD_PROC.load(Ordering::Relaxed);
    if old == 0 {
        // 已提交/正在销毁：直接走默认处理，避免回调进 app 造成重入
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    if msg == WM_KEYDOWN {
        let vk = wp as u16 as i32;
        if vk == VK_RETURN as i32 {
            commit_edit_from_hwnd(hwnd, false);
            return 0;
        }
        if vk == VK_ESCAPE as i32 {
            commit_edit_from_hwnd(hwnd, true);
            return 0;
        }
    } else if msg == WM_KILLFOCUS {
        commit_edit_from_hwnd(hwnd, false);
        return 0;
    } else if msg == WM_CHAR {
        if wp == 13 || wp == 27 {
            return 0;
        }
    }
    let old = EDIT_OLD_PROC.load(Ordering::Relaxed);
    if old != 0 {
        let f: WNDPROC = std::mem::transmute(old);
        CallWindowProcW(f, hwnd, msg, wp, lp)
    } else {
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

fn commit_edit_from_hwnd(edit_hwnd: HWND, cancel: bool) {
    unsafe {
        let parent = GetParent(edit_hwnd);
        crate::app::try_with_app(|a| {
            if let Some(ed) = a.editor.as_mut() {
                if ed.hwnd == parent {
                    ed.commit_text(cancel);
                }
            }
        });
    }
}

/// 悬浮工具栏布局：按最大宽度自动换行；返回 (命中矩形[卡片局部坐标], 卡片宽, 卡片高)
fn toolbar_layout(max_w: i32, m: &Metrics, show_mosaic_kind: bool) -> (Vec<(RECT, Hit)>, i32, i32) {
    let mut out: Vec<(RECT, Hit)> = Vec::new();
    let mut x = m.pad_x;
    let mut y = m.pad_y;
    let mut rows = 1;
    let max_x = (max_w - m.pad_x).max(m.pad_x + m.btn);
    let mut place = |out: &mut Vec<(RECT, Hit)>, x: &mut i32, y: &mut i32, rows: &mut i32, w: i32, hit: Hit| {
        if *x + w > max_x && *x > m.pad_x {
            *x = m.pad_x;
            *y += m.row_h;
            *rows += 1;
        }
        out.push((RECT { left: *x, top: *y, right: *x + w, bottom: *y + m.btn }, hit));
        *x += w + m.bgap;
    };
    let sep = (4.0 * m.sc).round() as i32;
    // 最左侧拖动条：按住可把工具栏拖到任意位置
    place(&mut out, &mut x, &mut y, &mut rows, m.grip_w, Hit::Grip);
    for t in Tool::ALL {
        place(&mut out, &mut x, &mut y, &mut rows, m.btn, Hit::Tool(t));
    }
    x += sep;
    for i in 0..PALETTE.len() {
        place(&mut out, &mut x, &mut y, &mut rows, m.col_w, Hit::Color(i));
    }
    x += sep;
    place(&mut out, &mut x, &mut y, &mut rows, m.w_ctl, Hit::Width);
    place(&mut out, &mut x, &mut y, &mut rows, m.mode_ctl, Hit::Mode);
    if show_mosaic_kind {
        place(&mut out, &mut x, &mut y, &mut rows, m.mode_ctl, Hit::MosaicKind);
    }
    x += sep;
    place(&mut out, &mut x, &mut y, &mut rows, m.btn, Hit::Undo);
    place(&mut out, &mut x, &mut y, &mut rows, m.btn, Hit::Redo);
    x += sep;
    place(&mut out, &mut x, &mut y, &mut rows, m.btn, Hit::Copy);
    place(&mut out, &mut x, &mut y, &mut rows, m.btn, Hit::Save);
    place(&mut out, &mut x, &mut y, &mut rows, m.btn, Hit::Pin);
    place(&mut out, &mut x, &mut y, &mut rows, m.btn, Hit::Ocr);
    place(&mut out, &mut x, &mut y, &mut rows, m.btn, Hit::Long);
    place(&mut out, &mut x, &mut y, &mut rows, m.btn, Hit::Wm);
    let mut right = m.pad_x;
    for (r, _) in &out {
        if r.right > right {
            right = r.right;
        }
    }
    let w = if rows == 1 { right + m.pad_x } else { max_w };
    let h = m.pad_y + (rows - 1) * m.row_h + m.btn + m.pad_y;
    (out, w, h)
}

/// 窗口内横跨选区的粗线边框（完全在选区外侧，不遮画面；深色衬边保证亮背景上也醒目）
fn draw_sel_border(img: &mut RgbaImage, r: RECT) {
    let accent = ui::ACCENT_CYAN;
    let t = 4.5f32;
    let d = 1.5f32;
    let (x0, y0, x1, y1) = (r.left as f32, r.top as f32, r.right as f32, r.bottom as f32);
    let (w, h) = ((x1 - x0).max(0.0), (y1 - y0).max(0.0));
    for (x, y, ww, hh) in [
        (x0 - t - d, y0 - t - d, w + 2.0 * (t + d), d),
        (x0 - t - d, y1 + t, w + 2.0 * (t + d), d),
        (x0 - t - d, y0 - t, d, h + 2.0 * t),
        (x1 + t, y0 - t, d, h + 2.0 * t),
    ] {
        imgutil::fill_rect(img, x, y, ww, hh, [6, 8, 14], 0.55);
    }
    for (x, y, ww, hh) in [
        (x0 - t, y0 - t, w + 2.0 * t, t),
        (x0 - t, y1, w + 2.0 * t, t),
        (x0 - t, y0, t, h),
        (x1, y0, t, h),
    ] {
        imgutil::fill_rect(img, x, y, ww, hh, accent, 1.0);
    }
}

/// 从 src 的 (sx,sy) 复制 w×h 区域到 dst 的 (dx,dy)（自动裁剪越界部分；dx/dy 需 ≥ 0）
fn copy_region_to(dst: &mut RgbaImage, src: &RgbaImage, sx: i32, sy: i32, dx: i32, dy: i32, w: i32, h: i32) {
    if w <= 0 || h <= 0 {
        return;
    }
    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let (dw_, dh_) = (dst.width() as i32, dst.height() as i32);
    let sx0 = sx.max(0);
    let sy0 = sy.max(0);
    let sx1 = (sx + w).min(sw);
    let sy1 = (sy + h).min(sh);
    if sx1 <= sx0 || sy1 <= sy0 {
        return;
    }
    let tx = dx + (sx0 - sx);
    let ty = dy + (sy0 - sy);
    let cw = (sx1 - sx0).min(dw_ - tx);
    let ch = (sy1 - sy0).min(dh_ - ty);
    if tx < 0 || ty < 0 || cw <= 0 || ch <= 0 {
        return;
    }
    let stride_d = dst.width() as usize * 4;
    let stride_s = src.width() as usize * 4;
    let d = dst.as_mut();
    let s = src.as_raw();
    let row_bytes = cw as usize * 4;
    for y in 0..ch {
        let di = (ty + y) as usize * stride_d + tx as usize * 4;
        let si = (sy0 + y) as usize * stride_s + sx0 as usize * 4;
        if di + row_bytes <= d.len() && si + row_bytes <= s.len() {
            d[di..di + row_bytes].copy_from_slice(&s[si..si + row_bytes]);
        }
    }
}

impl Editor {
    /// 打开就地编辑器。
    /// - `base`：底图（正常模式 = 整屏截图；长截图 = 拼接图）
    /// - `(win_x, win_y, win_w, win_h)`：全屏分层窗口的屏幕位置与尺寸
    /// - `src`：捕获区域（base 坐标）
    /// - `sel`：选区在窗口客户区里的显示矩形（正常模式与 src 一致；缩放模式按比例适配）
    pub fn open(base: RgbaImage, win_x: i32, win_y: i32, win_w: i32, win_h: i32, src: RECT, sel: RECT, settings: &Settings, init: EditorInit) -> Option<Editor> {
        crate::app::dbg_log("Editor::open begin");
        let m = Metrics::new(settings.scale());
        let src_w = (src.right - src.left).max(1);
        let src_h = (src.bottom - src.top).max(1);
        let disp_w = (sel.right - sel.left).max(1);
        let disp_h = (sel.bottom - sel.top).max(1);
        let zoom = disp_w as f32 / src_w as f32;
        let same_size = base.width() as i32 == win_w && base.height() as i32 == win_h;
        let dim = if same_size {
            let mut d = base.clone();
            for px in d.as_mut().chunks_exact_mut(4) {
                px[0] = (px[0] as f32 * SCRIM) as u8;
                px[1] = (px[1] as f32 * SCRIM) as u8;
                px[2] = (px[2] as f32 * SCRIM) as u8;
                px[3] = 255;
            }
            d
        } else {
            RgbaImage::from_pixel(win_w.max(1) as u32, win_h.max(1) as u32, image::Rgba([16, 18, 28, 255]))
        };
        let work = dim.clone();
        let wm_visible = init.wm_cfg.enabled && init.wm_cfg.auto;
        let wm_layer = if wm_visible { crate::watermark::badge_layer(&init.wm_cfg, &init.ts) } else { None };
        let wm_pos = match &wm_layer {
            Some(layer) => crate::watermark::badge_origin(&init.wm_cfg, src_w, src_h, layer.width() as i32, layer.height() as i32),
            None => (0, 0),
        };
        let wm_anchor_mode = init.wm_cfg.position;
        let wm_anchor = match &wm_layer {
            Some(layer) => anchor_from_mode(wm_anchor_mode, src_w, src_h, layer.width() as i32, layer.height() as i32, wm_pos.0, wm_pos.1),
            None => (0, 0),
        };
        let hwnd = unsafe { win::create_layered_window(CLASS_EDITOR, "PShop 标注", win_x, win_y, win_w, win_h, 0) };
        if hwnd.is_null() {
            return None;
        }
        crate::app::dbg_log(&format!(
            "Editor::open win=({},{},{},{}) src=({},{},{},{}) sel=({},{},{},{}) zoom={:.3} wm_pos={:?} wm_layer={:?}",
            win_x, win_y, win_w, win_h, src.left, src.top, src_w, src_h, sel.left, sel.top, disp_w, disp_h, zoom, wm_pos,
            wm_layer.as_ref().map(|l| (l.width(), l.height()))
        ));
        let allow_resize = same_size && src_w == disp_w && src_h == disp_h;
        let mut ed = Editor {
            hwnd,
            base,
            src,
            sel,
            zoom,
            mx: win_x,
            my: win_y,
            mw: win_w,
            mh: win_h,
            dim,
            work,
            surface: win::LayeredSurface::new(),
            bgra_buf: vec![0u8; (win_w.max(1) as usize) * (win_h.max(1) as usize) * 4],
            shapes: Vec::new(),
            history: vec![Vec::new()],
            hist_pos: 0,
            full_canvas: RgbaImage::new(src_w as u32, src_h as u32),
            canvas_dirty: true,
            canvas_sel: RECT { left: -1, top: -1, right: -1, bottom: -1 },
            wm_cfg: init.wm_cfg.clone(),
            wm_layer,
            wm_visible,
            wm_pos,
            wm_anchor_mode,
            wm_anchor,
            tool: Tool::Rect,
            color: PALETTE[0],
            color_idx: 0,
            width_idx: settings.default_stroke_idx.min(WIDTHS.len() - 1),
            mosaic_mode: MosaicMode::Pixelate,
            mosaic_brush: true,
            text_size: 24.0,
            number_next: 1,
            preview: None,
            preview_sel: None,
            drag: None,
            selected: None,
            tb_hits: Vec::new(),
            tb_x: 0,
            tb_y: 0,
            tb_w: 0,
            tb_h: 0,
            cfm_x: 0,
            cfm_y: 0,
            tb_off: (0, 0),
            ok_hit: empty_rect(),
            cancel_hit: empty_rect(),
            hover_hit: None,
            hover_confirm: 0,
            hover_edge: 0,
            width_pop_open: false,
            width_pop_rect: empty_rect(),
            width_pop_hits: Vec::new(),
            width_pop_hover: None,
            m,
            tb_bg: settings.toolbar_bg,
            allow_resize,
            edit: None,
            text_anchor: Pt::new(0.0, 0.0),
            ts: init.ts,
            source_rect: [win_x + sel.left, win_y + sel.top, disp_w, disp_h],
            copy_on_done: init.copy_on_done,
        };
        ed.layout_chrome();
        ed.draw_frame();
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            SetFocus(hwnd);
        }
        Some(ed)
    }

    fn canvas_w(&self) -> i32 {
        (self.src.right - self.src.left).max(1)
    }
    fn canvas_h(&self) -> i32 {
        (self.src.bottom - self.src.top).max(1)
    }

    fn width_px(&self) -> f32 {
        WIDTHS[self.width_idx.min(WIDTHS.len() - 1)]
    }

    /// 马赛克涂抹笔刷半径（直径取 5 档预设）
    fn brush_radius(&self) -> f32 {
        MOSAIC_BRUSH[self.width_idx.min(MOSAIC_BRUSH.len() - 1)] / 2.0
    }

    // ---------------- 画布合成与推送 ----------------

    fn rebuild_canvas(&mut self) {
        let Self { base, src, full_canvas, wm_layer, wm_visible, wm_pos, wm_cfg, shapes, sel, canvas_sel, canvas_dirty, .. } = self;
        let (sw, sh) = ((src.right - src.left).max(1), (src.bottom - src.top).max(1));
        let mut canvas = imgutil::crop_clamped(base, src.left, src.top, sw, sh).unwrap_or_else(|| RgbaImage::new(sw as u32, sh as u32));
        if *wm_visible {
            if let Some(layer) = wm_layer.as_ref() {
                crate::watermark::composite_badge(&mut canvas, layer, wm_pos.0, wm_pos.1, wm_cfg.opacity);
            }
        }
        for s in shapes.iter() {
            s.draw(&mut canvas);
        }
        *full_canvas = canvas;
        *canvas_sel = *sel;
        *canvas_dirty = false;
    }

    pub fn recompute(&mut self) {
        self.canvas_dirty = true;
        self.draw_frame();
    }

    /// 合成整帧并推送到分层窗口
    fn draw_frame(&mut self) {
        if self.preview_sel.is_none() && (self.canvas_dirty || !rect_eq(self.canvas_sel, self.sel)) {
            self.rebuild_canvas();
        }
        let mut work = std::mem::replace(&mut self.work, RgbaImage::new(0, 0));
        work.as_mut().copy_from_slice(self.dim.as_raw());
        if let Some(ps) = self.preview_sel {
            // 重新框选预览：压暗背景上把新选区恢复原亮度 + 粗线框
            copy_region_to(&mut work, &self.base, ps.left, ps.top, ps.left, ps.top, ps.right - ps.left, ps.bottom - ps.top);
            draw_sel_border(&mut work, ps);
        } else {
            let (dw, dh) = ((self.sel.right - self.sel.left).max(1), (self.sel.bottom - self.sel.top).max(1));
            let (fw, fh) = (self.full_canvas.width() as i32, self.full_canvas.height() as i32);
            let (tx, ty) = (self.sel.left, self.sel.top);
            if (self.zoom - 1.0).abs() < 0.001 && fw == dw && fh == dh {
                if let Some(p) = &self.preview {
                    let mut c = self.full_canvas.clone();
                    p.draw(&mut c);
                    copy_region_to(&mut work, &c, 0, 0, tx, ty, dw, dh);
                } else {
                    copy_region_to(&mut work, &self.full_canvas, 0, 0, tx, ty, dw, dh);
                }
            } else {
                let mut disp = imgutil::resize(&self.full_canvas, dw as u32, dh as u32, image::imageops::FilterType::Triangle);
                if let Some(p) = &self.preview {
                    let mut pp = p.clone();
                    pp.scale(self.zoom);
                    pp.draw(&mut disp);
                }
                copy_region_to(&mut work, &disp, 0, 0, tx, ty, dw, dh);
            }
            if let Some(p) = &self.preview {
                self.draw_preview_outline(&mut work, p);
            }
            draw_sel_border(&mut work, self.sel);
            self.draw_selection_feedback(&mut work);
            self.draw_toolbar(&mut work);
            self.draw_width_popover(&mut work);
            self.draw_confirm(&mut work);
            self.draw_tooltip(&mut work);
        }
        unsafe {
            imgutil::to_bgra_into(&work, &mut self.bgra_buf);
            self.surface.update(self.hwnd, self.mx, self.my, self.mw, self.mh, &self.bgra_buf, 255);
        }
        self.work = work;
    }

    pub fn render_final(&self) -> RgbaImage {
        let (sw, sh) = (self.canvas_w(), self.canvas_h());
        let mut img = imgutil::crop_clamped(&self.base, self.src.left, self.src.top, sw, sh).unwrap_or_else(|| RgbaImage::new(sw as u32, sh as u32));
        if self.wm_visible {
            if let Some(layer) = self.wm_layer.as_ref() {
                crate::watermark::composite_badge(&mut img, layer, self.wm_pos.0, self.wm_pos.1, self.wm_cfg.opacity);
            }
        }
        for s in &self.shapes {
            s.draw(&mut img);
        }
        img
    }

    /// 在编辑器里切换时间戳显示（隐藏 / 显示为可拖动徽章）
    pub fn toggle_watermark(&mut self, settings_wm: &WatermarkConfig) -> &'static str {
        if self.wm_visible {
            self.wm_visible = false;
            self.compute_watermark_layer(settings_wm);
            self.recompute();
            return "hidden";
        }
        if !settings_wm.enabled {
            return "disabled";
        }
        self.wm_cfg = settings_wm.clone();
        self.wm_visible = true;
        self.compute_watermark_layer(settings_wm);
        self.recompute();
        "applied"
    }

    fn compute_watermark_layer(&mut self, cfg: &WatermarkConfig) {
        let (iw, ih) = (self.canvas_w(), self.canvas_h());
        self.wm_cfg = cfg.clone();
        self.wm_layer = crate::watermark::badge_layer(cfg, &self.ts);
        self.wm_pos = match &self.wm_layer {
            Some(layer) => crate::watermark::badge_origin(cfg, iw, ih, layer.width() as i32, layer.height() as i32),
            None => (0, 0),
        };
        self.wm_anchor_mode = cfg.position;
        self.wm_anchor = match &self.wm_layer {
            Some(layer) => anchor_from_mode(self.wm_anchor_mode, iw, ih, layer.width() as i32, layer.height() as i32, self.wm_pos.0, self.wm_pos.1),
            None => (0, 0),
        };
    }

    /// 按当前画布尺寸与锚点重算水印位置（选区移动 / 缩放后调用）
    fn wm_apply_anchor(&mut self) {
        if let Some(layer) = &self.wm_layer {
            let (iw, ih) = (self.canvas_w(), self.canvas_h());
            let (lw, lh) = (layer.width() as i32, layer.height() as i32);
            self.wm_pos = pos_from_anchor(self.wm_anchor_mode, iw, ih, lw, lh, self.wm_anchor.0, self.wm_anchor.1);
        }
    }

    /// 用户手动拖动水印后：按水印中心所在象限重新选择锚角并记录偏移
    fn wm_reanchor_from_pos(&mut self) {
        if let Some(layer) = &self.wm_layer {
            let (iw, ih) = (self.canvas_w(), self.canvas_h());
            let (lw, lh) = (layer.width() as i32, layer.height() as i32);
            let cx = self.wm_pos.0 as f32 + lw as f32 / 2.0;
            let cy = self.wm_pos.1 as f32 + lh as f32 / 2.0;
            let left = cx < iw as f32 / 2.0;
            let top = cy < ih as f32 / 2.0;
            self.wm_anchor_mode = match (left, top) {
                (true, true) => WmPos::TopLeft,
                (false, true) => WmPos::TopRight,
                (true, false) => WmPos::BottomLeft,
                (false, false) => WmPos::BottomRight,
            };
            self.wm_anchor = anchor_from_mode(self.wm_anchor_mode, iw, ih, lw, lh, self.wm_pos.0, self.wm_pos.1);
        }
    }

    fn push_history(&mut self) {
        if self.hist_pos + 1 < self.history.len() {
            self.history.truncate(self.hist_pos + 1);
        }
        self.history.push(self.shapes.clone());
        self.hist_pos = self.history.len() - 1;
    }

    pub fn undo(&mut self) {
        if self.hist_pos > 0 {
            self.hist_pos -= 1;
            self.shapes = self.history[self.hist_pos].clone();
            self.selected = None;
            self.recompute();
        }
    }

    pub fn redo(&mut self) {
        if self.hist_pos + 1 < self.history.len() {
            self.hist_pos += 1;
            self.shapes = self.history[self.hist_pos].clone();
            self.selected = None;
            self.recompute();
        }
    }

    // ---------------- 坐标与命中 ----------------

    fn to_canvas(&self, lx: i32, ly: i32) -> Pt {
        let ix = (lx - self.sel.left) as f32 / self.zoom;
        let iy = (ly - self.sel.top) as f32 / self.zoom;
        let w = (self.src.right - self.src.left) as f32;
        let h = (self.src.bottom - self.src.top) as f32;
        Pt::new(ix.clamp(0.0, (w - 1.0).max(0.0)), iy.clamp(0.0, (h - 1.0).max(0.0)))
    }

    fn hit_toolbar(&self, lx: i32, ly: i32) -> Option<Hit> {
        for (r, h) in &self.tb_hits {
            let rr = RECT { left: self.tb_x + r.left, top: self.tb_y + r.top, right: self.tb_x + r.right, bottom: self.tb_y + r.bottom };
            if lx >= rr.left && lx < rr.right && ly >= rr.top && ly < rr.bottom {
                return Some(*h);
            }
        }
        None
    }

    fn confirm_hover(&self, lx: i32, ly: i32) -> u8 {
        let inside = |r: RECT| lx >= r.left && lx < r.right && ly >= r.top && ly < r.bottom;
        if inside(self.ok_hit) {
            1
        } else if inside(self.cancel_hit) {
            2
        } else {
            0
        }
    }

    /// 选区边缘/四角命中（1=左 2=右 4=上 8=下，可组合成角）
    fn edge_hit(&self, lx: i32, ly: i32) -> u8 {
        if !self.allow_resize {
            return 0;
        }
        let s = self.sel;
        let e = EDGE;
        let mut m = 0u8;
        let in_y = ly >= s.top - e && ly <= s.bottom + e;
        let in_x = lx >= s.left - e && lx <= s.right + e;
        if in_y && lx >= s.left - e && lx <= s.right + e {
            if (ly - s.top).abs() <= e {
                m |= 4;
            }
            if (ly - s.bottom).abs() <= e {
                m |= 8;
            }
        }
        if in_x && ly >= s.top - e && ly <= s.bottom + e {
            if (lx - s.left).abs() <= e {
                m |= 1;
            }
            if (lx - s.right).abs() <= e {
                m |= 2;
            }
        }
        m
    }

    fn cursor_for_state(&self) -> HCURSOR {
        if self.hover_hit.is_some() || self.hover_confirm != 0 || self.width_pop_hover.is_some() {
            return win::cursor_hand();
        }
        if let Some(d) = &self.drag {
            match d.kind {
                DragKind::SelResize(m) => return resize_cursor(m),
                DragKind::SelMove => return win::cursor_size_all(),
                DragKind::TbDrag => return win::cursor_size_all(),
                _ => {}
            }
        }
        if self.hover_edge != 0 {
            return resize_cursor(self.hover_edge);
        }
        match self.tool {
            Tool::Select => win::cursor_arrow(),
            _ => win::cursor_cross(),
        }
    }

    fn wm_rect_canvas(&self) -> Option<(f32, f32, f32, f32)> {
        if !self.wm_visible {
            return None;
        }
        let layer = self.wm_layer.as_ref()?;
        Some((self.wm_pos.0 as f32, self.wm_pos.1 as f32, layer.width() as f32, layer.height() as f32))
    }

    // ---------------- 悬浮控件自动布局 ----------------

    fn layout_chrome(&mut self) {
        let m = self.m;
        let (cfm_w, cfm_h, gap, inset) = (m.cfm_w, m.cfm_h, m.gap, m.inset);
        let show_mk = self.tool == Tool::Mosaic;
        let (_, single_w, _) = toolbar_layout(100_000, &m, show_mk);
        let max_row_w = (self.mw - 12 - gap - cfm_w).max((360.0 * m.sc) as i32);
        let (hits, tw, th) = toolbar_layout(single_w.min(max_row_w), &m, show_mk);
        let s = self.sel;
        let (mw, mh) = (self.mw, self.mh);
        let group_w = tw + gap + cfm_w;
        let mut cfm_x;
        let mut cfm_y;
        let mut tb_x;
        let mut tb_y;
        let below_y = s.bottom + gap;
        let above_y = s.top - gap - cfm_h;
        let has_below = below_y + cfm_h + 6 <= mh;
        let has_above = above_y >= 6;
        if has_below || has_above {
            // 1/2) 选区下方（或上方）外侧：整组靠选区右边界右对齐，工具栏在左、确认/取消在右
            let base_y = if has_below { below_y } else { above_y };
            let sw = s.right - s.left;
            let (cx, tx) = if sw >= group_w {
                (s.right - cfm_w, s.left)
            } else {
                // 选区比整组还窄：向右对齐选区右边界，整组向左延伸（不重叠）
                let tx0 = s.right - cfm_w - gap - tw;
                if tx0 >= 6 {
                    (s.right - cfm_w, tx0)
                } else {
                    (6 + tw + gap, 6)
                }
            };
            cfm_x = cx;
            cfm_y = base_y;
            tb_x = tx;
            tb_y = base_y + (cfm_h - th) / 2;
        } else {
            // 3) 选区占满 → 浮在图片右下角（半透明玻璃，不挡主要内容）
            cfm_x = s.right - inset - cfm_w;
            cfm_y = s.bottom - inset - cfm_h;
            let tx = cfm_x - gap - tw;
            let ty = cfm_y + (cfm_h - th) / 2;
            if tx >= s.left + inset {
                tb_x = tx;
                tb_y = ty;
            } else {
                // 横向放不下 → 工具栏移到确认组上方
                let x2 = (cfm_x + cfm_w) - tw;
                let y2 = cfm_y - gap - th;
                if y2 >= s.top + inset {
                    tb_x = x2;
                    tb_y = y2;
                } else {
                    tb_x = cfm_x - gap - tw;
                    tb_y = ty;
                }
            }
        }
        // 夹在窗口内（再叠加用户手动拖动的偏移）
        tb_x = (tb_x + self.tb_off.0).clamp(6, (mw - tw - 6).max(6));
        tb_y = (tb_y + self.tb_off.1).clamp(6, (mh - th - 6).max(6));
        cfm_x = cfm_x.clamp(6, (mw - cfm_w - 6).max(6));
        cfm_y = cfm_y.clamp(6, (mh - cfm_h - 6).max(6));
        let _ = group_w;
        self.tb_hits = hits;
        self.tb_x = tb_x;
        self.tb_y = tb_y;
        self.tb_w = tw;
        self.tb_h = th;
        self.cfm_x = cfm_x;
        self.cfm_y = cfm_y;
        let cy0 = cfm_y + (cfm_h - m.cfm_btn) / 2;
        self.ok_hit = RECT { left: cfm_x + m.cfm_pad, top: cy0, right: cfm_x + m.cfm_pad + m.cfm_btn, bottom: cy0 + m.cfm_btn };
        let cx2 = cfm_x + cfm_w - m.cfm_pad - m.cfm_btn;
        self.cancel_hit = RECT { left: cx2, top: cy0, right: cx2 + m.cfm_btn, bottom: cy0 + m.cfm_btn };
        self.layout_width_popup();
    }

    // ---------------- 线条粗细弹出面板 ----------------

    fn layout_width_popup(&mut self) {
        let m = self.m;
        let wb = self.tb_hits.iter().find(|(_, h)| *h == Hit::Width).map(|(r, _)| RECT { left: self.tb_x + r.left, top: self.tb_y + r.top, right: self.tb_x + r.right, bottom: self.tb_y + r.bottom });
        let Some(wb) = wb else {
            self.width_pop_rect = empty_rect();
            self.width_pop_hits.clear();
            return;
        };
        let pad = (8.0 * m.sc).round() as i32;
        let gap = (5.0 * m.sc).round() as i32;
        let item_w = (52.0 * m.sc).round() as i32;
        let item_h = (58.0 * m.sc).round() as i32;
        let n = WIDTHS.len() as i32;
        let pw = pad * 2 + item_w * n + gap * (n - 1);
        let ph = pad * 2 + item_h;
        let px = ((wb.left + wb.right) / 2 - pw / 2).clamp(6, (self.mw - pw - 6).max(6));
        let mut py = wb.top - (8.0 * m.sc).round() as i32 - ph;
        if py < 6 {
            py = wb.bottom + (8.0 * m.sc).round() as i32;
        }
        py = py.clamp(6, (self.mh - ph - 6).max(6));
        self.width_pop_rect = RECT { left: px, top: py, right: px + pw, bottom: py + ph };
        self.width_pop_hits.clear();
        for i in 0..WIDTHS.len() {
            let x = px + pad + i as i32 * (item_w + gap);
            let y = py + pad;
            self.width_pop_hits.push((RECT { left: x, top: y, right: x + item_w, bottom: y + item_h }, i));
        }
    }

    fn width_pop_at(&self, lx: i32, ly: i32) -> Option<usize> {
        if !self.width_pop_open {
            return None;
        }
        for (r, i) in &self.width_pop_hits {
            if lx >= r.left && lx < r.right && ly >= r.top && ly < r.bottom {
                return Some(*i);
            }
        }
        None
    }

    /// 当前生效的粗细档位：选中了有粗细的图形时以图形自身的粗细为准
    fn active_width_idx(&self) -> usize {
        if let Some(i) = self.selected {
            if let Some(sh) = self.shapes.get(i) {
                if let Some(idx) = shape_width_index(sh) {
                    return idx;
                }
            }
        }
        self.width_idx.min(WIDTHS.len() - 1)
    }

    fn sync_width_from_selected(&mut self) {
        if let Some(idx) = self.selected.and_then(|i| self.shapes.get(i)).and_then(shape_width_index) {
            self.width_idx = idx;
        }
    }

    /// 选择粗细预设：同时作用于「接下来绘制的图形」和「当前选中的图形」（若有）
    fn set_width_preset(&mut self, idx: usize) {
        let idx = idx.min(WIDTHS.len() - 1);
        self.width_idx = idx;
        let mut changed = false;
        if let Some(si) = self.selected {
            if let Some(sh) = self.shapes.get_mut(si) {
                match sh {
                    Shape::Rect { width, .. } | Shape::Ellipse { width, .. } | Shape::Arrow { width, .. } | Shape::Pen { width, .. } => {
                        if (*width - WIDTHS[idx]).abs() > 0.01 {
                            *width = WIDTHS[idx];
                            changed = true;
                        }
                    }
                    Shape::Highlighter { width, .. } => {
                        let nw = (WIDTHS[idx] * 4.0).max(12.0);
                        if (*width - nw).abs() > 0.01 {
                            *width = nw;
                            changed = true;
                        }
                    }
                    Shape::MosaicStroke { radius, .. } => {
                        let nr = MOSAIC_BRUSH[idx] / 2.0;
                        if (*radius - nr).abs() > 0.01 {
                            *radius = nr;
                            changed = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        if changed {
            self.push_history();
            self.canvas_dirty = true;
        }
        self.draw_frame();
    }

    fn draw_width_popover(&self, img: &mut RgbaImage) {
        if !self.width_pop_open {
            return;
        }
        let r = self.width_pop_rect;
        if r.right <= r.left || r.bottom <= r.top {
            return;
        }
        let m = &self.m;
        let (x, y, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
        ui::glass_card(img, x, y, w, h, m.radius, self.tb_bg, TB_BG_ALPHA, m.f(8.0), m.f(6.0));
        let tb = self.tb_bg;
        let lum = (0.299 * tb[0] as f32 + 0.587 * tb[1] as f32 + 0.114 * tb[2] as f32) / 255.0;
        let dark_tb = lum < 0.58;
        let fg: [u8; 3] = if dark_tb { [238, 242, 250] } else { [26, 36, 52] };
        let active_idx = self.active_width_idx();
        for (hr, idx) in &self.width_pop_hits {
            let selected = *idx == active_idx;
            let hovered = self.width_pop_hover == Some(*idx);
            let (ix, iy, iw, ih) = (hr.left as f32, hr.top as f32, (hr.right - hr.left) as f32, (hr.bottom - hr.top) as f32);
            if selected {
                ui::glass_button(img, ix, iy, iw, ih, m.f(10.0), [70, 156, 255], [22, 119, 255], 1.0, 0.20, Some((ui::ACCENT, 0.28)));
            } else if hovered {
                let ht: ([u8; 3], [u8; 3], f32) = if dark_tb { ([255, 255, 255], [255, 255, 255], 0.18) } else { ([22, 119, 255], [22, 119, 255], 0.12) };
                ui::glass_button(img, ix, iy, iw, ih, m.f(10.0), ht.0, ht.1, ht.2, 0.0, None);
            }
            let col = if selected { [255, 255, 255] } else { fg };
            let cx = ix + iw / 2.0;
            let ly = iy + ih * 0.40;
            let brush_mode = self.tool == Tool::Mosaic && (self.mosaic_brush || self.selected.and_then(|si| self.shapes.get(si)).map(|s| matches!(s, Shape::MosaicStroke { .. })).unwrap_or(false));
            if brush_mode {
                // 笔刷档位：按比例画出圆形笔头大小
                let d = (MOSAIC_BRUSH[*idx] * m.sc * 0.30).clamp(6.0, m.f(32.0));
                imgutil::dot(img, Pt::new(cx, ly), d / 2.0, col, 0.22);
                imgutil::stroke_round_circle(img, cx, ly, d / 2.0, col, 1.8, 0.95);
                let lbl = format!("{}", MOSAIC_BRUSH[*idx] as i32);
                ui::draw_text_c(img, cx, iy + ih * 0.80, &lbl, "微软雅黑", m.f(10.5), col, 0.94);
            } else {
                let th = (WIDTHS[*idx] * m.sc * 0.72).clamp(1.6, m.f(13.0));
                imgutil::line(img, Pt::new(cx - m.f(15.0), ly), Pt::new(cx + m.f(15.0), ly), col, th, 1.0);
                let lbl = format!("{}", WIDTHS[*idx] as i32);
                ui::draw_text_c(img, cx, iy + ih * 0.78, &lbl, "微软雅黑", m.f(11.5), col, 0.94);
            }
        }
    }
    /// 选区变化后同步来源矩形 / 屏幕矩形并重新布局
    /// 选中标注后的视觉反馈：高亮外框 + 四角手柄 + 小标签（只在编辑窗口显示，不进入导出图）
    fn draw_selection_feedback(&self, work: &mut RgbaImage) {
        let Some(i) = self.selected else { return };
        let Some(sh) = self.shapes.get(i) else { return };
        // 箭头：不画矩形框/手柄/标签，只沿箭头轮廓贴一圈白+蓝描边，避免框选范围被误认成新画的矩形
        if let Shape::Arrow { p0, p1, color, width } = sh {
            let z = self.zoom;
            let a = crate::imgutil::Pt::new(self.sel.left as f32 + p0.x * z, self.sel.top as f32 + p0.y * z);
            let b = crate::imgutil::Pt::new(self.sel.left as f32 + p1.x * z, self.sel.top as f32 + p1.y * z);
            crate::annotate::draw_arrow_halo(work, a, b, *color, (*width * z).max(1.0), z.max(0.5));
            return;
        }
        let (x0, y0, x1, y1) = sh.bbox();
        if x1 <= x0 && y1 <= y0 && !matches!(sh, Shape::Arrow { .. } | Shape::Number { .. }) {
            return;
        }
        let pad = 6.0f32;
        let bx = self.sel.left as f32 + x0 * self.zoom - pad;
        let by = self.sel.top as f32 + y0 * self.zoom - pad;
        let bw = ((x1 - x0) * self.zoom + pad * 2.0).max(14.0);
        let bh = ((y1 - y0) * self.zoom + pad * 2.0).max(14.0);
        let accent = ui::ACCENT;
        let rad = 6.0f32;
        // 1) 极淡的蓝色罩层 + 白/蓝双线外框：亮底、暗底、彩色图上都一眼能看出被选中
        imgutil::fill_round_rect(work, bx, by, bw, bh, rad, accent, 0.10);
        imgutil::stroke_round_rect(work, bx - 1.0, by - 1.0, bw + 2.0, bh + 2.0, rad + 1.0, [255, 255, 255], 5.0, 0.90);
        imgutil::stroke_round_rect(work, bx, by, bw, bh, rad, accent, 2.6, 1.0);
        // 2) 四角方形手柄（白底蓝边）
        let hs = 10.0f32;
        for (hx, hy) in [(bx, by), (bx + bw, by), (bx, by + bh), (bx + bw, by + bh)] {
            let (qx, qy) = (hx - hs / 2.0, hy - hs / 2.0);
            imgutil::shadow_round(work, qx, qy + 1.0, hs, hs, 3.0, 2.5, 1.2, 0.30);
            imgutil::fill_round_rect(work, qx, qy, hs, hs, 3.0, [255, 255, 255], 1.0);
            imgutil::stroke_round_rect(work, qx, qy, hs, hs, 3.0, accent, 2.0, 1.0);
        }
        // 3) 左上角小标签提示当前操作
        let label = "已选中 · 拖动移动 · Delete 删除";
        let fs = (12.0 * self.m.sc).clamp(11.0, 18.0);
        let tw = crate::text::measure_advance("微软雅黑", fs, label) + fs * 1.2;
        let th = fs * 1.75;
        let lx = bx.clamp(4.0, (self.mw as f32 - tw - 4.0).max(4.0));
        let ly = if by - th - 6.0 >= 2.0 { by - th - 6.0 } else { (by + bh + 6.0).min(self.mh as f32 - th - 2.0).max(2.0) };
        imgutil::shadow_round(work, lx, ly + 1.5, tw, th, th / 2.0, 5.0, 2.0, 0.28);
        imgutil::fill_round_rect(work, lx, ly, tw, th, th / 2.0, accent, 0.96);
        ui::draw_text_c(work, lx + tw / 2.0, ly + th / 2.0, label, "微软雅黑", fs, [255, 255, 255], 1.0);
    }

    /// 框选类工具（马赛克框选 / 聚光灯 / 放大镜）拖动时的范围显示：虚线框 + 四角角标
    fn draw_preview_outline(&self, work: &mut RgbaImage, sh: &Shape) {
        let rect = match sh {
            Shape::Mosaic { r, .. } | Shape::Spotlight { r } | Shape::Magnifier { r, .. } => *r,
            _ => return,
        };
        let x = self.sel.left as f32 + rect.x as f32 * self.zoom;
        let y = self.sel.top as f32 + rect.y as f32 * self.zoom;
        let w = rect.w as f32 * self.zoom;
        let h = rect.h as f32 * self.zoom;
        if w < 2.0 || h < 2.0 {
            return;
        }
        let accent = ui::ACCENT_CYAN;
        let t = 2.6f32;
        // 暗色衬底，亮背景上也能看清
        imgutil::stroke_round_rect(work, x, y, w, h, 2.0, [6, 8, 14], t + 2.0, 0.45);
        // 四边虚线
        let dash = 9.0f32;
        let gap = 6.0f32;
        let step = dash + gap;
        let mut px = x;
        while px < x + w {
            let e = (px + dash).min(x + w);
            imgutil::fill_rect(work, px, y - t / 2.0, e - px, t, accent, 0.98);
            imgutil::fill_rect(work, px, y + h - t / 2.0, e - px, t, accent, 0.98);
            px += step;
        }
        let mut py = y;
        while py < y + h {
            let e = (py + dash).min(y + h);
            imgutil::fill_rect(work, x - t / 2.0, py, t, e - py, accent, 0.98);
            imgutil::fill_rect(work, x + w - t / 2.0, py, t, e - py, accent, 0.98);
            py += step;
        }
        // 四角实线角标，范围边界更明确
        let l = (w.min(h) * 0.28).clamp(9.0, 20.0);
        for (cx, cy, sx, sy) in [(x, y, 1.0f32, 1.0f32), (x + w, y, -1.0, 1.0), (x, y + h, 1.0, -1.0), (x + w, y + h, -1.0, -1.0)] {
            imgutil::fill_rect(work, cx.min(cx + sx * l), cy - t / 2.0, l, t, accent, 1.0);
            imgutil::fill_rect(work, cx - t / 2.0, cy.min(cy + sy * l), t, l, accent, 1.0);
        }
    }

    fn sync_sel(&mut self) {
        if self.allow_resize {
            self.src = self.sel;
        }
        let (dw, dh) = ((self.sel.right - self.sel.left).max(1), (self.sel.bottom - self.sel.top).max(1));
        self.zoom = dw as f32 / (self.src.right - self.src.left).max(1) as f32;
        self.source_rect = [self.mx + self.sel.left, self.my + self.sel.top, dw, dh];
        self.layout_chrome();
    }

    // ---------------- 绘制：玻璃工具栏 / 大号确认取消 ----------------

    fn draw_toolbar(&self, img: &mut RgbaImage) {
        let m = &self.m;
        let (tx, ty, tw, th) = (self.tb_x, self.tb_y, self.tb_w, self.tb_h);
        if tw <= 0 || th <= 0 {
            return;
        }
        let (x, y, w, h) = (tx as f32, ty as f32, tw as f32, th as f32);
        // 卡片底色用不透明度更高的玻璃，避免被下方画面颜色干扰导致图标发糊
        ui::glass_card(img, x, y, w, h, m.radius, self.tb_bg, TB_BG_ALPHA, m.f(7.0), m.f(5.0));
        // 按工具栏底色亮度选择整套配色（浅底深图标 / 深底浅图标），保证足够对比度
        let tb = self.tb_bg;
        let lum = (0.299 * tb[0] as f32 + 0.587 * tb[1] as f32 + 0.114 * tb[2] as f32) / 255.0;
        let dark_tb = lum < 0.58;
        let fg: [u8; 3] = if dark_tb { [238, 242, 250] } else { [26, 36, 52] };
        let fg_hover: [u8; 3] = if dark_tb { [255, 255, 255] } else { ui::ACCENT };
        let fg_dis: [u8; 3] = if dark_tb { [118, 126, 146] } else { [156, 166, 184] };
        let ring: [u8; 3] = if dark_tb { [255, 255, 255] } else { ui::INK };
        let ring_a: f32 = if dark_tb { 0.30 } else { 0.32 };
        let hov_top_bot: ([u8; 3], [u8; 3], f32) = if dark_tb { ([255, 255, 255], [255, 255, 255], 0.18) } else { ([22, 119, 255], [22, 119, 255], 0.12) };
        let can_undo = self.hist_pos > 0;
        let can_redo = self.hist_pos + 1 < self.history.len();
        let can_long = self.can_long_shot();
        let rr_rad = m.f(10.0);
        // 分组分隔线：同一行里相邻控件间距明显大于普通间距时，在两控件中间画一条细竖线
        let sep_extra = (4.0 * m.sc).round() as i32;
        for pair in self.tb_hits.windows(2) {
            let (ra, ha) = (&pair[0].0, &pair[0].1);
            let (rb, _) = (&pair[1].0, &pair[1].1);
            if (ra.top - rb.top).abs() > 2 {
                continue;
            }
            let gap = rb.left - ra.right;
            if gap >= m.bgap + sep_extra - 1 {
                let lx = tx as f32 + ((ra.right + rb.left) as f32) / 2.0;
                let top = ty as f32 + ra.top as f32 + m.f(7.0);
                let bot = ty as f32 + ra.bottom as f32 - m.f(7.0);
                imgutil::fill_rect(img, lx - 0.5, top, 1.0, (bot - top).max(1.0), ring, if dark_tb { 0.20 } else { 0.14 });
                let _ = ha;
            }
        }
        for (r, hit) in &self.tb_hits {
            let rr = RECT { left: tx + r.left, top: ty + r.top, right: tx + r.right, bottom: ty + r.bottom };
            let rw = (rr.right - rr.left) as f32;
            let rh = (rr.bottom - rr.top) as f32;
            let cx = rr.left as f32 + rw / 2.0;
            let cy = rr.top as f32 + rh / 2.0;
            let hovered = self.hover_hit == Some(*hit);
            match hit {
                Hit::Grip => {
                    if hovered {
                        ui::glass_button(img, rr.left as f32, rr.top as f32, rw, rh, rr_rad, hov_top_bot.0, hov_top_bot.1, hov_top_bot.2, 0.0, None);
                    }
                    // 两列三点「⋮⋮」拖动把手
                    let gc = if hovered { fg_hover } else { fg };
                    let ga = if hovered { 0.95 } else { 0.55 };
                    let dxs = [-m.f(2.6), m.f(2.6)];
                    let dys = [-m.f(7.0), 0.0, m.f(7.0)];
                    for dxo in dxs {
                        for dyo in dys {
                            imgutil::dot(img, Pt::new(cx + dxo, cy + dyo), m.f(1.55), gc, ga);
                        }
                    }
                }
                Hit::Color(i) => {
                    let c = PALETTE[*i];
                    let sel = *i == self.color_idx;
                    let rad = if sel { m.f(11.0) } else { m.f(10.0) };
                    if sel {
                        imgutil::dot(img, Pt::new(cx, cy), m.f(14.5), ui::ACCENT, 0.95);
                    } else if hovered {
                        imgutil::dot(img, Pt::new(cx, cy), m.f(13.5), ring, if dark_tb { 0.24 } else { 0.12 });
                    }
                    imgutil::dot(img, Pt::new(cx, cy), rad, c, 1.0);
                    imgutil::stroke_round_circle(img, cx, cy, rad, ring, 1.0, ring_a);
                }
                Hit::Tool(t) => {
                    let active = *t == self.tool;
                    if active {
                        ui::glass_button(img, rr.left as f32, rr.top as f32, rw, rh, rr_rad, [70, 156, 255], [22, 119, 255], 1.0, 0.20, Some((ui::ACCENT, 0.28)));
                    } else if hovered {
                        ui::glass_button(img, rr.left as f32, rr.top as f32, rw, rh, rr_rad, hov_top_bot.0, hov_top_bot.1, hov_top_bot.2, 0.0, None);
                    }
                    let col = if active { [255, 255, 255] } else if hovered { fg_hover } else { fg };
                    ui::draw_icon(img, tool_icon(*t), cx, cy, m.icon, col, 1.0);
                }
                Hit::Width => {
                    let pop_open = self.width_pop_open;
                    if pop_open || hovered {
                        ui::glass_button(img, rr.left as f32, rr.top as f32, rw, rh, rr_rad, hov_top_bot.0, hov_top_bot.1, hov_top_bot.2, 0.0, None);
                    }
                    if pop_open {
                        imgutil::stroke_round_rect(img, rr.left as f32 + 0.5, rr.top as f32 + 0.5, rw - 1.0, rh - 1.0, rr_rad, ui::ACCENT, 1.6, 0.95);
                    }
                    let wcol = if pop_open { fg_hover } else if hovered { fg_hover } else { fg };
                    let th = m.f((1.6 + (self.active_width_idx() as f32) * 1.6).min(8.0));
                    imgutil::line(img, Pt::new(cx - m.f(13.0), cy), Pt::new(cx + m.f(8.0), cy), wcol, th, 1.0);
                    imgutil::dot(img, Pt::new(cx + m.f(14.0), cy), m.f(2.4), wcol, 0.9);
                }
                Hit::Mode => {
                    let active = self.tool == Tool::Mosaic;
                    if active {
                        ui::glass_button(img, rr.left as f32, rr.top as f32, rw, rh, rr_rad, [22, 119, 255], [22, 119, 255], if dark_tb { 0.26 } else { 0.16 }, 0.0, None);
                        imgutil::stroke_round_rect(img, rr.left as f32 + 0.5, rr.top as f32 + 0.5, rw - 1.0, rh - 1.0, rr_rad, ui::ACCENT, 1.4, 0.95);
                    } else if hovered {
                        ui::glass_button(img, rr.left as f32, rr.top as f32, rw, rh, rr_rad, hov_top_bot.0, hov_top_bot.1, hov_top_bot.2, 0.0, None);
                    } else {
                        imgutil::stroke_round_rect(img, rr.left as f32 + 0.5, rr.top as f32 + 0.5, rw - 1.0, rh - 1.0, rr_rad, ring, 1.2, ring_a * 0.72);
                    }
                    let mcol = if active { if dark_tb { [190, 222, 255] } else { ui::ACCENT } } else if hovered { fg_hover } else { fg };
                    ui::draw_text_c(img, cx, cy, self.mosaic_mode.label(), "微软雅黑", m.f(13.0), mcol, 1.0);
                }
                Hit::MosaicKind => {
                    let active = self.tool == Tool::Mosaic;
                    if active {
                        imgutil::stroke_round_rect(img, rr.left as f32 + 0.5, rr.top as f32 + 0.5, rw - 1.0, rh - 1.0, rr_rad, ui::ACCENT, 1.4, 0.95);
                    } else if hovered {
                        ui::glass_button(img, rr.left as f32, rr.top as f32, rw, rh, rr_rad, hov_top_bot.0, hov_top_bot.1, hov_top_bot.2, 0.0, None);
                    } else {
                        imgutil::stroke_round_rect(img, rr.left as f32 + 0.5, rr.top as f32 + 0.5, rw - 1.0, rh - 1.0, rr_rad, ring, 1.2, ring_a * 0.72);
                    }
                    let mcol = if active { if dark_tb { [190, 222, 255] } else { ui::ACCENT } } else if hovered { fg_hover } else { fg };
                    ui::draw_text_c(img, cx, cy, if self.mosaic_brush { "涂抹" } else { "框选" }, "微软雅黑", m.f(13.0), mcol, 1.0);
                }
                _ => {
                    let (icon, enabled) = match hit {
                        Hit::Undo => (Icon::Undo, can_undo),
                        Hit::Redo => (Icon::Redo, can_redo),
                        Hit::Copy => (Icon::Copy, true),
                        Hit::Save => (Icon::Save, true),
                        Hit::Pin => (Icon::Pin, true),
                        Hit::Ocr => (Icon::Ocr, true),
                        Hit::Long => (Icon::Scroll, can_long),
                        Hit::Wm => (Icon::Clock, true),
                        _ => (Icon::Select, true),
                    };
                    let active = matches!(hit, Hit::Wm) && self.wm_visible;
                    if active && enabled {
                        ui::glass_button(img, rr.left as f32, rr.top as f32, rw, rh, rr_rad, [70, 156, 255], [22, 119, 255], 1.0, 0.20, Some((ui::ACCENT, 0.28)));
                    } else if hovered && enabled {
                        ui::glass_button(img, rr.left as f32, rr.top as f32, rw, rh, rr_rad, hov_top_bot.0, hov_top_bot.1, hov_top_bot.2, 0.0, None);
                    }
                    let col = if active && enabled { [255, 255, 255] } else if !enabled { fg_dis } else if hovered { fg_hover } else { fg };
                    ui::draw_icon(img, icon, cx, cy, m.icon, col, if enabled { 1.0 } else { 0.6 });
                }
            }
        }
    }
    fn draw_confirm(&self, img: &mut RgbaImage) {
        // 确认 / 取消：无填充，只有彩色圆环 + 同色图标，中间完全透明
        let m = &self.m;
        let r = m.cfm_btn as f32 / 2.0 - m.f(1.5);
        let okx = (self.ok_hit.left + self.ok_hit.right) as f32 / 2.0;
        let oky = (self.ok_hit.top + self.ok_hit.bottom) as f32 / 2.0;
        let cax = (self.cancel_hit.left + self.cancel_hit.right) as f32 / 2.0;
        let cay = (self.cancel_hit.top + self.cancel_hit.bottom) as f32 / 2.0;
        let ring_w = m.f(2.6);
        let ok_c = [34, 197, 94];
        let ca_c = [229, 72, 77];
        // ✓ 确认：绿色细圆环 + 绿色对勾
        if self.hover_confirm == 1 {
            imgutil::glow_round(img, okx - r, oky - r, r * 2.0, r * 2.0, r, ok_c, m.f(4.5), 0.40);
        }
        // 极淡的暗色衬底，保证亮背景上也能看清（不是填充）
        imgutil::stroke_round_circle(img, okx + 0.8, oky + 1.4, r, [0, 0, 0], ring_w + m.f(1.6), 0.22);
        imgutil::stroke_round_circle(img, okx, oky, r, ok_c, ring_w, 1.0);
        ui::draw_icon(img, Icon::Check, okx, oky, m.f(26.0), ok_c, 1.0);
        // ✕ 取消：红色细圆环 + 红色叉
        if self.hover_confirm == 2 {
            imgutil::glow_round(img, cax - r, cay - r, r * 2.0, r * 2.0, r, ca_c, m.f(4.5), 0.40);
        }
        imgutil::stroke_round_circle(img, cax + 0.8, cay + 1.4, r, [0, 0, 0], ring_w + m.f(1.6), 0.22);
        imgutil::stroke_round_circle(img, cax, cay, r, ca_c, ring_w, 1.0);
        ui::draw_icon(img, Icon::Close, cax, cay, m.f(23.0), ca_c, 1.0);
    }

    /// 悬停控件的名称提示（鼠标停在图标上时显示“是什么 + 怎么用”）
    fn hover_tooltip(&self) -> Option<(RECT, String, String)> {
        if self.drag.is_some() || self.edit.is_some() || self.width_pop_open {
            return None;
        }
        if let Some(hit) = self.hover_hit {
            if let Some((r, _)) = self.tb_hits.iter().find(|(_, h)| *h == hit) {
                let rr = RECT { left: self.tb_x + r.left, top: self.tb_y + r.top, right: self.tb_x + r.right, bottom: self.tb_y + r.bottom };
                let (title, hint) = self.hit_tooltip(hit);
                return Some((rr, title, hint));
            }
        }
        if self.hover_confirm == 1 {
            return Some((self.ok_hit, "完成".into(), "Enter".into()));
        }
        if self.hover_confirm == 2 {
            return Some((self.cancel_hit, "取消".into(), "Esc".into()));
        }
        None
    }

    fn hit_tooltip(&self, hit: Hit) -> (String, String) {
        match hit {
            Hit::Grip => ("拖动工具栏".into(), "按住拖到任意位置".into()),
            Hit::Tool(t) => (t.label().to_string(), t.tip().to_string()),
            Hit::Color(i) => {
                let c = PALETTE[i.min(PALETTE.len() - 1)];
                (format!("颜色 #{}", format!("{:02X}{:02X}{:02X}", c[0], c[1], c[2])), String::new())
            }
            Hit::Width => ("线条粗细".into(), if self.selected.and_then(|i| self.shapes.get(i)).map(|s| shape_width_index(s).is_some()).unwrap_or(false) { "点击选预设，直接改选中图形".into() } else { "点击选预设；[ / ] 切换".into() }),
            Hit::Mode => (format!("马赛克：{}", self.mosaic_mode.label()), "点击切换 像素化/模糊/纯色".into()),
            Hit::MosaicKind => (format!("马赛克方式：{}", if self.mosaic_brush { "涂抹" } else { "框选" }), "点击切换 涂抹 / 框选".into()),
            Hit::Undo => ("撤销".into(), "Ctrl+Z".into()),
            Hit::Redo => ("重做".into(), "Ctrl+Y".into()),
            Hit::Copy => ("复制到剪贴板".into(), "Ctrl+C".into()),
            Hit::Save => ("保存为文件".into(), "Ctrl+S".into()),
            Hit::Pin => ("贴到屏幕".into(), "Ctrl+P".into()),
            Hit::Ocr => ("离线文字识别".into(), "OCR".into()),
            Hit::Long => ("转为长截图".into(), if self.can_long_shot() { "对当前选区滚动拼接 · Ctrl+L".into() } else { "当前已是长截图".into() }),
            Hit::Wm => ("显示 / 隐藏时间戳".into(), "选择工具下可拖动位置".into()),
            Hit::Done => ("完成".into(), "Enter".into()),
            Hit::Cancel => ("取消".into(), "Esc".into()),
        }
    }

    fn draw_tooltip(&self, img: &mut RgbaImage) {
        let Some((anchor, title, hint)) = self.hover_tooltip() else { return };
        let m = &self.m;
        let fs_t = m.f(12.5);
        let fs_h = m.f(11.0);
        let (tw, th) = ui::text_size(&title, "微软雅黑", fs_t);
        let (hw, hh) = if hint.is_empty() { (0.0, 0.0) } else { ui::text_size(&hint, "微软雅黑", fs_h) };
        let pad_x = m.f(11.0);
        let pad_y = m.f(6.0);
        let inner_gap = if hint.is_empty() { 0.0 } else { m.f(10.0) };
        let bw = tw + inner_gap + hw + pad_x * 2.0;
        let bh = th.max(hh) + pad_y * 2.0;
        let acx = (anchor.left + anchor.right) as f32 / 2.0;
        let mut bx = acx - bw / 2.0;
        bx = bx.clamp(4.0, (self.mw as f32 - bw - 4.0).max(4.0));
        // 优先放在控件上方；上方放不下改放下方
        let mut by = anchor.top as f32 - m.f(7.0) - bh;
        if by < 4.0 {
            by = anchor.bottom as f32 + m.f(7.0);
        }
        by = by.clamp(4.0, (self.mh as f32 - bh - 4.0).max(4.0));
        ui::glass_card(img, bx, by, bw, bh, m.f(8.0), [255, 255, 255], 0.97, m.f(5.0), m.f(3.0));
        let cy = by + bh / 2.0;
        ui::draw_text_l(img, (bx + pad_x) as i32, cy, &title, "微软雅黑", fs_t, ui::TEXT, 1.0);
        if !hint.is_empty() {
            ui::draw_text_l(img, (bx + pad_x + tw + inner_gap) as i32, cy, &hint, "微软雅黑", fs_h, ui::TEXT_DIM, 1.0);
        }
    }
    // ---------------- 交互 ----------------

    fn on_capture_lost(&mut self) {
        // 拖动过程中失去鼠标捕获（Alt+Tab 等）：取消本次拖动并复位预览
        if self.drag.take().is_some() {
            self.preview = None;
            self.preview_sel = None;
            self.draw_frame();
        }
    }

    fn on_mouse_move(&mut self, lx: i32, ly: i32) {
        if let Some(d) = self.drag {
            match d.kind {
                DragKind::Shape => {
                    let p = self.to_canvas(lx, ly);
                    if self.tool == Tool::Mosaic && self.mosaic_brush {
                        // 涂抹：累积笔迹点
                        if let Some(Shape::MosaicStroke { pts, .. }) = self.preview.as_mut() {
                            let last = *pts.last().unwrap_or(&d.start);
                            if (p.x - last.x).hypot(p.y - last.y) >= 2.0 {
                                pts.push(p);
                            }
                        } else {
                            self.preview = self.make_shape(self.tool, d.start, p);
                        }
                    } else {
                        self.preview = self.make_shape(self.tool, d.start, p);
                    }
                    self.draw_frame();
                }
                DragKind::Move(i) => {
                    let p = self.to_canvas(lx, ly);
                    let (dx, dy) = (p.x - d.start.x, p.y - d.start.y);
                    if dx != 0.0 || dy != 0.0 {
                        self.drag = Some(DragState { start: p, kind: DragKind::Move(i) });
                        self.shape_mut(i, |s| s.translate(dx, dy));
                        self.recompute();
                    }
                }
                DragKind::ResizeText(i, s0) => {
                    let p = self.to_canvas(lx, ly);
                    let new_size = (s0 + (p.x - d.start.x) * 0.35).clamp(8.0, 240.0);
                    self.shape_mut(i, |s| {
                        if let Shape::Text { size, .. } = s {
                            *size = new_size;
                        }
                    });
                    self.recompute();
                }
                DragKind::Wm => {
                    let p = self.to_canvas(lx, ly);
                    let (dx, dy) = (p.x - d.start.x, p.y - d.start.y);
                    if dx.abs() >= 0.5 || dy.abs() >= 0.5 {
                        self.drag = Some(DragState { start: p, kind: DragKind::Wm });
                        let iw = self.canvas_w();
                        let ih = self.canvas_h();
                        let (lw, lh) = self.wm_layer.as_ref().map(|l| (l.width() as i32, l.height() as i32)).unwrap_or((0, 0));
                        let nx = (self.wm_pos.0 as f32 + dx).round() as i32;
                        let ny = (self.wm_pos.1 as f32 + dy).round() as i32;
                        self.wm_pos.0 = nx.clamp(-lw + 40, iw - 40);
                        self.wm_pos.1 = ny.clamp(-lh + 24, ih - 24);
                        // 手动拖过后记录新的锚角与偏移，之后调整选区时水印会跟着新的锚角走
                        self.wm_reanchor_from_pos();
                        self.recompute();
                    }
                }
                DragKind::SelMove => {
                    let dx = lx - d.start.x as i32;
                    let dy = ly - d.start.y as i32;
                    if dx != 0 || dy != 0 {
                        let (w, h) = (self.sel.right - self.sel.left, self.sel.bottom - self.sel.top);
                        let nx = (self.sel.left + dx).clamp(0, (self.mw - w).max(0));
                        let ny = (self.sel.top + dy).clamp(0, (self.mh - h).max(0));
                        let (mx, my) = (nx - self.sel.left, ny - self.sel.top);
                        if mx != 0 || my != 0 {
                            self.drag = Some(DragState { start: Pt::new(lx as f32, ly as f32), kind: DragKind::SelMove });
                            self.sel = RECT { left: nx, top: ny, right: nx + w, bottom: ny + h };
                            for s in self.shapes.iter_mut() {
                                s.translate(-mx as f32, -my as f32);
                            }
                            // 水印锚定在选区上：选区整体平移时画布尺寸不变，水印随选区一起移动
                            // （不再按屏幕位置扣减，避免被拖出画面）
                            self.sync_sel();
                            self.wm_apply_anchor();
                            self.recompute();
                        }
                    }
                }
                DragKind::SelResize(mask) => {
                    let mut l = self.sel.left;
                    let mut t = self.sel.top;
                    let mut r = self.sel.right;
                    let mut b = self.sel.bottom;
                    if mask & 1 != 0 {
                        l = lx;
                    }
                    if mask & 2 != 0 {
                        r = lx;
                    }
                    if mask & 4 != 0 {
                        t = ly;
                    }
                    if mask & 8 != 0 {
                        b = ly;
                    }
                    // 夹在窗口内 + 保证最小尺寸
                    if mask & 1 != 0 {
                        l = l.clamp(0, (r - MIN_SEL).max(0));
                    } else {
                        r = r.clamp((l + MIN_SEL).min(self.mw), self.mw);
                    }
                    if mask & 4 != 0 {
                        t = t.clamp(0, (b - MIN_SEL).max(0));
                    } else {
                        b = b.clamp((t + MIN_SEL).min(self.mh), self.mh);
                    }
                    let ns = RECT { left: l.max(0), top: t.max(0), right: r.min(self.mw), bottom: b.min(self.mh) };
                    if ns.right - ns.left < MIN_SEL {
                        return;
                    }
                    if ns.bottom - ns.top < MIN_SEL {
                        return;
                    }
                    let (dx, dy) = (ns.left - self.sel.left, ns.top - self.sel.top);
                    if !rect_eq(ns, self.sel) {
                        if dx != 0 || dy != 0 {
                            for s in self.shapes.iter_mut() {
                                s.translate(-dx as f32, -dy as f32);
                            }
                        }
                        self.sel = ns;
                        self.sync_sel();
                        // 选区四边变化后按锚点重算水印：水印始终贴着自己所在一侧的边，不会留在旧位置/跑出画面
                        self.wm_apply_anchor();
                        self.recompute();
                    }
                }
                DragKind::NewSel => {
                    let sx = d.start.x as i32;
                    let sy = d.start.y as i32;
                    let r = norm_rect(sx.clamp(0, self.mw), sy.clamp(0, self.mh), lx.clamp(0, self.mw), ly.clamp(0, self.mh));
                    self.preview_sel = Some(r);
                    self.draw_frame();
                }
                DragKind::TbDrag => {
                    let dx = lx - d.start.x as i32;
                    let dy = ly - d.start.y as i32;
                    if dx != 0 || dy != 0 {
                        self.drag = Some(DragState { start: Pt::new(lx as f32, ly as f32), kind: DragKind::TbDrag });
                        let max_x = (self.mw - self.tb_w - 6).max(6);
                        let max_y = (self.mh - self.tb_h - 6).max(6);
                        let nx = (self.tb_x + dx).clamp(6, max_x);
                        let ny = (self.tb_y + dy).clamp(6, max_y);
                        self.tb_off.0 += nx - self.tb_x;
                        self.tb_off.1 += ny - self.tb_y;
                        self.layout_chrome();
                        self.draw_frame();
                    }
                }
            }
            return;
        }
        // 非拖动：悬停态刷新
        let pwh = self.width_pop_at(lx, ly);
        let nh = if pwh.is_some() { None } else { self.hit_toolbar(lx, ly) };
        let nc = if pwh.is_some() { 0 } else { self.confirm_hover(lx, ly) };
        let ne = if pwh.is_none() && nh.is_none() && nc == 0 { self.edge_hit(lx, ly) } else { 0 };
        if nh != self.hover_hit || nc != self.hover_confirm || ne != self.hover_edge || pwh != self.width_pop_hover {
            self.hover_hit = nh;
            self.hover_confirm = nc;
            self.hover_edge = ne;
            self.width_pop_hover = pwh;
            self.draw_frame();
            unsafe {
                win::set_cursor(self.cursor_for_state());
            }
        }
    }

    fn shape_mut(&mut self, i: usize, f: impl FnOnce(&mut Shape)) {
        if let Some(s) = self.shapes.get_mut(i) {
            f(s);
        }
    }

    fn make_shape(&self, tool: Tool, a: Pt, b: Pt) -> Option<Shape> {
        match tool {
            Tool::Rect => Some(Shape::Rect { r: RectI::from_pts(a, b), color: self.color, width: self.width_px() }),
            Tool::Ellipse => Some(Shape::Ellipse { r: RectI::from_pts(a, b), color: self.color, width: self.width_px() }),
            Tool::Arrow => Some(Shape::Arrow { p0: a, p1: b, color: self.color, width: self.width_px() }),
            Tool::Pen => Some(Shape::Pen { pts: vec![a, b], color: self.color, width: self.width_px() }),
            Tool::Highlighter => Some(Shape::Highlighter { pts: vec![a, b], color: self.color, width: (self.width_px() * 4.0).max(12.0) }),
            Tool::Mosaic => {
                if self.mosaic_brush {
                    Some(Shape::MosaicStroke { pts: vec![a], radius: self.brush_radius(), mode: self.mosaic_mode })
                } else {
                    Some(Shape::Mosaic { r: RectI::from_pts(a, b), mode: self.mosaic_mode })
                }
            }
            Tool::Spotlight => Some(Shape::Spotlight { r: RectI::from_pts(a, b) }),
            Tool::Magnifier => Some(Shape::Magnifier { r: RectI::from_pts(a, b), zoom: 2.5 }),
            _ => None,
        }
    }

    fn on_lbutton_down(&mut self, lx: i32, ly: i32) -> Option<EditorAction> {
        if self.edit.is_some() {
            self.commit_text(false);
            return None;
        }
        // 0) 线条粗细预设面板打开时：点选项生效；点按钮自身收起；点别处先收起再走正常流程
        if self.width_pop_open {
            if let Some(idx) = self.width_pop_at(lx, ly) {
                self.width_pop_open = false;
                self.width_pop_hover = None;
                self.set_width_preset(idx);
                return None;
            }
            let on_btn = self.tb_hits.iter().find(|(_, h)| *h == Hit::Width).map(|(r, _)| lx >= self.tb_x + r.left && lx < self.tb_x + r.right && ly >= self.tb_y + r.top && ly < self.tb_y + r.bottom).unwrap_or(false);
            self.width_pop_open = false;
            self.width_pop_hover = None;
            self.draw_frame();
            if on_btn {
                return None;
            }
        }
        // 1) 确认 / 取消
        match self.confirm_hover(lx, ly) {
            1 => return Some(EditorAction::Done),
            2 => return Some(EditorAction::Close),
            _ => {}
        }
        // 2) 悬浮工具栏
        if let Some(hit) = self.hit_toolbar(lx, ly) {
            if hit == Hit::Grip {
                self.drag = Some(DragState { start: Pt::new(lx as f32, ly as f32), kind: DragKind::TbDrag });
                unsafe {
                    SetCapture(self.hwnd);
                    win::set_cursor(win::cursor_size_all());
                }
                return None;
            }
            return self.on_toolbar(hit);
        }
        // 3) 选区边框 / 四角：调整截图范围
        let mask = self.edge_hit(lx, ly);
        if mask != 0 {
            self.drag = Some(DragState { start: Pt::new(lx as f32, ly as f32), kind: DragKind::SelResize(mask) });
            unsafe {
                SetCapture(self.hwnd);
                win::set_cursor(resize_cursor(mask));
            }
            return None;
        }
        // 4) 选区内部：绘制 / 选择
        if lx > self.sel.left && lx < self.sel.right && ly > self.sel.top && ly < self.sel.bottom {
            let p = self.to_canvas(lx, ly);
            let had_sel = self.selected.take().is_some();
            match self.tool {
                Tool::Select => {
                    // 优先拖动时间戳
                    if let Some((wx, wy, ww, wh)) = self.wm_rect_canvas() {
                        if p.x >= wx && p.y >= wy && p.x <= wx + ww && p.y <= wy + wh {
                            self.drag = Some(DragState { start: p, kind: DragKind::Wm });
                            unsafe {
                                SetCapture(self.hwnd);
                            }
                            if had_sel {
                                self.draw_frame();
                            }
                            return None;
                        }
                    }
                    for i in (0..self.shapes.len()).rev() {
                        if let Shape::Text { size, .. } = &self.shapes[i] {
                            if let Some((hx, hy)) = self.shapes[i].text_handle() {
                                let hx = self.sel.left as f32 + hx * self.zoom;
                                let hy = self.sel.top as f32 + hy * self.zoom;
                                if (lx as f32 - hx).abs() <= 12.0 && (ly as f32 - hy).abs() <= 12.0 {
                                    self.selected = Some(i);
                                    self.drag = Some(DragState { start: p, kind: DragKind::ResizeText(i, *size) });
                                    self.sync_width_from_selected();
                                    unsafe {
                                        SetCapture(self.hwnd);
                                    }
                                    self.draw_frame();
                                    return None;
                                }
                            }
                        }
                        if self.shapes[i].hit(p) {
                            self.selected = Some(i);
                            self.sync_width_from_selected();
                            self.drag = Some(DragState { start: p, kind: DragKind::Move(i) });
                            unsafe {
                                SetCapture(self.hwnd);
                            }
                            // 立即画出选中反馈（外框 + 手柄），无需等到拖动
                            self.draw_frame();
                            return None;
                        }
                    }
                    // 空白处：整体移动选区
                    if self.allow_resize {
                        self.drag = Some(DragState { start: Pt::new(lx as f32, ly as f32), kind: DragKind::SelMove });
                        unsafe {
                            SetCapture(self.hwnd);
                            win::set_cursor(win::cursor_size_all());
                        }
                        if had_sel {
                            self.draw_frame();
                        }
                    } else if had_sel {
                        self.draw_frame();
                    }
                }
                Tool::Number => {
                    let sh = Shape::Number { pos: p, num: self.number_next, color: self.color };
                    self.number_next += 1;
                    self.shapes.push(sh);
                    self.push_history();
                    self.recompute();
                }
                Tool::Text => {
                    self.start_text_edit(p);
                }
                _ => {
                    self.drag = Some(DragState { start: p, kind: DragKind::Shape });
                    self.preview = self.make_shape(self.tool, p, p);
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.draw_frame();
                }
            }
            return None;
        }
        // 5) 选区外空白：重新框选
        if self.allow_resize {
            self.drag = Some(DragState { start: Pt::new(lx as f32, ly as f32), kind: DragKind::NewSel });
            self.preview_sel = Some(RECT { left: lx, top: ly, right: lx, bottom: ly });
            unsafe {
                SetCapture(self.hwnd);
            }
            self.draw_frame();
            return None;
        }
        None
    }

    fn on_lbutton_up(&mut self, lx: i32, ly: i32) {
        let Some(d) = self.drag.take() else { return };
        unsafe {
            ReleaseCapture();
        }
        match d.kind {
            DragKind::Shape => {
                let p = self.to_canvas(lx, ly);
                if let Some(mut sh) = self.preview.take() {
                    match &mut sh {
                        Shape::Pen { pts, .. } | Shape::Highlighter { pts, .. } => {
                            if pts.len() >= 2 {
                                let last = pts.len() - 1;
                                pts[last] = p;
                            }
                            if pts.len() > 2 {
                                let mut simp = Vec::with_capacity(pts.len());
                                simp.push(pts[0]);
                                for &q in &pts[1..] {
                                    let l = *simp.last().unwrap();
                                    if (q.x - l.x).abs() + (q.y - l.y).abs() >= 1.5 || (q.x - p.x).abs() + (q.y - p.y).abs() < 0.01 {
                                        simp.push(q);
                                    }
                                }
                                *pts = simp;
                            }
                        }
                        Shape::Arrow { p1, .. } => *p1 = p,
                        Shape::MosaicStroke { pts, .. } => {
                            let last = *pts.last().unwrap_or(&p);
                            if (p.x - last.x).hypot(p.y - last.y) >= 1.0 {
                                pts.push(p);
                            }
                        }
                        _ => {}
                    }
                    let keep = match &sh {
                        Shape::Rect { r, .. } | Shape::Ellipse { r, .. } | Shape::Mosaic { r, .. } | Shape::Spotlight { r } | Shape::Magnifier { r, .. } => r.w >= 4 && r.h >= 4,
                        Shape::Arrow { p0, p1, .. } => ((p1.x - p0.x).powi(2) + (p1.y - p0.y).powi(2)).sqrt() >= 5.0,
                        Shape::Pen { pts, .. } | Shape::Highlighter { pts, .. } => pts.len() >= 2,
                        Shape::MosaicStroke { pts, .. } => !pts.is_empty(),
                        _ => true,
                    };
                    if keep {
                        let is_sized = matches!(
                            sh,
                            Shape::Rect { .. } | Shape::Ellipse { .. } | Shape::Arrow { .. } | Shape::Pen { .. } | Shape::Highlighter { .. } | Shape::MosaicStroke { .. }
                        );
                        self.shapes.push(sh);
                        if is_sized {
                            // 自动选中刚画完的图形：此时调粗细/颜色直接作用于它，不用再切选择工具去点
                            self.selected = Some(self.shapes.len() - 1);
                        }
                        self.push_history();
                        self.recompute();
                    } else {
                        self.canvas_dirty = true;
                        self.draw_frame();
                    }
                } else {
                    self.canvas_dirty = true;
                    self.draw_frame();
                }
            }
            DragKind::Move(_) | DragKind::ResizeText(..) => {
                self.push_history();
                self.recompute();
            }
            DragKind::Wm => {
                self.recompute();
            }
            DragKind::TbDrag => {
                self.draw_frame();
            }
            DragKind::SelMove | DragKind::SelResize(_) => {
                self.sync_sel();
                self.recompute();
            }
            DragKind::NewSel => {
                let r = self.preview_sel.take();
                if let Some(r) = r {
                    if r.right - r.left >= 16 && r.bottom - r.top >= 16 {
                        // 新选区：清空旧标注与旧时间戳位置
                        self.sel = r;
                        self.shapes.clear();
                        self.history = vec![Vec::new()];
                        self.hist_pos = 0;
                        self.selected = None;
                        self.number_next = 1;
                        self.sync_sel();
                        if self.wm_visible {
                            let cfg = self.wm_cfg.clone();
                            self.compute_watermark_layer(&cfg);
                        }
                        self.recompute();
                        return;
                    }
                }
                self.draw_frame();
            }
        }
    }

    fn on_rbutton_down(&mut self, lx: i32, ly: i32) -> Option<EditorAction> {
        if self.edit.is_some() {
            self.commit_text(false);
            return None;
        }
        if self.width_pop_open {
            self.width_pop_open = false;
            self.width_pop_hover = None;
            self.draw_frame();
            return None;
        }
        if self.preview.is_some() || self.drag.is_some() {
            self.drag = None;
            self.preview = None;
            self.preview_sel = None;
            unsafe {
                ReleaseCapture();
            }
            self.draw_frame();
            return None;
        }
        if self.tool != Tool::Select {
            self.tool = Tool::Select;
            self.selected = None;
            self.layout_chrome();
            self.draw_frame();
            return None;
        }
        // 「选择」工具下右键选区外 = 取消截图
        let inside = lx > self.sel.left && lx < self.sel.right && ly > self.sel.top && ly < self.sel.bottom;
        if !inside {
            return Some(EditorAction::Close);
        }
        None
    }

    fn on_key(&mut self, vk: i32) -> Option<EditorAction> {
        let ctrl = win::ctrl_down();
        let shift = win::shift_down();
        if ctrl {
            match vk {
                x if x == VK_Z as i32 => {
                    if shift {
                        self.redo();
                    } else {
                        self.undo();
                    }
                    return None;
                }
                x if x == VK_Y as i32 => {
                    self.redo();
                    return None;
                }
                x if x == VK_C as i32 => return Some(EditorAction::Copy),
                x if x == VK_S as i32 => return Some(EditorAction::Save),
                x if x == VK_P as i32 => return Some(EditorAction::Pin),
                x if x == 0x4C => {
                    // Ctrl+L：按当前选区直接开始长截图
                    if self.can_long_shot() {
                        return Some(EditorAction::LongShot);
                    }
                    return None;
                }
                _ => {}
            }
        }
        match vk {
            x if x == VK_ESCAPE as i32 => {
                if self.width_pop_open {
                    self.width_pop_open = false;
                    self.width_pop_hover = None;
                    self.draw_frame();
                } else if self.drag.take().is_some() {
                    self.preview = None;
                    self.preview_sel = None;
                    unsafe {
                        ReleaseCapture();
                    }
                    self.draw_frame();
                } else {
                    return Some(EditorAction::Close);
                }
            }
            x if x == VK_RETURN as i32 => {
                return Some(EditorAction::Done);
            }
            x if x == VK_DELETE as i32 => {
                if let Some(i) = self.selected.take() {
                    if i < self.shapes.len() {
                        self.shapes.remove(i);
                        self.push_history();
                        self.recompute();
                    }
                }
            }
            x if x == VK_OEM_4 as i32 => {
                let cur = self.active_width_idx();
                if cur > 0 {
                    self.set_width_preset(cur - 1);
                } else {
                    self.draw_frame();
                }
            }
            x if x == VK_OEM_6 as i32 => {
                let cur = self.active_width_idx();
                if cur + 1 < WIDTHS.len() {
                    self.set_width_preset(cur + 1);
                } else {
                    self.draw_frame();
                }
            }
            _ => {}
        }
        None
    }

    fn on_toolbar(&mut self, hit: Hit) -> Option<EditorAction> {
        crate::app::breadcrumb(&format!("editor toolbar {:?}", hit));
        if !matches!(hit, Hit::Width) {
            self.width_pop_open = false;
        }
        match hit {
            Hit::Grip => {}
            Hit::Tool(t) => {
                self.tool = t;
                self.selected = None;
                self.layout_chrome();
                self.draw_frame();
            }
            Hit::Color(i) => {
                self.color_idx = i;
                self.color = PALETTE[i];
                let mut changed = false;
                if let Some(si) = self.selected {
                    if let Some(sh) = self.shapes.get_mut(si) {
                        let col: Option<&mut [u8; 3]> = match sh {
                            Shape::Rect { color, .. }
                            | Shape::Ellipse { color, .. }
                            | Shape::Arrow { color, .. }
                            | Shape::Pen { color, .. }
                            | Shape::Highlighter { color, .. }
                            | Shape::Text { color, .. }
                            | Shape::Number { color, .. } => Some(color),
                            _ => None,
                        };
                        if let Some(c) = col {
                            if *c != self.color {
                                *c = self.color;
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    self.push_history();
                    self.recompute();
                } else {
                    self.draw_frame();
                }
            }
            Hit::Width => {
                self.width_pop_open = !self.width_pop_open;
                self.width_pop_hover = None;
                self.layout_width_popup();
                self.draw_frame();
            }
            Hit::Mode => {
                self.mosaic_mode = match self.mosaic_mode {
                    MosaicMode::Pixelate => MosaicMode::Blur,
                    MosaicMode::Blur => MosaicMode::Solid,
                    MosaicMode::Solid => MosaicMode::Pixelate,
                };
                if self.tool != Tool::Mosaic {
                    self.tool = Tool::Mosaic;
                    self.layout_chrome();
                }
                self.draw_frame();
            }
            Hit::MosaicKind => {
                self.mosaic_brush = !self.mosaic_brush;
                self.draw_frame();
            }
            Hit::Undo => self.undo(),
            Hit::Redo => self.redo(),
            Hit::Copy => return Some(EditorAction::Copy),
            Hit::Save => return Some(EditorAction::Save),
            Hit::Pin => return Some(EditorAction::Pin),
            Hit::Ocr => return Some(EditorAction::Ocr),
            Hit::Long => {
                if self.can_long_shot() {
                    return Some(EditorAction::LongShot);
                }
                return None;
            }
            Hit::Wm => return Some(EditorAction::ToggleWm),
            Hit::Done => return Some(EditorAction::Done),
            Hit::Cancel => return Some(EditorAction::Close),
        }
        unsafe {
            win::set_cursor(self.cursor_for_state());
        }
        None
    }

    // ---------------- 文字输入 ----------------
    fn start_text_edit(&mut self, p: Pt) {
        self.commit_text(false);
        unsafe {
            let ix = self.sel.left + (p.x * self.zoom).round() as i32;
            let iy = self.sel.top + (p.y * self.zoom).round() as i32;
            let w = ((260.0 * self.zoom) as i32).max(220);
            let h = ((self.text_size * self.zoom * 1.55) as i32).max(36);
            let ix = ix.clamp(0, (self.mw - w - 4).max(0));
            let iy = iy.clamp(0, (self.mh - h - 4).max(0));
            let cls = win::wide("EDIT");
            let empty = win::wide("");
            let hwnd_edit = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                cls.as_ptr(),
                empty.as_ptr(),
                WS_POPUP | WS_VISIBLE | WS_TABSTOP | (ES_LEFT | ES_AUTOHSCROLL) as u32,
                self.mx + ix,
                self.my + iy,
                w,
                h,
                self.hwnd,
                null_mut(),
                win::hinstance(),
                null_mut(),
            );
            crate::app::dbg_log(&format!("st step1 created={:?} err={}", hwnd_edit, GetLastError()));
            if hwnd_edit.is_null() {
                return;
            }
            let font = win::create_font("微软雅黑", (self.text_size * self.zoom).max(14.0) as i32, false);
            SendMessageW(hwnd_edit, WM_SETFONT, font.0 as WPARAM, 1);
            crate::app::dbg_log("st step2 fontset");
            SendMessageW(hwnd_edit, EM_SETLIMITTEXT, 300, 0);
            let old = SetWindowLongPtrW(hwnd_edit, GWLP_WNDPROC, edit_sub_proc as usize as isize);
            EDIT_OLD_PROC.store(old, Ordering::Relaxed);
            crate::app::dbg_log("st step3 subclassed");
            SetForegroundWindow(self.hwnd);
            crate::app::dbg_log("st step4 fg");
            let prev = SetFocus(hwnd_edit);
            crate::app::dbg_log("st step5 focused");
            crate::app::dbg_log(&format!(
                "start_text_edit created={:?} rect=({},{},{},{}) old={:x} prev_focus={:?} focus_now={:?} err={}",
                hwnd_edit, self.mx + ix, self.my + iy, w, h, old, prev, GetFocus(), GetLastError()
            ));
            self.edit = Some(TextEdit { hwnd: hwnd_edit, _font: font });
            self.text_anchor = p;
            self.draw_frame();
        }
    }

    /// 是否可以把当前选区直接转为长截图（仅普通截图编辑器可用；长截图结果再过一遍没有意义）
    pub fn can_long_shot(&self) -> bool {
        (self.zoom - 1.0).abs() < 0.01
    }

    pub fn commit_text(&mut self, cancel: bool) {
        let Some(te) = self.edit.take() else { return };
        unsafe {
            let mut buf = vec![0u16; 512];
            let n = GetWindowTextW(te.hwnd, buf.as_mut_ptr(), 512);
            let text = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            EDIT_OLD_PROC.store(0, Ordering::Relaxed);
            DestroyWindow(te.hwnd);
            SetFocus(self.hwnd);
            let text = text.trim().to_string();
            crate::app::dbg_log(&format!("commit_text cancel={} n={} text={:?} shapes_before={}", cancel, n, text, self.shapes.len()));
            if !cancel && !text.is_empty() {
                let pad = (self.text_size * 0.22).ceil().max(4.0);
                let pos = Pt::new(self.text_anchor.x - pad, self.text_anchor.y - pad);
                self.shapes.push(Shape::Text { pos, text, color: self.color, size: self.text_size });
                self.push_history();
                self.recompute();
                crate::app::dbg_log(&format!("commit_text pushed shapes={} anchor=({},{})", self.shapes.len(), self.text_anchor.x, self.text_anchor.y));
            } else {
                self.draw_frame();
            }
        }
    }
}