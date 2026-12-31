use crate::config::{edit_config_file, Config};
use crate::foreground::ForegroundWatcher;
use crate::keyboard::KeyboardListener;
use crate::painter::{get_cursor_pos, GdiAAPainter};
use crate::startup::Startup;
use crate::trayicon::TrayIcon;
use crate::utils::{
    check_error, get_app_icon, get_app_name, get_exe_name, get_foreground_window, get_owner_window,
    get_window_user_data, is_iconic_window, is_running_as_admin, list_windows,
    set_foreground_window, set_window_user_data,
};

use anyhow::{anyhow, Result};
use indexmap::IndexSet;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::{
    Foundation::{GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
    System::{
        Com::{CoInitializeEx, COINIT_APARTMENTTHREADED},
        LibraryLoader::GetModuleHandleW,
    },
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyIcon, DispatchMessageW, GetMessageW,
        GetWindowLongPtrW, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW,
        RegisterShellHookWindow, RegisterWindowMessageW, SetWindowLongPtrW, TranslateMessage,
        CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GWL_STYLE, HICON, HSHELL_HIGHBIT, HSHELL_REDRAW,
        HSHELL_WINDOWACTIVATED, HSHELL_WINDOWDESTROYED, HTCLIENT, IDC_ARROW, MSG, WINDOW_STYLE,
        WM_COMMAND, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST, WM_RBUTTONUP,
        WNDCLASSW, WS_CAPTION, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    },
};

pub const NAME: PCWSTR = w!("Window Switcher");
pub const WM_USER_TRAYICON: u32 = 6000;
pub const WM_USER_REGISTER_TRAYICON: u32 = 6001;
pub const WM_USER_SWITCH_APPS: u32 = 6010;
pub const WM_USER_SWITCH_APPS_DONE: u32 = 6011;
pub const WM_USER_SWITCH_APPS_CANCEL: u32 = 6012;
pub const WM_USER_SWITCH_WINDOWS: u32 = 6020;
pub const WM_USER_SWITCH_WINDOWS_DONE: u32 = 6021;
pub const WM_USER_SWITCH_WINDOWS_CANCEL: u32 = 6022;
pub const IDM_EXIT: u32 = 1;
pub const IDM_STARTUP: u32 = 2;
pub const IDM_CONFIGURE: u32 = 3;

pub fn start(config: &Config) -> Result<()> {
    info!("start config={config:?}");
    App::start(config)
}

/// Listen to this message to recreate the tray icon since the taskbar has been recreated.
static mut WM_TASKBARCREATED: u32 = 0;

/// Listen to this message to know the windows that flash their taskbar button.
static mut WM_SHELLHOOK: u32 = 0;
const HSHELL_FLASH: u32 = HSHELL_REDRAW | HSHELL_HIGHBIT;
const HSHELL_RUDEAPPACTIVATED: u32 = HSHELL_WINDOWACTIVATED | HSHELL_HIGHBIT;

/// The keyboard waits while the app names are looked up,
/// so the names left after this time are looked up the next time.
const APP_NAME_LOOKUP_TIME: Duration = Duration::from_millis(100);

pub static mut IS_WINDOW_LIST_SHOWN: bool = false;

pub struct App {
    hwnd: HWND,
    is_admin: bool,
    trayicon: Option<TrayIcon>,
    startup: Startup,
    config: Config,
    switch_windows_state: SwitchWindowsState,
    window_list_state: Option<ListState>,
    switch_apps_state: Option<ListState>,
    cursor_pos: POINT,
    attention_hwnds: HashSet<isize>,
    cached_icons: HashMap<String, HICON>,
    cached_names: HashMap<String, String>,
    painter: GdiAAPainter,
}

impl App {
    pub fn start(config: &Config) -> Result<()> {
        // The shell needs COM to look up the app names.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(|err| anyhow!("Failed to initialize COM, {err}"))?;

        let hwnd = Self::create_window()?;
        let painter = GdiAAPainter::new(hwnd, config.switch_apps_icon_size)?;

        let _foreground_watcher = ForegroundWatcher::init(&config.switch_windows_blacklist)?;
        let _keyboard_listener = KeyboardListener::init(hwnd, &config.to_hotkeys())?;

        let trayicon = match config.trayicon {
            true => Some(TrayIcon::create()),
            false => None,
        };

        let is_admin = is_running_as_admin()?;
        debug!("is_admin {is_admin}");

        let startup = Startup::init(is_admin)?;

        let mut app = App {
            hwnd,
            is_admin,
            trayicon,
            startup,
            config: config.clone(),
            switch_windows_state: SwitchWindowsState {
                cache: None,
                modifier_released: true,
            },
            window_list_state: None,
            switch_apps_state: None,
            cursor_pos: Default::default(),
            attention_hwnds: Default::default(),
            cached_icons: Default::default(),
            cached_names: Default::default(),
            painter,
        };

        app.set_trayicon();
        if !unsafe { RegisterShellHookWindow(hwnd) }.as_bool() {
            error!("Failed to watch the windows that need attention");
        }

        let app_ptr = Box::into_raw(Box::new(app)) as _;
        check_error(|| set_window_user_data(hwnd, app_ptr))
            .map_err(|err| anyhow!("Failed to set window ptr, {err}"))?;

        Self::eventloop()
    }

    fn eventloop() -> Result<()> {
        let mut message = MSG::default();
        loop {
            let ret = unsafe { GetMessageW(&mut message, None, 0, 0) };
            match ret.0 {
                -1 => {
                    unsafe { GetLastError() }.ok()?;
                }
                0 => break,
                _ => unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                },
            }
        }

        Ok(())
    }

    fn create_window() -> Result<HWND> {
        unsafe {
            WM_TASKBARCREATED = RegisterWindowMessageW(w!("TaskbarCreated"));
            WM_SHELLHOOK = RegisterWindowMessageW(w!("SHELLHOOK"));
        };

        let hinstance = unsafe { GetModuleHandleW(None) }
            .map_err(|err| anyhow!("Failed to get current module handle, {err}"))?;

        let hcursor = unsafe { LoadCursorW(None, IDC_ARROW) }
            .map_err(|err| anyhow!("Failed to load arrow cursor, {err}"))?;

        let window_class = WNDCLASSW {
            hCursor: hcursor,
            hInstance: HINSTANCE(hinstance.0),
            lpszClassName: NAME,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(App::window_proc),
            ..Default::default()
        };

        let atom = check_error(|| unsafe { RegisterClassW(&window_class) })
            .map_err(|err| anyhow!("Failed to register class, {err}"))?;

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                PCWSTR(atom as _),
                NAME,
                WINDOW_STYLE(0),
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
        }
        .map_err(|err| anyhow!("Failed to create windows, {err}"))?;

        // hide caption
        let mut style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        style &= !WS_CAPTION.0;
        unsafe { SetWindowLongPtrW(hwnd, GWL_STYLE, style as _) };

        Ok(hwnd)
    }

    fn set_trayicon(&mut self) {
        if let Some(trayicon) = self.trayicon.as_mut() {
            match trayicon.register(self.hwnd) {
                Ok(()) => info!("trayicon registered"),
                Err(err) => {
                    if !trayicon.exist() {
                        error!("{err}, retrying in 3 second");
                        let hwnd = self.hwnd.0 as isize;
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_secs(3));
                            let _ = unsafe {
                                PostMessageW(
                                    Some(HWND(hwnd as _)),
                                    WM_USER_REGISTER_TRAYICON,
                                    WPARAM(0),
                                    LPARAM(0),
                                )
                            };
                        });
                    }
                }
            }
        }
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match Self::handle_message(hwnd, msg, wparam, lparam) {
            Ok(ret) => ret,
            Err(err) => {
                error!("{err}");
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
    }

    fn handle_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Result<LRESULT> {
        match msg {
            WM_USER_TRAYICON => {
                let app = get_app(hwnd)?;
                if let Some(trayicon) = app.trayicon.as_mut() {
                    let keycode = lparam.0 as u32;
                    if keycode == WM_LBUTTONUP || keycode == WM_RBUTTONUP {
                        trayicon.show(app.startup.is_enable)?;
                    }
                }
                return Ok(LRESULT(0));
            }
            WM_USER_SWITCH_APPS => {
                debug!("message WM_USER_SWITCH_APPS");
                let app = get_app(hwnd)?;
                let reverse = lparam.0 == 1;
                app.cursor_pos = get_cursor_pos();
                app.cancel_window_list();
                app.switch_apps(reverse)?;
                if let Some(state) = &app.switch_apps_state {
                    app.painter.paint(state);
                }
            }
            WM_USER_SWITCH_APPS_DONE => {
                debug!("message WM_USER_SWITCH_APPS_DONE");
                let app = get_app(hwnd)?;
                app.do_switch_app();
            }
            WM_USER_SWITCH_APPS_CANCEL => {
                debug!("message WM_USER_SWITCH_APPS_CANCEL");
                let app = get_app(hwnd)?;
                app.cancel_switch_app();
            }
            WM_USER_SWITCH_WINDOWS => {
                debug!("message WM_USER_SWITCH_WINDOWS");
                let app = get_app(hwnd)?;
                let reverse = lparam.0 == 1;
                app.cursor_pos = get_cursor_pos();
                if app.config.switch_windows_show_list {
                    app.switch_window_list(reverse)?;
                    return Ok(LRESULT(0));
                }
                let hwnd = app
                    .switch_apps_state
                    .as_ref()
                    .and_then(ListState::selected_hwnd)
                    .unwrap_or_else(get_foreground_window);
                app.switch_windows(hwnd, reverse)?;
                app.cancel_switch_app();
            }
            WM_USER_SWITCH_WINDOWS_DONE => {
                debug!("message WM_USER_SWITCH_WINDOWS_DONE");
                let app = get_app(hwnd)?;
                app.switch_windows_state.modifier_released = true;
                app.do_switch_window();
            }
            WM_USER_SWITCH_WINDOWS_CANCEL => {
                debug!("message WM_USER_SWITCH_WINDOWS_CANCEL");
                let app = get_app(hwnd)?;
                app.cancel_window_list();
            }
            WM_NCHITTEST => {
                return Ok(LRESULT(HTCLIENT as _));
            }
            WM_MOUSEMOVE => {
                let app = get_app(hwnd)?;
                app.hover();
            }
            WM_LBUTTONUP => {
                let app = get_app(hwnd)?;
                app.click();
            }
            WM_COMMAND => {
                let value = wparam.0 as u32;
                let kind = ((value >> 16) & 0xffff) as u16;
                let id = value & 0xffff;
                if kind == 0 {
                    match id {
                        IDM_EXIT => {
                            if let Ok(app) = get_app(hwnd) {
                                unsafe { drop(Box::from_raw(app)) }
                            }
                            unsafe { PostQuitMessage(0) }
                        }
                        IDM_STARTUP => {
                            let app = get_app(hwnd)?;
                            app.startup.toggle()?;
                        }
                        IDM_CONFIGURE => {
                            if let Err(err) = edit_config_file() {
                                alert!("{err}");
                            }
                        }
                        _ => {}
                    }
                }
            }
            WM_ERASEBKGND => {
                return Ok(LRESULT(0));
            }
            _ if unsafe { msg == WM_SHELLHOOK } => {
                let app = get_app(hwnd)?;
                app.update_attention(wparam.0 as u32, HWND(lparam.0 as _));
            }
            _ if msg == WM_USER_REGISTER_TRAYICON || unsafe { msg == WM_TASKBARCREATED } => {
                let app = get_app(hwnd)?;
                app.set_trayicon();
            }
            _ => {}
        }
        Ok(unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
    }

    fn switch_windows(&mut self, hwnd: HWND, reverse: bool) -> Result<bool> {
        let windows = list_windows(
            self.config.switch_windows_ignore_minimal,
            self.config.switch_windows_only_current_desktop(),
            self.is_admin,
            self.config.switch_windows_merge_browser_profiles,
        )?;
        debug!(
            "switch windows: hwnd:{hwnd:?} reverse:{reverse} state:{:?}",
            self.switch_windows_state
        );
        let module_path = match windows
            .iter()
            .find(|(_, v)| v.iter().any(|(id, _)| *id == hwnd))
            .map(|(k, _)| k.clone())
        {
            Some(v) => v,
            None => return Ok(false),
        };
        match windows.get(&module_path) {
            None => Ok(false),
            Some(windows) => {
                let windows_len = windows.len();
                if windows_len == 1 {
                    return Ok(false);
                }
                let current_id = windows[0].0;
                let mut index = 1;
                let mut state_id = current_id;
                let mut state_windows = vec![];
                if windows_len > 2 {
                    if let Some((cache_module_path, cache_id, cache_index, cache_windows)) =
                        self.switch_windows_state.cache.as_ref()
                    {
                        if cache_module_path == &module_path {
                            if self.switch_windows_state.modifier_released {
                                if *cache_id != current_id {
                                    if let Some((i, _)) =
                                        windows.iter().enumerate().find(|(_, (v, _))| v == cache_id)
                                    {
                                        index = i;
                                    }
                                }
                            } else {
                                state_id = *cache_id;
                                let mut windows_set: IndexSet<isize> =
                                    windows.iter().map(|(v, _)| v.0 as _).collect();
                                for id in cache_windows {
                                    if windows_set.contains(id) {
                                        state_windows.push(*id);
                                        windows_set.swap_remove(id);
                                    }
                                }
                                state_windows.extend(windows_set);
                                index = if reverse {
                                    if *cache_index == 0 {
                                        windows_len - 1
                                    } else {
                                        cache_index - 1
                                    }
                                } else if *cache_index >= windows_len - 1 {
                                    0
                                } else {
                                    cache_index + 1
                                };
                            }
                        }
                    }
                }
                if state_windows.is_empty() {
                    state_windows = windows.iter().map(|(v, _)| v.0 as _).collect();
                }
                let hwnd = HWND(state_windows[index] as _);
                self.switch_windows_state = SwitchWindowsState {
                    cache: Some((module_path.clone(), state_id, index, state_windows)),
                    modifier_released: false,
                };
                set_foreground_window(hwnd);

                Ok(true)
            }
        }
    }

    /// Opens the window list, or moves the selection when it is already open.
    ///
    /// The windows belong to the app selected in the app switcher if there is one,
    /// otherwise to the foreground app.
    fn switch_window_list(&mut self, reverse: bool) -> Result<()> {
        debug!(
            "switch window list: reverse:{reverse}, state:{:?}",
            self.window_list_state
        );
        if let Some(state) = self.window_list_state.as_mut() {
            state.select_next(reverse);
            self.painter.paint(state);
            return Ok(());
        }
        let selected_app = self
            .switch_apps_state
            .as_ref()
            .and_then(ListState::selected_hwnd);
        let hwnd = selected_app.unwrap_or_else(get_foreground_window);
        let app_windows = list_windows(
            self.config.switch_windows_ignore_minimal,
            self.config.switch_windows_only_current_desktop(),
            self.is_admin,
            self.config.switch_windows_merge_browser_profiles,
        )?
        .into_iter()
        .find(|(_, v)| v.iter().any(|(id, _)| *id == hwnd));
        let (module_path, windows) = match app_windows {
            // An app picked in the app switcher still has to be activated,
            // so its list is shown even if it only has one window.
            Some((k, v)) if v.len() > 1 || selected_app.is_some() => (k, v),
            _ => {
                self.do_switch_app();
                return Ok(());
            }
        };
        let icon = self.get_cached_icon(&module_path, hwnd);
        let items = windows
            .into_iter()
            .map(|(hwnd, title)| ListItem {
                icon,
                hwnd,
                title,
                num_windows: 1,
                is_minimized: is_iconic_window(hwnd),
                needs_attention: self.needs_attention(hwnd),
            })
            .collect();
        let state = ListState::new(items, reverse);
        self.switch_apps_state = None;
        self.painter.paint(&state);
        self.window_list_state = Some(state);
        unsafe { IS_WINDOW_LIST_SHOWN = true };
        Ok(())
    }

    fn switch_apps(&mut self, reverse: bool) -> Result<()> {
        debug!(
            "switch apps: reverse:{reverse}, state:{:?}",
            self.switch_apps_state
        );
        if let Some(state) = self.switch_apps_state.as_mut() {
            state.select_next(reverse);
            debug!("switch apps: new index:{}", state.index);
            return Ok(());
        }
        let windows = list_windows(
            self.config.switch_apps_ignore_minimal,
            self.config.switch_apps_only_current_desktop(),
            self.is_admin,
            // Keep browser profiles as separate apps for app switching.
            false,
        )?;
        // Count the windows of the list that opens for the app.
        let switch_windows = list_windows(
            self.config.switch_windows_ignore_minimal,
            self.config.switch_windows_only_current_desktop(),
            self.is_admin,
            self.config.switch_windows_merge_browser_profiles,
        )?;
        let count_windows = |hwnd: HWND| {
            switch_windows
                .values()
                .find(|v| v.iter().any(|(id, _)| *id == hwnd))
                .map_or(1, |v| v.len())
        };
        let mut apps = vec![];
        let name_deadline = Instant::now() + APP_NAME_LOOKUP_TIME;
        for (module_path, hwnds) in windows.iter() {
            let module_hwnd = if is_iconic_window(hwnds[0].0) {
                hwnds[hwnds.len() - 1].0
            } else {
                hwnds[0].0
            };
            apps.push(ListItem {
                icon: self.get_cached_icon(module_path, module_hwnd),
                hwnd: module_hwnd,
                title: self.get_cached_name(module_path, module_hwnd, name_deadline),
                num_windows: count_windows(module_hwnd),
                is_minimized: hwnds.iter().all(|(hwnd, _)| is_iconic_window(*hwnd)),
                needs_attention: hwnds.iter().any(|(hwnd, _)| self.needs_attention(*hwnd)),
            });
        }
        if apps.is_empty() {
            return Ok(());
        }

        self.switch_apps_state = Some(ListState::new(apps, reverse));
        debug!("switch apps, new state:{:?}", self.switch_apps_state);
        Ok(())
    }

    fn update_attention(&mut self, event: u32, hwnd: HWND) {
        debug!("shell event {event:#x} {hwnd:?}");
        match event {
            // The last flash may come after the window is activated.
            HSHELL_FLASH if hwnd != get_foreground_window() => {
                self.attention_hwnds.insert(hwnd.0 as isize);
            }
            HSHELL_WINDOWACTIVATED | HSHELL_RUDEAPPACTIVATED | HSHELL_WINDOWDESTROYED => {
                self.attention_hwnds.remove(&(hwnd.0 as isize));
                self.attention_hwnds
                    .remove(&(get_owner_window(hwnd).0 as isize));
            }
            _ => {}
        }
    }

    /// Whether the window, or the window it is a dialog of, asks for attention.
    fn needs_attention(&self, hwnd: HWND) -> bool {
        hwnd != get_foreground_window()
            && [hwnd, get_owner_window(hwnd)]
                .iter()
                .any(|v| self.attention_hwnds.contains(&(v.0 as isize)))
    }

    fn get_cached_icon(&mut self, module_path: &str, hwnd: HWND) -> HICON {
        *self
            .cached_icons
            .entry(module_path.to_string())
            .or_insert_with(|| {
                get_app_icon(&self.config.switch_apps_override_icons, module_path, hwnd)
            })
    }

    fn get_cached_name(&mut self, module_path: &str, hwnd: HWND, deadline: Instant) -> String {
        if let Some(name) = self.cached_names.get(module_path) {
            return name.clone();
        }
        if Instant::now() > deadline {
            return get_exe_name(module_path);
        }
        let name = get_app_name(module_path, hwnd);
        self.cached_names
            .insert(module_path.to_string(), name.clone());
        name
    }

    fn hover(&mut self) {
        let cursor_pos = get_cursor_pos();
        // The message is also sent when the panel shows up under a resting cursor.
        if cursor_pos == self.cursor_pos {
            return;
        }
        self.cursor_pos = cursor_pos;
        let state = self
            .switch_apps_state
            .as_mut()
            .or(self.window_list_state.as_mut());
        if let Some(state) = state {
            match self.painter.find_hovered_index(state) {
                // Keep the scroll position, or the list would move away from the cursor.
                Some(i) if i != state.index => {
                    state.index = i;
                    self.painter.paint(state);
                }
                _ => {}
            }
        }
    }

    fn click(&mut self) {
        if let Some(state) = self.switch_apps_state.as_mut() {
            if let Some(i) = self.painter.find_hovered_index(state) {
                state.index = i;
                self.do_switch_app();
            }
        } else if let Some(state) = self.window_list_state.as_mut() {
            if let Some(i) = self.painter.find_hovered_index(state) {
                state.index = i;
                self.do_switch_window();
            }
        }
    }

    fn do_switch_window(&mut self) {
        if let Some(state) = self.window_list_state.take() {
            if let Some(hwnd) = state.selected_hwnd() {
                set_foreground_window(hwnd);
            }
            self.painter.unpaint();
            unsafe { IS_WINDOW_LIST_SHOWN = false };
        }
    }

    fn cancel_window_list(&mut self) {
        if self.window_list_state.take().is_some() {
            self.painter.unpaint();
            unsafe { IS_WINDOW_LIST_SHOWN = false };
        }
    }

    fn do_switch_app(&mut self) {
        if let Some(state) = self.switch_apps_state.take() {
            if let Some(hwnd) = state.selected_hwnd() {
                set_foreground_window(hwnd);
            }
            self.painter.unpaint();
        }
    }

    fn cancel_switch_app(&mut self) {
        if self.switch_apps_state.take().is_some() {
            self.painter.unpaint();
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        for (_, icon) in self.cached_icons.drain() {
            unsafe {
                let _ = DestroyIcon(icon);
            }
        }
    }
}

fn get_app(hwnd: HWND) -> Result<&'static mut App> {
    unsafe {
        let ptr = check_error(|| get_window_user_data(hwnd))
            .map_err(|err| anyhow!("Failed to get window ptr, {err}"))?;
        let tx: &mut App = &mut *(ptr as *mut App);
        Ok(tx)
    }
}

/// Moves to the next or previous index, wrapping around at both ends.
fn next_index(index: usize, len: usize, reverse: bool) -> usize {
    if reverse {
        (index + len - 1) % len
    } else {
        (index + 1) % len
    }
}

#[derive(Debug)]
struct SwitchWindowsState {
    cache: Option<(String, HWND, usize, Vec<isize>)>,
    modifier_released: bool,
}

#[derive(Debug)]
pub struct ListItem {
    pub icon: HICON,
    pub hwnd: HWND,
    pub title: String,
    pub num_windows: usize,
    pub is_minimized: bool,
    pub needs_attention: bool,
}

/// The apps or the windows to choose from.
#[derive(Debug)]
pub struct ListState {
    pub items: Vec<ListItem>,
    pub index: usize,
    /// Index of the item the list is scrolled to.
    pub scroll_index: usize,
}

impl ListState {
    fn new(items: Vec<ListItem>, reverse: bool) -> Self {
        let index = next_index(0, items.len(), reverse);
        Self {
            items,
            index,
            scroll_index: index,
        }
    }

    fn select_next(&mut self, reverse: bool) {
        self.index = next_index(self.index, self.items.len(), reverse);
        self.scroll_index = self.index;
    }

    fn selected_hwnd(&self) -> Option<HWND> {
        self.items.get(self.index).map(|item| item.hwnd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_next_index() {
        assert_eq!(next_index(0, 1, false), 0);
        assert_eq!(next_index(0, 1, true), 0);
        assert_eq!(next_index(0, 3, false), 1);
        assert_eq!(next_index(2, 3, false), 0);
        assert_eq!(next_index(0, 3, true), 2);
        assert_eq!(next_index(2, 3, true), 1);
    }
}
