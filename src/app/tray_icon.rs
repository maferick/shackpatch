//! The four pictures by the clock. Each has an outline of its own, so that nobody needs the colours
//! to tell them apart: a ring, a plug in a jack, a triangle, and a square with TX.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Nothing to be linked to.
    Alone,
    Linked,
    /// Someone should look.
    Look,
    /// Sound can reach a transmitter.
    Armed,
}

impl Mark {
    pub const ALL: [Mark; 4] = [Mark::Alone, Mark::Linked, Mark::Look, Mark::Armed];
}

type Color = [u8; 3];
const BRASS: Color = [0xC9, 0x9A, 0x3E];
const DARK: Color = [0x16, 0x1C, 0x1F];
const BLUE: Color = [0x4F, 0xB3, 0xE8];
const AMBER: Color = [0xFF, 0xC2, 0x2E];
const RED: Color = [0xD8, 0x1E, 0x1E];
const WHITE: Color = [0xFF; 3];

/// The colour at a place in a square of 16 by 16.
fn at(mark: Mark, x: f32, y: f32) -> Option<Color> {
    let r = (x - 8.0).hypot(y - 8.0);
    // How far below its top a triangle is, with sides that go down twice as fast as they go out.
    let inside = |top: f32, bottom: f32| y < bottom && (y - top) > (x - 8.0).abs() * 1.75;
    match mark {
        Mark::Alone => (4.4..7.6).contains(&r).then(|| if (5.4..6.8).contains(&r) { WHITE } else { DARK }),
        Mark::Linked => (r < 8.0).then(|| match r {
            r if r < 3.6 => BLUE,
            r if r < 4.6 => DARK,
            r if r < 7.2 => BRASS,
            _ => DARK,
        }),
        Mark::Look => inside(0.0, 15.5).then(|| {
            let sign = (7.0..9.0).contains(&x) && ((5.0..10.0).contains(&y) || (11.0..13.0).contains(&y));
            if sign || !inside(1.8, 14.6) { DARK } else { AMBER }
        }),
        Mark::Armed => {
            let corner = (x - x.clamp(2.0, 14.0)).hypot(y - y.clamp(2.0, 14.0));
            let t = (1.0..7.0).contains(&x) && (4.0..6.0).contains(&y) || (3.0..5.0).contains(&x) && (4.0..12.0).contains(&y);
            let across = (y - 4.0) / 8.0 * 5.0;
            let near = |middle: f32| (x - middle).abs() < 1.15;
            let cross = (4.0..12.0).contains(&y) && (near(9.1 + across) || near(14.1 - across));
            (corner < 2.0).then_some(if t || cross { WHITE } else { RED })
        }
    }
}

/// `size` by `size` dots, each red, green, blue and opacity.
pub fn draw(mark: Mark, size: usize) -> Vec<u8> {
    const FINE: usize = 8;
    let step = 16.0 / (size * FINE) as f32;
    let mut dots = Vec::with_capacity(size * size * 4);
    for i in 0..size * size {
        let (mut sum, mut n) = ([0usize; 3], 0);
        for j in 0..FINE * FINE {
            let x = ((i % size) * FINE + j % FINE) as f32 + 0.5;
            let y = ((i / size) * FINE + j / FINE) as f32 + 0.5;
            if let Some(c) = at(mark, x * step, y * step) {
                (0..3).for_each(|k| sum[k] += c[k] as usize);
                n += 1;
            }
        }
        dots.extend(sum.map(|s| (s / n.max(1)) as u8));
        dots.push((n * 255 / (FINE * FINE)) as u8);
    }
    dots
}

pub fn png(dots: &[u8], width: usize) -> Result<Vec<u8>, png::EncodingError> {
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, width as u32, (dots.len() / 4 / width) as u32);
    e.set_color(png::ColorType::Rgba);
    e.write_header()?.write_image_data(dots)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which of the 16 by 16 dots are filled at all, and how light the filled ones are.
    #[test]
    fn they_differ_without_colours() {
        let pictures = Mark::ALL.map(|m| draw(m, 16));
        for (i, a) in pictures.iter().enumerate() {
            for b in &pictures[..i] {
                let other = a.chunks(4).zip(b.chunks(4)).filter(|(a, b)| a[3].abs_diff(b[3]) > 128).count();
                assert!(other >= 24, "only {other} of 256 dots differ in outline");
            }
        }
    }

    /// Run with SHACKPATCH_PICTURES set to a folder, to see them.
    #[test]
    #[ignore]
    fn save_pictures() {
        let folder = std::path::PathBuf::from(std::env::var("SHACKPATCH_PICTURES").unwrap());
        for m in Mark::ALL {
            for size in [16, 20, 24, 32, 64] {
                let name = format!("{m:?}-{size}.png").to_lowercase();
                std::fs::write(folder.join(name), png(&draw(m, size), size).unwrap()).unwrap();
            }
        }
    }
}
