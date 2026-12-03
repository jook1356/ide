//! Tests of the composited UI (plan ②, `composite.rs`): a picture of one window as DWM composes
//! it, through Windows.Graphics.Capture. iced's screenshot has no browser windows, `PrintWindow`
//! no DirectComposition visuals, and a screen copy shows whatever window is on top; this capture
//! is of the window itself (child windows and visuals included), also while it is covered, and
//! shows nothing of other windows. No input is sent.

use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_FLAG, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_RESOURCE_MISC_FLAG, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice,
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::core::Interface;

/// The window `h` as DWM composes it, cropped to its client area: (width, height, RGBA).
/// Blocks up to 3 s for the first frame; call it off the UI thread.
pub(crate) fn capture_client(h: isize) -> Result<(u32, u32, Vec<u8>), String> {
    fn e(what: &'static str) -> impl Fn(windows::core::Error) -> String {
        move |err| format!("{what}: {err}")
    }
    let hwnd = HWND(h as *mut core::ffi::c_void);
    // SAFETY: plain COM / WinRT calls on objects created here; every out pointer is a local
    // of the declared type; the mapped staging texture is read within its row pitch and height
    // and unmapped before it is dropped. `hwnd` is only passed to the OS (it checks it).
    unsafe {
        let mut device: Option<ID3D11Device> = None;
        let mut ctx: Option<ID3D11DeviceContext> = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut ctx),
        )
        .map_err(e("D3D11CreateDevice"))?;
        let (device, ctx) = (device.ok_or("no D3D11 device")?, ctx.ok_or("no D3D11 context")?);
        let dxgi: IDXGIDevice = device.cast().map_err(e("IDXGIDevice"))?;
        let d3d: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)
            .and_then(|i| i.cast())
            .map_err(e("CreateDirect3D11DeviceFromDXGIDevice"))?;
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(e("IGraphicsCaptureItemInterop"))?;
        let item: GraphicsCaptureItem = interop.CreateForWindow(hwnd).map_err(e("CreateForWindow"))?;
        let size = item.Size().map_err(e("item size"))?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, 1, size)
            .map_err(e("frame pool"))?;
        let session = pool.CreateCaptureSession(&item).map_err(e("capture session"))?;
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(false);
        session.StartCapture().map_err(e("StartCapture"))?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let frame = loop {
            if let Ok(f) = pool.TryGetNextFrame() {
                break f;
            }
            if std::time::Instant::now() > deadline {
                let _ = session.Close();
                let _ = pool.Close();
                return Err("no frame within 3 s".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        };
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface().and_then(|s| s.cast()).map_err(e("surface"))?;
        let tex: ID3D11Texture2D = access.GetInterface().map_err(e("texture"))?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut desc);
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: D3D11_BIND_FLAG(0).0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: D3D11_RESOURCE_MISC_FLAG(0).0 as u32,
            ..desc
        };
        let mut staging: Option<ID3D11Texture2D> = None;
        device.CreateTexture2D(&staging_desc, None, Some(&mut staging)).map_err(e("staging texture"))?;
        let staging = staging.ok_or("no staging texture")?;
        ctx.CopyResource(&staging, &tex);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).map_err(e("Map"))?;
        let (fw, fh) = (desc.Width, desc.Height);
        // The frame covers the window's visible bounds (DWM's extended frame bounds); crop to
        // the client area.
        let mut bounds = RECT::default();
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&mut bounds as *mut RECT).cast(), size_of::<RECT>() as u32);
        let mut origin = POINT::default();
        let _ = ClientToScreen(hwnd, &mut origin);
        let mut client = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client);
        let (ox, oy) = ((origin.x - bounds.left).max(0) as u32, (origin.y - bounds.top).max(0) as u32);
        let cw = (client.right as u32).min(fw.saturating_sub(ox));
        let ch = (client.bottom as u32).min(fh.saturating_sub(oy));
        let mut out = vec![0u8; cw as usize * ch as usize * 4];
        let src = map.pData as *const u8;
        for y in 0..ch as usize {
            let row = std::slice::from_raw_parts(src.add((y + oy as usize) * map.RowPitch as usize + ox as usize * 4), cw as usize * 4);
            let dst = &mut out[y * cw as usize * 4..(y + 1) * cw as usize * 4];
            for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(row.as_chunks::<4>().0) {
                d.copy_from_slice(&[s[2], s[1], s[0], 255]);
            }
        }
        ctx.Unmap(&staging, 0);
        let _ = session.Close();
        let _ = pool.Close();
        Ok((cw, ch, out))
    }
}
