use crate::{
    app::{
        SWITCH_APPS_DOWN, SWITCH_APPS_NEXT, SWITCH_APPS_PREV, SWITCH_APPS_UP, WM_USER_SWITCH_APPS,
        WM_USER_SWITCH_APPS_CANCEL, WM_USER_SWITCH_APPS_DONE, WM_USER_SWITCH_WINDOWS,
        WM_USER_SWITCH_WINDOWS_DONE,
    },
    config::{Hotkey, SWITCH_APPS_HOTKEY_ID, SWITCH_WINDOWS_HOTKEY_ID},
    foreground::IS_FOREGROUND_IN_BLACKLIST,
};

use anyhow::{anyhow, Result};
use indexmap::IndexSet;
use parking_lot::Mutex;
use std::sync::{
    atomic::{AtomicIsize, Ordering},
    mpsc, LazyLock,
};
use std::thread::{self, JoinHandle};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{
        Input::KeyboardAndMouse::{SCANCODE_LSHIFT, SCANCODE_RSHIFT},
        WindowsAndMessaging::{
            CallNextHookEx, DispatchMessageW, GetMessageW, PeekMessageW, PostMessageW,
            PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
            KBDLLHOOKSTRUCT, LLKHF_UP, MSG, PM_NOREMOVE, WH_KEYBOARD_LL, WM_QUIT, WM_USER,
        },
    },
};

static KEYBOARD_STATE: LazyLock<Mutex<Vec<HotKeyState>>> = LazyLock::new(|| Mutex::new(Vec::new()));
static WINDOW: AtomicIsize = AtomicIsize::new(0);
// Hook-thread-only state (accessed exclusively inside keyboard_proc on the dedicated hook thread).
static mut IS_SHIFT_PRESSED: bool = false;
static mut IS_SWITCHING_APPS: bool = false;
static mut PREVIOUS_KEYCODE: u32 = 0;

#[derive(Debug)]
pub struct KeyboardListener {
    thread_id: u32,
    join_handle: Option<JoinHandle<()>>,
}

impl KeyboardListener {
    pub fn init(hwnd: HWND, hotkeys: &[&Hotkey]) -> Result<Self> {
        WINDOW.store(hwnd.0 as isize, Ordering::Release);

        let keyboard_state = hotkeys
            .iter()
            .map(|hotkey| HotKeyState {
                hotkey: (*hotkey).clone(),
                is_modifier_pressed: false,
            })
            .collect();
        *KEYBOARD_STATE.lock() = keyboard_state;

        let (tx, rx) = mpsc::sync_channel::<Result<u32>>(1);
        let join_handle = thread::Builder::new()
            .name("keyboard-hook".to_string())
            .spawn(move || {
                // Reset hook-thread-local state before installing the hook.
                unsafe {
                    IS_SHIFT_PRESSED = false;
                    IS_SWITCHING_APPS = false;
                    PREVIOUS_KEYCODE = 0;
                }

                let hinstance = match unsafe { GetModuleHandleW(None) } {
                    Ok(h) => h,
                    Err(err) => {
                        let _ = tx.send(Err(anyhow!("Failed to get module handle, {err}")));
                        return;
                    }
                };

                let hook = match unsafe {
                    SetWindowsHookExW(
                        WH_KEYBOARD_LL,
                        Some(keyboard_proc),
                        Some(hinstance.into()),
                        0,
                    )
                } {
                    Ok(h) => h,
                    Err(err) => {
                        let _ = tx.send(Err(anyhow!("Failed to set windows hook, {err}")));
                        return;
                    }
                };

                // Force message queue creation before exposing thread_id so Drop's
                // PostThreadMessageW(WM_QUIT) can never race queue initialization.
                let mut msg = MSG::default();
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
                }

                let thread_id = unsafe { GetCurrentThreadId() };
                if tx.send(Ok(thread_id)).is_err() {
                    unsafe {
                        let _ = UnhookWindowsHookEx(hook);
                    }
                    return;
                }

                while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }

                if !hook.is_invalid() {
                    let _ = unsafe { UnhookWindowsHookEx(hook) };
                }
            })
            .map_err(|err| anyhow!("Failed to spawn keyboard hook thread, {err}"))?;

        let thread_id = rx
            .recv()
            .map_err(|err| anyhow!("Keyboard hook thread exited unexpectedly, {err}"))??;
        info!("keyboard listener start");

        Ok(Self {
            thread_id,
            join_handle: Some(join_handle),
        })
    }
}

impl Drop for KeyboardListener {
    fn drop(&mut self) {
        debug!("keyboard listener destroyed");
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Debug)]
struct HotKeyState {
    hotkey: Hotkey,
    is_modifier_pressed: bool,
}

unsafe fn post_message(msg: u32, wparam: WPARAM, lparam: LPARAM) {
    let raw = WINDOW.load(Ordering::Acquire);
    if raw != 0 {
        let _ = PostMessageW(Some(HWND(raw as _)), msg, wparam, lparam);
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(None, code, w_param, l_param);
    }
    let kbd_data: &KBDLLHOOKSTRUCT = &*(l_param.0 as *const _);
    debug!("keyboard {kbd_data:?}");
    let mut is_modifier = false;
    let scan_code = kbd_data.scanCode;
    let is_key_pressed = || kbd_data.flags.0 & LLKHF_UP.0 == 0;
    if [SCANCODE_LSHIFT, SCANCODE_RSHIFT].contains(&scan_code) {
        IS_SHIFT_PRESSED = is_key_pressed();
    }
    let mut keyboard_state = KEYBOARD_STATE.lock();
    let mut send_done_hotkeys: IndexSet<u32> = IndexSet::new();
    let mut send_action_message: Option<(u32, isize, bool)> = None;

    for state in keyboard_state.iter_mut() {
        if state.hotkey.modifier.contains(&scan_code) {
            is_modifier = true;
            if is_key_pressed() {
                state.is_modifier_pressed = true;
            } else {
                state.is_modifier_pressed = false;
                if PREVIOUS_KEYCODE == state.hotkey.code {
                    send_done_hotkeys.insert(state.hotkey.id);
                }
            }
        }
    }
    if !send_done_hotkeys.is_empty() {
        PREVIOUS_KEYCODE = 0;
    }
    if !is_modifier {
        for state in keyboard_state.iter_mut() {
            if is_key_pressed() && state.is_modifier_pressed {
                let id = state.hotkey.id;
                if scan_code == state.hotkey.code {
                    let reverse = if IS_SHIFT_PRESSED { 1 } else { 0 };
                    if id == SWITCH_APPS_HOTKEY_ID
                        || (id == SWITCH_WINDOWS_HOTKEY_ID && !IS_FOREGROUND_IN_BLACKLIST)
                    {
                        send_action_message = Some((id, reverse, false));
                        PREVIOUS_KEYCODE = scan_code;
                        break;
                    };
                } else if id == SWITCH_APPS_HOTKEY_ID {
                    if scan_code == 0x01 {
                        // escape key
                        send_action_message = Some((id, 0, true));
                        PREVIOUS_KEYCODE = scan_code;
                        break;
                    } else if [0x48, 0x4b, 0x4d, 0x50].contains(&scan_code) && IS_SWITCHING_APPS {
                        // arrow keys: Up=0x48, Left=0x4b, Right=0x4d, Down=0x50
                        let direction = match scan_code {
                            0x48 => SWITCH_APPS_UP,
                            0x4b => SWITCH_APPS_PREV,
                            0x50 => SWITCH_APPS_DOWN,
                            _ => SWITCH_APPS_NEXT,
                        };
                        send_action_message = Some((id, direction, false));
                        break;
                    }
                }
            }
        }
    }
    drop(keyboard_state);

    for id in send_done_hotkeys {
        if id == SWITCH_APPS_HOTKEY_ID {
            post_message(WM_USER_SWITCH_APPS_DONE, WPARAM(0), LPARAM(0));
            IS_SWITCHING_APPS = false;
        } else if id == SWITCH_WINDOWS_HOTKEY_ID {
            post_message(WM_USER_SWITCH_WINDOWS_DONE, WPARAM(0), LPARAM(0));
        }
    }

    if let Some((id, reverse, is_cancel)) = send_action_message {
        if id == SWITCH_APPS_HOTKEY_ID {
            if is_cancel {
                post_message(WM_USER_SWITCH_APPS_CANCEL, WPARAM(0), LPARAM(0));
                IS_SWITCHING_APPS = false;
            } else {
                post_message(WM_USER_SWITCH_APPS, WPARAM(0), LPARAM(reverse));
                IS_SWITCHING_APPS = true;
            }
            return LRESULT(1);
        } else if id == SWITCH_WINDOWS_HOTKEY_ID {
            post_message(WM_USER_SWITCH_WINDOWS, WPARAM(0), LPARAM(reverse));
            IS_SWITCHING_APPS = false;
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, w_param, l_param)
}
