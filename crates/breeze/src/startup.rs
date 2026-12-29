use anyhow::Result;
use windows_sys::{
    Win32::{Foundation::*, System::Registry::*},
    core::w,
};
pub fn set(enable: bool) -> Result<()> {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = w!("BreezeWallpaper");
    let code = if enable {
        let value: Vec<_> = format!("\"{}\" --engine\0", std::env::current_exe()?.display())
            .encode_utf16()
            .collect();
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key,
                name,
                REG_SZ,
                value.as_ptr().cast(),
                (value.len() * 2) as _,
            )
        }
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, name) }
    };
    if code != 0 && (enable || code != ERROR_FILE_NOT_FOUND) {
        return Err(std::io::Error::from_raw_os_error(code as _).into());
    }
    Ok(())
}
