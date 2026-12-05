use std::collections::HashMap;
use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    AO_NONE, ApplicationActivationManager, IApplicationActivationManager, ILFree, SHFILEINFOW,
    SHGFI_DISPLAYNAME, SHGFI_PIDL, SHGetFileInfoW, SHParseDisplayName, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOW;
use windows::core::{PCWSTR, w};

static NAME_CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

/// 读取可执行文件版本资源中的 FileDescription（优先中文/英文），失败时回退到文件名。
pub fn get_friendly_app_name(exe_path: &str) -> String {
    let cache = NAME_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = exe_path.to_lowercase();
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.get(&key)
    {
        return cached.clone();
    }

    let resolved = if exe_path.starts_with("::") || exe_path.starts_with("shell:") {
        read_shell_display_name(exe_path).unwrap_or_else(|| exe_path.to_string())
    } else if Path::new(exe_path).is_dir() {
        Path::new(exe_path)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(exe_path)
            .to_string()
    } else {
        read_version_description(exe_path).unwrap_or_else(|| {
            Path::new(exe_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("App")
                .to_string()
        })
    };

    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, resolved.clone());
    }
    resolved
}

fn read_version_description(exe_path: &str) -> Option<String> {
    let wide: Vec<u16> = OsStr::new(exe_path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), Some(&mut handle));
        if size == 0 {
            return None;
        }

        let mut buf = vec![0u8; size as usize];
        if GetFileVersionInfoW(
            PCWSTR(wide.as_ptr()),
            Some(handle),
            size,
            buf.as_mut_ptr() as *mut c_void,
        )
        .is_err()
        {
            return None;
        }

        #[repr(C)]
        #[derive(Clone, Copy)]
        struct LangAndCodePage {
            language: u16,
            code_page: u16,
        }

        let mut trans_ptr: *mut c_void = std::ptr::null_mut();
        let mut trans_len: u32 = 0;
        let trans_sub = to_wide(r"\VarFileInfo\Translation");
        let mut pairs: Vec<(u16, u16)> = Vec::new();
        if VerQueryValueW(
            buf.as_ptr() as *const c_void,
            PCWSTR(trans_sub.as_ptr()),
            &mut trans_ptr,
            &mut trans_len,
        )
        .as_bool()
            && !trans_ptr.is_null()
            && trans_len as usize >= std::mem::size_of::<LangAndCodePage>()
        {
            let count = trans_len as usize / std::mem::size_of::<LangAndCodePage>();
            let slice = std::slice::from_raw_parts(trans_ptr as *const LangAndCodePage, count);
            // 优先简体中文 (0x0804)，其次英文 (0x0409)，再其余语言
            for p in slice {
                if p.language == 0x0804 {
                    pairs.push((p.language, p.code_page));
                }
            }
            for p in slice {
                if p.language == 0x0409 {
                    pairs.push((p.language, p.code_page));
                }
            }
            for p in slice {
                if p.language != 0x0804 && p.language != 0x0409 {
                    pairs.push((p.language, p.code_page));
                }
            }
        }
        pairs.push((0x0804, 0x04B0));
        pairs.push((0x0409, 0x04B0));

        for (lang, cp) in pairs {
            for field in ["FileDescription", "ProductName"] {
                let sub = format!(r"\StringFileInfo\{:04x}{:04x}\{}", lang, cp, field);
                let sub_w = to_wide(&sub);
                let mut val_ptr: *mut c_void = std::ptr::null_mut();
                let mut val_len: u32 = 0;
                if VerQueryValueW(
                    buf.as_ptr() as *const c_void,
                    PCWSTR(sub_w.as_ptr()),
                    &mut val_ptr,
                    &mut val_len,
                )
                .as_bool()
                    && !val_ptr.is_null()
                    && val_len > 1
                {
                    let slice = std::slice::from_raw_parts(val_ptr as *const u16, val_len as usize);
                    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                    let text = String::from_utf16_lossy(&slice[..end]).trim().to_string();
                    if !text.is_empty() {
                        return Some(text);
                    }
                }
            }
        }
        None
    }
}

fn read_shell_display_name(parsing_name: &str) -> Option<String> {
    let wide = to_wide(parsing_name);
    unsafe {
        let mut pidl = std::ptr::null_mut();
        if SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None).is_err()
            || pidl.is_null()
        {
            return None;
        }
        let mut shfi = SHFILEINFOW::default();
        let res = SHGetFileInfoW(
            PCWSTR(pidl as *const u16),
            Default::default(),
            Some(&mut shfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_PIDL | SHGFI_DISPLAYNAME,
        );
        ILFree(Some(pidl));
        if res == 0 {
            return None;
        }
        let end = shfi
            .szDisplayName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(shfi.szDisplayName.len());
        let name = String::from_utf16_lossy(&shfi.szDisplayName[..end])
            .trim()
            .to_string();
        if name.is_empty() { None } else { Some(name) }
    }
}

fn extract_aumid(path: &str) -> Option<&str> {
    let lower = path.to_lowercase();
    if lower.starts_with("shell:appsfolder\\") {
        let rest = &path["shell:appsfolder\\".len()..];
        if !rest.is_empty() {
            return Some(rest);
        }
    } else if lower.starts_with("::{4234d49b-0245-4df3-b780-3893943456e1}\\") {
        let rest = &path["::{4234d49b-0245-4df3-b780-3893943456e1}\\".len()..];
        if !rest.is_empty() {
            return Some(rest);
        }
    }
    None
}

/// 在后台线程异步启动应用：微软商店/UWP 应用优先使用 `IApplicationActivationManager`，其余使用 `ShellExecuteW`。
pub fn launch_app_async(path: String) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let mut launched = false;
        if let Some(aumid) = extract_aumid(&path)
            && let Ok(mgr) = CoCreateInstance::<_, IApplicationActivationManager>(
                &ApplicationActivationManager,
                None,
                CLSCTX_ALL,
            )
        {
            let aumid_w = to_wide(aumid);
            launched = mgr
                .ActivateApplication(PCWSTR(aumid_w.as_ptr()), None, AO_NONE)
                .is_ok();
        }
        if !launched {
            let path_w = to_wide(&path);
            let _ = ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(path_w.as_ptr()),
                None,
                None,
                SW_SHOW,
            );
        }
        CoUninitialize();
    });
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}
