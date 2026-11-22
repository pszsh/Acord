use std::path::PathBuf;

use image::{GrayImage, Luma};
use swash::scale::{Render, ScaleContext, Source};
use swash::zeno::{Format, Vector};
use swash::FontRef;

const SAMPLES: [&str; 8] = [
    "The quick brown fox jumps over the lazy dog. Sphinx of black quartz, judge my vow!",
    "abcdefghijklmnopqrstuvwxyz",
    "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
    "0123456789 !\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~",
    "fn fill_factor(d_out: f64, d_in: f64) -> f64 { il1I| O0o }",
    "let total = items.iter().map(|x| x.price * 1.08).sum();",
    "àéîõü ÀÉÎÕÜ Çç ß æœ Øø Þþ ð ¿¡ «» “quotes” ‘’ – — … € £ ¥ © ® ™",
    "4.7 kΩ ±5% · 20 °C · 3 µF · x² y³ · π ≤ ≥ ≠ ≈ ∞ √ ∫ ∂ ← → ↑ ↓ ⇒ ▸ ▾ ✓ ✕",
];
const BOXES: [&str; 6] = ["┌──┬──┐ ╔══╦══╗ ╭──╮ ▁▂▃▄▅▆▇█", "│░░│▒▒│ ║▓▓║██║ │  │ ▏▎▍▌▋▊▉█", "├──┼──┤ ╠══╬══╣ ╰──╯ ▖▗▘▙▚▛▜▝▞▟", "│▀▀│▄▄│ ║▌▌║▐▐║ ╱╲╳ ┏━━┳━━┓", "└──┴──┘ ╚══╩══╝ ┄┈╌ ┗━━┻━━┛", "├─ 2 ▾ [array] └─ 3 ┆┊╎ ⇄⇅↹↺↻⇦⇧⇨⇩"];
const LINE: f32 = 1.3;
const SIZES: [(f32, f32); 4] = [(13.0, 1.0), (14.0, 1.0), (16.0, 1.0), (14.0, 2.0)];
const DISPLAY: &str = "Hamburgefonstiv 0123";
const MARGIN: u32 = 24;

struct Face {
    label: String,
    data: Vec<u8>,
    index: usize,
}

struct Sheet {
    image: GrayImage,
    y: u32,
    context: ScaleContext,
}

impl Sheet {
    fn line(&mut self, face: &Face, text: &str, px: f32, hint: bool) {
        let font = FontRef::from_index(&face.data, face.index).expect("the font parses");
        let metrics = font.metrics(&[]).scale(px);
        let glyphs = font.glyph_metrics(&[]).scale(px);
        let baseline = self.y as f32 + metrics.ascent.ceil();
        let mut scaler = self.context.builder(font).size(px).hint(hint).build();
        let mut x = MARGIN as f32;
        for c in text.chars() {
            let id = font.charmap().map(c);
            let whole = x.floor();
            let offset = Vector::new(x - whole, 0.0);
            if let Some(image) = Render::new(&[Source::Outline]).format(Format::Alpha).offset(offset).render(&mut scaler, id) {
                let p = image.placement;
                for row in 0..p.height {
                    for column in 0..p.width {
                        let coverage = image.data[(row * p.width + column) as usize];
                        let px_x = whole as i32 + p.left + column as i32;
                        let px_y = baseline as i32 - p.top + row as i32;
                        if px_x >= 0 && px_y >= 0 && (px_x as u32) < self.image.width() && (px_y as u32) < self.image.height() {
                            let pixel = self.image.get_pixel_mut(px_x as u32, px_y as u32);
                            pixel.0[0] = pixel.0[0].min(255 - coverage);
                        }
                    }
                }
            }
            x += glyphs.advance_width(id);
        }
        self.y += (metrics.ascent + metrics.descent + metrics.leading).ceil() as u32 + 4;
    }

    fn block(&mut self, face: &Face, lines: &[&str], px: f32) {
        let start = self.y;
        for (i, text) in lines.iter().enumerate() {
            self.y = start + (i as f32 * px * LINE).round() as u32;
            let font = FontRef::from_index(&face.data, face.index).expect("the font parses");
            let metrics = font.metrics(&[]).scale(px);
            let centring = (px * LINE - (metrics.ascent + metrics.descent)) / 2.0;
            self.y = (self.y as f32 + centring) as u32;
            self.line(face, text, px, true);
        }
        self.y = start + (lines.len() as f32 * px * LINE).round() as u32 + 8;
    }

    fn gap(&mut self, px: u32) {
        self.y += px;
    }
}

fn system(label: &str, path: &str, index: usize) -> Face {
    Face { label: label.to_string(), data: std::fs::read(path).unwrap_or_else(|why| panic!("{path}: {why}")), index }
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let licence = std::fs::read_to_string(root.join("../LICENCE")).expect("Acord's licence");
    let out = PathBuf::from("/tmp/acord-proof");
    std::fs::create_dir_all(&out).expect("the proof folder");
    let label_face = system("SF Pro", "/System/Library/Fonts/SFNS.ttf", 0);
    let references = |file: &str| match file {
        f if f.starts_with("pll") => [system("Menlo", "/System/Library/Fonts/Menlo.ttc", 0), system("SF Mono", "/System/Library/Fonts/SFNSMono.ttf", 0)],
        f if f.starts_with("Unsigned") => [system("SF Pro", "/System/Library/Fonts/SFNS.ttf", 0), system("Helvetica Neue", "/System/Library/Fonts/HelveticaNeue.ttc", 0)],
        _ => [system("Futura", "/System/Library/Fonts/Supplemental/Futura.ttc", 0), system("Avenir Next", "/System/Library/Fonts/Avenir Next.ttc", 0)],
    };
    for (file, font) in foundry::drawn(&licence) {
        let ours = Face { label: file.to_string(), data: awoff2::sfnt::write(&font), index: 0 };
        std::fs::write(out.join(format!("{file}.ttf")), &ours.data).expect("the font file writes");
        let references = references(file);
        let faces: Vec<&Face> = std::iter::once(&ours).chain(references.iter()).collect();
        let mut sheet = Sheet { image: GrayImage::from_pixel(1700, 9000, Luma([255])), y: MARGIN, context: ScaleContext::new() };
        for &(px, scale) in &SIZES {
            let hint = scale == 1.0;
            sheet.line(&label_face, &format!("{px} px at {scale}×{}", if hint { ", hinted" } else { "" }), 12.0, true);
            for face in &faces {
                sheet.line(&label_face, &face.label, 10.0, true);
                for sample in SAMPLES {
                    sheet.line(face, sample, px * scale, hint);
                }
                sheet.gap(6);
            }
            sheet.gap(14);
        }
        for face in &faces {
            sheet.line(face, DISPLAY, 72.0, false);
        }
        sheet.gap(20);
        let monospace = file.starts_with("pll");
        if monospace {
            for px in [14.0, 28.0] {
                sheet.block(&ours, &BOXES, px);
            }
            sheet.gap(20);
        }
        let every: Vec<char> = if monospace { foundry::pll::characters().collect() } else { foundry::coverage::text().collect() };
        let rows: Vec<String> = every.chunks(32).map(|row| row.iter().collect()).collect();
        let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
        sheet.block(&ours, &rows, 64.0);
        let height = sheet.y + MARGIN;
        let image = image::imageops::crop_imm(&sheet.image, 0, 0, 1700, height.min(9000)).to_image();
        let path = out.join(format!("{file}.png"));
        image.save(&path).expect("the proof sheet saves");
        println!("{}", path.display());
    }
}
