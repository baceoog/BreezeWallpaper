//! Read only the compositor output of the private test host, never monitor pixels.
use std::{
    io::Write,
    time::{Duration, Instant},
};
use windows::{
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::HWND,
        Graphics::{Direct3D::D3D_DRIVER_TYPE_HARDWARE, Direct3D11::*, Dxgi::IDXGIDevice},
        System::WinRT::{
            Direct3D11::*, Graphics::Capture::IGraphicsCaptureItemInterop, RO_INIT_MULTITHREADED,
            RoInitialize,
        },
        UI::WindowsAndMessaging::{GetWindowTextW, GetWindowThreadProcessId},
    },
    core::{Interface, Result, factory},
};

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let hwnd = HWND(args[1].parse::<usize>().unwrap() as _);
    let mut pid = 0;
    let mut title = [0u16; 128];
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        assert_eq!(pid, args[2].parse::<u32>().unwrap());
        let n = GetWindowTextW(hwnd, &mut title);
        assert_eq!(
            String::from_utf16_lossy(&title[..n as usize]),
            format!("BreezePixelTest-{}", args[3])
        );
        RoInitialize(RO_INIT_MULTITHREADED)?;
        let (mut device, mut ctx) = (None, None);
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut ctx),
        )?;
        let device = device.unwrap();
        let ctx = ctx.unwrap();
        let dx: IDXGIDevice = device.cast()?;
        let rt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dx)?.cast()?;
        let interop: IGraphicsCaptureItemInterop = factory::<GraphicsCaptureItem, _>()?;
        let item: GraphicsCaptureItem = interop.CreateForWindow(hwnd)?;
        let size = item.Size()?;
        assert_eq!((size.Width, size.Height), (640, 180));
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &rt,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        session.SetIsCursorCaptureEnabled(false)?;
        session.StartCapture()?;
        let start = Instant::now();
        let frame = loop {
            if let Ok(f) = pool.TryGetNextFrame() {
                break f;
            }
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "no composed frame"
            );
            std::thread::sleep(Duration::from_millis(8));
        };
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        let src: ID3D11Texture2D = access.GetInterface()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        src.GetDesc(&mut desc);
        assert_eq!((desc.Width, desc.Height), (640, 180));
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as _;
        let mut staging = None;
        device.CreateTexture2D(&desc, None, Some(&mut staging))?;
        let staging = staging.unwrap();
        ctx.CopyResource(&staging, &src);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let mut out = std::io::stdout().lock();
        for side in 0..2 {
            for y in (4..176).step_by(4) {
                let row = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                for x in (4..316).step_by(4) {
                    let p = row.add((x + 320 * side) * 4);
                    out.write_all(&[*p.add(2), *p.add(1), *p]).unwrap();
                }
            }
        }
        ctx.Unmap(&staging, 0);
        session.Close()?;
        pool.Close()?;
    }
    Ok(())
}
