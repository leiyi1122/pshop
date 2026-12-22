//! 应用主控：托盘、热键、命令分发、截图管线、编辑动作、贴图管理、OCR/录屏/长截图调度
#![allow(non_snake_case)]
use crate::annotate::Tool;
use crate::config::*;
use crate::editor::{Editor, EditorAction, EditorInit};
use crate::ocrwin::OcrWin;
use crate::overlay::{self, Overlay, OverlayKind, OverlayResult, Selection};
use crate::pin::{self, Pin};
use crate::scroll;
use crate::settings_ui::{self, SettingsUi};
use crate::tray_menu::{self, MenuItem};
use crate::ui::Icon;
use crate::win::{self, Timestamp};
use image::RgbaImage;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, ShellExecuteW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CLASS_MAIN: &str = "PShopMain";

pub const WM_TRAY: u32 = WM_APP + 1;
pub const WM_APP_CMD: u32 = WM_APP + 2;
pub const WM_OCR_DONE: u32 = WM_APP + 3;
pub const WM_SCROLL_DONE: u32 = WM_APP + 4;

pub const CMD_SCREENSHOT: u32 = 101;
pub const CMD_WINDOW: u32 = 102;
pub const CMD_FULLSCREEN: u32 = 103;
pub const CMD_SCROLL: u32 = 105;
pub const CMD_COLOR: u32 = 107;
pub const CMD_RULER: u32 = 108;
pub const CMD_PIN_CLIP: u32 = 109;
pub const CMD_SETTINGS: u32 = 110;
pub const CMD_TOGGLE_WM: u32 = 111;
pub const CMD_TOGGLE_WM_AUTO: u32 = 112;
pub const CMD_CLOSE_PINS: u32 = 113;
pub const CMD_OPEN_DIR: u32 = 114;
pub const CMD_QUIT: u32 = 115;
pub const CMD_WM_POS_NEXT: u32 = 116;
pub const CMD_WM_MODE_NEXT: u32 = 117;
pub const CMD_WM_POS_BASE: u32 = 120;
pub const CMD_WM_MODE_BASE: u32 = 130;
pub const CMD_MONITOR_BASE: u32 = 150;

thread_local! {
    static APP: RefCell<Option<App>> = RefCell::new(None);
    static MAIN_HWND: Cell<isize> = Cell::new(0);
}

pub struct App {
    pub settings: Settings,
    pub overlay: Option<Overlay>,
    pub editor: Option<Editor>,
    pub pins: HashMap<isize, Pin>,
    pub pin_group_counter: u32,
    pub settings_ui: Option<SettingsUi>,
    pub ocr_win: Option<OcrWin>,
    pub scrolling: bool,
}

pub fn dbg_log(s: &str) {
    if std::env::var_os("PSHOP_LOG").is_some() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(crate::config::exe_dir().join("pshop_debug.log")) {
            let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            let _ = writeln!(f, "[{}] {}", ms, s);
        }
    }
}

/// 崩溃/致命路径日志：不受 PSHOP_LOG 控制，始终写 pshop_crash.log（排查闪退用）
pub fn crash_log(s: &str) {
    use std::io::Write;
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(crate::config::exe_dir().join("pshop_crash.log")) {
        let _ = writeln!(f, "[{}] {}", ms, s);
        let _ = f.flush();
    }
}

pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> R {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut b) => {
            let app = b.as_mut().expect("App not initialized");
            f(app)
        }
        Err(_) => {
            // 重入（模态循环里再次进 with_app）：不再直接 abort 整进程，
            // 交给上层 guard_proc 兜住，只让本次操作失败
            crash_log("FATAL: re-entrant with_app");
            dbg_log("FATAL: re-entrant with_app");
            panic!("re-entrant with_app");
        }
    })
}

/// 可重入安全版 with_app：若当前已处于 with_app 闭包内（如 ReleaseCapture 同步回调本窗口过程），直接返回 None
pub fn try_with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut b) => {
            let app = b.as_mut().expect("App not initialized");
            Some(f(app))
        }
        Err(_) => None,
    })
}

/// 窗口过程护栏：任何 panic 只让本次消息处理失败，进程继续活着（并把位置写进 pshop_crash.log）。
/// 配合 Cargo.toml 里的 panic = "unwind" 使用。
/// 同时带一层递归深度保护：消息派发里出现自激（SendMessage 自己给自己）时，
/// 以前会一路递归到栈溢出闪退（0xc0000409），现在到深度上限就丢消息并记日志。
pub fn guard_proc<F: FnOnce() -> isize>(what: &str, f: F) -> isize {
    thread_local! {
        static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }
    const MAX_DEPTH: u32 = 48;
    let d = DEPTH.with(|c| {
        let d = c.get() + 1;
        c.set(d);
        d
    });
    if d > MAX_DEPTH {
        if d == MAX_DEPTH + 1 {
            crash_log(&format!("DEEP RECURSION in {} proc（深度 {}），已开始丢弃嵌套消息", what, d));
        }
        DEPTH.with(|c| c.set(c.get() - 1));
        return 0;
    }
    let r = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => v,
        Err(_) => {
            crash_log(&format!("RECOVERED: panic in {} proc（本次消息已丢弃，进程继续运行）", what));
            0
        }
    };
    DEPTH.with(|c| c.set(c.get() - 1));
    r
}

/// 轻量“面包屑”：记录最近一次用户动作，闪退后能知道最后一步做了什么。
/// 只写 pshop_crash.log，超过 256KB 自动清空，避免无限增长。
pub fn breadcrumb(s: &str) {
    use std::io::Write;
    let p = crate::config::exe_dir().join("pshop_crash.log");
    if let Ok(md) = std::fs::metadata(&p) {
        if md.len() > 256 * 1024 {
            let _ = std::fs::remove_file(&p);
        }
    }
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "[{}] {}", ms, s);
    }
}

pub fn main_hwnd() -> HWND {
    MAIN_HWND.with(|c| c.get() as HWND)
}

/// 关闭编辑器/贴图/导出后调用：把刚释放的大图像缓冲对应的工作集页面还给系统，让空闲内存回落
pub fn trim_memory() {
    unsafe {
        // 合并释放后的堆块（尽量让大图像缓冲占用的页真正归还），再收工作集
        let heap = windows_sys::Win32::System::Memory::GetProcessHeap();
        if !heap.is_null() {
            windows_sys::Win32::System::Memory::HeapCompact(heap, 0);
        }
        windows_sys::Win32::System::Threading::SetProcessWorkingSetSize(
            windows_sys::Win32::System::Threading::GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
        );
    }
}

// ---------------- 托盘 ----------------
fn nid_base() -> NOTIFYICONDATAW {
    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = main_hwnd();
        nid.uID = 1;
        nid
    }
}

fn wstr_into(dst: &mut [u16], s: &str) {
    let w = win::wide(s);
    let n = w.len().min(dst.len());
    dst[..n].copy_from_slice(&w[..n]);
    if n == dst.len() {
        dst[n - 1] = 0;
    }
}

fn tray_add() {
    unsafe {
        let mut nid = nid_base();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = win::app_icon(32);
        wstr_into(&mut nid.szTip, "PShop 截图 · 右键菜单 · 双击截图");
        Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn tray_remove() {
    unsafe {
        let nid = nid_base();
        Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

/// 提示：不再用 Windows 原生托盘气泡（右下角，挡视线），改为自绘的半透明提示（屏幕顶部居中、很快淡出消失）
pub fn toast(title: &str, msg: &str) {
    crate::toast::show(title, msg);
}

fn show_tray_menu(_hwnd: HWND) {
    let s = with_app(|a| a.settings.clone());
    let ui_scale = s.scale();
    let pin_count = with_app(|a| a.pins.len());
    let monitors = win::monitor_list();
    let wm = &s.watermark;
    let mut items: Vec<MenuItem> = Vec::new();
    items.push(MenuItem::header("截图"));
    items.push(MenuItem::item("区域截图", &s.hotkey_screenshot, Icon::Shot, CMD_SCREENSHOT));
    items.push(MenuItem::item("窗口截图", "", Icon::Window, CMD_WINDOW));
    items.push(MenuItem::item("全屏截图（光标所在屏）", "", Icon::Fullscreen, CMD_FULLSCREEN));
    if monitors.len() > 1 {
        for (i, m) in monitors.iter().enumerate() {
            let label = format!("显示器 {}  {}×{}{}", i + 1, m.rect.right - m.rect.left, m.rect.bottom - m.rect.top, if m.primary { " 主" } else { "" });
            items.push(MenuItem::item(&label, "", Icon::Monitor, CMD_MONITOR_BASE + i as u32));
        }
    }
    items.push(MenuItem::item("长截图（滚动拼接）", &s.hotkey_scroll, Icon::Scroll, CMD_SCROLL));
    items.push(MenuItem::sep());
    items.push(MenuItem::header("工具"));
    items.push(MenuItem::item("屏幕取色器", &s.hotkey_color, Icon::Color, CMD_COLOR));
    items.push(MenuItem::item("标尺测量", &s.hotkey_ruler, Icon::Ruler, CMD_RULER));
    items.push(MenuItem::item("剪贴板贴图", &s.hotkey_pin_clipboard, Icon::Clip, CMD_PIN_CLIP));
    items.push(MenuItem::sep());
    items.push(MenuItem::header("时间戳水印"));
    items.push(MenuItem::toggle("启用水印（总开关）", wm.enabled, Icon::Clock, CMD_TOGGLE_WM));
    items.push(MenuItem::toggle("截图时自动添加", wm.auto, Icon::Image, CMD_TOGGLE_WM_AUTO));
    items.push(MenuItem::item(&format!("位置：{}", wm.position.label()), "›", Icon::Settings, CMD_WM_POS_NEXT));
    let mode_label = match wm.mode {
        WmMode::Both => "上下两行",
        WmMode::DateTime => "仅日期时间",
        WmMode::Unix => "仅 Unix 时间戳",
    };
    items.push(MenuItem::item(&format!("内容：{}", mode_label), "›", Icon::Text, CMD_WM_MODE_NEXT));
    items.push(MenuItem::sep());
    items.push(MenuItem::item("设置…", "", Icon::Settings, CMD_SETTINGS));
    items.push(MenuItem::item("打开截图保存目录", "", Icon::Folder, CMD_OPEN_DIR));
    let mut close_pins = MenuItem::item(&format!("关闭所有贴图（{}）", pin_count), "", Icon::Pin, CMD_CLOSE_PINS);
    if pin_count == 0 {
        close_pins = close_pins.disabled();
    }
    items.push(close_pins);
    items.push(MenuItem::sep());
    items.push(MenuItem::item("退出 PShop", "", Icon::Quit, CMD_QUIT));
    tray_menu::show(items, ui_scale);
}

// ---------------- 热键 ----------------
fn parse_vk(s: &str) -> Option<u32> {
    let vk = |v: u16| v as u32;
    let u = s.trim().to_ascii_uppercase();
    if u.is_empty() {
        return None;
    }
    if let Some(rest) = u.strip_prefix('F') {
        if let Ok(n) = rest.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(VK_F1 as u32 + (n - 1));
            }
        }
    }
    if u.len() == 1 {
        let c = u.as_bytes()[0];
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            return Some(c as u32);
        }
    }
    match u.as_str() {
        "PRINTSCREEN" | "PRTSC" | "SNAPSHOT" => Some(VK_SNAPSHOT as u32),
        "SCROLLLOCK" | "SCROLL" => Some(VK_SCROLL as u32),
        "INSERT" | "INS" => Some(VK_INSERT as u32),
        "DELETE" | "DEL" => Some(VK_DELETE as u32),
        "HOME" => Some(VK_HOME as u32),
        "END" => Some(VK_END as u32),
        "PAGEUP" | "PGUP" => Some(VK_PRIOR as u32),
        "PAGEDOWN" | "PGDN" => Some(VK_NEXT as u32),
        "PAUSE" => Some(VK_PAUSE as u32),
        "SPACE" => Some(VK_SPACE as u32),
        "TAB" => Some(VK_TAB as u32),
        "BACKSPACE" | "BACK" => Some(VK_BACK as u32),
        "`" | "~" | "OEM3" => Some(VK_OEM_3 as u32),
        "-" | "MINUS" => Some(VK_OEM_MINUS as u32),
        "=" | "PLUS" => Some(VK_OEM_PLUS as u32),
        "[" => Some(VK_OEM_4 as u32),
        "]" => Some(VK_OEM_6 as u32),
        "," => Some(VK_OEM_COMMA as u32),
        "." => Some(VK_OEM_PERIOD as u32),
        "/" => Some(VK_OEM_2 as u32),
        ";" => Some(VK_OEM_1 as u32),
        "'" => Some(VK_OEM_7 as u32),
        "\\" => Some(VK_OEM_5 as u32),
        _ => None,
    }
}

pub fn parse_hotkey(s: &str) -> Option<(u32, u32)> {
    let mut mods = 0u32;
    let mut vk = 0u32;
    for part in s.split('+').map(|x| x.trim()).filter(|x| !x.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "super" => mods |= MOD_WIN,
            other => {
                if let Some(v) = parse_vk(other) {
                    vk = v;
                } else {
                    return None;
                }
            }
        }
    }
    if vk == 0 {
        return None;
    }
    Some((mods, vk))
}

const HOTKEY_DEFS: [(u32, u32); 5] = [(1, CMD_SCREENSHOT), (3, CMD_COLOR), (4, CMD_RULER), (5, CMD_SCROLL), (6, CMD_PIN_CLIP)];

pub fn unregister_hotkeys() {
    let hwnd = main_hwnd();
    if hwnd.is_null() {
        return;
    }
    unsafe {
        for (id, _) in HOTKEY_DEFS {
            UnregisterHotKey(hwnd, id as i32);
        }
    }
}

pub fn register_hotkeys() {
    let s = with_app(|a| a.settings.clone());
    let hwnd = main_hwnd();
    unregister_hotkeys();
    let keys = [&s.hotkey_screenshot, &s.hotkey_color, &s.hotkey_ruler, &s.hotkey_scroll, &s.hotkey_pin_clipboard];
    let mut failed = Vec::new();
    let mut invalid = Vec::new();
    for (i, (id, _)) in HOTKEY_DEFS.iter().enumerate() {
        let k = keys[i].trim();
        if k.is_empty() {
            continue; // 留空 = 禁用该热键
        }
        match parse_hotkey(k) {
            Some((mods, vk)) => {
                let ok = unsafe { RegisterHotKey(hwnd, *id as i32, mods | MOD_NOREPEAT, vk) };
                if ok == 0 {
                    failed.push(k.to_string());
                }
            }
            None => invalid.push(k.to_string()),
        }
    }
    if !failed.is_empty() || !invalid.is_empty() {
        let mut msg = String::new();
        if !failed.is_empty() {
            msg.push_str(&format!("已被其他程序占用：{}", failed.join("、")));
        }
        if !invalid.is_empty() {
            if !msg.is_empty() {
                msg.push_str("；");
            }
            msg.push_str(&format!("格式无效：{}", invalid.join("、")));
        }
        toast("PShop 热键注册失败", &msg);
    }
}

// ---------------- 截图管线 ----------------
pub fn start_overlay(kind: OverlayKind) {
    dbg_log(&format!("start_overlay {:?}", kind));
    let mut err = false;
    with_app(|a| {
        if a.overlay.is_some() {
            return;
        }
        if let Some(ed) = &a.editor {
            unsafe {
                SetForegroundWindow(ed.hwnd);
            }
            return;
        }
        let (cx, cy) = win::cursor_pos();
        let mon = win::monitor_at_point(cx, cy);
        match Overlay::open(kind, mon, &a.settings) {
            Some(ov) => {
                    dbg_log("overlay opened");
                    a.overlay = Some(ov);
                }
            None => err = true,
        }
    });
    if err {
        toast("PShop 截图", "屏幕采集失败，请重试");
    }
}

pub fn remember_region(x: i32, y: i32, w: i32, h: i32) {
    with_app(|a| {
        a.settings.last_region = Some([x, y, w, h]);
        let _ = a.settings.save();
    });
}

pub fn complete_overlay(result: OverlayResult) {
    dbg_log(&format!(
        "complete_overlay {}",
        match &result {
            OverlayResult::Selected(_) => "Selected",
            OverlayResult::Color(_) => "Color",
            OverlayResult::Scroll(_) => "Scroll",
            OverlayResult::Cancel => "Cancel",
        }
    ));
    let ov = with_app(|a| a.overlay.take());
    if let Some(ov) = ov {
        unsafe {
            DestroyWindow(ov.hwnd);
        }
        drop(ov);
    }
    let mut handed_to_editor = false;
    let mut quick_scroll = false;
    match result {
        OverlayResult::Selected(sel) => {
            match with_app(|a| a.settings.after_capture) {
                AfterCapture::Editor => handed_to_editor = true,
                _ => {}
            }
            on_selection(sel);
        }
        OverlayResult::Color(rgb) => {
            let hex = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
            let _ = win::clipboard_set_text(&hex);
            toast("PShop 取色器", &format!("已复制 {}   RGB({}, {}, {})", hex, rgb[0], rgb[1], rgb[2]));
        }
        OverlayResult::Scroll(rect) => {
            quick_scroll = true;
            scroll::start(rect);
        }
        OverlayResult::Cancel => {}
    }
    // 交给就地编辑器 / 长截图刚起步时不立刻压缩工作集，避免截屏后第一帧卡顿
    if !handed_to_editor && !quick_scroll {
        trim_memory();
    }
}

pub fn on_selection(sel: Selection) {
    dbg_log(&format!("on_selection {}x{}", sel.image.width(), sel.image.height()));
    let settings = with_app(|a| a.settings.clone());
    let (w, h) = (sel.image.width() as i32, sel.image.height() as i32);
    match settings.after_capture {
        AfterCapture::Editor => {
            // 就地编辑：分层窗口直接盖住整个显示器（压暗背板 + 原亮度选区 + 可拖动选区框）
            let (base, wx, wy, local) = match sel.full {
                Some(full) => {
                    let l = sel.local.unwrap_or([0, 0, w, h]);
                    (full, sel.mx, sel.my, windows_sys::Win32::Foundation::RECT { left: l[0], top: l[1], right: l[0] + l[2], bottom: l[1] + l[3] })
                }
                None => (
                    sel.image,
                    sel.screen_x,
                    sel.screen_y,
                    windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: w, bottom: h },
                ),
            };
            let win_w = base.width() as i32;
            let win_h = base.height() as i32;
            let src = local;
            let sel_rect = local;
            if let Some(ed) = Editor::open(
                base,
                wx,
                wy,
                win_w,
                win_h,
                src,
                sel_rect,
                &settings,
                EditorInit { wm_cfg: settings.watermark.clone(), ts: sel.ts, copy_on_done: settings.copy_after_finish },
            ) {
                with_app(|a| a.editor = Some(ed));
                dbg_log("editor created");
            } else {
                dbg_log("Editor::open returned None");
                toast("PShop 截图", "无法创建标注窗口");
            }
        }
        AfterCapture::Copy => {
            let mut img = sel.image;
            if settings.watermark.enabled && settings.watermark.auto {
                crate::watermark::apply_watermark(&mut img, &settings.watermark, &sel.ts);
            }
            match win::clipboard_set_image(&img) {
                Ok(_) => toast("PShop 截图", "已复制到剪贴板"),
                Err(e) => toast("PShop 截图", &format!("复制失败：{}", e)),
            }
            if settings.auto_save_copy {
                let _ = save_image_default(&img, &sel.ts);
            }
        }
        AfterCapture::Save => {
            let mut img = sel.image;
            if settings.watermark.enabled && settings.watermark.auto {
                crate::watermark::apply_watermark(&mut img, &settings.watermark, &sel.ts);
            }
            let _ = save_image_default(&img, &sel.ts);
        }
        AfterCapture::Pin => {
            let mut img = sel.image;
            if settings.watermark.enabled && settings.watermark.auto {
                crate::watermark::apply_watermark(&mut img, &settings.watermark, &sel.ts);
            }
            if settings.auto_save_copy {
                let _ = save_image_default(&img, &sel.ts);
            }
            create_pin_at(img, sel.screen_x, sel.screen_y, "截图");
        }
    }
}

fn capture_fullscreen(mon_index: Option<usize>) {
    let monitors = win::monitor_list();
    let mon = match mon_index {
        Some(i) => monitors.get(i).copied().unwrap_or(monitors[0]),
        None => {
            let (cx, cy) = win::cursor_pos();
            win::monitor_at_point(cx, cy)
        }
    };
    let w = mon.rect.right - mon.rect.left;
    let h = mon.rect.bottom - mon.rect.top;
    if let Some(img) = win::capture_rect(mon.rect.left, mon.rect.top, w, h) {
        let ts = win::now_timestamp();
        let settings = with_app(|a| a.settings.clone());
        let editor_full = settings.after_capture == AfterCapture::Editor;
        let full = if editor_full { Some(img.clone()) } else { None };
        let local = if editor_full { Some([0, 0, w, h]) } else { None };
        on_selection(Selection { image: img, screen_x: mon.rect.left, screen_y: mon.rect.top, ts, full, local, mx: mon.rect.left, my: mon.rect.top });
    } else {
        toast("PShop 截图", "屏幕采集失败");
    }
}

// ---------------- 编辑器 ----------------
pub fn editor_action(act: EditorAction) {
    dbg_log(&format!("editor_action {:?}", act));
    breadcrumb(&format!("editor_action {:?}", act));
    match act {
        EditorAction::Copy => {
            if let Some((img, _)) = take_editor_image() {
                match win::clipboard_set_image(&img) {
                    Ok(_) => toast("PShop 截图", "已复制到剪贴板"),
                    Err(e) => toast("PShop 截图", &format!("复制失败：{}", e)),
                }
            }
        }
        EditorAction::Save => {
            if let Some((img, _)) = take_editor_image() {
                let ts = win::now_timestamp();
                let _ = save_image_default(&img, &ts);
            }
        }
        EditorAction::Pin => {
            if let Some((img, rect)) = take_editor_image() {
                create_pin_at(img, rect[0], rect[1], "截图");
            }
        }
        EditorAction::Ocr => {
            let img = with_app(|a| a.editor.as_ref().map(|e| e.render_final()));
            if let Some(img) = img {
                start_ocr(OcrTarget::Editor, img);
            }
        }
        EditorAction::ToggleWm => editor_toggle_watermark(),
        EditorAction::LongShot => {
            let rect = with_app(|a| -> Option<[i32; 4]> {
                let ed = a.editor.as_ref()?;
                if !ed.can_long_shot() {
                    return None;
                }
                Some(ed.source_rect)
            });
            if let Some(r) = rect {
                if r[2] >= 8 && r[3] >= 8 {
                    close_editor_ex(false);
                    if with_app(|a| a.scrolling) {
                        toast("PShop 长截图", "长截图正在进行中，请稍候…");
                    } else {
                        scroll::start(windows_sys::Win32::Foundation::RECT {
                            left: r[0],
                            top: r[1],
                            right: r[0] + r[2],
                            bottom: r[1] + r[3],
                        });
                    }
                } else {
                    toast("PShop 长截图", "选区太小，请重新框选后再转为长截图");
                }
            }
        }
        EditorAction::Done => {
            let copy = with_app(|a| a.editor.as_ref().map(|e| e.copy_on_done).unwrap_or(false));
            let autosave = with_app(|a| a.settings.auto_save_copy);
            if let Some((img, _)) = take_editor_image() {
                if copy {
                    match win::clipboard_set_image(&img) {
                        Ok(_) => toast("PShop 截图", "已完成并复制到剪贴板"),
                        Err(e) => toast("PShop 截图", &format!("完成，但复制失败：{}", e)),
                    }
                }
                if autosave {
                    let ts = win::now_timestamp();
                    let _ = save_image_default(&img, &ts);
                }
            }
        }
        EditorAction::Close => close_editor(),
    }
}

pub fn take_editor_image() -> Option<(RgbaImage, [i32; 4])> {
    dbg_log("take_editor_image");
    let mut ed = with_app(|a| a.editor.take())?;
    ed.commit_text(false);
    let img = ed.render_final();
    let rect = ed.source_rect;
    let hwnd = ed.hwnd;
    drop(ed);
    unsafe {
        DestroyWindow(hwnd);
    }
    trim_memory();
    Some((img, rect))
}

pub fn close_editor() {
    close_editor_ex(true);
}

/// trim=false：保留工作集不压缩（长截图转场时避免卡顿）
pub fn close_editor_ex(trim: bool) {
    dbg_log("close_editor");
    if let Some(mut ed) = with_app(|a| a.editor.take()) {
        ed.commit_text(true);
        unsafe {
            DestroyWindow(ed.hwnd);
        }
    }
    if trim {
        trim_memory();
    }
}

pub fn editor_toggle_watermark() {
    let settings_wm = with_app(|a| a.settings.watermark.clone());
    let res = with_app(|a| -> Option<&'static str> {
        let ed = a.editor.as_mut()?;
        Some(ed.toggle_watermark(&settings_wm))
    });
    match res {
        Some("hidden") => toast("PShop 水印", "已隐藏时间戳（再次点击可重新显示并拖动位置）"),
        Some("disabled") => toast("PShop 水印", "水印总开关已关闭，请先在托盘菜单或设置中开启"),
        Some("applied") => toast("PShop 水印", "已显示时间戳：切到「选择」工具即可拖动它"),
        _ => {}
    }
}

// 兼容旧调用名
pub fn editor_copy() {
    editor_action(EditorAction::Copy);
}
pub fn editor_save() {
    editor_action(EditorAction::Save);
}
pub fn editor_pin() {
    editor_action(EditorAction::Pin);
}
pub fn editor_ocr() {
    editor_action(EditorAction::Ocr);
}
pub fn finish_editor_done() {
    editor_action(EditorAction::Done);
}

// ---------------- 保存 ----------------
pub fn save_image_default(img: &RgbaImage, ts: &Timestamp) -> Option<PathBuf> {
    let (dir, tmpl) = with_app(|a| (a.settings.save_dir_path(), a.settings.filename_template.clone()));
    if let Err(e) = std::fs::create_dir_all(&dir) {
        toast("PShop 保存失败", &format!("无法创建目录：{}", e));
        return None;
    }
    let base = crate::watermark::format_tokens(if tmpl.trim().is_empty() { "PShop_{yyyy}{MM}{dd}_{HH}{mm}{ss}" } else { tmpl.trim() }, ts);
    let safe: String = base.chars().map(|c| if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect();
    let mut path = dir.join(format!("{}.png", safe));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{}_{}.png", safe, n));
        n += 1;
    }
    match img.save_with_format(&path, image::ImageFormat::Png) {
        Ok(_) => {
            toast("PShop 已保存", &path.display().to_string());
            Some(path)
        }
        Err(e) => {
            toast("PShop 保存失败", &format!("{}", e));
            None
        }
    }
}

// ---------------- 贴图 ----------------
pub fn create_pin_at(img: RgbaImage, x: i32, y: i32, title: &str) {
    // 贴图位置限制在可视区域内
    let v = win::virtual_screen();
    let (w, h) = (img.width() as i32, img.height() as i32);
    let px = x.clamp(v.left, (v.right - 60).max(v.left));
    let py = y.clamp(v.top, (v.bottom - 60).max(v.top));
    let group = with_app(|a| {
        a.pin_group_counter += 1;
        a.pin_group_counter
    });
    match Pin::new(img, px, py, title, group) {
        Some(p) => {
            let key = p.hwnd as isize;
            with_app(|a| {
                a.pins.insert(key, p);
            });
            let _ = w;
            let _ = h;
            toast("PShop 贴图", "已贴到屏幕：滚轮缩放 · Alt+滚轮旋转 · Ctrl+滚轮透明度 · 右键菜单 · 双击/ESC 关闭");
        }
        None => toast("PShop 贴图", "创建贴图失败"),
    }
}

pub fn close_pin(hwnd: HWND) {
    let key = hwnd as isize;
    let p = with_app(|a| a.pins.remove(&key));
    if let Some(p) = p {
        unsafe {
            DestroyWindow(p.hwnd);
        }
        // p 在此处 drop：图像缓冲、OCR 数据全部释放
        drop(p);
        trim_memory();
    }
}

pub fn close_all_pins() {
    let pins: Vec<Pin> = with_app(|a| a.pins.drain().collect::<Vec<_>>().into_iter().map(|(_, p)| p).collect());
    let n = pins.len();
    for p in pins {
        unsafe {
            DestroyWindow(p.hwnd);
        }
        drop(p);
    }
    if n > 0 {
        trim_memory();
        toast("PShop 贴图", &format!("已关闭 {} 张贴图并释放内存", n));
    }
}

pub fn handle_pin_cmd(hwnd: HWND, cmd: u32) {
    if let Some(c) = pin::handle_cmd(hwnd, cmd) {
        if c == 5 {
            close_pin(hwnd);
        }
    }
}

fn parse_color_text(t: &str) -> Option<[u8; 3]> {
    let s = t.trim().trim_start_matches('#');
    if s.len() == 6 {
        let r = u8::from_str_radix(&s[0..2], 16).ok()?;
        let g = u8::from_str_radix(&s[2..4], 16).ok()?;
        let b = u8::from_str_radix(&s[4..6], 16).ok()?;
        return Some([r, g, b]);
    }
    if s.len() == 3 {
        let r = u8::from_str_radix(&s[0..1], 16).ok()? * 17;
        let g = u8::from_str_radix(&s[1..2], 16).ok()? * 17;
        let b = u8::from_str_radix(&s[2..3], 16).ok()? * 17;
        return Some([r, g, b]);
    }
    None
}

fn pin_from_clipboard() {
    if let Some(img) = win::clipboard_get_image() {
        let (cx, cy) = win::cursor_pos();
        create_pin_at(img, cx - 20, cy - 20, "剪贴板图片");
        return;
    }
    if let Some(t) = win::clipboard_get_text() {
        let t = t.trim().to_string();
        if t.is_empty() {
            toast("PShop 贴图", "剪贴板为空");
            return;
        }
        let (cx, cy) = win::cursor_pos();
        if let Some(rgb) = parse_color_text(&t) {
            let card = pin::render_color_card(rgb);
            create_pin_at(card, cx - 20, cy - 20, "剪贴板颜色");
            return;
        }
        // 长文本截断
        let short: String = t.chars().take(120).collect();
        let card = pin::render_text_card(&short);
        create_pin_at(card, cx - 20, cy - 20, "剪贴板文字");
        return;
    }
    toast("PShop 贴图", "剪贴板里没有图片、文字或颜色值");
}

// ---------------- OCR ----------------
#[derive(Clone, Copy, Debug)]
pub enum OcrTarget {
    Editor,
    Pin(isize),
}

pub struct OcrMsg {
    pub target: OcrTarget,
    pub result: Result<Vec<crate::ocr::OcrLine>, String>,
}

pub fn start_ocr(target: OcrTarget, img: RgbaImage) {
    let hwnd = main_hwnd() as isize;
    std::thread::spawn(move || {
        let res = crate::ocr::recognize(&img);
        let msg = Box::new(OcrMsg { target, result: res });
        unsafe {
            PostMessageW(hwnd as HWND, WM_OCR_DONE, 0, Box::into_raw(msg) as LPARAM);
        }
    });
    toast("PShop OCR", "正在离线识别文字…");
}

pub fn request_ocr_for_pin(hwnd: HWND, img: RgbaImage) {
    start_ocr(OcrTarget::Pin(hwnd as isize), img);
}

fn handle_ocr_done(msg: OcrMsg) {
    match msg.target {
        OcrTarget::Editor => match msg.result {
            Ok(lines) => {
                let text: String = lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>().join("\n");
                if text.trim().is_empty() {
                    toast("PShop OCR", "未识别到文字");
                } else {
                    let _ = OcrWin::open(&text);
                }
            }
            Err(e) => {
                toast("PShop OCR 失败", &e);
            }
        },
        OcrTarget::Pin(key) => match msg.result {
            Ok(lines) => {
                let count = lines.iter().map(|l| l.text.chars().count()).sum::<usize>();
                let ok = with_app(|a| {
                    if let Some(p) = a.pins.get_mut(&key) {
                        p.ocr_ready(lines);
                        true
                    } else {
                        false
                    }
                });
                if ok {
                    toast("PShop OCR", &format!("识别完成（{} 字）：在贴图上拖动即可划选文字复制", count));
                }
            }
            Err(e) => toast("PShop OCR 失败", &e),
        },
    }
}

// ---------------- 长截图 ----------------
use crate::scroll::ScrollMsg;

fn handle_scroll_done(msg: ScrollMsg) {
    with_app(|a| a.scrolling = false);
    scroll::cleanup_hotkeys();
    scroll::close_frame();
    dbg_log(&format!("scroll done cancelled={} ok={}", msg.cancelled, msg.result.is_ok()));
    if msg.cancelled {
        toast("PShop 长截图", "已取消长截图");
        return;
    }
    match msg.result {
        Ok(mut img) => {
            let settings = with_app(|a| a.settings.clone());
            let ts = win::now_timestamp();
            let mut wm_cfg = settings.watermark.clone();
            if settings.watermark.enabled && settings.watermark.auto {
                crate::watermark::apply_watermark(&mut img, &wm_cfg, &ts);
                wm_cfg.enabled = false; // 已烧录
            }
            let (iw, ih) = (img.width() as i32, img.height() as i32);
            let (cx, cy) = win::cursor_pos();
            let mon = win::monitor_at_point(cx, cy);
            let (wx, wy) = (mon.work.left, mon.work.top);
            let (ww, wh) = ((mon.work.right - wx).max(320), (mon.work.bottom - wy).max(260));
            // 整张长图等比适配到工作区（上下留出悬浮工具栏空间），在就地编辑器里缩放显示
            let avail_w = (ww - 48).max(200) as f32;
            let avail_h = (wh - 140).max(200) as f32;
            let zoom = (avail_w / iw as f32).min(avail_h / ih as f32).min(1.0);
            let sw = ((iw as f32 * zoom).round() as i32).max(1);
            let sh = ((ih as f32 * zoom).round() as i32).max(1);
            let left = (ww - sw) / 2;
            let top = 56 + ((wh - 140) - sh).max(0) / 2;
            let sel_rect = windows_sys::Win32::Foundation::RECT { left, top, right: left + sw, bottom: top + sh };
            let src = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: iw, bottom: ih };
            let backup = img.clone();
            if let Some(ed) = Editor::open(img, wx, wy, ww, wh, src, sel_rect, &settings, EditorInit { wm_cfg, ts, copy_on_done: settings.copy_after_finish }) {
                with_app(|a| a.editor = Some(ed));
            } else {
                let _ = save_image_default(&backup, &ts);
            }
        }
        Err(e) => toast("PShop 长截图", &e),
    }
}

// ---------------- 命令分发 ----------------
pub fn dispatch_cmd(cmd: u32) {
    dbg_log(&format!("dispatch_cmd {}", cmd));
    match cmd {
        CMD_SCREENSHOT => start_overlay(OverlayKind::Region),
        CMD_WINDOW => start_overlay(OverlayKind::Window),
        CMD_FULLSCREEN => capture_fullscreen(None),
        CMD_SCROLL => {
            if with_app(|a| a.scrolling) {
                toast("PShop 长截图", "长截图正在进行中，请稍候…");
            } else {
                start_overlay(OverlayKind::Scroll);
            }
        }
        CMD_COLOR => start_overlay(OverlayKind::ColorPicker),
        CMD_WM_POS_NEXT => {
            let (next, label) = with_app(|a| {
                let cur = a.settings.watermark.position.index();
                let nxt = WmPos::ALL[(cur + 1) % WmPos::ALL.len()];
                a.settings.watermark.position = nxt;
                let _ = a.settings.save();
                if let Some(ui) = a.settings_ui.as_mut() {
                    ui.sync_from_settings(&a.settings);
                }
                (nxt, nxt.label())
            });
            let _ = next;
            toast("PShop 水印", &format!("水印位置：{}", label));
        }
        CMD_WM_MODE_NEXT => {
            let label = with_app(|a| {
                let nxt = match a.settings.watermark.mode {
                    WmMode::Both => WmMode::DateTime,
                    WmMode::DateTime => WmMode::Unix,
                    WmMode::Unix => WmMode::Both,
                };
                a.settings.watermark.mode = nxt;
                let _ = a.settings.save();
                if let Some(ui) = a.settings_ui.as_mut() {
                    ui.sync_from_settings(&a.settings);
                }
                match nxt {
                    WmMode::Both => "上下两行",
                    WmMode::DateTime => "仅日期时间",
                    WmMode::Unix => "仅 Unix 时间戳",
                }
            });
            toast("PShop 水印", &format!("水印内容：{}", label));
        }
        CMD_RULER => start_overlay(OverlayKind::Ruler),
        CMD_PIN_CLIP => pin_from_clipboard(),
        CMD_SETTINGS => {
            let _ = settings_ui::open();
        }
        CMD_TOGGLE_WM => {
            let (en, auto) = with_app(|a| {
                a.settings.watermark.enabled = !a.settings.watermark.enabled;
                let _ = a.settings.save();
                if let Some(ui) = a.settings_ui.as_mut() {
                    ui.sync_from_settings(&a.settings);
                }
                (a.settings.watermark.enabled, a.settings.watermark.auto)
            });
            toast("PShop 水印", if en { "时间戳水印：已开启" } else { "时间戳水印：已关闭（截图画面不带水印）" });
            let _ = auto;
        }
        CMD_TOGGLE_WM_AUTO => {
            let en = with_app(|a| {
                a.settings.watermark.auto = !a.settings.watermark.auto;
                let _ = a.settings.save();
                if let Some(ui) = a.settings_ui.as_mut() {
                    ui.sync_from_settings(&a.settings);
                }
                a.settings.watermark.auto
            });
            toast("PShop 水印", if en { "截图时自动添加水印：开" } else { "截图时自动添加水印：关（可在编辑器点“水印”手动添加）" });
        }
        x if x >= CMD_WM_POS_BASE && x < CMD_WM_POS_BASE + 7 => {
            let idx = (x - CMD_WM_POS_BASE) as usize;
            let label = WmPos::ALL[idx].label();
            with_app(|a| {
                a.settings.watermark.position = WmPos::ALL[idx];
                let _ = a.settings.save();
                if let Some(ui) = a.settings_ui.as_mut() {
                    ui.sync_from_settings(&a.settings);
                }
            });
            toast("PShop 水印", &format!("水印位置：{}", label));
        }
        x if x >= CMD_WM_MODE_BASE && x < CMD_WM_MODE_BASE + 3 => {
            let idx = (x - CMD_WM_MODE_BASE) as usize;
            let mode = [WmMode::Both, WmMode::DateTime, WmMode::Unix][idx];
            let label = ["上下两行（日期时间 + Unix 时间戳）", "仅日期时间", "仅 Unix 时间戳"][idx];
            with_app(|a| {
                a.settings.watermark.mode = mode;
                let _ = a.settings.save();
                if let Some(ui) = a.settings_ui.as_mut() {
                    ui.sync_from_settings(&a.settings);
                }
            });
            toast("PShop 水印", &format!("水印内容：{}", label));
        }
        x if x >= CMD_MONITOR_BASE && x < CMD_MONITOR_BASE + 16 => {
            capture_fullscreen(Some((x - CMD_MONITOR_BASE) as usize));
        }
        CMD_CLOSE_PINS => close_all_pins(),
        CMD_OPEN_DIR => {
            let dir = with_app(|a| a.settings.save_dir_path());
            let _ = std::fs::create_dir_all(&dir);
            let op = win::wide("open");
            let d = win::wide(&dir.display().to_string());
            unsafe {
                ShellExecuteW(null_mut(), op.as_ptr(), d.as_ptr(), null(), null(), SW_SHOWNORMAL);
            }
        }
        CMD_QUIT => {
            tray_remove();
            unsafe {
                PostQuitMessage(0);
            }
        }
        _ => {}
    }
}

// ---------------- 主窗口过程 ----------------
unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    guard_proc("main", move || unsafe { main_proc_inner(hwnd, msg, wp, lp) })
}

unsafe extern "system" fn main_proc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_TRAY => {
                let ev = lp as u32 & 0xffff;
                if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                    show_tray_menu(hwnd);
                } else if ev == WM_LBUTTONDBLCLK {
                    PostMessageW(hwnd, WM_APP_CMD, CMD_SCREENSHOT as WPARAM, 0);
                }
                0
            }
            WM_HOTKEY => {
                let id = wp as i32;
                dbg_log(&format!("WM_HOTKEY id={}", id));
                let cmd = match id {
                    1 => CMD_SCREENSHOT,
                    3 => CMD_COLOR,
                    4 => CMD_RULER,
                    5 => CMD_SCROLL,
                    6 => CMD_PIN_CLIP,
                    91 => {
                        scroll::stop(1);
                        0
                    }
                    92 => {
                        scroll::stop(-1);
                        0
                    }
                    _ => 0,
                };
                if cmd != 0 {
                    PostMessageW(hwnd, WM_APP_CMD, cmd as WPARAM, 0);
                }
                0
            }
            WM_APP_CMD => {
                dbg_log(&format!("WM_APP_CMD cmd={}", wp));
                breadcrumb(&format!("cmd {}", wp));
                dispatch_cmd(wp as u32);
                0
            }
            WM_OCR_DONE => {
                let msg = *Box::from_raw(lp as *mut OcrMsg);
                handle_ocr_done(msg);
                0
            }
            WM_SCROLL_DONE => {
                let msg = *Box::from_raw(lp as *mut ScrollMsg);
                handle_scroll_done(msg);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

// ---------------- 启动 ----------------
pub fn run() {
    dbg_log(&format!("run args={:?}", std::env::args().collect::<Vec<_>>()));
    let t_start = std::time::Instant::now();
    let mark = |label: &str| dbg_log(&format!("startup {:>4}ms {}", t_start.elapsed().as_millis(), label));
    win::set_dpi_aware();
    mark("dpi");
    unsafe {
        // 单实例
        let mname = win::wide("Local\\PShop_SingleInstance_Mutex");
        let mtx = CreateMutexW(null(), 0, mname.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let cls = win::wide(CLASS_MAIN);
            let h = FindWindowW(cls.as_ptr(), null());
            if !h.is_null() {
                PostMessageW(h, WM_APP_CMD, CMD_SCREENSHOT as WPARAM, 0);
            }
            if !mtx.is_null() {
                CloseHandle(mtx);
            }
            return;
        }
        // 注册窗口类
        overlay::register();
        crate::editor::register();
        crate::pin::register();
        settings_ui::register();
        crate::ocrwin::register();
        tray_menu::register();
        crate::toast::register();
        scroll::register();
        win::register_class(CLASS_MAIN, main_proc, null_mut());
        mark("register classes");
        let cls = win::wide(CLASS_MAIN);
        let title = win::wide("PShop");
        let hwnd = CreateWindowExW(0, cls.as_ptr(), title.as_ptr(), WS_OVERLAPPED, 0, 0, 0, 0, null_mut(), null_mut(), win::hinstance(), null_mut());
        if hwnd.is_null() {
            return;
        }
        MAIN_HWND.with(|c| c.set(hwnd as isize));
        mark("create main window");
        let settings = Settings::load();
        let settings = if !config_path().exists() {
            let _ = settings.save();
            settings
        } else {
            settings
        };
        APP.with(|cell| {
            *cell.borrow_mut() = Some(App {
                settings,
                overlay: None,
                editor: None,
                pins: HashMap::new(),
                pin_group_counter: 0,
                settings_ui: None,
                ocr_win: None,
                scrolling: false,
            });
        });
        tray_add();
        mark("tray add");
        register_hotkeys();
        mark("hotkeys");
        // 启动不再弹托盘气泡提示，避免遮挡屏幕内容
        // 调试自启动参数：--screenshot 启动后直接进入截图
        if std::env::args().any(|a| a == "--screenshot") {
            PostMessageW(hwnd, WM_APP_CMD, CMD_SCREENSHOT as WPARAM, 0);
        } else if std::env::args().any(|a| a == "--settings") {
            PostMessageW(hwnd, WM_APP_CMD, CMD_SETTINGS as WPARAM, 0);
        }
        let mut msg: MSG = std::mem::zeroed();
        mark("enter message loop");
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        tray_remove();
        let _ = mtx;
    }
}

// 供 settings_ui 应用设置后调用
pub fn apply_settings(new_settings: Settings) {
    let changed_hotkey = with_app(|a| {
        let old = format!("{}|{}|{}|{}|{}", a.settings.hotkey_screenshot, a.settings.hotkey_color, a.settings.hotkey_ruler, a.settings.hotkey_scroll, a.settings.hotkey_pin_clipboard);
        let new = format!("{}|{}|{}|{}|{}", new_settings.hotkey_screenshot, new_settings.hotkey_color, new_settings.hotkey_ruler, new_settings.hotkey_scroll, new_settings.hotkey_pin_clipboard);
        let keep_last = a.settings.last_region;
        a.settings = new_settings.clone();
        a.settings.last_region = keep_last;
        let _ = a.settings.save();
        old != new
    });
    if changed_hotkey {
        register_hotkeys();
    }
    toast("PShop 设置", "设置已保存并生效");
}

pub fn set_tool_hint(_t: Tool) {}