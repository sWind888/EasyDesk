use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC, SelectObject,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SYSICONINDEX, SHGetFileInfoW, SHGetImageList, SHFILEINFOW,
    SHIL_JUMBO,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::PCWSTR;

pub struct ExtractedIcon {
    pub width: u32,
    pub height: u32,
    /// 预乘 Alpha 的 BGRA 像素数据，可直接上传至 Direct2D。
    pub bgra_premultiplied: Vec<u8>,
}

/// 从可执行文件路径提取高清图标（优先 256px Jumbo，失败回退 LargeIcon）。
pub fn extract_exe_icon(exe_path: &str) -> Option<ExtractedIcon> {
    let wide: Vec<u16> = OsStr::new(exe_path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let mut shfi = SHFILEINFOW::default();
        let flags = SHGFI_ICON | SHGFI_LARGEICON | SHGFI_SYSICONINDEX;
        let res = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut shfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        if res == 0 {
            return None;
        }

        let fallback_icon = shfi.hIcon;
        let jumbo_icon = SHGetImageList::<IImageList>(SHIL_JUMBO as i32)
            .ok()
            .and_then(|list| list.GetIcon(shfi.iIcon, ILD_TRANSPARENT.0).ok());

        let target_icon = jumbo_icon.unwrap_or(fallback_icon);
        let extracted = hicon_to_bgra_premultiplied(target_icon);

        if let Some(j_icon) = jumbo_icon {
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
        })
    }
}

/// 抑制未使用 HWND 导入告警的占位（若后续需要可移除）。
const _: Option<HWND> = None;
