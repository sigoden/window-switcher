use super::{to_wstring, window::get_aumid, window::get_process_aumid};

use std::{ffi::c_void, path::Path};
use windows::core::PCWSTR;
use windows::Win32::{
    Foundation::HWND,
    Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
    System::Com::CoTaskMemFree,
    UI::Shell::{IShellItem, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY},
};

/// File Explorer calls itself "Windows Explorer" in its file description.
const EXPLORER_AUMID: &str = "Microsoft.Windows.Explorer";

pub fn get_app_name(module_path: &str, hwnd: HWND) -> String {
    let base_path = module_path.split("::").next().unwrap_or(module_path);
    if base_path.to_lowercase().ends_with("\\explorer.exe") {
        if let Some(name) = get_start_menu_name(EXPLORER_AUMID) {
            return name;
        }
    }
    get_aumid(hwnd)
        .and_then(|aumid| get_start_menu_name(&aumid))
        .or_else(|| get_process_aumid(hwnd).and_then(|aumid| get_start_menu_name(&aumid)))
        .unwrap_or_else(|| get_exe_name(module_path))
}

/// Gets the name from the executable only, which is faster but less friendly.
pub fn get_exe_name(module_path: &str) -> String {
    let base_path = module_path.split("::").next().unwrap_or(module_path);
    get_file_description(base_path).unwrap_or_else(|| {
        Path::new(base_path)
            .file_stem()
            .map(|v| v.to_string_lossy().to_string())
            .unwrap_or_default()
    })
}

/// Gets the localized name that the start menu shows for the app.
/// Requires COM to be initialized on the current thread.
fn get_start_menu_name(aumid: &str) -> Option<String> {
    if aumid.is_empty() {
        return None;
    }
    let path = to_wstring(&format!("shell:AppsFolder\\{aumid}"));
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(PCWSTR::from_raw(path.as_ptr()), None).ok()?;
        let name_ptr = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let name = name_ptr.to_string().ok();
        CoTaskMemFree(Some(name_ptr.as_ptr() as *const c_void));
        name.filter(|v| !v.is_empty())
    }
}

fn get_file_description(path: &str) -> Option<String> {
    let path = to_wstring(path);
    let path = PCWSTR::from_raw(path.as_ptr());
    unsafe {
        let size = GetFileVersionInfoSizeW(path, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(path, None, size, data.as_mut_ptr() as *mut c_void).ok()?;

        // The first entry holds the language and the code page.
        let translation = query_version_value(&data, "\\VarFileInfo\\Translation")?;
        let (language, code_page) = match translation {
            [language, code_page, ..] => (language, code_page),
            _ => return None,
        };
        let key = format!("\\StringFileInfo\\{language:04x}{code_page:04x}\\FileDescription");
        let description = String::from_utf16_lossy(query_version_value(&data, &key)?);
        let description = description.trim_end_matches('\0').trim();
        (!description.is_empty()).then(|| description.to_string())
    }
}

unsafe fn query_version_value<'a>(data: &'a [u8], key: &str) -> Option<&'a [u16]> {
    let is_text = key.starts_with("\\StringFileInfo");
    let key = to_wstring(key);
    let mut value = std::ptr::null_mut();
    let mut len = 0u32;
    let found = VerQueryValueW(
        data.as_ptr() as *const c_void,
        PCWSTR::from_raw(key.as_ptr()),
        &mut value,
        &mut len,
    );
    if !found.as_bool() || value.is_null() || len == 0 {
        return None;
    }
    // The length is in characters for texts, and in bytes for other values.
    let len = if is_text { len } else { len / 2 };
    Some(std::slice::from_raw_parts(
        value as *const u16,
        len as usize,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};

    #[test]
    fn test_get_start_menu_name() {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.unwrap();
        assert!(get_start_menu_name(EXPLORER_AUMID).is_some());
        assert_eq!(get_start_menu_name("Not.Exist.App"), None);
        assert_eq!(get_start_menu_name(""), None);
    }

    #[test]
    fn test_get_file_description() {
        let explorer = "C:\\Windows\\explorer.exe";
        assert!(get_file_description(explorer).is_some());
        assert_eq!(get_file_description("C:\\not-exist.exe"), None);
    }

    #[test]
    fn test_get_app_name_falls_back_to_file_name() {
        let name = get_app_name("C:\\not-exist\\Some App.exe::Default", HWND::default());
        assert_eq!(name, "Some App");
    }
}
