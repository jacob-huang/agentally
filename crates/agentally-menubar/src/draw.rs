//! Marks as pixels for the Linux tray: the same shapes as the macOS menu bar
//! (`mac.rs`) and the GNOME extension, the ID cut out of the shape so the
//! panel shows through. Text uses the desktop's bold sans font, found with
//! fontconfig; without one the marks have no ID.

use ab_glyph::{point, Font, FontVec, PxScale, ScaleFont};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};

use crate::view::{Mark, Shape};

/// Colour of "+N" on the panel: readable on light and dark panels alike.
const MORE: (u8, u8, u8) = (0x77, 0x76, 0x7b);

/// The desktop's bold sans-serif font (`fc-match sans:bold`).
pub fn system_font() -> Option<FontVec> {
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", "sans:bold"])
        .output()
        .ok()?;
    let path = String::from_utf8(out.stdout).ok()?;
    let data = std::fs::read(path.trim()).ok()?;
    FontVec::try_from_vec_and_index(data, 0).ok()
}

/// Where the ID sits in each shape: its centre as a fraction of the size
/// from the top, and its font size as a fraction (as on macOS and GNOME).
fn text_box(shape: Shape) -> (f32, f32) {
    match shape {
        Shape::Triangle => (0.66, 0.56),
        Shape::Diamond => (0.5, 0.56),
        Shape::Square => (0.5, 0.7),
        Shape::Circle | Shape::Ring => (0.5, 0.68),
    }
}

fn paint((r, g, b): (u8, u8, u8)) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(r, g, b, 255);
    p.anti_alias = true;
    p
}

/// One mark, `size` pixels square.
pub fn mark(mark: &Mark, size: u32, font: Option<&FontVec>) -> Pixmap {
    let mut p = Pixmap::new(size, size).expect("size > 0");
    let m = size as f32;
    // Points as fractions of the size, y from the top.
    let at = |x: f32, y: f32| (x * m, y * m);
    let polygon = |pts: &[(f32, f32)]| {
        let mut pb = PathBuilder::new();
        let (x, y) = at(pts[0].0, pts[0].1);
        pb.move_to(x, y);
        for &(px, py) in &pts[1..] {
            let (x, y) = at(px, py);
            pb.line_to(x, y);
        }
        pb.close();
        pb.finish()
    };
    let path = match mark.shape {
        Shape::Circle => PathBuilder::from_circle(m / 2.0, m / 2.0, m / 2.0),
        Shape::Ring => PathBuilder::from_circle(m / 2.0, m / 2.0, m * 0.44),
        Shape::Square => {
            Rect::from_ltrb(m * 0.08, m * 0.08, m * 0.92, m * 0.92).map(PathBuilder::from_rect)
        }
        Shape::Triangle => polygon(&[(0.5, 0.0), (1.0, 0.92), (0.0, 0.92)]),
        Shape::Diamond => polygon(&[(0.5, 0.0), (1.0, 0.5), (0.5, 1.0), (0.0, 0.5)]),
    };
    let Some(path) = path else {
        return p;
    };
    let colour = paint(mark.color);
    if mark.shape == Shape::Ring {
        let stroke = Stroke {
            width: m * 0.12,
            ..Stroke::default()
        };
        p.stroke_path(&path, &colour, &stroke, Transform::identity(), None);
        return p;
    }
    p.fill_path(
        &path,
        &colour,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    if let (Some(font), false) = (font, mark.text.is_empty()) {
        let (from_top, scale) = text_box(mark.shape);
        text(&mut p, font, &mark.text, m * scale, m * from_top, Ink::Cut);
    }
    p
}

/// "+N" for the sessions past the sixth, `size` pixels high.
pub fn more(n: usize, size: u32, font: Option<&FontVec>) -> Pixmap {
    let mut p = Pixmap::new(size, size).expect("size > 0");
    let m = size as f32;
    match font {
        Some(font) => {
            let label = format!("+{n}");
            // Smaller for longer counts, so it fits the square.
            let scale = m * if label.len() <= 2 { 0.7 } else { 0.5 };
            text(&mut p, font, &label, scale, m * 0.5, Ink::Fill(MORE));
        }
        None => {
            // A plus sign.
            for r in [
                Rect::from_xywh(m * 0.42, m * 0.15, m * 0.16, m * 0.7),
                Rect::from_xywh(m * 0.15, m * 0.42, m * 0.7, m * 0.16),
            ]
            .into_iter()
            .flatten()
            {
                p.fill_rect(r, &paint(MORE), Transform::identity(), None);
            }
        }
    }
    p
}

enum Ink {
    /// Clear the glyphs out of what is drawn.
    Cut,
    Fill((u8, u8, u8)),
}

/// Draw `s` centred horizontally, its capitals centred on `centre_y`.
fn text(p: &mut Pixmap, font: &FontVec, s: &str, px: f32, centre_y: f32, ink: Ink) {
    let scale = PxScale::from(px);
    let scaled = font.as_scaled(scale);
    let cap = font
        .outline_glyph(font.glyph_id('H').with_scale(scale))
        .map_or(px * 0.7, |g| g.px_bounds().height());
    let width: f32 = s.chars().map(|c| scaled.h_advance(font.glyph_id(c))).sum();
    let (w, h) = (p.width() as i32, p.height() as i32);
    let mut x = (w as f32 - width) / 2.0;
    let baseline = centre_y + cap / 2.0;
    let data = p.data_mut();
    for c in s.chars() {
        let id = font.glyph_id(c);
        let glyph = id.with_scale_and_position(scale, point(x, baseline));
        x += scaled.h_advance(id);
        let Some(outline) = font.outline_glyph(glyph) else {
            continue;
        };
        let b = outline.px_bounds();
        outline.draw(|gx, gy, cov| {
            let (px_x, px_y) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
            if px_x < 0 || px_y < 0 || px_x >= w || px_y >= h {
                return;
            }
            let i = ((px_y * w + px_x) * 4) as usize;
            let cov = cov.clamp(0.0, 1.0);
            match ink {
                // Premultiplied RGBA: scaling every channel keeps the colour.
                Ink::Cut => {
                    for v in &mut data[i..i + 4] {
                        *v = (f32::from(*v) * (1.0 - cov)).round() as u8;
                    }
                }
                Ink::Fill((r, g, b)) => {
                    for (k, src) in [r, g, b, 255].into_iter().enumerate() {
                        let dst = f32::from(data[i + k]);
                        data[i + k] = (f32::from(src) * cov + dst * (1.0 - cov)).round() as u8;
                    }
                }
            }
        });
    }
}

/// ARGB32 in network byte order, not premultiplied, as StatusNotifierItem
/// icon pixmaps are.
pub fn argb(p: &Pixmap) -> Vec<u8> {
    let mut out = Vec::with_capacity(p.data().len());
    for px in p.pixels() {
        let c = px.demultiply();
        out.extend_from_slice(&[c.alpha(), c.red(), c.green(), c.blue()]);
    }
    out
}

/// PNG, for menu item icons.
pub fn png(p: &Pixmap) -> Vec<u8> {
    p.encode_png().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(p: &Pixmap, x: u32, y: u32) -> u8 {
        p.pixel(x, y).map_or(0, |c| c.alpha())
    }

    #[test]
    fn shapes_fill_their_centre_and_rings_stay_hollow() {
        for shape in [Shape::Circle, Shape::Square, Shape::Diamond] {
            let m = Mark {
                shape,
                color: (0x35, 0x84, 0xe4),
                text: String::new(),
            };
            let p = mark(&m, 32, None);
            assert_eq!(alpha(&p, 16, 16), 255, "{shape:?}");
            assert_eq!(alpha(&p, 0, 31), 0, "{shape:?} corner");
        }
        let ring = Mark {
            shape: Shape::Ring,
            color: (0x9a, 0x99, 0x96),
            text: String::new(),
        };
        let p = mark(&ring, 32, None);
        assert_eq!(alpha(&p, 16, 16), 0);
        assert!(alpha(&p, 16, 2) > 200);
    }

    #[test]
    fn the_id_is_cut_out_of_the_shape() {
        let Some(font) = system_font() else {
            eprintln!("no font from fc-match; skipped");
            return;
        };
        let plain = Mark {
            shape: Shape::Circle,
            color: (0xf6, 0xa0, 0x0a),
            text: String::new(),
        };
        let one = Mark {
            text: "1".into(),
            ..plain.clone()
        };
        let count = |p: &Pixmap| p.pixels().iter().filter(|c| c.alpha() < 128).count();
        let (a, b) = (mark(&plain, 44, Some(&font)), mark(&one, 44, Some(&font)));
        assert!(count(&b) > count(&a) + 20, "{} vs {}", count(&b), count(&a));
        assert!(more(3, 44, Some(&font))
            .pixels()
            .iter()
            .any(|c| c.alpha() > 200));
    }

    #[test]
    fn argb_is_straight_alpha_in_network_order() {
        let mut p = Pixmap::new(1, 1).unwrap();
        p.fill(tiny_skia::Color::from_rgba8(0x35, 0x84, 0xe4, 0x80));
        let v = argb(&p);
        assert_eq!(v[0], 0x80);
        assert!((i32::from(v[1]) - 0x35).abs() <= 2 && (i32::from(v[3]) - 0xe4).abs() <= 2);
    }
}
