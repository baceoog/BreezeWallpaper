use anyhow::Result;
use breeze_common::Request;
use std::ptr::null_mut;
use windows_sys::{
    Win32::{
        Foundation::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

pub fn alert(text: &str) {
    let s: Vec<_> = text.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(null_mut(), s.as_ptr(), w!("Breeze"), MB_ICONERROR);
    }
}
pub fn window(pid: u32, close: bool) {
    unsafe extern "system" fn visit(h: HWND, param: LPARAM) -> i32 {
        unsafe {
            let (pid, close) = *(param as *const (u32, bool));
            let mut owner = 0;
            GetWindowThreadProcessId(h, &mut owner);
            if owner == pid && IsWindowVisible(h) != 0 && GetWindow(h, GW_OWNER).is_null() {
                if close {
                    PostMessageW(h, WM_CLOSE, 0, 0);
                } else {
                    if IsIconic(h) != 0 {
                        ShowWindowAsync(h, SW_RESTORE);
                    }
                    SetForegroundWindow(h);
                }
                return 0;
            }
            1
        }
    }
    unsafe {
        EnumWindows(Some(visit), &(pid, close) as *const _ as _);
    }
}
const EVENT: u32 = WM_APP + 1;
const ICON: u32 = WM_APP + 2;
const RESTORE: u32 = WM_APP + 3;
// Explorer can send callbacks directly, bypassing PeekMessage.
unsafe extern "system" fn procedure(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    static RESTART: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    unsafe {
        let restart = *RESTART.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
        if msg == ICON || (restart != 0 && msg == restart) {
            PostMessageW(h, if msg == ICON { EVENT } else { RESTORE }, w, l);
            return 0;
        }
        DefWindowProcW(h, msg, w, l)
    }
}
pub struct Tray {
    data: NOTIFYICONDATAW,
    isolated: bool,
}
impl Tray {
    pub fn new() -> Result<Self> {
        let isolated = breeze_common::ipc::isolation()?.is_some();
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(null_mut()),
                lpszClassName: w!("BreezeTray"),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let h = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.lpszClassName,
                w!("Breeze"),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                class.hInstance,
                null_mut(),
            );
            if h.is_null() {
                return Err(std::io::Error::last_os_error().into());
            }
            let mut data = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as _,
                hWnd: h,
                uID: 1,
                uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                uCallbackMessage: ICON,
                hIcon: LoadImageW(
                    class.hInstance,
                    1 as _,
                    IMAGE_ICON,
                    GetSystemMetrics(SM_CXSMICON),
                    GetSystemMetrics(SM_CYSMICON),
                    LR_SHARED,
                ),
                ..Default::default()
            };
            data.szTip[..6].copy_from_slice(&"Breeze".encode_utf16().collect::<Vec<_>>());
            if !isolated && Shell_NotifyIconW(NIM_ADD, &data) == 0 {
                anyhow::bail!("无法添加托盘图标")
            }
            Ok(Self { data, isolated })
        }
    }
    pub fn poll(&mut self, paused: bool) -> Option<Request> {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    return Some(Request::Exit);
                }
                if !self.isolated && msg.hwnd == self.data.hWnd {
                    if msg.message == RESTORE {
                        Shell_NotifyIconW(NIM_ADD, &self.data);
                    }
                    if msg.message == EVENT {
                        match msg.lParam as u32 {
                            WM_LBUTTONUP => return Some(Request::Show),
                            WM_RBUTTONUP => {
                                let menu = CreatePopupMenu();
                                AppendMenuW(menu, MF_STRING, 1, w!("打开 Breeze"));
                                AppendMenuW(menu, MF_STRING, 4, w!("下一张"));
                                AppendMenuW(
                                    menu,
                                    MF_STRING,
                                    2,
                                    if paused {
                                        w!("继续播放")
                                    } else {
                                        w!("暂停播放")
                                    },
                                );
                                AppendMenuW(menu, MF_STRING, 3, w!("退出"));
                                let mut pt = POINT::default();
                                GetCursorPos(&mut pt);
                                SetForegroundWindow(msg.hwnd);
                                let item = TrackPopupMenu(
                                    menu,
                                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                                    pt.x,
                                    pt.y,
                                    0,
                                    msg.hwnd,
                                    null_mut(),
                                );
                                DestroyMenu(menu);
                                PostMessageW(msg.hwnd, WM_NULL, 0, 0);
                                return match item {
                                    1 => Some(Request::Show),
                                    4 => Some(Request::Next),
                                    2 => Some(Request::Pause(!paused)),
                                    3 => Some(Request::Exit),
                                    _ => None,
                                };
                            }
                            _ => {}
                        }
                    }
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            None
        }
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            if !self.isolated {
                Shell_NotifyIconW(NIM_DELETE, &self.data);
            }
            DestroyWindow(self.data.hWnd);
        }
    }
}
