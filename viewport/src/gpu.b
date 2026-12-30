use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba8Unorm, Rgba16Float, Rgba16Unorm}

seed surface_format as chosen {
    make chosen(&[Rgba16Unorm, Rgba16Float, Bgra8UnormSrgb, Bgra8Unorm, Rgba8Unorm]) when Some(Bgra8Unorm)
    break chosen(&[Rgba16Unorm, Rgba16Float, Bgra8UnormSrgb, Rgba8Unorm]) when Some(Bgra8Unorm)
}
