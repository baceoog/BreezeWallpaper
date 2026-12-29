use windows_sys::Win32::UI::WindowsAndMessaging::*;
pub fn alert(text: &str) {
    eprintln!("{text}");
}
pub fn window(_: u32, _: bool) {}
pub struct Tray;
impl Tray {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self)
    }
    pub fn poll(&mut self, _: bool) -> Option<breeze_common::Request> {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        None
    }
}
