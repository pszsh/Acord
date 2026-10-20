use iced_graphics::{Shell, Viewport};
use iced_wgpu::core::{Pixels, Size};
use iced_wgpu::Engine;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

pub(crate) struct Gpu {
    pub(crate) surface: wgpu::Surface<'static>,
    pub(crate) device: wgpu::Device,
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) scale: f32,
    pub(crate) renderer: iced_wgpu::Renderer,
    pub(crate) viewport: Viewport,
}

impl Gpu {
    pub(crate) unsafe fn create_native(
        raw_display: RawDisplayHandle,
        raw_window: RawWindowHandle,
        width: f32,
        height: f32,
        scale: f32,
    ) -> Option<Gpu> {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let backends = wgpu::Backends::METAL;
        #[cfg(target_os = "windows")]
        let backends = wgpu::Backends::DX12;
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "windows")))]
        let backends = wgpu::Backends::VULKAN | wgpu::Backends::GL;

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends,
            ..Default::default()
        });

        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: raw_display,
            raw_window_handle: raw_window,
        };

        let surface = unsafe { instance.create_surface_unsafe(target).ok()? };

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .ok()?;

        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;

        let phys_w = (width * scale) as u32;
        let phys_h = (height * scale) as u32;

        let caps = surface.get_capabilities(&adapter);
        let format = caps.formats.first().copied()?;
        let alpha_mode = caps.alpha_modes.first().copied().unwrap_or(wgpu::CompositeAlphaMode::Auto);
        crate::ios_dlog!(
            "surface formats={:?} chose={:?} alpha_modes={:?} chose={:?} adapter={}",
            caps.formats, format, caps.alpha_modes, alpha_mode,
            adapter.get_info().name,
        );

        surface.configure(
            &device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format,
                width: phys_w.max(1),
                height: phys_h.max(1),
                present_mode: wgpu::PresentMode::AutoVsync,
                alpha_mode,
                view_formats: vec![],
                desired_maximum_frame_latency: 2,
            },
        );

        let engine = Engine::new(&adapter, device.clone(), queue.clone(), format, None, Shell::headless());

        crate::fonts::install();
        crate::ios_dlog!("renderer init font={:?}", crate::fonts::TEXT_FONT);
        let renderer = iced_wgpu::Renderer::new(engine, crate::fonts::TEXT_FONT, Pixels(16.0));

        let viewport = Viewport::with_physical_size(Size::new(phys_w.max(1), phys_h.max(1)), scale);

        Some(Gpu {
            surface,
            device,
            format,
            width: phys_w,
            height: phys_h,
            scale,
            renderer,
            viewport,
        })
    }

    pub(crate) fn resize(&mut self, width: f32, height: f32, scale: f32) {
        let phys_w = (width * scale) as u32;
        let phys_h = (height * scale) as u32;
        if phys_w == 0 || phys_h == 0 {
            return;
        }

        self.width = phys_w;
        self.height = phys_h;
        self.scale = scale;

        self.viewport = Viewport::with_physical_size(Size::new(phys_w, phys_h), scale);

        self.surface.configure(
            &self.device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: self.format,
                width: phys_w,
                height: phys_h,
                present_mode: wgpu::PresentMode::AutoVsync,
                alpha_mode: wgpu::CompositeAlphaMode::Auto,
                view_formats: vec![],
                desired_maximum_frame_latency: 2,
            },
        );
    }
}
