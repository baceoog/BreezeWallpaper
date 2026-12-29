use super::*;
use windows_sys::Win32::{Graphics::Dwm::*, System::StationsAndDesktops::*};

pub fn unlocked() -> bool {
    // The secure desktop (including UAC) either denies access or has a different name.
    unsafe {
        let desktop = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desktop.is_null() {
            return false;
        }
        let mut buf = [0u16; 128];
        let ok = GetUserObjectInformationW(
            desktop,
            UOI_NAME,
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as _,
            null_mut(),
        );
        CloseDesktop(desktop);
        ok != 0 && wide(&buf).eq_ignore_ascii_case("default")
    }
}

struct Region(HRGN);
impl Region {
    fn new(r: &RECT) -> Self {
        Self(unsafe { CreateRectRgnIndirect(r) })
    }
    fn subtract(&self, other: &Region) -> bool {
        unsafe { CombineRgn(self.0, self.0, other.0, RGN_DIFF) == NULLREGION }
    }
}
impl Drop for Region {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.0);
        }
    }
}

fn opaque(style: u32, layer: Option<(u8, u32)>) -> bool {
    if style & WS_EX_TRANSPARENT != 0 {
        return false;
    }
    if style & WS_EX_LAYERED == 0 {
        return true;
    }
    // Per-pixel alpha and color keys cannot establish full coverage.
    layer.is_some_and(|(alpha, flags)| {
        flags & LWA_COLORKEY == 0 && flags & LWA_ALPHA != 0 && alpha == 255
    })
}

fn candidate(h: HWND) -> bool {
    unsafe {
        if IsWindowVisible(h) == 0 || IsIconic(h) != 0 || h == GetShellWindow() {
            return false;
        }
        let style = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        let mut alpha = 0;
        let mut flags = 0;
        let layer = if style & WS_EX_LAYERED != 0
            && GetLayeredWindowAttributes(h, null_mut(), &mut alpha, &mut flags) != 0
        {
            Some((alpha, flags))
        } else {
            None
        };
        if !opaque(style, layer)
            || matches!(
                shell::class(h).as_str(),
                "Progman"
                    | "WorkerW"
                    | "SHELLDLL_DefView"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "SysListView32"
            )
        {
            return false;
        }
        let mut cloak = 0u32;
        DwmGetWindowAttribute(h, DWMWA_CLOAKED as _, (&mut cloak as *mut u32).cast(), 4) >= 0
            && cloak == 0
    }
}

fn coverage(h: HWND) -> Option<Region> {
    unsafe {
        let mut bounds = RECT::default();
        if GetWindowRect(h, &mut bounds) == 0 {
            return None;
        }
        let mut frame = RECT::default();
        if DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS as _,
            (&mut frame as *mut RECT).cast(),
            size_of::<RECT>() as _,
        ) < 0
        {
            frame = bounds;
        }
        let area = Region::new(&frame);
        let shape = Region::new(&bounds);
        if GetWindowRgn(h, shape.0) != 0 {
            OffsetRgn(shape.0, bounds.left, bounds.top);
            CombineRgn(area.0, area.0, shape.0, RGN_AND);
        }
        Some(area)
    }
}

pub(super) fn evaluate(
    monitors: &[Monitor],
    play: &mut [bool],
    manager: Option<&IVirtualDesktopManager>,
) -> bool {
    let remaining: Vec<_> = monitors.iter().map(|m| Region::new(&m.work)).collect();
    let mut healthy = true;
    for h in shell::windows() {
        if !candidate(h) {
            continue;
        }
        if let Some(manager) = manager {
            match unsafe {
                manager.IsWindowOnCurrentVirtualDesktop(windows::Win32::Foundation::HWND(h))
            } {
                Ok(on) if !on.as_bool() => continue,
                Err(_) => healthy = false,
                _ => (),
            }
        }
        if let Some(area) = coverage(h) {
            for (visible, r) in play.iter_mut().zip(&remaining) {
                if *visible && r.subtract(&area) {
                    *visible = false;
                }
            }
            if !play.contains(&true) {
                break;
            }
        }
    }
    healthy
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rect(left: i32, right: i32) -> Region {
        Region::new(&RECT {
            left,
            top: -200,
            right,
            bottom: 880,
        })
    }

    #[test]
    fn spanning_and_tiled_windows() {
        let left = rect(-1920, 0);
        let right = rect(0, 1920);
        let spanning = rect(-1920, 960);
        assert!(left.subtract(&spanning));
        assert!(!right.subtract(&spanning));
        assert!(!right.subtract(&rect(961, 1920)));
        assert!(right.subtract(&rect(960, 961)));
    }

    #[test]
    fn transparent_windows_do_not_pause() {
        assert!(opaque(0, None));
        assert!(!opaque(WS_EX_TRANSPARENT, None));
        assert!(!opaque(WS_EX_LAYERED, None));
        assert!(!opaque(WS_EX_LAYERED, Some((254, LWA_ALPHA))));
        assert!(!opaque(
            WS_EX_LAYERED,
            Some((255, LWA_ALPHA | LWA_COLORKEY))
        ));
        assert!(opaque(WS_EX_LAYERED, Some((255, LWA_ALPHA))));
    }
}
