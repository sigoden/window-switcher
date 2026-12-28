use crate::app::WM_USER_SWITCH_APPS_DONE;
use crate::utils::{check_error, get_window_user_data, set_window_user_data};

use anyhow::{anyhow, Result};
use std::ffi::c_void;
use std::mem::size_of;
use windows::core::{w, PCWSTR};
use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::{
        Dwm::{
            DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmSetWindowAttribute,
            DwmUnregisterThumbnail, DwmUpdateThumbnailProperties, DWMWA_BORDER_COLOR,
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWM_THUMBNAIL_PROPERTIES,
            DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY,
            DWM_TNP_VISIBLE, DWM_WINDOW_CORNER_PREFERENCE,
        },
        Gdi::{CreateSolidBrush, DeleteObject, HBRUSH},
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, LoadCursorW, PostMessageW,
        RegisterClassW, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST, IDC_ARROW,
        SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_ERASEBKGND, WM_LBUTTONUP, WNDCLASSW,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    },
};

pub const PREVIEW_MAX_WIDTH_BASE: i32 = 480;
pub const PREVIEW_MAX_HEIGHT_BASE: i32 = 270;
pub const PREVIEW_GAP_BASE: i32 = 16;
const PREVIEW_PADDING_BASE: i32 = 6;
const PREVIEW_SCREEN_MARGIN_BASE: i32 = 16;

const PREVIEW_CLASS_NAME: PCWSTR = w!("Window Switcher Preview");
const PREVIEW_BG_COLOR: COLORREF = COLORREF(0x001E1C1C); // #1C1C1E in 0x00BBGGRR
const PREVIEW_BORDER_COLOR: COLORREF = COLORREF(0x00736E6E); // #6E6E73 in 0x00BBGGRR

pub struct PreviewWindow {
    hwnd: HWND,
    bg_brush: HBRUSH,
    thumbnail: Option<isize>,
    current_target: Option<HWND>,
}

impl PreviewWindow {
    pub fn new(owner_hwnd: HWND) -> Result<Self> {
        let hinstance = unsafe { GetModuleHandleW(None) }
            .map_err(|err| anyhow!("Failed to get module handle for preview, {err}"))?;
        let hcursor = unsafe { LoadCursorW(None, IDC_ARROW) }
            .map_err(|err| anyhow!("Failed to load cursor for preview, {err}"))?;
        let bg_brush = unsafe { CreateSolidBrush(PREVIEW_BG_COLOR) };

        let window_class = WNDCLASSW {
            hCursor: hcursor,
            hInstance: hinstance.into(),
            hbrBackground: bg_brush,
            lpszClassName: PREVIEW_CLASS_NAME,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(preview_window_proc),
            ..Default::default()
        };

        let atom = check_error(|| unsafe { RegisterClassW(&window_class) })
            .map_err(|err| anyhow!("Failed to register preview window class, {err}"))?;

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(atom as _),
                PREVIEW_CLASS_NAME,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
        }
        .map_err(|err| {
            unsafe {
                let _ = DeleteObject(bg_brush.into());
            }
            anyhow!("Failed to create preview window, {err}")
        })?;

        if let Err(err) = check_error(|| set_window_user_data(hwnd, owner_hwnd.0 as isize)) {
            unsafe {
                let _ = DestroyWindow(hwnd);
                let _ = DeleteObject(bg_brush.into());
            }
            return Err(anyhow!("Failed to set preview owner hwnd, {err}"));
        }

        unsafe {
            let corner_pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner_pref as *const DWM_WINDOW_CORNER_PREFERENCE as *const c_void,
                size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
            let border_color = PREVIEW_BORDER_COLOR;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &border_color as *const COLORREF as *const c_void,
                size_of::<COLORREF>() as u32,
            );
        }

        Ok(Self {
            hwnd,
            bg_brush,
            thumbnail: None,
            current_target: None,
        })
    }

    pub fn max_reserved_height(monitor_height: i32, dpi_scale: f64) -> i32 {
        let max_h = ((PREVIEW_MAX_HEIGHT_BASE as f64 * dpi_scale).round() as i32)
            .min((monitor_height as f64 * 0.35) as i32);
        let gap = (PREVIEW_GAP_BASE as f64 * dpi_scale).round() as i32;
        max_h + gap
    }

    pub fn show(&mut self, target_hwnd: HWND, monitor_rect: RECT, grid_top_y: i32, dpi_scale: f64) {
        if target_hwnd == self.hwnd || target_hwnd.0.is_null() {
            self.hide();
            return;
        }

        let padding = (PREVIEW_PADDING_BASE as f64 * dpi_scale).round() as i32;
        let gap = (PREVIEW_GAP_BASE as f64 * dpi_scale).round() as i32;
        let margin = (PREVIEW_SCREEN_MARGIN_BASE as f64 * dpi_scale).round() as i32;

        let monitor_w = monitor_rect.right - monitor_rect.left;
        let monitor_h = monitor_rect.bottom - monitor_rect.top;
        let max_w = ((PREVIEW_MAX_WIDTH_BASE as f64 * dpi_scale).round() as i32)
            .min((monitor_w as f64 * 0.45) as i32);
        let max_h = ((PREVIEW_MAX_HEIGHT_BASE as f64 * dpi_scale).round() as i32)
            .min((monitor_h as f64 * 0.35) as i32)
            .min((grid_top_y - gap - monitor_rect.top - margin).max(80));
        let inner_max_w = (max_w - padding * 2).max(1);
        let inner_max_h = (max_h - padding * 2).max(1);

        let (thumb, old_thumb) = if self.current_target == Some(target_hwnd) {
            if let Some(existing) = self.thumbnail {
                (existing, None)
            } else {
                match unsafe { DwmRegisterThumbnail(self.hwnd, target_hwnd) } {
                    Ok(new_thumb) => {
                        let old = self.thumbnail.replace(new_thumb);
                        self.current_target = Some(target_hwnd);
                        (new_thumb, old)
                    }
                    Err(_) => {
                        self.hide();
                        return;
                    }
                }
            }
        } else {
            match unsafe { DwmRegisterThumbnail(self.hwnd, target_hwnd) } {
                Ok(new_thumb) => {
                    let old = self.thumbnail.replace(new_thumb);
                    self.current_target = Some(target_hwnd);
                    (new_thumb, old)
                }
                Err(_) => {
                    self.hide();
                    return;
                }
            }
        };

        let source_size = match unsafe { DwmQueryThumbnailSourceSize(thumb) } {
            Ok(size) if size.cx > 0 && size.cy > 0 => size,
            _ => {
                if let Some(old) = old_thumb {
                    unsafe {
                        let _ = DwmUnregisterThumbnail(old);
                    }
                }
                self.hide();
                return;
            }
        };

        let scale = (inner_max_w as f64 / source_size.cx as f64)
            .min(inner_max_h as f64 / source_size.cy as f64)
            .min(1.0);
        let thumb_w = ((source_size.cx as f64 * scale).round() as i32).max(1);
        let thumb_h = ((source_size.cy as f64 * scale).round() as i32).max(1);
        let win_w = thumb_w + padding * 2;
        let win_h = thumb_h + padding * 2;
        let win_x = monitor_rect.left + (monitor_w - win_w) / 2;
        let win_y = (grid_top_y - gap - win_h).max(monitor_rect.top + margin);

        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_VISIBLE
                | DWM_TNP_OPACITY
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT {
                left: padding,
                top: padding,
                right: padding + thumb_w,
                bottom: padding + thumb_h,
            },
            opacity: 255,
            fVisible: true.into(),
            fSourceClientAreaOnly: false.into(),
            ..Default::default()
        };

        unsafe {
            let _ = DwmUpdateThumbnailProperties(thumb, &props);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                win_x,
                win_y,
                win_w,
                win_h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            if let Some(old) = old_thumb {
                let _ = DwmUnregisterThumbnail(old);
            }
        }
    }

    pub fn hide(&mut self) {
        if let Some(thumb) = self.thumbnail.take() {
            unsafe {
                let _ = DwmUnregisterThumbnail(thumb);
            }
        }
        self.current_target = None;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for PreviewWindow {
    fn drop(&mut self) {
        self.hide();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = DeleteObject(self.bg_brush.into());
        }
    }
}

unsafe extern "system" fn preview_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_LBUTTONUP => {
            if let Ok(owner_raw) = check_error(|| get_window_user_data(hwnd)) {
                if owner_raw != 0 {
                    let owner = HWND(owner_raw as _);
                    let _ = PostMessageW(Some(owner), WM_USER_SWITCH_APPS_DONE, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => DefWindowProcW(hwnd, msg, wparam, lparam),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
