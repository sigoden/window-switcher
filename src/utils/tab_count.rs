use crate::utils::is_iconic_window;

use parking_lot::{Condvar, Mutex};
use std::{collections::HashMap, sync::Arc, thread};
use windows::{
    core::Interface,
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
                COINIT_MULTITHREADED,
            },
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2,
                IUIAutomationCondition, TreeScope_Descendants, UIA_ControlTypePropertyId,
                UIA_TabControlTypeId, UIA_TabItemControlTypeId,
            },
            WindowsAndMessaging::{IsWindow, PostMessageW},
        },
    },
};

const UIA_TIMEOUT_MS: u32 = 1000;

const TABBED_EXES: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "brave.exe",
    "firefox.exe",
    "opera.exe",
    "vivaldi.exe",
    "arc.exe",
    "waterfox.exe",
    "zen.exe",
    "floorp.exe",
    "librewolf.exe",
    "thorium.exe",
    "chromium.exe",
    "windowsterminal.exe",
    "notepad.exe",
];

struct WorkerState {
    pending: Option<Vec<isize>>,
    shutdown: bool,
}

struct UiaClient {
    uia: IUIAutomation,
    tab_strip_cond: IUIAutomationCondition,
    tab_item_cond: IUIAutomationCondition,
}

impl UiaClient {
    unsafe fn new() -> Option<Self> {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
            .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
            .ok()?;

        if let Ok(uia2) = uia.cast::<IUIAutomation2>() {
            let _ = uia2.SetConnectionTimeout(UIA_TIMEOUT_MS);
            let _ = uia2.SetTransactionTimeout(UIA_TIMEOUT_MS);
        }

        let tab_strip_cond = uia
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_TabControlTypeId.0 as i32),
            )
            .ok()?;
        let tab_item_cond = uia
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_TabItemControlTypeId.0 as i32),
            )
            .ok()?;

        Some(Self {
            uia,
            tab_strip_cond,
            tab_item_cond,
        })
    }

    unsafe fn query_tab_count(&self, hwnd: HWND) -> Option<usize> {
        let element = self.uia.ElementFromHandle(hwnd).ok()?;
        let tab_strip = element
            .FindFirst(TreeScope_Descendants, &self.tab_strip_cond)
            .ok()?;
        let items = tab_strip
            .FindAll(TreeScope_Descendants, &self.tab_item_cond)
            .ok()?;
        let len = items.Length().ok()?;
        if len > 0 {
            Some(len as usize)
        } else {
            None
        }
    }
}

/// Asynchronous UI Automation tab counter running on a dedicated MTA background thread.
///
/// The UI thread reads cached counts instantly via [`TabCounter::get_cached`] and
/// triggers non-blocking refreshes via [`TabCounter::request_refresh`]. When any
/// count changes, the worker posts `notify_msg` to `notify_hwnd`.
pub struct TabCounter {
    cache: Arc<Mutex<HashMap<isize, usize>>>,
    worker: Arc<(Mutex<WorkerState>, Condvar)>,
}

impl TabCounter {
    pub fn new(notify_hwnd: HWND, notify_msg: u32) -> Self {
        let cache = Arc::new(Mutex::new(HashMap::new()));
        let worker = Arc::new((
            Mutex::new(WorkerState {
                pending: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));

        let cache_bg = Arc::clone(&cache);
        let worker_bg = Arc::clone(&worker);
        let notify_hwnd_raw = notify_hwnd.0 as isize;

        let spawn_result = thread::Builder::new()
            .name("tab-counter".to_string())
            .spawn(move || {
                run_worker(cache_bg, worker_bg, notify_hwnd_raw, notify_msg);
            });
        if let Err(err) = spawn_result {
            warn!("Failed to spawn tab-counter worker thread: {err}");
        }

        Self { cache, worker }
    }

    /// Returns the last known tab count for `hwnd` immediately without blocking on UIA.
    pub fn get_cached(&self, hwnd: HWND) -> Option<usize> {
        self.cache.lock().get(&(hwnd.0 as isize)).copied()
    }

    /// Schedules a background UIA refresh for `hwnds`, coalescing any pending unstarted refresh.
    pub fn request_refresh(&self, hwnds: Vec<HWND>) {
        if hwnds.is_empty() {
            return;
        }
        let raw_hwnds: Vec<isize> = hwnds.into_iter().map(|h| h.0 as isize).collect();
        let (lock, cvar) = &*self.worker;
        let mut state = lock.lock();
        if !state.shutdown {
            state.pending = Some(raw_hwnds);
            cvar.notify_one();
        }
    }
}

impl Drop for TabCounter {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.worker;
        let mut state = lock.lock();
        state.shutdown = true;
        state.pending = None;
        cvar.notify_one();
    }
}

fn run_worker(
    cache: Arc<Mutex<HashMap<isize, usize>>>,
    worker: Arc<(Mutex<WorkerState>, Condvar)>,
    notify_hwnd_raw: isize,
    notify_msg: u32,
) {
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let client = unsafe { UiaClient::new() };
    let Some(client) = client else {
        warn!("Failed to initialize UI Automation client on background thread");
        if com_hr.is_ok() {
            unsafe { CoUninitialize() };
        }
        return;
    };

    loop {
        let hwnds = {
            let (lock, cvar) = &*worker;
            let mut state = lock.lock();
            while state.pending.is_none() && !state.shutdown {
                cvar.wait(&mut state);
            }
            if state.shutdown {
                break;
            }
            state.pending.take().unwrap_or_default()
        };

        let mut interrupted = false;
        for raw_hwnd in hwnds {
            {
                let state = worker.0.lock();
                if state.shutdown || state.pending.is_some() {
                    interrupted = true;
                    break;
                }
            }

            let hwnd = HWND(raw_hwnd as _);
            let queried = unsafe { client.query_tab_count(hwnd) }.filter(|&c| c > 0);
            let changed = {
                let mut cache_guard = cache.lock();
                let prev = cache_guard.get(&raw_hwnd).copied();
                let next = match queried {
                    Some(c) => {
                        cache_guard.insert(raw_hwnd, c);
                        Some(c)
                    }
                    None => {
                        if is_iconic_window(hwnd) {
                            prev
                        } else {
                            cache_guard.remove(&raw_hwnd);
                            None
                        }
                    }
                };
                prev != next
            };

            if changed && notify_hwnd_raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(notify_hwnd_raw as _)),
                        notify_msg,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }

        if !interrupted {
            let mut cache_guard = cache.lock();
            cache_guard.retain(|&raw_hwnd, _| {
                unsafe { IsWindow(Some(HWND(raw_hwnd as _))) }.as_bool()
            });
        }
    }

    // Release all COM interface pointers before uninitializing COM on this thread.
    drop(client);
    if com_hr.is_ok() {
        unsafe { CoUninitialize() };
    }
}

pub fn is_tabbed_app(module_path: &str) -> bool {
    let exe_path = module_path.split("::").next().unwrap_or(module_path);
    let lower = exe_path.to_lowercase();
    TABBED_EXES
        .iter()
        .any(|exe| lower.ends_with(&format!("\\{exe}")) || lower == *exe)
}

pub fn is_file_explorer(module_path: &str) -> bool {
    let exe_path = module_path.split("::").next().unwrap_or(module_path);
    let lower = exe_path.to_lowercase();
    lower.ends_with("\\explorer.exe") || lower == "explorer.exe"
}

pub fn extract_explorer_label(title: &str) -> Option<String> {
    let mut name = title.trim();
    for suffix in [" - File Explorer", " - Windows Explorer"] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            name = stripped.trim();
            break;
        }
    }
    // Strip Windows 11 multi-tab File Explorer suffix like "Downloads and 2 more tabs"
    if let Some(idx) = name.rfind(" and ") {
        let tail = &name[idx + 5..];
        if tail.ends_with(" more tab") || tail.ends_with(" more tabs") {
            name = name[..idx].trim();
        }
    }
    let trimmed_sep = name.trim_end_matches(['\\', '/']);
    let last = trimmed_sep
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed_sep)
        .trim();
    if last.is_empty() {
        None
    } else {
        Some(last.to_string())
    }
}
