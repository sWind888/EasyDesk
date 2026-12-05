use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::mpsc::{self, Receiver, Sender};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_PROPERTIES1, ID2D1Bitmap1, ID2D1DeviceContext,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC, SelectObject,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    ILFree, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_PIDL, SHGFI_SYSICONINDEX,
    SHGetFileInfoW, SHGetImageList, SHIL_EXTRALARGE, SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, HICON, ICONINFO, PostMessageW, WM_APP,
};
use windows::core::PCWSTR;

pub struct ExtractedIcon {
    pub width: u32,
    pub height: u32,
    /// 预乘 Alpha 的 BGRA 像素数据，可直接上传至 Direct2D。
    pub bgra_premultiplied: Vec<u8>,
    /// 从图标像素中提取的代表主色调（RGB），用于自动取色圆角方块底板。
    pub accent_rgb: Option<(u8, u8, u8)>,
}

pub const WM_APP_ICONS_READY: u32 = WM_APP + 11;

pub struct CachedIcon {
    pub bitmap: ID2D1Bitmap1,
    pub accent_rgb: Option<(u8, u8, u8)>,
}

enum IconEntry {
    Loading(u64),
    Ready(Option<CachedIcon>),
}

type LoadedIcons = Vec<(String, u64, Option<ExtractedIcon>)>;

struct IconJob {
    hwnd: isize,
    paths: Vec<(String, u64, String)>,
    loaded: Sender<LoadedIcons>,
}

thread_local! {
    static ICON_WORKER: RefCell<Option<Sender<IconJob>>> = const { RefCell::new(None) };
}

pub fn stop_icon_worker() {
    ICON_WORKER.with(|slot| drop(slot.borrow_mut().take()));
}

fn load_icons(receiver: Receiver<IconJob>) {
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    while let Ok(job) = receiver.recv() {
        let result = job
            .paths
            .into_iter()
            .map(|(key, id, path)| (key, id, com.then(|| extract_exe_icon(&path)).flatten()))
            .collect();
        if job.loaded.send(result).is_ok() {
            // Only pixel data crosses threads. The UI thread owns the Direct2D bitmaps.
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(job.hwnd as *mut _)),
                    WM_APP_ICONS_READY,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
    if com {
        unsafe { CoUninitialize() };
    }
}

pub struct IconCache {
    entries: HashMap<String, IconEntry>,
    next_request: u64,
    loaded: Receiver<LoadedIcons>,
    results: Sender<LoadedIcons>,
}

impl IconCache {
    pub fn new() -> Self {
        let (results, loaded) = mpsc::channel();
        Self {
            entries: HashMap::new(),
            next_request: 0,
            loaded,
            results,
        }
    }

    pub fn request<'a>(&mut self, hwnd: HWND, paths: impl Iterator<Item = (&'a str, &'a str)>) {
        let first_id = self.next_request;
        let mut missing = Vec::new();
        for (key, path) in paths {
            if !self.entries.contains_key(key) {
                let id = self.next_request;
                self.next_request += 1;
                self.entries.insert(key.to_owned(), IconEntry::Loading(id));
                missing.push((key.to_owned(), id, path.to_owned()));
            }
        }
        if missing.is_empty() {
            return;
        }
        let queued = ICON_WORKER.with(|slot| {
            let mut worker = slot.borrow_mut();
            if worker.is_none() {
                let (jobs, receiver) = mpsc::channel();
                if std::thread::Builder::new()
                    .name("EasyDesk icons".into())
                    .spawn(move || load_icons(receiver))
                    .is_ok()
                {
                    *worker = Some(jobs);
                }
            }
            worker.as_ref().is_some_and(|jobs| {
                jobs.send(IconJob {
                    hwnd: hwnd.0 as isize,
                    paths: missing,
                    loaded: self.results.clone(),
                })
                .is_ok()
            })
        });
        if !queued {
            for entry in self.entries.values_mut() {
                if matches!(entry, IconEntry::Loading(id) if *id >= first_id) {
                    *entry = IconEntry::Ready(None);
                }
            }
        }
    }

    pub fn upload_ready(&mut self, ctx: &ID2D1DeviceContext) -> bool {
        let mut changed = false;
        for result in self.loaded.try_iter() {
            for (key, id, icon) in result {
                let Some(entry) = self.entries.get_mut(&key) else {
                    continue;
                };
                if !matches!(entry, IconEntry::Loading(current) if *current == id) {
                    continue;
                }
                let cached = icon.and_then(|icon| unsafe {
                    let props = D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        ..Default::default()
                    };
                    ctx.CreateBitmap(
                        D2D_SIZE_U {
                            width: icon.width,
                            height: icon.height,
                        },
                        Some(icon.bgra_premultiplied.as_ptr().cast()),
                        icon.width * 4,
                        &props,
                    )
                    .ok()
                    .map(|bitmap| CachedIcon {
                        bitmap,
                        accent_rgb: icon.accent_rgb,
                    })
                });
                changed |= cached.is_some();
                *entry = IconEntry::Ready(cached);
            }
        }
        changed
    }

    pub fn get(&self, key: &str) -> Option<&CachedIcon> {
        match self.entries.get(key) {
            Some(IconEntry::Ready(Some(icon))) => Some(icon),
            _ => None,
        }
    }

    pub fn invalidate(&mut self, key: &str) {
        self.entries.remove(key);
    }
}

/// 从可执行文件路径提取高清图标（优先 256px Jumbo，失败回退 LargeIcon）。
pub fn extract_exe_icon(exe_path: &str) -> Option<ExtractedIcon> {
    let wide: Vec<u16> = OsStr::new(exe_path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let mut shfi = SHFILEINFOW::default();
        let is_shell_obj = exe_path.starts_with("::") || exe_path.starts_with("shell:");
        let res = if is_shell_obj {
            let mut pidl = std::ptr::null_mut();
            if SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None).is_err()
                || pidl.is_null()
            {
                return None;
            }
            let r = SHGetFileInfoW(
                PCWSTR(pidl as *const u16),
                Default::default(),
                Some(&mut shfi),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_PIDL | SHGFI_ICON | SHGFI_LARGEICON | SHGFI_SYSICONINDEX,
            );
            ILFree(Some(pidl));
            r
        } else {
            let flags = SHGFI_ICON | SHGFI_LARGEICON | SHGFI_SYSICONINDEX;
            SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                FILE_ATTRIBUTE_NORMAL,
                Some(&mut shfi),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                flags,
            )
        };
        if res == 0 {
            return None;
        }

        let fallback_icon = shfi.hIcon;
        // 使用 48px ExtraLarge 替代 256px Jumbo，避免把系统超大 256px 图标缓存表载入进程内存
        let xl_icon = SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32)
            .ok()
            .and_then(|list| list.GetIcon(shfi.iIcon, ILD_TRANSPARENT.0).ok());

        let target_icon = xl_icon.unwrap_or(fallback_icon);
        let extracted = hicon_to_bgra_premultiplied(target_icon);

        if let Some(j_icon) = xl_icon {
            let _ = DestroyIcon(j_icon);
        }
        if !fallback_icon.is_invalid() {
            let _ = DestroyIcon(fallback_icon);
        }

        extracted
    }
}

unsafe fn hicon_to_bgra_premultiplied(hicon: HICON) -> Option<ExtractedIcon> {
    if hicon.is_invalid() {
        return None;
    }

    unsafe {
        let mut icon_info = ICONINFO::default();
        if GetIconInfo(hicon, &mut icon_info).is_err() {
            return None;
        }

        let result = if !icon_info.hbmColor.is_invalid() {
            read_color_bitmap(icon_info.hbmColor, icon_info.hbmMask)
        } else {
            None
        };

        if !icon_info.hbmColor.is_invalid() {
            let _ = DeleteObject(icon_info.hbmColor.into());
        }
        if !icon_info.hbmMask.is_invalid() {
            let _ = DeleteObject(icon_info.hbmMask.into());
        }
        result
    }
}

unsafe fn read_color_bitmap(hbm_color: HBITMAP, hbm_mask: HBITMAP) -> Option<ExtractedIcon> {
    unsafe {
        let mut bmp = BITMAP::default();
        if GetObjectW(
            hbm_color.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut _ as *mut _),
        ) == 0
        {
            return None;
        }

        let width = bmp.bmWidth;
        let height = bmp.bmHeight.abs();
        if width <= 0 || height <= 0 || width > 512 || height > 512 {
            return None;
        }

        let hdc: HDC = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return None;
        }

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // 负高度表示自顶向下（top-down）扫描行，符合 Direct2D 坐标系
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let pixel_count = (width * height) as usize;
        let mut pixels = vec![0u8; pixel_count * 4];
        let old = SelectObject(hdc, hbm_color.into());
        let scanlines = GetDIBits(
            hdc,
            hbm_color,
            0,
            height as u32,
            Some(pixels.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        SelectObject(hdc, old);

        if scanlines == 0 {
            let _ = DeleteDC(hdc);
            return None;
        }

        // 检查是否所有像素 Alpha 均为 0（老式无 Alpha 图标），若是则用 hbmMask 补全 Alpha
        let has_alpha = pixels.chunks_exact(4).any(|px| px[3] != 0);
        if !has_alpha && !hbm_mask.is_invalid() {
            let mut mask_pixels = vec![0u8; pixel_count * 4];
            let old_mask = SelectObject(hdc, hbm_mask.into());
            let mask_lines = GetDIBits(
                hdc,
                hbm_mask,
                0,
                height as u32,
                Some(mask_pixels.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            SelectObject(hdc, old_mask);
            if mask_lines > 0 {
                for (px, mask) in pixels.chunks_exact_mut(4).zip(mask_pixels.chunks_exact(4)) {
                    px[3] = if mask[0] == 0 { 255 } else { 0 };
                }
            }
        } else if !has_alpha {
            for px in pixels.chunks_exact_mut(4) {
                px[3] = 255;
            }
        }

        let _ = DeleteDC(hdc);

        // 提取代表主色调（在预乘前基于原始 RGB 统计）
        let accent_rgb = compute_accent_rgb(&pixels);

        // 预乘 Alpha（Direct2D 要求 D2D1_ALPHA_MODE_PREMULTIPLIED）
        for px in pixels.chunks_exact_mut(4) {
            let a = px[3] as u16;
            if a == 0 {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
            } else if a < 255 {
                px[0] = ((px[0] as u16 * a) / 255) as u8;
                px[1] = ((px[1] as u16 * a) / 255) as u8;
                px[2] = ((px[2] as u16 * a) / 255) as u8;
            }
        }

        Some(ExtractedIcon {
            width: width as u32,
            height: height as u32,
            bgra_premultiplied: pixels,
            accent_rgb,
        })
    }
}

fn compute_accent_rgb(bgra: &[u8]) -> Option<(u8, u8, u8)> {
    let mut sum_r = 0f64;
    let mut sum_g = 0f64;
    let mut sum_b = 0f64;
    let mut weight_sum = 0f64;

    // 跳步采样加速统计
    for px in bgra.chunks_exact(4).step_by(4) {
        let a = px[3];
        if a < 128 {
            continue;
        }
        let b = px[0] as f64;
        let g = px[1] as f64;
        let r = px[2] as f64;
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let sat = if max_c > 0.0 {
            (max_c - min_c) / max_c
        } else {
            0.0
        };
        // 忽略纯白/纯黑底色，优先高饱和度色彩
        if sat < 0.15 {
            continue;
        }
        let w = sat * (a as f64 / 255.0);
        sum_r += r * w;
        sum_g += g * w;
        sum_b += b * w;
        weight_sum += w;
    }

    if weight_sum > 0.5 {
        Some((
            (sum_r / weight_sum).round().clamp(0.0, 255.0) as u8,
            (sum_g / weight_sum).round().clamp(0.0, 255.0) as u8,
            (sum_b / weight_sum).round().clamp(0.0, 255.0) as u8,
        ))
    } else {
        None
    }
}

/// 抑制未使用 HWND 导入告警的占位（若后续需要可移除）。
const _: Option<HWND> = None;
