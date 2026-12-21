//! 滚动长截图：在选定区域内自动向下滚轮并逐帧拼接（重叠区域对齐）
#![allow(non_snake_case)]
use image::RgbaImage;
use windows_sys::Win32::Foundation::RECT;

pub struct ScrollMsg {
    pub result: Result<RgbaImage, String>,
}

pub fn register() {}

pub fn start(rect: RECT) {
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w < 16 || h < 16 {
        crate::app::toast("PShop 长截图", "选区太小");
        return;
    }
    crate::app::with_app(|a| a.scrolling = true);
    let hwnd_main = crate::app::main_hwnd() as isize;
    std::thread::spawn(move || {
        let res = run_scroll(rect, w, h);
        let m = Box::new(ScrollMsg { result: res });
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(hwnd_main as _, crate::app::WM_SCROLL_DONE, 0, Box::into_raw(m) as isize);
        }
    });
    crate::app::toast("PShop 长截图", "开始自动滚动截图，请勿操作鼠标；完成后自动进入编辑器");
}

fn row_diff(a: &[u8], b: &[u8], w: usize, x_step: usize) -> u64 {
    // 行内 RGB 平均绝对差（采样 x_step）
    let mut sum: u64 = 0;
    let mut cnt: u64 = 0;
    let mut x = 0;
    while x < w {
        let p = x * 4;
        let d = (a[p] as i32 - b[p] as i32).abs() + (a[p + 1] as i32 - b[p + 1] as i32).abs() + (a[p + 2] as i32 - b[p + 2] as i32).abs();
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
    // 粗搜：每隔 k_step 行求一次匹配，再在最优附近细化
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
        // 偏好靠上的 k（说明新增内容多）
        if avg < best_score {
            best_score = avg;
            best_k = k;
        }
        if avg <= 2 {
            break;
        }
        k += step;
    }
    // 精细搜索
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

fn run_scroll(rect: RECT, w: i32, h: i32) -> Result<RgbaImage, String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    let cx = rect.left + w / 2;
    let cy = rect.top + h / 2;
    unsafe {
        SetCursorPos(cx, cy);
    }
    let first = crate::win::capture_rect(rect.left, rect.top, w, h).ok_or_else(|| "首帧采集失败".to_string())?;
    let mut stitched = first.clone();
    let mut last = first;
    let mut partial_note = false;
    let max_total_h: u32 = 20000;
    let mut progress = 0usize;
    for _step in 0..60 {
        if stitched.height() >= max_total_h {
            partial_note = true;
            break;
        }
        unsafe {
            SetCursorPos(cx, cy);
            mouse_event(MOUSEEVENTF_WHEEL, 0, 0, -(120 * 4), 0);
        }
        std::thread::sleep(std::time::Duration::from_millis(420));
        let Some(frame) = crate::win::capture_rect(rect.left, rect.top, w, h) else {
            partial_note = true;
            break;
        };
        // 画面没变化 → 已到底
        let mut same = true;
        {
            let a = last.as_raw();
            let b = frame.as_raw();
            let mut i = 0usize;
            let len = a.len().min(b.len());
            let stride = 4 * 37;
            while i < len {
                if (a[i] as i32 - b[i] as i32).abs() > 6 {
                    same = false;
                    break;
                }
                i += stride;
            }
        }
        if same {
            break;
        }
        match find_overlap(&last, &frame) {
            Some(k) => {
                let fh = frame.height();
                let band = 90u32.min(last.height() / 2).min(fh / 3);
                let start_row = (k + band).min(fh);
                if start_row >= fh {
                    break;
                }
                let add_h = fh - start_row;
                let new_h = stitched.height() + add_h;
                let mut merged = RgbaImage::new(stitched.width(), new_h);
                image::imageops::replace(&mut merged, &stitched, 0, 0);
                let piece = image::imageops::crop_imm(&frame, 0, start_row, frame.width(), add_h).to_image();
                image::imageops::replace(&mut merged, &piece, 0, stitched.height() as i64);
                stitched = merged;
                last = frame;
                progress += 1;
            }
            None => {
                // 采样没匹配上：可能是滚动到位（内容不足）或懒加载，停止并保留当前结果
                partial_note = progress > 0;
                break;
            }
        }
    }
    if progress == 0 {
        return Err("未检测到可拼接的滚动（页面可能已到底部，或该窗口不响应滚轮）".into());
    }
    let _ = partial_note;
    Ok(stitched)
}