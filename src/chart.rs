//! A calibration chart: one solid one-inch square for every colour a ribbon
//! can print, struck with the raw `ESC K` codes instead of being dithered.
//! Printing it and measuring the squares shows what each band, overprint and
//! half really looks like, to give back as `--band1`.., `--orange`.. and
//! `--half12`..

use crate::palette::{Band, Palette};
use crate::pitch::{Pitch, VERTICAL_DPI};
use crate::stripe::{Stripe, StripeSink};
use anyhow::Result;

/// The squares in order: paper, black, bands 1 to 3, the orange, green and
/// purple overprints, then the three halves. A palette without halves skips
/// the last three.
const ORDER: [Band; 11] =
    [None, Some(0), Some(1), Some(2), Some(3), Some(4), Some(5), Some(6), Some(7), Some(8), Some(9)];

/// Squares per row: an 8 inch line holds eight one-inch squares at any pitch.
const PER_ROW: usize = 8;

/// The squares `palette` can print, in chart order.
pub fn patches(palette: &Palette) -> Vec<Band> {
    ORDER.into_iter().filter(|&code| palette.has(code)).collect()
}

/// Sends the chart to `sink`, then finishes it. Each patch is an inch wide
/// at `pitch` and an inch tall, laid out left to right in rows of eight with
/// a gap between rows.
pub fn print(sink: &mut dyn StripeSink, pitch: Pitch, palette: &Palette) -> Result<()> {
    let patch_width = pitch.dpi() as usize;
    let mut stripe = Stripe::new(patch_width * PER_ROW);
    let patches = patches(palette);

    for (i, row) in patches.chunks(PER_ROW).enumerate() {
        if i > 0 {
            // One stripe of paper between rows.
            stripe.clear();
            while !stripe.is_full() {
                stripe.push_row().fill(None);
            }
            sink.stripe(&stripe)?;
        }
        for _ in 0..VERTICAL_DPI as usize / Stripe::HEIGHT {
            stripe.clear();
            while !stripe.is_full() {
                let dots = stripe.push_row();
                dots.fill(None);
                for (patch, cells) in row.iter().zip(dots.chunks_mut(patch_width)) {
                    cells.fill(*patch);
                }
            }
            sink.stripe(&stripe)?;
        }
    }
    sink.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::{PaletteMode, PaletteSettings};

    fn palette(halves: bool) -> Palette {
        Palette::new(PaletteMode::Kcmy, &PaletteSettings { halves, ..Default::default() }, 1.0)
    }

    /// Records each stripe's width and row count, and the dot at the middle of
    /// every patch position in the first row of each patch row.
    #[derive(Default)]
    struct Collect {
        stripes: Vec<(usize, usize)>,
        /// Codes down the middle of each square of each patch row (a blank row gives all `None`).
        patch_rows: Vec<Vec<Band>>,
        finished: bool,
    }

    impl StripeSink for Collect {
        fn stripe(&mut self, stripe: &Stripe) -> Result<()> {
            self.stripes.push((stripe.width(), stripe.rows().len()));
            assert!(stripe.rows().iter().all(|row| row == &stripe.rows()[0]), "rows differ within a stripe");
            let square = stripe.width() / PER_ROW;
            let codes: Vec<Band> = (0..PER_ROW).map(|i| stripe.rows()[0][i * square + square / 2]).collect();
            if self.patch_rows.last() != Some(&codes) {
                self.patch_rows.push(codes);
            }
            Ok(())
        }
        fn finish(&mut self) -> Result<()> {
            self.finished = true;
            Ok(())
        }
    }

    /// One inch square patches in the documented order, filling the line, at
    /// every pitch.
    #[test]
    fn patches_are_inch_squares_in_order() {
        for pitch in Pitch::ALL {
            let mut sink = Collect::default();
            print(&mut sink, pitch, &palette(false)).unwrap();

            assert_eq!(sink.stripes.len(), 9, "{pitch}: 72 rows are 9 stripes");
            assert!(sink.stripes.iter().all(|&(w, rows)| w == pitch.dpi() as usize * 8 && rows == 8));
            assert_eq!(sink.stripes[0].0, pitch.max_dots(), "{pitch}: fills the line");
            let expected = [None, Some(0), Some(1), Some(2), Some(3), Some(4), Some(5), Some(6)];
            assert_eq!(sink.patch_rows, vec![expected.to_vec()], "{pitch}");
            assert!(sink.finished);
        }
    }

    /// Halves add three more squares, which spill onto a second row after a
    /// stripe of blank paper.
    #[test]
    fn halves_are_charted_only_when_enabled() {
        assert_eq!(patches(&palette(false)).len(), 8);
        assert_eq!(patches(&palette(true)).len(), 11);

        let mut sink = Collect::default();
        print(&mut sink, Pitch::DEFAULT, &palette(true)).unwrap();
        assert_eq!(sink.stripes.len(), 9 + 1 + 9);
        assert_eq!(
            sink.patch_rows,
            vec![
                vec![None, Some(0), Some(1), Some(2), Some(3), Some(4), Some(5), Some(6)],
                vec![None; 8],
                vec![Some(7), Some(8), Some(9), None, None, None, None, None],
            ]
        );
    }
}
