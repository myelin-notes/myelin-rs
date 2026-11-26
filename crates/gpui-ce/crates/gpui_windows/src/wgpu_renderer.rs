//! Window renderer backed by `gpui_wgpu` (DX12) for the `wgpu` feature, with the same surface as
//! `DirectXRenderer`. `DirectXDevices` stays alive for DirectWrite. Applications can share the
//! window's device through `gpui_wgpu::WgpuContextHandle`.
//!
//! DirectComposition: `gpui_wgpu` picks `DxgiFromVisual` unless `GPUI_DISABLE_DIRECT_COMPOSITION`
//! is set (then `DxgiFromHwnd`), the same switch `window.rs` uses for `WS_EX_NOREDIRECTIONBITMAP`.

use std::{cell::RefCell, num::NonZeroIsize, sync::Arc};

use anyhow::{Context as _, Result};
use gpui::{DevicePixels, GpuSpecs, PlatformAtlas, Scene, Size, WindowBackgroundAppearance, size};
use gpui_wgpu::{
    GpuContext, WgpuContextHandle, WgpuDeviceRequirements, WgpuRenderer, WgpuSurfaceConfig, wgpu,
};
use raw_window_handle as rwh;
use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::GetClientRect,
};

use crate::DirectXDevices;

/// Same switch `gpui_wgpu` reads to pick `DxgiFromHwnd` over `DxgiFromVisual`.
pub(crate) const DISABLE_DIRECT_COMPOSITION: &str = "GPUI_DISABLE_DIRECT_COMPOSITION";

/// The device every window shares, and what the application requires of it.
#[derive(Default)]
struct Context {
    gpu: GpuContext,
    requirements: Option<WgpuDeviceRequirements>,
}

// Windows are all created on the main thread, so a thread-local avoids plumbing the context
// through window creation.
thread_local! {
    static CONTEXT: RefCell<Context> = RefCell::new(Context::default());
}

pub(crate) fn set_requirements(requirements: WgpuDeviceRequirements) {
    CONTEXT.with_borrow_mut(|context| context.requirements = Some(requirements));
}

#[derive(Clone, Copy, Debug)]
struct Hwnd(NonZeroIsize);

impl rwh::HasWindowHandle for Hwnd {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        let raw = rwh::Win32WindowHandle::new(self.0).into();
        Ok(unsafe { rwh::WindowHandle::borrow_raw(raw) })
    }
}

impl rwh::HasDisplayHandle for Hwnd {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        Ok(rwh::DisplayHandle::windows())
    }
}

pub(crate) struct DirectXRenderer {
    renderer: WgpuRenderer,
    hwnd: Hwnd,
    transparent: bool,
}

impl DirectXRenderer {
    pub(crate) fn new(
        hwnd: HWND,
        _devices: &DirectXDevices,
        _disable_direct_composition: bool,
    ) -> Result<Self> {
        let hwnd = Hwnd(NonZeroIsize::new(hwnd.0 as isize).context("null HWND")?);
        let mut rect = RECT::default();
        unsafe { GetClientRect(HWND(hwnd.0.get() as _), &mut rect)? };
        let config = WgpuSurfaceConfig {
            size: size(
                DevicePixels((rect.right - rect.left).max(1)),
                DevicePixels((rect.bottom - rect.top).max(1)),
            ),
            transparent: false,
            preferred_present_mode: None,
        };
        let (gpu, requirements) =
            CONTEXT.with_borrow(|context| (context.gpu.clone(), context.requirements.clone()));
        let renderer = WgpuRenderer::new(gpu, &hwnd, config, None, requirements)?;
        Ok(Self {
            renderer,
            hwnd,
            transparent: false,
        })
    }

    pub(crate) fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.renderer.sprite_atlas().clone()
    }

    pub(crate) fn resize(&mut self, new_size: Size<DevicePixels>) -> Result<()> {
        self.renderer.update_drawable_size(new_size);
        Ok(())
    }

    /// Recovery runs from `draw`, which retries every frame; the D3D11 devices lost here only
    /// back DirectWrite, which the platform has already recreated.
    pub(crate) fn handle_device_lost(&mut self, _devices: &DirectXDevices) -> Result<()> {
        Ok(())
    }

    pub(crate) fn mark_drawable(&mut self) {}

    pub(crate) fn draw(
        &mut self,
        scene: &Scene,
        background_appearance: WindowBackgroundAppearance,
    ) -> Result<()> {
        if self.renderer.device_lost() {
            if let Err(error) = self.renderer.recover(&self.hwnd) {
                log::warn!("GPU recovery failed, will retry on next frame: {error}");
            }
            return Ok(());
        }
        let transparent = background_appearance != WindowBackgroundAppearance::Opaque;
        if transparent != self.transparent {
            self.transparent = transparent;
            self.renderer.update_transparency(transparent);
        }
        self.renderer.draw(scene);
        Ok(())
    }

    pub(crate) fn gpu_specs(&self) -> Result<GpuSpecs> {
        Ok(self.renderer.gpu_specs())
    }

    pub(crate) fn gpu_context(&self) -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
        self.renderer.gpu_context()
    }

    pub(crate) fn device_lost(&self) -> bool {
        self.renderer.device_lost()
    }

    pub(crate) fn gpu_context_info(&self) -> Option<WgpuContextHandle> {
        self.renderer.gpu_context_info()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn render_to_image(
        &mut self,
        scene: &Scene,
        _background_appearance: WindowBackgroundAppearance,
    ) -> Result<image::RgbaImage> {
        #[cfg(feature = "test-support")]
        return self.renderer.render_to_image(scene);
        #[cfg(not(feature = "test-support"))]
        {
            let _ = scene;
            anyhow::bail!("rendering to an image needs the test-support feature")
        }
    }
}
