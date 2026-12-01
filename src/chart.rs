//! A calibration chart: one solid one-inch square for every colour a ribbon
//! can print, struck with the raw `ESC K` codes instead of being dithered.
//! Printing it and measuring the squares shows what each band, overprint and
//! half really looks like, to give back as `--band1`.., `--orange`.. and
//! `--half12`..

use crate::palette::{Dot, Palette};
use crate::setup::PrinterSetup;
use crate::stripe::{StripeSink, StripeWriter};
use anyhow::Result;
use std::iter;

/// Squares per row: an 8 inch line holds eight one-inch squares at any pitch.
const PER_ROW: usize = 8;

/// The squares `palette` can print, in chart order: paper, black, bands 1 to
/// 3, the orange, green and purple overprints, then the three halves (which a
/// palette without halves skips).
fn patches(palette: &Palette) -> Vec<Option<Dot>> {
    iter::once(None).chain(Dot::ALL.map(Some)).filter(|&dot| palette.has(dot)).collect()
}

/// Sends the chart to `sink`, then finishes it. Each patch is an inch wide
/// at `setup`'s pitch and an inch tall, laid out left to right in rows of
/// eight with a gap of one stripe between rows.
pub fn print(sink: &mut dyn StripeSink, setup: PrinterSetup, palette: &Palette) -> Result<()> {
    let patch_width = setup.pitch.dpi() as usize;
    let inch_rows = setup.vertical.dpi() as usize;
    let mut stripes = StripeWriter::new(sink, patch_width * PER_ROW, setup.stripe_rows());

    for (i, row) in patches(palette).chunks(PER_ROW).enumerate() {
        if i > 0 {
            for _ in 0..setup.stripe_rows() {
                stripes.push_row(|dots| dots.fill(None))?;
            }
        }
        for _ in 0..inch_rows {
            stripes.push_row(|dots| {
                dots.fill(None);
                for (patch, cells) in row.iter().zip(dots.chunks_mut(patch_width)) {
                    cells.fill(*patch);
                }
            })?;
        }
    }
    stripes.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::{PaletteMode, PaletteSettings};
    use crate::setup::{Pitch, Vertical};
    use crate::stripe::Stripe;

    fn palette(halves: bool) -> Palette {
        Palette::new(PaletteMode::Kcmy, &PaletteSettings { halves, ..Default::default() }, 1.0)
    }

    /// Records each stripe's width and row count, and the dot at the middle of
    /// every patch position in the first row of each patch row.
    #[derive(Default)]
    struct Collect {
        stripes: Vec<(usize, usize)>,
        /// Dots down the middle of each square of each patch row (a blank row gives all `None`).
        patch_rows: Vec<Vec<Option<Dot>>>,
        finished: bool,
    }

    impl StripeSink for Collect {
        fn stripe(&mut self, stripe: &Stripe) -> Result<()> {
            self.stripes.push((stripe.width(), stripe.rows().len()));
            assert!(stripe.rows().iter().all(|row| row == &stripe.rows()[0]), "rows differ within a stripe");
            let square = stripe.width() / PER_ROW;
            let dots: Vec<Option<Dot>> = (0..PER_ROW).map(|i| stripe.rows()[0][i * square + square / 2]).collect();
            if self.patch_rows.last() != Some(&dots) {
                self.patch_rows.push(dots);
            }
            Ok(())
        }
        fn finish(&mut self) -> Result<()> {
            self.finished = true;
            Ok(())
        }
    }

    /// The first eight squares: paper, black, bands 1 to 3 and the overprints.
    const FIRST_ROW: [Option<Dot>; 8] = [
        None,
        Some(Dot::Black),
        Some(Dot::Band1),
        Some(Dot::Band2),
        Some(Dot::Band3),
        Some(Dot::Orange),
        Some(Dot::Green),
        Some(Dot::Purple),
    ];

    /// One inch square patches in the documented order, filling the line, at
    /// every pitch and vertical density.
    #[test]
    fn patches_are_inch_squares_in_order() {
        for pitch in Pitch::ALL {
            for vertical in [Vertical::Standard, Vertical::Interlaced] {
                let mut sink = Collect::default();
                print(&mut sink, PrinterSetup { pitch, vertical, pass_rows: None }, &palette(false)).unwrap();

                assert_eq!(sink.stripes.len(), 9, "{pitch}: an inch is 9 stripes");
                assert!(sink
                    .stripes
                    .iter()
                    .all(|&(w, rows)| w == pitch.dpi() as usize * 8 && rows == vertical.stripe_rows()));
                assert_eq!(sink.stripes[0].0, pitch.max_dots(), "{pitch}: fills the line");
                assert_eq!(sink.patch_rows, vec![FIRST_ROW.to_vec()], "{pitch}");
                assert!(sink.finished);
            }
        }
    }

    /// Halves add three more squares, which spill onto a second row after a
    /// stripe of blank paper.
    #[test]
    fn halves_are_charted_only_when_enabled() {
        assert_eq!(patches(&palette(false)).len(), 8);
        assert_eq!(patches(&palette(true)).len(), 11);

        let mut sink = Collect::default();
        let setup = PrinterSetup { pitch: Pitch::DEFAULT, vertical: Vertical::DEFAULT, pass_rows: None };
        print(&mut sink, setup, &palette(true)).unwrap();
        assert_eq!(sink.stripes.len(), 9 + 1 + 9);
        assert_eq!(
            sink.patch_rows,
            vec![
                FIRST_ROW.to_vec(),
                vec![None; 8],
                vec![Some(Dot::Half12), Some(Dot::Half13), Some(Dot::Half23), None, None, None, None, None],
            ]
        );
    }
}
