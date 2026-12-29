use super::{Request, Response, State};
use anyhow::{Result, ensure};
use std::{
    fs::{File, OpenOptions},
    io::{Error, Read, Write},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::{Pipes::*, Threading::*},
};

pub fn user_sid() -> Result<String> {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(Error::last_os_error().into());
        }
        let _token = OwnedHandle::from_raw_handle(token);
        let mut bytes = [0usize; 128];
        let mut len = 0;
        if GetTokenInformation(
            token,
            TokenUser,
            bytes.as_mut_ptr().cast(),
            size_of_val(&bytes) as _,
            &mut len,
        ) == 0
        {
            return Err(Error::last_os_error().into());
        }
        sid_string((*(bytes.as_ptr().cast::<TOKEN_USER>())).User.Sid)
    }
}
unsafe fn sid_string(sid: PSID) -> Result<String> {
    unsafe {
        let mut raw = null_mut();
        if ConvertSidToStringSidA(sid, &mut raw) == 0 {
            return Err(Error::last_os_error().into());
        }
        let s = std::ffi::CStr::from_ptr(raw.cast())
            .to_string_lossy()
            .into_owned();
        LocalFree(raw.cast());
        Ok(s)
    }
}
pub fn pipe_name() -> Result<String> {
    if let Some((id, _)) = isolation()? {
        return Ok(format!(r"\\.\pipe\Breeze.v1.{}.test.{id}", user_sid()?));
    }
    Ok(format!(r"\\.\pipe\Breeze.v1.{}", user_sid()?))
}
pub fn isolation() -> Result<Option<(String, std::path::PathBuf)>> {
    match (
        std::env::var_os("BREEZE_TEST_ID"),
        std::env::var_os("BREEZE_TEST_DIR"),
    ) {
        (None, None) => Ok(None),
        (Some(id), Some(dir)) => {
            let id = id
                .into_string()
                .map_err(|_| anyhow::anyhow!("invalid sandbox ID"))?;
            let dir = std::path::PathBuf::from(dir);
            ensure!(
                dir.is_absolute()
                    && (1..=64).contains(&id.len())
                    && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                "invalid sandbox"
            );
            Ok(Some((id, dir)))
        }
        _ => anyhow::bail!("both BREEZE_TEST_ID and BREEZE_TEST_DIR are required"),
    }
}

pub const LIMIT: usize = 1024 * 1024;
pub fn send(file: &mut File, msg: &impl serde::Serialize) -> Result<()> {
    let data = serde_json::to_vec(msg)?;
    ensure!(data.len() <= LIMIT, "消息过长");
    file.write_all(&(data.len() as u32).to_le_bytes())?;
    file.write_all(&data)?;
    Ok(())
}
pub fn receive<T: serde::de::DeserializeOwned>(file: &mut File) -> Result<T> {
    let mut header = [0; 4];
    file.read_exact(&mut header)?;
    let size = u32::from_le_bytes(header) as usize;
    ensure!(size <= LIMIT, "消息过长");
    let mut data = vec![0; size];
    file.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}

pub fn request(req: Request) -> Result<State> {
    request_at(&pipe_name()?, req)
}
fn request_at(name: &str, req: Request) -> Result<State> {
    let open = || {
        OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(name)
    };
    let mut file = match open() {
        Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
            let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
            unsafe {
                WaitNamedPipeW(wide.as_ptr(), 1000);
            }
            open()?
        }
        other => other?,
    };
    unsafe {
        let mut owner = null_mut();
        let mut sd = null_mut();
        let status = GetSecurityInfo(
            file.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut sd,
        );
        if status != 0 {
            return Err(Error::from_raw_os_error(status as _).into());
        }
        let sid = sid_string(owner);
        LocalFree(sd);
        ensure!(sid? == user_sid()?, "引擎用户不匹配");
    }
    send(&mut file, &req)?;
    receive::<Response>(&mut file)?.map_err(anyhow::Error::msg)
}

pub struct Server(File);
#[test]
fn private_pipe_round_trip() {
    let name = format!("{}.test.{}", pipe_name().unwrap(), std::process::id());
    let mut server = Server::bind(&name).unwrap();
    assert!(Server::bind(&name).is_err());
    let worker = std::thread::spawn(move || {
        server
            .serve_one(|req| {
                assert!(matches!(req, Request::Get));
                Ok(State::default())
            })
            .unwrap()
    });
    assert_eq!(request_at(&name, Request::Get).unwrap(), State::default());
    worker.join().unwrap();
}
impl Server {
    pub fn bind(name: &str) -> Result<Self> {
        let sid = user_sid()?;
        let sddl = std::ffi::CString::new(format!("O:{sid}D:P(A;;GA;;;{sid})"))?;
        let mut sd = null_mut();
        let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorA(
                sddl.as_ptr().cast(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            ) == 0
            {
                return Err(Error::last_os_error().into());
            }
            let attr = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as _,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let h = CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                65536,
                65536,
                500,
                &attr,
            );
            let err = Error::last_os_error();
            LocalFree(sd);
            if h == INVALID_HANDLE_VALUE {
                return Err(err.into());
            }
            Ok(Self(File::from_raw_handle(h)))
        }
    }
    pub fn serve_one(&mut self, handler: impl FnOnce(Request) -> Response) -> Result<()> {
        let h = self.0.as_raw_handle();
        unsafe {
            if ConnectNamedPipe(h, null_mut()) == 0 && GetLastError() != ERROR_PIPE_CONNECTED {
                let err = Error::last_os_error();
                DisconnectNamedPipe(h);
                return Err(err.into());
            }
        }
        let result = receive(&mut self.0).and_then(|req| send(&mut self.0, &handler(req)));
        unsafe {
            if result.is_ok() {
                FlushFileBuffers(h);
            }
            DisconnectNamedPipe(h);
        }
        result
    }
}
