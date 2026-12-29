use super::*;
use windows_sys::core::w;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Host {
    explorer: u32,
    parent: HWND,
    icons: HWND,
    worker: HWND,
}

fn pid(h: HWND) -> u32 {
    let mut id = 0;
    unsafe {
        GetWindowThreadProcessId(h, &mut id);
    }
    id
}

pub(super) fn class(h: HWND) -> String {
    let mut buf = [0; 128];
    unsafe {
        GetClassNameW(h, buf.as_mut_ptr(), buf.len() as _);
    }
    wide(&buf)
}

fn progman() -> Option<HWND> {
    let h = unsafe { GetShellWindow() };
    (!h.is_null() && class(h) == "Progman" && pid(h) != 0).then_some(h)
}

pub(super) fn request_worker() {
    if let Some(shell) = progman() {
        // Undocumented Explorer request. The result is never taken as proof of a host.
        unsafe {
            SendMessageTimeoutW(shell, 0x052c, 0xd, 1, SMTO_ABORTIFHUNG, 300, null_mut());
        }
    }
}

unsafe extern "system" fn collect_window(h: HWND, data: LPARAM) -> i32 {
    unsafe { (*(data as *mut Vec<HWND>)).push(h) }
    1
}

pub(super) fn windows() -> Vec<HWND> {
    let mut list = vec![];
    if unsafe { EnumWindows(Some(collect_window), (&mut list as *mut _) as _) } == 0 {
        list.clear()
    }
    list
}

pub(super) fn discover() -> Option<Host> {
    let shell = progman()?;
    let explorer = pid(shell);
    if explorer == 0 {
        return None;
    }
    unsafe {
        let raised = GetWindowLongW(shell, GWL_EXSTYLE) as u32 & WS_EX_NOREDIRECTIONBITMAP != 0;
        let mut found_icons = null_mut();
        for h in windows() {
            if pid(h) != explorer || IsWindowVisible(h) == 0 {
                continue;
            }
            if h != shell && class(h) != "WorkerW" {
                continue;
            }
            let icons = FindWindowExW(h, null_mut(), w!("SHELLDLL_DefView"), null());
            if !icons.is_null() && pid(icons) == explorer {
                if raised {
                    if h != shell {
                        return None;
                    }
                    let worker = FindWindowExW(shell, icons, w!("WorkerW"), null());
                    if worker.is_null() || pid(worker) != explorer {
                        return None;
                    }
                    return Some(Host {
                        explorer,
                        parent: shell,
                        icons,
                        worker,
                    });
                }
                found_icons = icons;
            } else if !found_icons.is_null() && icons.is_null() && h != shell {
                return Some(Host {
                    explorer,
                    parent: h,
                    icons: found_icons,
                    worker: h,
                });
            }
        }
    }
    None
}

const MARKER: *const u16 = w!("BreezeWallpaper.Surface.75CF57DC");

pub(super) struct Surface {
    pub host: Host,
    pub screen: Screen,
    hwnd: HWND,
    // A recycled HWND must never authorize moving or destroying a different window.
    token: Box<u8>,
}

impl Surface {
    pub fn create(host: Host, s: &Screen) -> Option<Self> {
        // COM and Win32 calls can pump messages while Explorer is being replaced.
        if pid(host.parent) != host.explorer || pid(host.icons) != host.explorer {
            return None;
        }
        unsafe {
            let raised = host.parent != host.worker;
            let ex = WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | if raised { WS_EX_LAYERED } else { 0 };
            let hwnd = CreateWindowExW(
                ex,
                w!("STATIC"),
                null(),
                WS_CHILD | WS_DISABLED | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                0,
                0,
                0,
                0,
                host.parent,
                null_mut(),
                null_mut(),
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let surface = Self {
                host,
                screen: s.clone(),
                hwnd,
                token: Box::new(0),
            };
            if SetPropW(hwnd, MARKER, surface.tag()) == 0 {
                DestroyWindow(hwnd);
                return None;
            }
            if raised && SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) == 0 {
                return None;
            }
            Some(surface)
        }
    }

    fn tag(&self) -> HANDLE {
        (&*self.token as *const u8).cast_mut().cast()
    }
    fn owned(&self) -> bool {
        unsafe { pid(self.hwnd) == std::process::id() && GetPropW(self.hwnd, MARKER) == self.tag() }
    }
    pub fn valid(&self) -> bool {
        unsafe {
            self.owned()
                && GetParent(self.hwnd) == self.host.parent
                && pid(self.host.parent) == self.host.explorer
                && GetWindowLongW(self.hwnd, GWL_STYLE) as u32 & WS_CHILD != 0
        }
    }

    pub fn position(&self, first: bool) -> Option<isize> {
        if !self.valid() {
            return None;
        }
        let s = &self.screen;
        let h = self.hwnd;
        let raised = self.host.parent != self.host.worker;
        unsafe {
            let mut pt = POINT { x: s.x, y: s.y };
            let mut client = RECT::default();
            if ScreenToClient(self.host.parent, &mut pt) == 0
                || GetClientRect(self.host.parent, &mut client) == 0
                || pt.x < 0
                || pt.y < 0
                || pt.x + s.width > client.right
                || pt.y + s.height > client.bottom
            {
                return None;
            }
            let mut r = RECT::default();
            let misplaced = GetWindowRect(h, &mut r) == 0
                || r.left != s.x
                || r.top != s.y
                || r.right - r.left != s.width
                || r.bottom - r.top != s.height;
            let reorder = raised && !self.ordered();
            if first || misplaced || reorder || IsWindowVisible(h) == 0 {
                let after = if raised { self.host.icons } else { HWND_TOP };
                let flags = SWP_NOACTIVATE
                    | SWP_SHOWWINDOW
                    | if first || reorder { 0 } else { SWP_NOZORDER };
                if SetWindowPos(h, after, pt.x, pt.y, s.width, s.height, flags) == 0 {
                    return None;
                }
            }
            (self.valid() && IsWindowVisible(h) != 0 && (!raised || self.ordered()))
                .then_some(h as isize)
        }
    }

    fn ordered(&self) -> bool {
        unsafe {
            let mut h = self.host.icons;
            let mut seen = false;
            for _ in 0..1024 {
                h = GetWindow(h, GW_HWNDNEXT);
                if h.is_null() {
                    break;
                }
                if h == self.hwnd {
                    seen = true
                }
                if h == self.host.worker {
                    return seen;
                }
            }
            false
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        if self.owned() {
            unsafe {
                RemovePropW(self.hwnd, MARKER);
                DestroyWindow(self.hwnd);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_only_our_child_of_a_hidden_test_window() {
        unsafe {
            let parent = CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                8,
                8,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            assert!(!parent.is_null());
            let host = Host {
                explorer: std::process::id(),
                parent,
                icons: parent,
                worker: parent,
            };
            let s = Screen {
                id: "test".into(),
                name: String::new(),
                device: String::new(),
                x: 0,
                y: 0,
                width: 8,
                height: 8,
                primary: true,
            };
            assert!(
                Surface::create(
                    Host {
                        explorer: 0,
                        ..host
                    },
                    &s
                )
                .is_none()
            );
            let child = Surface::create(host, &s).unwrap();
            assert!(child.valid());
            let raw = child.hwnd;
            drop(child);
            assert_eq!(IsWindow(raw), 0);
            assert_ne!(IsWindow(parent), 0);
            let orphan = Surface::create(host, &s).unwrap();
            DestroyWindow(parent);
            assert!(!orphan.valid());
            drop(orphan);
        }
    }
}
