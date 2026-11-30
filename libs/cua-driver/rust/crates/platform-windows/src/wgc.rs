// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! Windows.Graphics.Capture (WGC) backend for window screenshots.
//!
//! Used when PrintWindow returns black (UWP / DirectComposition) AND/OR
//! when the target window is occluded by another window. WGC captures
//! the window's own composited frames out of DWM regardless of z-order,
//! which is the only correct way to screenshot UWP apps like Calculator
//! when they're behind the user's terminal.
//!
//! Constraints:
//! - Minimum OS: Windows 10 version 1903 (~April 2019). ~100% of users
//!   today; we surface a structured error on older builds.
//! - Cannot capture **minimized** windows. They have no rendered content.
//!   `get_window_state` still returns the UIA tree for a minimized target
//!   (the screenshot is reported unavailable). We surface this as an
//!   error with the recommended fallback.
//! - First call per process pays ~50ms for D3D11 device creation +
//!   COM activation factory lookup. Subsequent calls don't cache the
//!   device — could be optimized later, but a single-shot screenshot
//!   tool isn't the place to fight that.

use anyhow::{bail, Context, Result};
use std::time::Duration;

use windows::{
    core::Interface,
    Graphics::{
        Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::HWND,
        Graphics::{
            Direct3D::{
                D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
                D3D_FEATURE_LEVEL_11_0,
            },
            Direct3D11::{
                D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
                D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
                D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
            },
            Dxgi::IDXGIDevice,
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
        },
        UI::WindowsAndMessaging::IsIconic,
    },
};

// ── persistent per-window capture sessions ─────────────────────────────────
//
// cua-plus optimization: the upstream implementation built a D3D11 device,
// WinRT frame pool, and capture session from scratch on EVERY screenshot
// (~296ms median on XAML windows, measured), then tore them down. Reads
// dominate agent cost, so this made every screenshot-including read pay a
// flat quarter-second. WGC sessions are designed to be long-lived: the pool
// keeps accumulating frames as DWM composes them, so a warm session answers
// a capture request with zero setup and usually zero wait — frames that
// arrived since the last drain are already queued.
//
// Correctness of frame reuse: WGC produces a frame ONLY when the window's
// composited content changes. Therefore, when the pool queue is empty the
// last copied frame IS the current content — except for the compositor-
// latency race (content changed in the last frame-cycle or two, frame not
// yet queued). We cover that race by waiting up to 48ms (~3 cycles at 60fps)
// for a late frame before falling back to the retained copy, so consumers
// never see content more than one frame-generation stale.
//
// Lifecycle: sessions are keyed by hwnd, dropped on resize (item size
// mismatch), window destruction, copy failure, or after 120s idle; at most 8
// live sessions (LRU eviction). All access is serialized through one mutex —
// the D3D11 immediate context is single-threaded, and mutex-serialized use
// from different threads is the documented pattern.

struct WgcSession {
    d3d_device: ID3D11Device,
    d3d_context: ID3D11DeviceContext,
    pool: Direct3D11CaptureFramePool,
    session: windows::Graphics::Capture::GraphicsCaptureSession,
    item: GraphicsCaptureItem,
    width: i32,
    height: i32,
    last_bgra: Option<(Vec<u8>, u32, u32)>,
    last_used: std::time::Instant,
}

// COM/WinRT interface pointers are not auto-Send, but every access is
// serialized through WGC_SESSIONS: no two threads ever touch a session
// concurrently, and moving them across threads under that guarantee is the
// documented usage pattern for the D3D11 immediate context.
unsafe impl Send for WgcSession {}

static WGC_SESSIONS: std::sync::Mutex<Option<std::collections::HashMap<u64, WgcSession>>> =
    std::sync::Mutex::new(None);

const WGC_SESSION_IDLE_EVICT: Duration = Duration::from_secs(120);
const WGC_SESSION_MAX: usize = 8;
/// How long a warm session waits for a late frame before reusing the
/// retained copy (covers the compositor-latency race; ~3 cycles at 60fps).
const WGC_LATE_FRAME_WAIT: Duration = Duration::from_millis(48);
const WGC_LATE_FRAME_POLL: Duration = Duration::from_millis(4);
/// First-frame deadline for a freshly created session (unchanged semantics).
const WGC_FIRST_FRAME_DEADLINE: Duration = Duration::from_millis(1500);

fn wgc_sessions(
) -> std::sync::MutexGuard<'static, Option<std::collections::HashMap<u64, WgcSession>>> {
    let mut guard = WGC_SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Some(std::collections::HashMap::new());
    }
    guard
}

fn evict_wgc_sessions(map: &mut std::collections::HashMap<u64, WgcSession>) {
    let now = std::time::Instant::now();
    map.retain(|_, s| now.duration_since(s.last_used) < WGC_SESSION_IDLE_EVICT);
    while map.len() >= WGC_SESSION_MAX {
        if let Some(oldest) = map
            .iter()
            .max_by_key(|(_, s)| now.duration_since(s.last_used))
            .map(|(k, _)| *k)
        {
            map.remove(&oldest);
        } else {
            break;
        }
    }
}

/// Copy a WGC frame's texture out to a BGRA Vec (the row-copy logic shared
/// by both the cold and warm paths).
unsafe fn copy_frame_bgra(
    d3d_device: &ID3D11Device,
    d3d_context: &ID3D11DeviceContext,
    frame: &windows::Graphics::Capture::Direct3D11CaptureFrame,
) -> Result<(Vec<u8>, u32, u32)> {
    let surface = frame.Surface().context("frame.Surface")?;
    let access: IDirect3DDxgiInterfaceAccess = surface
        .cast()
        .context("IDirect3DSurface → IDirect3DDxgiInterfaceAccess cast")?;
    let frame_texture: ID3D11Texture2D = access
        .GetInterface()
        .context("IDirect3DDxgiInterfaceAccess::GetInterface(ID3D11Texture2D)")?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    frame_texture.GetDesc(&mut desc);
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    desc.MiscFlags = 0;
    let mut staging: Option<ID3D11Texture2D> = None;
    d3d_device
        .CreateTexture2D(&desc, None, Some(&mut staging))
        .context("CreateTexture2D(staging)")?;
    let staging = staging.context("CreateTexture2D returned a None texture")?;
    d3d_context.CopyResource(&staging, &frame_texture);
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    d3d_context
        .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        .context("ID3D11DeviceContext::Map")?;
    let width = desc.Width as usize;
    let height = desc.Height as usize;
    let stride = mapped.RowPitch as usize;
    let mut bgra = vec![0u8; width * height * 4];
    let src_base = mapped.pData as *const u8;
    for row in 0..height {
        std::ptr::copy_nonoverlapping(
            src_base.add(row * stride),
            bgra.as_mut_ptr().add(row * width * 4),
            width * 4,
        );
    }
    d3d_context.Unmap(&staging, 0);
    Ok((bgra, width as u32, height as u32))
}

/// Build a fresh persistent capture session for `hwnd` (device, WinRT
/// wrapper, item, pool, session; capture started). Expensive — once per
/// window per session lifetime, not per screenshot.
unsafe fn create_wgc_session(hwnd: HWND, driver_type: D3D_DRIVER_TYPE) -> Result<WgcSession> {
    let mut d3d_device: Option<ID3D11Device> = None;
    let mut d3d_context: Option<ID3D11DeviceContext> = None;
    D3D11CreateDevice(
        None,
        driver_type,
        windows::Win32::Foundation::HMODULE(std::ptr::null_mut()),
        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        Some(&[D3D_FEATURE_LEVEL_11_0]),
        D3D11_SDK_VERSION,
        Some(&mut d3d_device),
        None,
        Some(&mut d3d_context),
    )
    .with_context(|| {
        format!("D3D11CreateDevice failed ({driver_type:?}, feature-level 11.0 + BGRA)")
    })?;
    let d3d_device = d3d_device.context("D3D11CreateDevice returned a None device")?;
    let d3d_context = d3d_context.context("D3D11CreateDevice returned a None context")?;

    let dxgi_device: IDXGIDevice = d3d_device
        .cast()
        .context("ID3D11Device → IDXGIDevice cast")?;
    let inspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device)
        .context("CreateDirect3D11DeviceFromDXGIDevice failed")?;
    let direct3d_device: IDirect3DDevice = inspectable
        .cast()
        .context("CreateDirect3D11DeviceFromDXGIDevice → IDirect3DDevice cast")?;

    let interop_factory: IGraphicsCaptureItemInterop =
        windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .context("IGraphicsCaptureItemInterop activation factory")?;
    let item: GraphicsCaptureItem = interop_factory.CreateForWindow(hwnd).context(
        "IGraphicsCaptureItemInterop::CreateForWindow failed — \
         requires Win10 1903+ and the target window must exist",
    )?;
    let item_size = item.Size().context("GraphicsCaptureItem::Size")?;
    if item_size.Width <= 0 || item_size.Height <= 0 {
        bail!(
            "WGC item size is {}x{} — target may be hidden/cloaked. \
             Try restoring the window or use UIA.",
            item_size.Width,
            item_size.Height
        );
    }

    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &direct3d_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        item_size,
    )
    .context("Direct3D11CaptureFramePool::CreateFreeThreaded")?;
    let session = pool
        .CreateCaptureSession(&item)
        .context("Direct3D11CaptureFramePool::CreateCaptureSession")?;
    let _ = session.SetIsBorderRequired(false);
    let _ = session.SetIsCursorCaptureEnabled(false);
    session
        .StartCapture()
        .context("GraphicsCaptureSession::StartCapture")?;

    Ok(WgcSession {
        d3d_device,
        d3d_context,
        pool,
        session,
        item,
        width: item_size.Width,
        height: item_size.Height,
        last_bgra: None,
        last_used: std::time::Instant::now(),
    })
}

/// Capture through the persistent-session cache. Warm sessions answer with
/// the newest queued frame (zero wait in the common changed-content case)
/// or the retained copy when nothing was recomposed (after covering the
/// compositor-latency race window).
unsafe fn wgc_capture_cached(
    hwnd: HWND,
    driver_type: D3D_DRIVER_TYPE,
) -> Result<(Vec<u8>, u32, u32)> {
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;

    let hwnd_raw = hwnd.0 as u64;
    let mut guard = wgc_sessions();
    let map = guard.as_mut().expect("map initialized");
    evict_wgc_sessions(map);

    // Drop sessions whose window died or resized (item size no longer matches).
    if let Some(existing) = map.get(&hwnd_raw) {
        let valid_window = IsWindow(Some(hwnd)).as_bool() && !IsIconic(hwnd).as_bool();
        let size_now = existing.item.Size().ok();
        let size_matches = size_now
            .map(|sz| sz.Width == existing.width && sz.Height == existing.height)
            .unwrap_or(false);
        if !valid_window || !size_matches {
            map.remove(&hwnd_raw);
        }
    }

    if !map.contains_key(&hwnd_raw) {
        let session = create_wgc_session(hwnd, driver_type)?;
        map.insert(hwnd_raw, session);
    }

    let session = map.get_mut(&hwnd_raw).expect("session present");
    session.last_used = std::time::Instant::now();

    // Drain every queued frame; the last one is the newest.
    let mut newest = None;
    while let Ok(frame) = session.pool.TryGetNextFrame() {
        newest = Some(frame);
    }

    if newest.is_none() {
        // Nothing queued. First capture on this session waits the full
        // deadline (initial frame always arrives for a rendered window);
        // warm sessions wait only the compositor-race window before the
        // retained copy is known-current.
        let wait_budget = if session.last_bgra.is_some() {
            WGC_LATE_FRAME_WAIT
        } else {
            WGC_FIRST_FRAME_DEADLINE
        };
        let deadline = std::time::Instant::now() + wait_budget;
        while std::time::Instant::now() < deadline && newest.is_none() {
            if let Ok(frame) = session.pool.TryGetNextFrame() {
                newest = Some(frame);
            } else {
                std::thread::sleep(WGC_LATE_FRAME_POLL);
            }
        }
    }

    match newest {
        Some(frame) => {
            match copy_frame_bgra(&session.d3d_device, &session.d3d_context, &frame) {
                Ok(copied) => {
                    session.last_bgra = Some(copied.clone());
                    Ok(copied)
                }
                Err(e) => {
                    // A copy failure on a warm session usually means the device
                    // or pool went stale — drop it so the next call rebuilds.
                    map.remove(&hwnd_raw);
                    Err(e)
                }
            }
        }
        None => {
            if let Some(cached) = &session.last_bgra {
                Ok(cached.clone())
            } else {
                map.remove(&hwnd_raw);
                bail!(
                    "WGC produced no frame within the deadline — DWM may not be \
                     compositing this window (cloaked / not actually rendered). \
                     Fall through to screen-region BitBlt."
                )
            }
        }
    }
}

/// Capture a window via WGC, returning BGRA pixels + (width, height).
/// Caller is responsible for encoding to PNG (or whatever format) via
/// `cua_driver_core::image_utils::encode_bgra_to_png`.
pub fn screenshot_window_via_wgc(hwnd: u64) -> Result<(Vec<u8>, u32, u32)> {
    unsafe { wgc_capture_impl(HWND(hwnd as *mut _), D3D_DRIVER_TYPE_HARDWARE) }
}

/// WARP isolates capture/readback from a broken virtual or hardware D3D driver.
/// It still captures the target's own DWM surface, including covered windows.
pub fn screenshot_window_via_wgc_software(hwnd: u64) -> Result<(Vec<u8>, u32, u32)> {
    unsafe { wgc_capture_impl(HWND(hwnd as *mut _), D3D_DRIVER_TYPE_WARP) }
}

unsafe fn wgc_capture_impl(
    hwnd: HWND,
    driver_type: D3D_DRIVER_TYPE,
) -> Result<(Vec<u8>, u32, u32)> {
    if IsIconic(hwnd).as_bool() {
        bail!(
            "WGC cannot capture a minimized window (no rendered content). \
             Call bring_to_front with this window_id to restore it first. \
             `get_window_state` still returns the \
             UIA tree for a minimized window (the screenshot is reported \
             unavailable)."
        );
    }

    wgc_capture_cached(hwnd, driver_type)
}
