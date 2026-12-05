use std::cell::RefCell;
use std::path::Path;
use windows::Win32::Foundation::{HWND, LPARAM, POINTL, WPARAM};
use windows::Win32::System::Com::{
    DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
    RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    DragQueryFileW, HDROP, ILCombine, ILFree, SHGetNameFromIDList,
    SIGDN_DESKTOPABSOLUTEPARSING,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::{Ref, Result, implement, w};

use crate::platform::shortcut::resolve_lnk_target;

pub const WM_APP_DROP_PATHS: u32 = WM_APP + 5;

thread_local! {
    static DROPPED_PATHS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static DROPPED_RAW_PATHS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub fn take_dropped_paths() -> Vec<String> {
    DROPPED_PATHS.with(|slot| std::mem::take(&mut *slot.borrow_mut()))
}

pub fn take_dropped_raw_paths() -> Vec<String> {
    DROPPED_RAW_PATHS.with(|slot| std::mem::take(&mut *slot.borrow_mut()))
}

pub struct OleDropRegistration {
    hwnd: HWND,
    registered: bool,
}

impl OleDropRegistration {
    pub fn register(hwnd: HWND) -> Self {
        unsafe {
            let target: IDropTarget = DockDropTarget { hwnd }.into();
            let registered = RegisterDragDrop(hwnd, &target).is_ok();
            Self { hwnd, registered }
        }
    }

    pub fn registered(&self) -> bool {
        self.registered
    }
}

impl Drop for OleDropRegistration {
    fn drop(&mut self) {
        if self.registered && !self.hwnd.is_invalid() {
            unsafe {
                let _ = RevokeDragDrop(self.hwnd);
            }
        }
    }
}

#[implement(IDropTarget)]
struct DockDropTarget {
    hwnd: HWND,
}

impl DockDropTarget {
    fn is_supported(data_obj: &IDataObject) -> bool {
        let fmt_hdrop = FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        if unsafe { data_obj.QueryGetData(&fmt_hdrop).is_ok() } {
            return true;
        }
        let cf_idlist = unsafe { RegisterClipboardFormatW(w!("Shell IDList Array")) } as u16;
        let fmt_idlist = FORMATETC {
            cfFormat: cf_idlist,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        unsafe { data_obj.QueryGetData(&fmt_idlist).is_ok() }
    }

    fn extract_paths(data_obj: &IDataObject) -> (Vec<String>, Vec<String>) {
        let mut results = Vec::new();
        let mut raw_results = Vec::new();

        // 1. 优先尝试 CF_HDROP（支持 .exe、.lnk、普通文件夹）
        let fmt_hdrop = FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        if let Ok(mut medium) = unsafe { data_obj.GetData(&fmt_hdrop) } {
            unsafe {
                let hdrop = HDROP(medium.u.hGlobal.0);
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                for i in 0..count {
                    let len = DragQueryFileW(hdrop, i, None);
                    if len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u16; (len + 1) as usize];
                    if DragQueryFileW(hdrop, i, Some(&mut buf)) > 0 {
                        let raw = String::from_utf16_lossy(&buf[..len as usize]);
                        raw_results.push(raw.clone());
                        let path_obj = Path::new(&raw);
                        if path_obj.is_dir() {
                            results.push(raw);
                        } else if path_obj
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
                        {
                            // 若 .lnk 指向真实 .exe 则存目标路径，否则保留 .lnk 本身（支持 UWP/文件夹快捷方式）
                            results.push(resolve_lnk_target(&raw).unwrap_or(raw));
                        } else {
                            results.push(raw);
                        }
                    }
                }
                ReleaseStgMedium(&mut medium);
            }
            if !results.is_empty() {
                return (results, raw_results);
            }
        }

        // 2. 尝试 Shell IDList Array（支持此电脑、回收站、控制面板、UWP 等虚拟对象）
        let cf_idlist = unsafe { RegisterClipboardFormatW(w!("Shell IDList Array")) } as u16;
        let fmt_idlist = FORMATETC {
            cfFormat: cf_idlist,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        if let Ok(mut medium) = unsafe { data_obj.GetData(&fmt_idlist) } {
            unsafe {
                let hglobal = medium.u.hGlobal;
                let ptr = GlobalLock(hglobal);
                if !ptr.is_null() {
                    let base = ptr as *const u8;
                    let cidl = std::ptr::read_unaligned(base as *const u32);
                    let parent_off = std::ptr::read_unaligned(base.add(4) as *const u32);
                    let parent_pidl = base.add(parent_off as usize) as *const ITEMIDLIST;
                    for i in 0..cidl {
                        let off = std::ptr::read_unaligned(
                            base.add(8 + (i as usize) * 4) as *const u32,
                        );
                        let child_pidl = base.add(off as usize) as *const ITEMIDLIST;
                        let full_pidl = ILCombine(Some(parent_pidl), Some(child_pidl));
                        if !full_pidl.is_null() {
                            if let Ok(pwstr) =
                                SHGetNameFromIDList(full_pidl, SIGDN_DESKTOPABSOLUTEPARSING)
                            {
                                if let Ok(name) = pwstr.to_string()
                                    && !name.is_empty()
                                {
                                    results.push(name);
                                }
                                windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0 as *const _));
                            }
                            ILFree(Some(full_pidl));
                        }
                    }
                    let _ = GlobalUnlock(hglobal);
                }
                ReleaseStgMedium(&mut medium);
            }
        }

        (results, raw_results)
    }
}

impl IDropTarget_Impl for DockDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: Ref<'_, IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        let ok = pdataobj.as_ref().is_some_and(DockDropTarget::is_supported);
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if ok { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = DROPEFFECT_COPY;
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Ref<'_, IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        let (paths, raw_paths) = pdataobj
            .as_ref()
            .map(DockDropTarget::extract_paths)
            .unwrap_or_default();

        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = if paths.is_empty() && raw_paths.is_empty() {
                    DROPEFFECT_NONE
                } else {
                    DROPEFFECT_COPY
                };
            }
        }

        if !paths.is_empty() || !raw_paths.is_empty() {
            DROPPED_PATHS.with(|slot| {
                slot.borrow_mut().extend(paths);
            });
            DROPPED_RAW_PATHS.with(|slot| {
                slot.borrow_mut().extend(raw_paths);
            });
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_APP_DROP_PATHS, WPARAM(0), LPARAM(0));
            }
        }
        Ok(())
    }
}

const _: Option<*mut STGMEDIUM> = None;
