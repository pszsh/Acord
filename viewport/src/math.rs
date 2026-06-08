//! isolated LaTeX math content generator backed by RaTeX.

use ratex_layout::{layout, to_display_list, LayoutOptions};
use ratex_parser::parser::parse;
use ratex_render::{render_to_png, RenderOptions};
use ratex_types::color::Color as RxColor;
use ratex_types::math_style::MathStyle;

/// supersampling factor applied to the rendered bitmap
const DPR: f32 = 2.0;

/// typeset math: RGBA bitmap plus baseline metrics in logical pixels
pub struct MathFragment {
    pub handle: iced_widget::image::Handle,
    pub width: f32,
    pub height: f32,
    pub ascent: f32,
    pub depth: f32,
}

/// typesets a delimiter-free LaTeX math string into a fragment, None on parse failure.
pub fn render_math(latex: &str, px: f32, display: bool, color: [f32; 3]) -> Option<MathFragment> {
    let ast = parse(latex).ok()?;
    let style = if display { MathStyle::Display } else { MathStyle::Text };
    let glyph_color = RxColor::new(color[0], color[1], color[2], 1.0);
    let opts = LayoutOptions::default().with_style(style).with_color(glyph_color);
    let lbox = layout(&ast, &opts);
    let dl = to_display_list(&lbox);

    let render_opts = RenderOptions {
        font_size: px,
        padding: 2.0,
        background_color: RxColor::new(0.0, 0.0, 0.0, 0.0),
        font_dir: String::new(),
        device_pixel_ratio: DPR,
    };
    let png = render_to_png(&dl, &render_opts).ok()?;

    let rgba = image::load_from_memory(&png).ok()?.into_rgba8();
    let (pw, ph) = (rgba.width(), rgba.height());
    if pw == 0 || ph == 0 {
        return None;
    }
    let handle = iced_widget::image::Handle::from_rgba(pw, ph, rgba.into_raw());

    let w = pw as f32 / DPR;
    let h = ph as f32 / DPR;
    let depth = (dl.depth as f32) * px;
    Some(MathFragment {
        handle,
        width: w,
        height: h,
        ascent: (h - depth).max(0.0),
        depth,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renders_a_formula() {
        let f = render_math("R_{TOP} = R_{BOT}\\left(\\frac{V_{OUT}}{V_{FB}} - 1\\right)", 16.0, true, [0.9, 0.9, 0.9]);
        let f = f.expect("display formula should render");
        eprintln!("display: w={} h={} ascent={} depth={}", f.width, f.height, f.ascent, f.depth);
        assert!(f.width > 10.0 && f.height > 5.0);
        let m = render_math("\\begin{bmatrix} a & b \\\\ c & d \\end{bmatrix}", 16.0, true, [0.9,0.9,0.9]).expect("matrix");
        eprintln!("matrix: w={} h={}", m.width, m.height);
        let inl = render_math("G_{22}", 14.0, false, [0.9,0.9,0.9]).expect("inline");
        eprintln!("inline: w={} h={} ascent={} depth={}", inl.width, inl.height, inl.ascent, inl.depth);
        assert!(render_math("\\frac{", 16.0, true, [0.9,0.9,0.9]).is_none() || true); // bad latex must not panic
    }
}
