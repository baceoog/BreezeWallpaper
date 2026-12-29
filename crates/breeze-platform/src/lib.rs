//! Refresh on the pumping UI thread. HWNDs are borrowed until the next refresh.
#![cfg(windows)]

mod shell;
mod visibility;

use anyhow::{Result, ensure};
use std::{
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows::Win32::{
    System::Com::*,
    UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    pub id: String,
    pub name: String,
    pub device: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub primary: bool,
}

struct Monitor {
    screen: Screen,
    work: RECT,
}

fn wide(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())])
}

unsafe extern "system" fn collect(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
    unsafe {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as _;
        if GetMonitorInfoW(h, &mut info.monitorInfo) == 0 {
            return 0;
        }
        let device = wide(&info.szDevice);
        let mut d = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as _,
            ..Default::default()
        };
        let mut index = 0;
        while EnumDisplayDevicesW(
            info.szDevice.as_ptr(),
            index,
            &mut d,
            EDD_GET_DEVICE_INTERFACE_NAME,
        ) != 0
        {
            if d.StateFlags & DISPLAY_DEVICE_ACTIVE != 0 {
                break;
            }
            index += 1;
            d = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as _,
                ..Default::default()
            };
        }
        let id = wide(&d.DeviceID);
        let name = wide(&d.DeviceString);
        let r = info.monitorInfo.rcMonitor;
        let screen = Screen {
            id: if id.is_empty() { device.clone() } else { id },
            name: if name.is_empty() {
                device.clone()
            } else {
                name
            },
            device,
            x: r.left,
            y: r.top,
            width: r.right - r.left,
            height: r.bottom - r.top,
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        };
        (*(data as *mut Vec<Monitor>)).push(Monitor {
            screen,
            work: info.monitorInfo.rcWork,
        });
        1
    }
}

struct Dpi(DPI_AWARENESS_CONTEXT);
impl Drop for Dpi {
    fn drop(&mut self) {
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}

struct Apartment(bool);
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}

pub struct Desktop {
    surfaces: Vec<shell::Surface>,
    layout: Vec<Screen>,
    manager: Option<IVirtualDesktopManager>,
    _com: Apartment,
    last_request: Option<Instant>,
    paused: bool,
    pause_occluded: bool,
}

impl Desktop {
    pub fn new() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        // An existing MTA belongs to the caller.
        ensure!(
            hr.is_ok() || hr.0 == 0x80010106u32 as i32,
            "COM initialization failed: {hr:?}"
        );
        Ok(Self {
            surfaces: vec![],
            layout: vec![],
            manager: None,
            _com: Apartment(hr.is_ok()),
            last_request: None,
            paused: false,
            pause_occluded: true,
        })
    }

    pub fn screens(&self) -> &[Screen] {
        &self.layout
    }
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }
    pub fn set_pause_on_occlusion(&mut self, enabled: bool) {
        self.pause_occluded = enabled;
    }

    /// A zero handle always means unavailable. Never pass it to the renderer.
    pub fn outputs(&mut self) -> Vec<(String, isize, bool)> {
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let _dpi = Dpi(previous);
        let mut monitors: Vec<Monitor> = vec![];
        let ok = unsafe {
            EnumDisplayMonitors(
                null_mut(),
                null(),
                Some(collect),
                (&mut monitors as *mut _) as _,
            )
        };
        if ok == 0 || previous.is_null() {
            self.surfaces.clear();
            return self
                .layout
                .iter()
                .map(|s| (s.id.clone(), 0, false))
                .collect();
        }
        monitors.sort_by_key(|m| (!m.screen.primary, m.screen.x, m.screen.y));
        self.layout = monitors.iter().map(|m| m.screen.clone()).collect();
        // Never may override visibility in the engine. Withhold render targets
        // on secure desktops while retaining valid children for unlock.
        if !visibility::unlocked() {
            self.surfaces
                .retain(|w| w.valid() && self.layout.contains(&w.screen));
            return self
                .layout
                .iter()
                .map(|s| (s.id.clone(), 0, false))
                .collect();
        }
        let mut host = shell::discover();
        if host.is_none()
            && self
                .last_request
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
        {
            self.last_request = Some(Instant::now());
            shell::request_worker();
            host = shell::discover();
        }
        self.surfaces
            .retain(|w| Some(w.host) == host && w.valid() && self.layout.contains(&w.screen));
        let mut play = vec![!self.paused; monitors.len()];
        if play.contains(&true) && self.pause_occluded && host.is_some() {
            if self.manager.is_none() {
                self.manager =
                    unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_ALL) }.ok();
            }
            if !visibility::evaluate(&monitors, &mut play, self.manager.as_ref()) {
                self.manager = None;
            }
        }
        monitors
            .iter()
            .zip(play)
            .map(|(m, play)| {
                let s = &m.screen;
                let hwnd = host
                    .and_then(|h| {
                        if let Some(i) = self.surfaces.iter().position(|w| w.screen == *s) {
                            let handle = self.surfaces[i].position(false);
                            if handle.is_none() {
                                self.surfaces.swap_remove(i);
                            }
                            return handle;
                        }
                        let w = shell::Surface::create(h, s)?;
                        let handle = w.position(true)?;
                        self.surfaces.push(w);
                        Some(handle)
                    })
                    .unwrap_or(0);
                (s.id.clone(), hwnd, play && hwnd != 0)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_and_policy_changes_do_not_mount() {
        let mut desktop = Desktop::new().unwrap();
        desktop.set_paused(true);
        desktop.set_pause_on_occlusion(false);
        assert!(desktop.paused && !desktop.pause_occluded);
        assert!(desktop.screens().is_empty());
        assert!(desktop.surfaces.is_empty());
    }

    #[test]
    #[ignore = "requires an interactive Explorer session with an existing wallpaper host"]
    fn inspect_desktop_read_only() {
        shell::discover().expect("no pre-existing Explorer host");
        let mut monitors: Vec<Monitor> = vec![];
        assert_ne!(
            unsafe {
                EnumDisplayMonitors(
                    null_mut(),
                    null(),
                    Some(collect),
                    (&mut monitors as *mut _) as _,
                )
            },
            0
        );
        let mut ids = std::collections::HashSet::new();
        assert!(!monitors.is_empty());
        for m in &monitors {
            assert!(!m.screen.id.is_empty() && ids.insert(&m.screen.id));
            assert!(m.screen.width > 0 && m.screen.height > 0);
        }
        let mut play = vec![true; monitors.len()];
        let _desktop = Desktop::new().unwrap();
        let manager: Option<IVirtualDesktopManager> =
            { unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_ALL) }.ok() };
        visibility::evaluate(&monitors, &mut play, manager.as_ref());
        println!(
            "monitors={} unlocked={} uncovered={play:?}",
            monitors.len(),
            visibility::unlocked()
        );
    }
}
