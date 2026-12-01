//! The unit the print head works in: a stripe of dithered rows, plus the
//! sinks that consume stripes (ImageWriter printer bytes, PNG preview).

use crate::palette::{bands_of, Band, Palette, PASS_ORDER, POSITIONS};
use crate::pitch::{Pitch, VERTICAL_DPI};
use anyhow::{bail, Context, Result};
use std::io::Write;
use std::path::PathBuf;

/// Up to `HEIGHT` dithered rows, one band (or paper) per dot. Rows are
/// pushed in order; the last stripe of an image may hold fewer than `HEIGHT`.
pub struct Stripe {
    rows: [Vec<Band>; Stripe::HEIGHT],
    len: usize,
}

impl Stripe {
    /// Dots the print head strikes at once in graphics mode.
    pub const HEIGHT: usize = 8;
    /// Widest stripe the 4-digit `ESC G` column count can describe.
    pub const MAX_WIDTH: usize = 9999;

    pub fn new(width: usize) -> Self {
        Self { rows: std::array::from_fn(|_| vec![None; width]), len: 0 }
    }

    pub fn width(&self) -> usize {
        self.rows[0].len()
    }

    /// Empties the stripe for reuse.
    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn is_full(&self) -> bool {
        self.len == Self::HEIGHT
    }

    /// Appends a row and returns it to be filled in; its contents are
    /// whatever the stripe held before, so the caller must write every dot.
    pub fn push_row(&mut self) -> &mut [Band] {
        let row = &mut self.rows[self.len];
        self.len += 1;
        row
    }

    /// The rows pushed so far, top to bottom.
    pub fn rows(&self) -> &[Vec<Band>] {
        &self.rows[..self.len]
    }
}

/// Consumer of a dithered image, one stripe at a time.
pub trait StripeSink {
    fn stripe(&mut self, stripe: &Stripe) -> Result<()>;
    /// Called once after the last stripe.
    fn finish(&mut self) -> Result<()>;
}

/// How the printer is driven.
#[derive(Clone, Copy, Debug)]
pub struct PrinterSetup {
    /// Horizontal dot density, selected with a character-pitch command.
    pub pitch: Pitch,
    /// Rows struck in one band before the paper is retracted for the next;
    /// rounded down to whole stripes, at least one. `None` for the whole image.
    pub pass_rows: Option<usize>,
}

/// Writes ImageWriter II graphics commands to `out`, one `ESC K` position at
/// a time.
///
/// Shifting the ribbon is slow and wears the mechanism, so the ribbon is not
/// changed for every stripe. Instead one position (a band, or with halves one
/// of `ESC K 4`..`6` between two bands) strikes a whole run of stripes (a
/// pass), the paper is retracted with reverse line feeds, and the next
/// position strikes the same rows. An overprint dot is struck in the passes of
/// both its bands. A run is the whole image unless `pass_rows` limits it,
/// which a SheetFeeder needs: it retracts at most 1/2 inch.
///
/// Before the first run: `ESC Z` opens the switch that adds a line feed after
/// each carriage return, `ESC n`/`N`/`E`/... selects the pitch, `ESC T 16`
/// sets the line feed to one stripe (8 dots at 1/72 inch, in 144ths) and
/// `ESC f` selects forward feeding. Per pass, `ESC K n` selects the band; per
/// stripe, `ESC G nnnn` and one byte per column (one bit per row, top row in
/// the least significant bit), then `CR` and `LF`. Between passes `ESC r`,
/// one `LF` per stripe, and `ESC f` retract the paper. The last pass leaves
/// the paper at the end of the run.
pub struct Printer<W: Write> {
    out: W,
    pitch: Pitch,
    /// Stripes per run; `None` for the whole image.
    run_stripes: Option<usize>,
    started: bool,
    /// Packed columns per `ESC K` position for each stripe of the current run.
    pending: Vec<[Option<Vec<u8>>; POSITIONS]>,
}

impl<W: Write> Printer<W> {
    pub fn new(out: W, setup: PrinterSetup) -> Self {
        Self {
            out,
            pitch: setup.pitch,
            run_stripes: setup.pass_rows.map(|rows| (rows / Stripe::HEIGHT).max(1)),
            started: false,
            pending: Vec::new(),
        }
    }

    /// Prints the pending stripes, one pass per band that has ink.
    fn print_run(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        if !self.started {
            self.out.write_all(&[0x1B, b'Z', 0x80, 0x00])?;
            self.out.write_all(&[0x1B, self.pitch.command()])?;
            write!(self.out, "\x1BT{:02}", Stripe::HEIGHT as u32 * 144 / VERTICAL_DPI)?;
            self.out.write_all(b"\x1Bf")?;
            self.started = true;
        }

        let stripes = self.pending.len();
        let bands: Vec<u8> = PASS_ORDER
            .into_iter()
            .filter(|&band| self.pending.iter().any(|planes| planes[band as usize].is_some()))
            .collect();

        for (i, &band) in bands.iter().enumerate() {
            self.out.write_all(&[0x1B, b'K', b'0' + band])?;
            for planes in &self.pending {
                if let Some(column) = &planes[band as usize] {
                    write!(self.out, "\x1BG{:04}", column.len())?;
                    self.out.write_all(column)?;
                }
                self.out.write_all(b"\r\n")?;
            }
            if i + 1 < bands.len() {
                self.out.write_all(b"\x1Br")?;
                self.out.write_all("\n".repeat(stripes).as_bytes())?;
                self.out.write_all(b"\x1Bf")?;
            }
        }
        if bands.is_empty() {
            // Nothing to strike; just move the paper past the blank run.
            self.out.write_all("\n".repeat(stripes).as_bytes())?;
        }

        self.pending.clear();
        Ok(())
    }
}

impl<W: Write> StripeSink for Printer<W> {
    fn stripe(&mut self, stripe: &Stripe) -> Result<()> {
        let width = stripe.width();
        let mut planes: [Option<Vec<u8>>; POSITIONS] = std::array::from_fn(|_| None);
        for (row_index, row) in stripe.rows().iter().enumerate() {
            let bit = 1u8 << row_index;
            for (x, &dot) in row.iter().enumerate() {
                if let Some(code) = dot {
                    for &band in bands_of(code) {
                        planes[band as usize].get_or_insert_with(|| vec![0; width])[x] |= bit;
                    }
                }
            }
        }
        self.pending.push(planes);

        if Some(self.pending.len()) == self.run_stripes {
            self.print_run()?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        self.print_run()?;
        self.out.flush()?;
        Ok(())
    }
}

/// Renders stripes to a PNG, one pixel per dot in its palette colour.
pub struct Preview {
    path: PathBuf,
    palette: Palette,
    width: usize,
    pixels: Vec<u8>,
}

impl Preview {
    pub fn new(path: PathBuf, palette: Palette) -> Self {
        Self { path, palette, width: 0, pixels: Vec::new() }
    }
}

impl StripeSink for Preview {
    fn stripe(&mut self, stripe: &Stripe) -> Result<()> {
        self.width = stripe.width();
        for row in stripe.rows() {
            for &band in row {
                self.pixels.extend_from_slice(&self.palette.display_rgb(band));
            }
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if self.width == 0 {
            bail!("input image is empty");
        }
        let height = self.pixels.len() / (self.width * 3);
        image::RgbImage::from_raw(self.width as u32, height as u32, std::mem::take(&mut self.pixels))
            .context("preview buffer size mismatch")?
            .save_with_format(&self.path, image::ImageFormat::Png)
            .with_context(|| format!("failed to write preview {}", self.path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: usize = 3;
    const SETUP: &[u8] = b"\x1BZ\x80\x00\x1Bn\x1BT16\x1Bf";

    /// Cuts rows into stripes, as the dither does.
    fn stripes_from(rows: &[Vec<Band>]) -> Vec<Stripe> {
        rows.chunks(Stripe::HEIGHT)
            .map(|chunk| {
                let mut stripe = Stripe::new(rows[0].len());
                for row in chunk {
                    stripe.push_row().copy_from_slice(row);
                }
                stripe
            })
            .collect()
    }

    fn setup(pass_rows: Option<usize>) -> PrinterSetup {
        PrinterSetup { pitch: Pitch::DEFAULT, pass_rows }
    }

    fn print_with(stripes: &[Stripe], setup: PrinterSetup) -> Vec<u8> {
        let mut printer = Printer::new(Vec::new(), setup);
        for stripe in stripes {
            printer.stripe(stripe).unwrap();
        }
        printer.finish().unwrap();
        printer.out
    }

    fn print(stripes: &[Stripe], pass_rows: Option<usize>) -> Vec<u8> {
        print_with(stripes, setup(pass_rows))
    }

    /// Pins the byte layout the program emits today (not checked against a
    /// real printer): one pass per band, yellow before black, the page
    /// retracted between passes, top row in the low bit.
    #[test]
    fn stripe_is_emitted_as_one_pass_per_band() {
        let stripes = stripes_from(&[vec![Some(0), None], vec![Some(1), Some(0)]]);
        let expected = [
            SETUP,
            b"\x1BK1\x1BG0002\x02\x00\r\n",
            b"\x1Br\n\x1Bf",
            b"\x1BK0\x1BG0002\x01\x02\r\n",
        ]
        .concat();
        assert_eq!(print(&stripes, None), expected);
    }

    #[test]
    fn blank_image_only_advances_the_paper() {
        let stripes = stripes_from(&vec![vec![None, None]; 3]);
        assert_eq!(print(&stripes, None), [SETUP, b"\n"].concat());
    }

    /// What a printer would do with the stream: where each strike lands,
    /// which bands were selected, and where the paper ends up.
    #[derive(Debug)]
    struct Decoded {
        /// Band selected by each `ESC K`, in order.
        shifts: Vec<u8>,
        /// (band, stripe the head is on, column bytes) for each `ESC G`.
        strikes: Vec<(u8, i32, Vec<u8>)>,
        /// Net paper position in stripes.
        paper: i32,
    }

    fn decode(bytes: &[u8]) -> Decoded {
        let (mut i, mut band, mut paper, mut dir) = (0, None, 0i32, 1i32);
        let mut out = Decoded { shifts: vec![], strikes: vec![], paper: 0 };
        while i < bytes.len() {
            match bytes[i] {
                0x1B => match bytes[i + 1] {
                    b'Z' | b'T' => i += 4,
                    b'n' | b'N' | b'E' | b'e' | b'q' | b'Q' | b'p' | b'P' => i += 2,
                    b'f' => {
                        dir = 1;
                        i += 2;
                    }
                    b'r' => {
                        dir = -1;
                        i += 2;
                    }
                    b'K' => {
                        band = Some(bytes[i + 2] - b'0');
                        out.shifts.push(band.unwrap());
                        i += 3;
                    }
                    b'G' => {
                        let n: usize = std::str::from_utf8(&bytes[i + 2..i + 6]).unwrap().parse().unwrap();
                        out.strikes.push((band.expect("band selected"), paper, bytes[i + 6..i + 6 + n].to_vec()));
                        i += 6 + n;
                    }
                    other => panic!("unexpected ESC {other:#x}"),
                },
                b'\r' => i += 1,
                b'\n' => {
                    paper += dir;
                    i += 1;
                }
                other => panic!("unexpected byte {other:#x} at {i}"),
            }
        }
        out.paper = paper;
        out
    }

    /// 21 rows: bands 1 and 0 and an orange overprint (bands 1 and 2), then a
    /// blank stripe, then bands 3 and 1 and a purple overprint (bands 2 and 3)
    /// in a short last stripe.
    fn sample_rows() -> Vec<Vec<Band>> {
        (0..21usize)
            .map(|r| {
                (0..WIDTH)
                    .map(|x| match r / Stripe::HEIGHT {
                        0 if r == 5 && x == 2 => Some(4),
                        2 if r == 18 && x == 2 => Some(6),
                        0 if (x + r) % 3 == 0 => Some(1),
                        0 if r % 2 == 0 && x == 1 => Some(0),
                        2 if x == 0 => Some(3),
                        2 if r % 2 == 1 => Some(1),
                        _ => None,
                    })
                    .collect()
            })
            .collect()
    }

    /// Packs one band of one stripe the long way, to compare with the printer.
    fn expected_column(stripe: &Stripe, band: u8) -> Option<Vec<u8>> {
        let column: Vec<u8> = (0..stripe.width())
            .map(|x| {
                stripe.rows().iter().enumerate().fold(0u8, |byte, (r, row)| {
                    if row[x].is_some_and(|code| bands_of(code).contains(&band)) { byte | (1 << r) } else { byte }
                })
            })
            .collect();
        column.iter().any(|&b| b != 0).then_some(column)
    }

    /// Every dot lands on the right stripe whatever the pass length, the
    /// paper ends one line feed per stripe forward, and the ribbon changes
    /// once per band per run, not once per stripe.
    #[test]
    fn passes_strike_every_stripe_and_shift_the_ribbon_rarely() {
        let stripes = stripes_from(&sample_rows());
        assert_eq!(stripes.len(), 3);

        let mut expected = Vec::new();
        for (s, stripe) in stripes.iter().enumerate() {
            for band in 0..POSITIONS as u8 {
                if let Some(column) = expected_column(stripe, band) {
                    expected.push((band, s as i32, column));
                }
            }
        }
        expected.sort();

        // (rows per pass, expected ribbon shifts in order)
        let cases: [(Option<usize>, Vec<u8>); 3] = [
            (None, vec![1, 2, 3, 0]),                // one run
            (Some(16), vec![1, 2, 0, 1, 2, 3]),      // runs of 2 stripes, then 1
            (Some(1), vec![1, 2, 0, 1, 2, 3]),       // one stripe per run (rounded up from 1 row)
        ];
        for (pass_rows, shifts) in cases {
            let decoded = decode(&print(&stripes, pass_rows));
            let mut strikes = decoded.strikes.clone();
            strikes.sort();
            assert_eq!(strikes, expected, "pass_rows {pass_rows:?}");
            assert_eq!(decoded.paper, 3, "pass_rows {pass_rows:?}");
            assert_eq!(decoded.shifts, shifts, "pass_rows {pass_rows:?}");
        }
    }

    /// A half (codes 7 to 9) is struck once at its parked `ESC K 4`..`6`
    /// position, not in the passes of its two bands, and struck after the
    /// yellow pass and before black.
    #[test]
    fn halves_are_struck_at_their_own_ribbon_position() {
        let stripes = stripes_from(&[vec![Some(1), Some(7), Some(9), Some(0)]]);
        let decoded = decode(&print(&stripes, None));
        assert_eq!(decoded.shifts, vec![1, 4, 6, 0]);
        let columns: Vec<(u8, Vec<u8>)> = decoded.strikes.iter().map(|(band, _, col)| (*band, col.clone())).collect();
        assert_eq!(columns, vec![(1, vec![1, 0, 0, 0]), (4, vec![0, 1, 0, 0]), (6, vec![0, 0, 1, 0]), (0, vec![0, 0, 0, 1])]);
    }

    #[test]
    fn pitch_command_follows_the_setup() {
        let stripes = stripes_from(&sample_rows());
        let setup = PrinterSetup { pitch: Pitch::from_dpi(144).unwrap(), pass_rows: None };
        let bytes = print_with(&stripes, setup);
        assert!(bytes.starts_with(b"\x1BZ\x80\x00\x1Bp\x1BT16\x1Bf"));
    }
}
