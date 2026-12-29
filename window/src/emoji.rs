//! Emoji in color, out of the system's own font. The file is only looked into, not loaded: it has 10 MB. Nothing happens before the
//! first emoji is shown.
use egui::{ColorImage, vec2};
use harfrust::{Buffer, Direction, Font as Face, GlyphId, ShapeOptions, ShapePlan, ShaperFont, font::{Blob, glyph::bitmap::Pixels}};
use std::sync::{Arc, OnceLock};

pub struct Font {
    face: Face,
    plan: ShapePlan,
}

impl Font {
    pub fn load() -> Option<Self> {
        const PLACES: [&str; 4] = ["/usr/share/fonts/noto/NotoColorEmoji.ttf", "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf", "/usr/share/fonts/noto-emoji/NotoColorEmoji.ttf", "/usr/share/fonts/google-noto-color-emoji-fonts/NotoColorEmoji.ttf"];
        let file = PLACES.iter().find_map(|p| std::fs::File::open(p).ok())?;
        // an update puts a new file in its place and leaves this one as it is
        let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(unsafe { memmap2::Mmap::map(&file) }.ok()?);
        let face = Face::new(Blob::from(data), 0)?;
        let plan = ShapePlan::new(&face, Direction::LeftToRight, None, None, &[]);
        Some(Font { face, plan })
    }

    /// The glyph for a whole emoji, None when this font has none (then it would be several pictures side by side)
    fn glyph(&self, shaper: &ShaperFont, b: &mut Buffer, e: &str) -> Option<GlyphId> {
        b.clear();
        b.push_str(e);
        b.set_direction(Direction::LeftToRight);
        harfrust::shape(shaper, b, ShapeOptions::new().plan(Some(&self.plan))).ok()?;
        let mut ids = b.glyph_infos().iter().zip(b.glyph_positions()).filter(|(i, p)| i.glyph_id != 0 && p.x_advance != 0).map(|(i, _)| i.glyph_id);
        let id = ids.next()?;
        ids.next().is_none().then_some(GlyphId::new(id))
    }

    /// Which of them this font has a picture for
    pub fn has<'a>(&self, all: impl Iterator<Item = &'a str>) -> Vec<bool> {
        let (shaper, mut b) = (ShaperFont::new(&self.face), Buffer::new());
        all.map(|e| self.glyph(&shaper, &mut b, e).is_some()).collect()
    }

    /// As large as fits into `side` pixels
    pub fn picture(&self, e: &str, side: usize) -> Option<ColorImage> {
        let id = self.glyph(&ShaperFont::new(&self.face), &mut Buffer::new(), e)?;
        let Pixels::Png(data) = self.face.bitmap_strikes().select_bitmap(id, None)?.pixels() else { return None };
        let mut png = png::Decoder::new(std::io::Cursor::new(data));
        png.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA | png::Transformations::STRIP_16);
        let mut png = png.read_info().ok()?;
        let mut px = vec![0; png.output_buffer_size()?];
        let i = png.next_frame(&mut px).ok()?;
        let (w, h) = (i.width as usize, i.height as usize);
        // first times alpha, then smaller: otherwise the edges get dark
        let from: Vec<[f32; 4]> = match i.color_type {
            png::ColorType::Rgba => px.chunks_exact(4).map(|p| {
                let a = p[3] as f32 / 255.0;
                [p[0] as f32 * a, p[1] as f32 * a, p[2] as f32 * a, p[3] as f32]
            }).collect(),
            png::ColorType::GrayscaleAlpha => px.chunks_exact(2).map(|p| {
                let v = p[0] as f32 * p[1] as f32 / 255.0;
                [v, v, v, p[1] as f32]
            }).collect(),
            _ => return None,
        };
        let by = side as f32 / w.max(h) as f32;
        let (nw, nh) = (((w as f32 * by).round() as usize).max(1), ((h as f32 * by).round() as usize).max(1));
        let half = turned(&smaller(&from, w, nw), nw);
        let done = turned(&smaller(&half, h, nh), nh);
        let bytes: Vec<u8> = done.iter().flat_map(|p| {
            // a color is never more than its alpha
            let a = p[3].round().clamp(0.0, 255.0);
            [p[0].round().clamp(0.0, a) as u8, p[1].round().clamp(0.0, a) as u8, p[2].round().clamp(0.0, a) as u8, a as u8]
        }).collect();
        Some(ColorImage::from_rgba_premultiplied([nw, nh], &bytes))
    }
}

/// Every row of `w` pixels becomes one of `to` pixels (Catmull-Rom, as wide as the step is large)
fn smaller(px: &[[f32; 4]], w: usize, to: usize) -> Vec<[f32; 4]> {
    let step = w as f32 / to as f32;
    let wide = step.max(1.0);
    let curve = |x: f32| match x.abs() {
        x if x < 1.0 => (1.5 * x - 2.5) * x * x + 1.0,
        x if x < 2.0 => ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0,
        _ => 0.0,
    };
    let parts: Vec<(usize, Vec<f32>)> = (0..to).map(|n| {
        let middle = (n as f32 + 0.5) * step - 0.5;
        let first = (middle - 2.0 * wide).ceil().max(0.0) as usize;
        let last = ((middle + 2.0 * wide).floor() as usize).min(w - 1);
        let much: Vec<f32> = (first..=last).map(|i| curve((i as f32 - middle) / wide)).collect();
        let all: f32 = much.iter().sum();
        (first, much.into_iter().map(|m| m / all).collect())
    }).collect();
    px.chunks_exact(w).flat_map(|row| parts.iter().map(|(first, much)| {
        let mut sum = [0.0; 4];
        for (p, m) in row[*first..].iter().zip(much) {
            for n in 0..4 {
                sum[n] += p[n] * m;
            }
        }
        sum
    })).collect()
}

/// Rows become columns
fn turned(px: &[[f32; 4]], w: usize) -> Vec<[f32; 4]> {
    (0..w).flat_map(|x| px.iter().skip(x).step_by(w).copied()).collect()
}

/// From now on emoji in any text of this app are shown in color
pub fn in_color(ctx: &egui::Context) {
    use egui::epaint::text::{FontPriority, GlyphBitmap, GlyphRasterizer, RasterizedGlyph, has_emoji_presentation};
    let font: OnceLock<Option<Font>> = OnceLock::new();
    ctx.add_glyph_rasterizer(GlyphRasterizer::new("floppa_window::emoji", move |r| {
        if !has_emoji_presentation(r.cluster) {
            return None;
        }
        // the font draws them 136 wide and 128 high for a letter size of 109, 101 of it above the line
        let em = r.font_size_px / 109.0;
        let image = font.get_or_init(Font::load).as_ref()?.picture(r.cluster, (em * 136.0).round() as usize)?;
        let advance_px = image.width() as f32;
        Some(RasterizedGlyph { bitmap: GlyphBitmap { image, offset_px: vec2(0.0, -(em * 101.0).round()), is_color: true }, advance_px })
    }).with_priority(FontPriority::Highest));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pictures() {
        let Some(f) = Font::load() else { return eprintln!("no emoji font here") };
        for e in ["😀", "❤️", "👋🏿", "👨‍👩‍👧", "🇩🇪", "🏴‍☠️"] {
            let p = f.picture(e, 60).expect(e);
            assert!(p.width() == 60 && p.height() == 56, "{e}");
            assert!(p.pixels().iter().filter(|c| c.a() == 255).count() > 600 && p.pixels().iter().all(|c| c.r() <= c.a() && c.g() <= c.a() && c.b() <= c.a()), "{e}");
        }
        assert!(f.picture("😀😀", 60).is_none() && f.picture("a", 60).is_none());
        assert_eq!(f.has(["😀", "a", "🇩🇪"].into_iter()), [true, false, true]);
    }
    #[test]
    fn a_plain_area_stays_plain() {
        let px = vec![[200.0, 100.0, 50.0, 255.0]; 136 * 128];
        let s = turned(&smaller(&turned(&smaller(&px, 136, 31), 31), 128, 29), 29);
        assert_eq!(s.len(), 31 * 29);
        assert!(s.iter().all(|p| (p[0] - 200.0).abs() < 0.01 && (p[3] - 255.0).abs() < 0.01));
    }
}
