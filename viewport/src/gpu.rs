use iced_graphics::{Shell, Viewport};
use iced_wgpu::core::{Pixels, Size};
use iced_wgpu::Engine;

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

pub(crate) fn surface_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    formats.iter().copied().find(|format| format.is_srgb() == iced_graphics::color::GAMMA_CORRECTION)
}

impl Gpu {
    pub(crate) fn new(
        window: impl Into<wgpu::SurfaceTarget<'static>>,
        width: f32,
        height: f32,
        scale: f32,
        text_size: Pixels,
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

        let surface = instance.create_surface(window).ok()?;

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .ok()?;

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .ok()?;

        let phys_w = (width * scale) as u32;
        let phys_h = (height * scale) as u32;

        let caps = surface.get_capabilities(&adapter);
        let format = surface_format(&caps.formats)?;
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
        let renderer = iced_wgpu::Renderer::new(engine, crate::fonts::TEXT_FONT, text_size);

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
        let largest = self.device.limits().max_texture_dimension_2d;
        let phys_w = ((width * scale) as u32).min(largest);
        let phys_h = ((height * scale) as u32).min(largest);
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

#[cfg(test)]
mod tests {
    use super::*;

    const GLYPH_SHADER: &str = include_str!("../../vendor/cryoglyph/src/shader.wgsl");

    fn validated(source: &str) -> Result<(), String> {
        let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&module)
            .map(|_| ())
            .map_err(|e| format!("{e:?}"))
    }

    #[test]
    fn the_glyph_shader_validates_and_a_call_to_a_missing_correction_does_not() {
        let broken = GLYPH_SHADER.replace("corrected_coverage(coverage,", "uncorrected_coverage(coverage,");
        assert_eq!(
            [validated(GLYPH_SHADER).is_ok(), validated(&broken).is_ok()],
            [true, false],
            "the vendored glyph shader is valid WGSL, and naga refuses it once the correction it calls is missing",
        );
    }

    #[test]
    fn the_surface_is_the_one_kind_the_colour_packing_writes() {
        use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb};
        assert_eq!(
            [surface_format(&[Bgra8UnormSrgb, Bgra8Unorm]), surface_format(&[Bgra8UnormSrgb])],
            [Some(Bgra8Unorm), None],
            "with gamma-space colours the surface is the first plain format, never an sRGB one",
        );
    }
}
