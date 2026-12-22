//! 手动滚动长截图：用户自己滚动页面，程序定时抓取选区并逐帧拼接
//! 操作：滚到底后按 Enter 完成；Esc 取消（键盘用低级钩子全局监听，不抢目标窗口焦点）
#![allow(non_snake_case)]
use image::RgbaImage;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{RECT, WPARAM};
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

pub fn register() {}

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
    let toast_raw = crate::toast::show_sticky("PShop 长截图", "请自行滚动页面 · 滚到底后按 Enter 完成 · Esc 取消") as isize;
    std::thread::spawn(move || {
        let (result, cancelled) = run_manual(rect, w, h);
        crate::toast::close_sticky(toast_raw);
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

fn row_diff(a: &[u8], b: &[u8], w: usize, x_step: usize) -> u64 {
    // 行内 RGB 平均绝对差（采样 x_step）
    let mut sum: u64 = 0;
    let mut cnt: u64 = 0;
    let mut x = 0;
    while x < w {
        let p = x * 4;
        let d = (a[p] as i32 - b[p] as i32).abs()
            + (a[p + 1] as i32 - b[p + 1] as i32).abs()
            + (a[p + 2] as i32 - b[p + 2] as i32).abs();
        sum += d as u64;
        cnt += 1;
        x += x_step;
    }
    sum / cnt.max(1)
}

/// 在 new 帧中查找与 prev 底部 band 匹配的起始行 k（使 prev 底 band 与 new[k..k+band] 对齐）
fn find_overlap(prev: &RgbaImage, new: &RgbaImage) -> Option<u32> {
    let w = prev.width() as usize;
    let ph = prev.height() as usize;
    let nh = new.height() as usize;
    if w != new.width() as usize {
        return None;
    }
    let band = 90usize.min(ph / 2).min(nh / 3);
    if band < 8 {
        return None;
    }
    let x_step = if w > 1200 { 8 } else { 4 };
    let y_step = 3usize;
    let prev_raw = prev.as_raw();
    let new_raw = new.as_raw();
    let band_top = ph - band;
    let max_k = nh.saturating_sub(band);
    if max_k == 0 {
        return None;
    }
    let mut best_k = 0usize;
    let mut best_score = u64::MAX;
    let mut k = 0usize;
    let step = if max_k > 400 { 4 } else { 1 };
    while k <= max_k {
        let mut score: u64 = 0;
        let mut cnt: u64 = 0;
        let mut y = 0usize;
        while y < band {
            let a = &prev_raw[((band_top + y) * w) * 4..((band_top + y) * w + w) * 4];
            let b = &new_raw[((k + y) * w) * 4..((k + y) * w + w) * 4];
            score += row_diff(a, b, w, x_step);
            cnt += 1;
            y += y_step;
        }
        let avg = score / cnt.max(1);
        if avg < best_score {
            best_score = avg;
            best_k = k;
        }
        if avg <= 2 {
            break;
        }
        k += step;
    }
    let lo = best_k.saturating_sub(step);
    let hi = (best_k + step).min(max_k);
    let mut fine_k = best_k;
    let mut fine = u64::MAX;
    for kk in lo..=hi {
        let mut score: u64 = 0;
        let mut cnt: u64 = 0;
        let mut y = 0usize;
        while y < band {
            let a = &prev_raw[((band_top + y) * w) * 4..((band_top + y) * w + w) * 4];
            let b = &new_raw[((kk + y) * w) * 4..((kk + y) * w + w) * 4];
            score += row_diff(a, b, w, 2);
            cnt += 1;
            y += 1;
        }
        let avg = score / cnt.max(1);
        if avg < fine {
            fine = avg;
            fine_k = kk;
        }
    }
    if fine <= 10 {
        Some(fine_k as u32)
    } else {
        None
    }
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
            if last_poll.elapsed() >= Duration::from_millis(160) {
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
                if let Some(k) = find_overlap(&last, &frame) {
                    let fh = frame.height();
                    let band = 90u32.min(last.height() / 2).min(fh / 3);
                    let start_row = (k + band).min(fh);
                    if start_row >= fh {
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
                }
                // 没匹配上（滚得太快/懒加载/滚回上方）：先不追加，等用户继续滚动或调整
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