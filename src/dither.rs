//! Floyd–Steinberg dithering of a row stream down to ribbon dots, delivered
//! to a stripe sink.

use crate::input::RowStream;
use crate::palette::{Dot, Palette, Rgb};
use crate::setup::PrinterSetup;
use crate::stripe::{Stripe, StripeSink, StripeWriter};
use anyhow::{bail, Result};

/// Dithers `stream` to `palette` and hands it to `sink` as stripes the shape
/// `setup` prints, then finishes `sink`. Only the current and next row are
/// held in memory.
pub fn dither(
    stream: &mut dyn RowStream,
    palette: &Palette,
    setup: PrinterSetup,
    sink: &mut dyn StripeSink,
) -> Result<()> {
    let width = stream.width();
    let height = stream.height();
    if width > Stripe::MAX_WIDTH {
        bail!("image is {width} px wide; at most {} is supported, resize it first", Stripe::MAX_WIDTH);
    }

    let mut raw_row = vec![0u8; width * 3];
    let mut row_a = vec![Rgb::WHITE; width];
    let mut row_b = vec![Rgb::WHITE; width];
    let mut stripes = StripeWriter::new(sink, width, setup.stripe_rows());

    let mut has_row_a = stream.next_rgb_row(&mut raw_row)?;
    if has_row_a {
        palette.load_row(&raw_row, &mut row_a);
    }

    let mut y = 0usize;
    while y < height && has_row_a {
        let has_row_b = stream.next_rgb_row(&mut raw_row)?;
        if has_row_b {
            palette.load_row(&raw_row, &mut row_b);
        }
        stripes.push_row(|out| dither_row(&mut row_a, has_row_b.then_some(&mut row_b[..]), palette, out))?;

        y += 1;
        std::mem::swap(&mut row_a, &mut row_b);
        has_row_a = has_row_b;
    }

    stripes.finish()
}

/// Dithers `curr` into `out`, pushing each pixel's error right and into
/// `next` (the row below), if any.
fn dither_row(curr: &mut [Rgb], mut next: Option<&mut [Rgb]>, palette: &Palette, out: &mut [Option<Dot>]) {
    let w = curr.len();

    for x in 0..w {
        let old = curr[x];
        let chosen = palette.nearest(old);
        out[x] = chosen.dot;

        let err_r = old.r - chosen.rgb.r;
        let err_g = old.g - chosen.rgb.g;
        let err_b = old.b - chosen.rgb.b;

        let add_err = |dst: &mut Rgb, weight: f32| {
            dst.r += err_r * weight;
            dst.g += err_g * weight;
            dst.b += err_b * weight;
        };

        if x + 1 < w {
            add_err(&mut curr[x + 1], 7.0 / 16.0);
        }
        if let Some(below) = next.as_deref_mut() {
            if x > 0 {
                add_err(&mut below[x - 1], 3.0 / 16.0);
            }
            add_err(&mut below[x], 5.0 / 16.0);
            if x + 1 < w {
                add_err(&mut below[x + 1], 1.0 / 16.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::{PaletteMode, PaletteSettings};
    use crate::setup::{Pitch, Vertical};

    const SETUP: PrinterSetup = PrinterSetup { pitch: Pitch::DEFAULT, vertical: Vertical::Standard, pass_rows: None };

    struct FlatStream {
        width: usize,
        height: usize,
        rgb: [u8; 3],
        row: usize,
    }

    impl RowStream for FlatStream {
        fn width(&self) -> usize {
            self.width
        }
        fn height(&self) -> usize {
            self.height
        }
        fn next_rgb_row(&mut self, out: &mut [u8]) -> Result<bool> {
            if self.row >= self.height {
                return Ok(false);
            }
            self.row += 1;
            for px in out.chunks_exact_mut(3) {
                px.copy_from_slice(&self.rgb);
            }
            Ok(true)
        }
    }

    /// Records the dots chosen, in order.
    #[derive(Default)]
    struct Collect {
        dots: Vec<Option<Dot>>,
        stripes: usize,
        rows: usize,
        finished: bool,
    }

    impl StripeSink for Collect {
        fn stripe(&mut self, stripe: &Stripe) -> Result<()> {
            self.stripes += 1;
            self.rows += stripe.rows().len();
            self.dots.extend(stripe.rows().iter().flatten());
            Ok(())
        }
        fn finish(&mut self) -> Result<()> {
            self.finished = true;
            Ok(())
        }
    }

    fn palette(mode: PaletteMode, gamma: f32) -> Palette {
        Palette::new(mode, &PaletteSettings::default(), gamma)
    }

    fn run(width: usize, height: usize, gray: u8, palette: &Palette) -> Collect {
        let mut stream = FlatStream { width, height, rgb: [gray; 3], row: 0 };
        let mut sink = Collect::default();
        dither(&mut stream, palette, SETUP, &mut sink).unwrap();
        sink
    }

    /// Mean light intensity of the dots chosen for a flat gray, measured at
    /// display gamma 2.2.
    fn dithered_light(mode: PaletteMode, gray: u8, gamma: f32) -> f32 {
        let palette = palette(mode, gamma);
        let sink = run(64, 64, gray, &palette);
        let total: f32 = sink
            .dots
            .iter()
            .map(|&band| {
                let [r, g, b] = palette.display_rgb(band).map(|c| 255.0 * (c as f32 / 255.0).powf(2.2));
                (r + g + b) / 3.0
            })
            .sum();
        total / sink.dots.len() as f32
    }

    /// Without `--gamma` a mid gray is matched in encoded values, which prints
    /// far too much light; with `--gamma 2.2` the printed light matches.
    #[test]
    fn gamma_makes_dithered_light_match_the_source() {
        let target = 255.0 * (128.0f32 / 255.0).powf(2.2);
        for mode in [PaletteMode::Kcmy, PaletteMode::Kbry] {
            let off = dithered_light(mode, 128, 1.0);
            let on = dithered_light(mode, 128, 2.2);
            assert!(off > target * 1.5, "{mode:?} off: {off}, target: {target}");
            assert!((on - target).abs() < target * 0.1, "{mode:?} on: {on}, target: {target}");
        }
    }

    #[test]
    fn image_is_cut_into_stripes_and_sink_is_finished() {
        let sink = run(5, 19, 255, &palette(PaletteMode::Kcmy, 1.0));
        assert_eq!(sink.stripes, 3); // 8 + 8 + 3 rows
        assert_eq!(sink.rows, 19);
        assert_eq!(sink.dots.len(), 5 * 19);
        assert!(sink.finished);
    }

    /// An interlaced stripe holds 16 rows, so the same image is cut into fewer stripes.
    #[test]
    fn interlaced_stripes_are_sixteen_rows() {
        let mut stream = FlatStream { width: 5, height: 35, rgb: [255; 3], row: 0 };
        let mut sink = Collect::default();
        let setup = PrinterSetup { vertical: Vertical::Interlaced, ..SETUP };
        dither(&mut stream, &palette(PaletteMode::Kcmy, 1.0), setup, &mut sink).unwrap();
        assert_eq!((sink.stripes, sink.rows), (3, 35)); // 16 + 16 + 3 rows
    }

    #[test]
    fn pure_white_prints_no_ink() {
        let sink = run(8, 8, 255, &palette(PaletteMode::Kbry, 1.0));
        assert!(sink.dots.iter().all(|d| d.is_none()));
    }

    #[test]
    fn width_beyond_the_escape_code_limit_is_rejected() {
        let mut stream = FlatStream { width: Stripe::MAX_WIDTH + 1, height: 1, rgb: [0; 3], row: 0 };
        let err = dither(&mut stream, &palette(PaletteMode::Kcmy, 1.0), SETUP, &mut Collect::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("resize"), "got: {err}");
    }

    /// Rows served from a buffer.
    struct ImageStream {
        width: usize,
        height: usize,
        rgb: Vec<u8>,
        row: usize,
    }

    impl RowStream for ImageStream {
        fn width(&self) -> usize {
            self.width
        }
        fn height(&self) -> usize {
            self.height
        }
        fn next_rgb_row(&mut self, out: &mut [u8]) -> Result<bool> {
            if self.row >= self.height {
                return Ok(false);
            }
            let start = self.row * self.width * 3;
            out[..self.width * 3].copy_from_slice(&self.rgb[start..start + self.width * 3]);
            self.row += 1;
            Ok(true)
        }
    }

    /// Textbook Floyd–Steinberg over the whole image held in memory.
    fn reference_dots(width: usize, height: usize, rgb: &[u8], palette: &Palette) -> Vec<Option<Dot>> {
        let mut rows: Vec<Vec<Rgb>> = (0..height)
            .map(|y| {
                let mut row = vec![Rgb::WHITE; width];
                palette.load_row(&rgb[y * width * 3..(y + 1) * width * 3], &mut row);
                row
            })
            .collect();
        let mut dots = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let old = rows[y][x];
                let chosen = palette.nearest(old);
                dots.push(chosen.dot);
                let err = [old.r - chosen.rgb.r, old.g - chosen.rgb.g, old.b - chosen.rgb.b];
                for (dx, dy, weight) in [(1isize, 0usize, 7.0 / 16.0), (-1, 1, 3.0 / 16.0), (0, 1, 5.0 / 16.0), (1, 1, 1.0 / 16.0)] {
                    let (nx, ny) = (x as isize + dx, y + dy);
                    if nx >= 0 && (nx as usize) < width && ny < height {
                        let p = &mut rows[ny][nx as usize];
                        p.r += err[0] * weight;
                        p.g += err[1] * weight;
                        p.b += err[2] * weight;
                    }
                }
            }
        }
        dots
    }

    /// The streaming row pump (lookahead, row swap, stripe cutting) must pick
    /// exactly the dots a whole-image Floyd–Steinberg picks, including across
    /// stripe boundaries and in the short last stripe.
    #[test]
    fn streaming_matches_whole_image_reference() {
        let (width, height) = (7, 19); // 8 + 8 + 3 rows
        let rgb: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).flat_map(move |x| [(x * 36) as u8, (y * 13) as u8, ((x * y * 5) % 256) as u8]))
            .collect();

        for (mode, gamma) in [(PaletteMode::Kcmy, 1.0), (PaletteMode::Kbry, 1.0), (PaletteMode::Kcmy, 2.2)] {
            let palette = palette(mode, gamma);
            let mut stream = ImageStream { width, height, rgb: rgb.clone(), row: 0 };
            let mut sink = Collect::default();
            dither(&mut stream, &palette, SETUP, &mut sink).unwrap();

            let expected = reference_dots(width, height, &rgb, &palette);
            assert_eq!(sink.dots.len(), expected.len());
            if let Some(i) = sink.dots.iter().zip(&expected).position(|(a, b)| a != b) {
                panic!("{mode:?} gamma {gamma}: first difference at row {}, column {}", i / width, i % width);
            }
        }
    }

    /// A fixture photo (see `tests/data/README.md`) decoded through the input module.
    fn fixture(name: &str) -> (usize, usize, Vec<u8>) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name);
        let mut stream = crate::input::open(&path, None).unwrap();
        let (width, height) = (stream.width(), stream.height());
        let mut row = vec![0u8; width * 3];
        let mut rgb = Vec::with_capacity(width * height * 3);
        while stream.next_rgb_row(&mut row).unwrap() {
            rgb.extend_from_slice(&row);
        }
        (width, height, rgb)
    }

    /// Mean absolute difference, on the 0..=255 scale, between the average
    /// colour of each full 8x8 block of printed dots and of the source after
    /// it is pulled into the ribbon's gamut. Measured in the space the
    /// dithering works in (light, when `gamma` is not 1).
    fn block_mean_error(mode: PaletteMode, gamma: f32, name: &str) -> f32 {
        let (width, height, rgb) = fixture(name);
        let palette = palette(mode, gamma);
        let mut stream = ImageStream { width, height, rgb: rgb.clone(), row: 0 };
        let mut sink = Collect::default();
        dither(&mut stream, &palette, SETUP, &mut sink).unwrap();

        let mut source = vec![Rgb::WHITE; width * height];
        for (y, row) in source.chunks_exact_mut(width).enumerate() {
            palette.load_row(&rgb[y * width * 3..(y + 1) * width * 3], row);
        }
        let decode = |c: u8| if gamma == 1.0 { c as f32 } else { 255.0 * (c as f32 / 255.0).powf(gamma) };

        let (mut total, mut blocks) = (0.0f32, 0usize);
        for by in 0..height / 8 {
            for bx in 0..width / 8 {
                let (mut printed, mut wanted) = ([0.0f32; 3], [0.0f32; 3]);
                for y in by * 8..by * 8 + 8 {
                    for x in bx * 8..bx * 8 + 8 {
                        let dot = palette.display_rgb(sink.dots[y * width + x]).map(decode);
                        let src = source[y * width + x];
                        for c in 0..3 {
                            printed[c] += dot[c] / 64.0;
                        }
                        wanted[0] += src.r / 64.0;
                        wanted[1] += src.g / 64.0;
                        wanted[2] += src.b / 64.0;
                    }
                }
                total += (0..3).map(|c| (printed[c] - wanted[c]).abs()).sum::<f32>() / 3.0;
                blocks += 1;
            }
        }
        total / blocks as f32
    }

    /// Real photos (public domain or CC0) on both ribbons and with and without
    /// gamma: each ribbon prints dots whose local average matches the colour
    /// it can reach, however different the two palettes are.
    #[test]
    fn photos_keep_their_local_average_colour() {
        for name in ["macaw.jpg", "bulb_fields.jpg", "blue_marble.jpg", "mona_lisa.jpg", "fruit_basket.jpg"] {
            for mode in [PaletteMode::Kcmy, PaletteMode::Kbry] {
                for gamma in [1.0, 2.2] {
                    let err = block_mean_error(mode, gamma, name);
                    assert!(err < 4.0, "{name} {mode:?} gamma {gamma}: blocks are off by {err:.2} on average");
                }
            }
        }
    }

    /// The streaming pump picks exactly the dots a whole-image Floyd–Steinberg
    /// picks, on real photos too (more colours, more edge cases than the
    /// synthetic gradient).
    #[test]
    fn photos_stream_like_the_whole_image_reference() {
        for name in ["macaw.jpg", "bulb_fields.jpg", "blue_marble.jpg", "mona_lisa.jpg", "fruit_basket.jpg"] {
            let (width, height, rgb) = fixture(name);
            for mode in [PaletteMode::Kcmy, PaletteMode::Kbry] {
                for (gamma, halves) in [(1.0, false), (2.2, false), (1.0, true), (2.2, true)] {
                    let palette = Palette::new(mode, &PaletteSettings { halves, ..Default::default() }, gamma);
                    let mut stream = ImageStream { width, height, rgb: rgb.clone(), row: 0 };
                    let mut sink = Collect::default();
                    dither(&mut stream, &palette, SETUP, &mut sink).unwrap();
                    let expected = reference_dots(width, height, &rgb, &palette);
                    assert!(sink.dots == expected, "{name} {mode:?} gamma {gamma} halves {halves}: streaming differs from the reference");
                }
            }
        }
    }
}
