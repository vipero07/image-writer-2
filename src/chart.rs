//! A calibration chart: one solid one-inch square for every colour a ribbon
//! can print, struck with the raw `ESC K` codes instead of being dithered.
//! Printing it and measuring the squares shows what each band and each
//! overprint really looks like, to give back as `--band1`.. and `--orange`..

use crate::palette::{Band, COLOURS};
use crate::pitch::{Pitch, VERTICAL_DPI};
use crate::stripe::{Stripe, StripeSink};
use anyhow::Result;

/// The squares, left to right: paper, black, bands 1 to 3, then the orange,
/// green and purple overprints.
pub const PATCHES: [Band; COLOURS] = [None, Some(0), Some(1), Some(2), Some(3), Some(4), Some(5), Some(6)];

/// Sends the chart to `sink`, then finishes it. Each patch is an inch wide
/// at `pitch` and an inch tall, so the chart fills an 8 inch line.
pub fn print(sink: &mut dyn StripeSink, pitch: Pitch) -> Result<()> {
    let patch_width = pitch.dpi() as usize;
    let mut stripe = Stripe::new(patch_width * PATCHES.len());
    for _ in 0..VERTICAL_DPI as usize / Stripe::HEIGHT {
        stripe.clear();
        while !stripe.is_full() {
            for (patch, dots) in PATCHES.iter().zip(stripe.push_row().chunks_mut(patch_width)) {
                dots.fill(*patch);
            }
        }
        sink.stripe(&stripe)?;
    }
    sink.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Collect {
        /// (width, rows) of each stripe, and the code at the middle of every patch in its first row.
        stripes: Vec<(usize, usize)>,
        first_row_codes: Vec<Band>,
        finished: bool,
    }

    impl StripeSink for Collect {
        fn stripe(&mut self, stripe: &Stripe) -> Result<()> {
            self.stripes.push((stripe.width(), stripe.rows().len()));
            if self.first_row_codes.is_empty() {
                let patch = stripe.width() / PATCHES.len();
                self.first_row_codes = (0..PATCHES.len()).map(|i| stripe.rows()[0][i * patch + patch / 2]).collect();
            }
            assert!(stripe.rows().iter().all(|row| row == &stripe.rows()[0]), "rows differ within a stripe");
            Ok(())
        }
        fn finish(&mut self) -> Result<()> {
            self.finished = true;
            Ok(())
        }
    }

    /// One inch square patches in the order the README lists, filling the
    /// line, at every pitch.
    #[test]
    fn patches_are_inch_squares_in_order() {
        for pitch in Pitch::ALL {
            let mut sink = Collect::default();
            print(&mut sink, pitch).unwrap();

            assert_eq!(sink.stripes.len(), 9, "{pitch}: 72 rows are 9 stripes");
            assert!(sink.stripes.iter().all(|&(w, rows)| w == pitch.dpi() as usize * 8 && rows == 8));
            assert_eq!(sink.stripes[0].0, pitch.max_dots(), "{pitch}: fills the line");
            assert_eq!(sink.first_row_codes, PATCHES, "{pitch}");
            assert!(sink.finished);
        }
    }
}
