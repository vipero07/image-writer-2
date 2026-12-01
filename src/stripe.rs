//! The unit the print head works in: a stripe of dithered rows, the writer
//! that cuts a row stream into stripes, and the sinks that consume stripes
//! (ImageWriter printer bytes, PNG preview).

use crate::palette::{Dot, Palette, PASS_ORDER, POSITIONS};
use crate::setup::{PrinterSetup, Vertical, PINS};
use anyhow::{bail, Context, Result};
use std::io::Write;
use std::path::PathBuf;

/// Up to a stripe's worth of dithered rows (`Vertical::stripe_rows`), one dot
/// (or paper) each. Rows are pushed in order; the last stripe of an image may
/// hold fewer.
pub struct Stripe {
    rows: Vec<Vec<Option<Dot>>>,
    len: usize,
}

impl Stripe {
    /// Widest stripe the 4-digit `ESC G` column count can describe.
    pub const MAX_WIDTH: usize = 9999;

    fn new(width: usize, height: usize) -> Self {
        Self { rows: vec![vec![None; width]; height], len: 0 }
    }

    pub fn width(&self) -> usize {
        self.rows[0].len()
    }

    /// Empties the stripe for reuse.
    fn clear(&mut self) {
        self.len = 0;
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn is_full(&self) -> bool {
        self.len == self.rows.len()
    }

    /// Appends a row and returns it to be filled in; its contents are
    /// whatever the stripe held before, so the caller must write every dot.
    fn push_row(&mut self) -> &mut [Option<Dot>] {
        let row = &mut self.rows[self.len];
        self.len += 1;
        row
    }

    /// The rows pushed so far, top to bottom.
    pub fn rows(&self) -> &[Vec<Option<Dot>>] {
        &self.rows[..self.len]
    }
}

/// Consumer of a dithered image, one stripe at a time.
pub trait StripeSink {
    fn stripe(&mut self, stripe: &Stripe) -> Result<()>;
    /// Called once after the last stripe.
    fn finish(&mut self) -> Result<()>;
}

/// Cuts a stream of dithered rows into stripes and delivers them to a sink,
/// so a producer (the dither, the calibration chart) only pushes rows.
pub struct StripeWriter<'a> {
    stripe: Stripe,
    sink: &'a mut dyn StripeSink,
}

impl<'a> StripeWriter<'a> {
    /// A writer of `width` dots across that delivers stripes of
    /// `stripe_rows` rows (see `PrinterSetup::stripe_rows`) to `sink`.
    pub fn new(sink: &'a mut dyn StripeSink, width: usize, stripe_rows: usize) -> Self {
        Self { stripe: Stripe::new(width, stripe_rows), sink }
    }

    /// Appends a row, which `fill` writes in full (the slice holds whatever
    /// the previous row left), and delivers the stripe once it is full.
    pub fn push_row(&mut self, fill: impl FnOnce(&mut [Option<Dot>])) -> Result<()> {
        fill(self.stripe.push_row());
        if self.stripe.is_full() {
            self.sink.stripe(&self.stripe)?;
            self.stripe.clear();
        }
        Ok(())
    }

    /// Delivers the short last stripe, if there is one, then finishes the sink.
    pub fn finish(self) -> Result<()> {
        if !self.stripe.is_empty() {
            self.sink.stripe(&self.stripe)?;
        }
        self.sink.finish()
    }
}

/// Line feed that moves the paper one stripe, in 1/144 inch: `PINS` dots at 1/72.
const STRIPE_FEED: u32 = PINS as u32 * 2;

/// Line feed between the two passes of an interlaced stripe, in 1/144 inch.
const INTERLACE_SHIFT: u32 = 1;

/// Packed columns per `ESC K` position, for one pass of the head over a stripe.
type Planes = [Option<Vec<u8>>; POSITIONS];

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
///
/// Interlaced, a stripe is 16 rows and the head strikes it twice: the even
/// rows (one per pin), then after `ESC T 01` and `LF` (1/144 inch) the odd
/// rows, then `ESC T 15`, `LF` and `ESC T 16` finish the stripe's feed and
/// restore the line feed, so every stripe boundary is where it would be
/// without interlacing and retracts work the same.
pub struct Printer<W: Write> {
    out: W,
    setup: PrinterSetup,
    /// Stripes per run; `None` for the whole image.
    run_stripes: Option<usize>,
    started: bool,
    /// For each stripe of the current run, the planes of each pass of the head
    /// (one, or two when interlaced).
    pending: Vec<Vec<Planes>>,
}

impl<W: Write> Printer<W> {
    pub fn new(out: W, setup: PrinterSetup) -> Self {
        Self { out, setup, run_stripes: setup.run_stripes(), started: false, pending: Vec::new() }
    }

    /// Moves the paper on after pass `pass` of the head over a stripe.
    fn feed(&mut self, pass: usize) -> Result<()> {
        match (self.setup.vertical, pass) {
            (Vertical::Standard, _) => self.out.write_all(b"\n")?,
            (Vertical::Interlaced, 0) => write!(self.out, "\x1BT{INTERLACE_SHIFT:02}\n")?,
            (Vertical::Interlaced, _) => {
                write!(self.out, "\x1BT{:02}\n\x1BT{STRIPE_FEED:02}", STRIPE_FEED - INTERLACE_SHIFT)?
            }
        }
        Ok(())
    }

    /// Prints the pending stripes, one pass per band that has ink.
    fn print_run(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        if !self.started {
            self.out.write_all(&[0x1B, b'Z', 0x80, 0x00])?;
            self.out.write_all(&[0x1B, self.setup.pitch.command()])?;
            write!(self.out, "\x1BT{STRIPE_FEED:02}")?;
            self.out.write_all(b"\x1Bf")?;
            self.started = true;
        }

        let stripes = self.pending.len();
        let bands: Vec<u8> = PASS_ORDER
            .into_iter()
            .filter(|&band| {
                self.pending.iter().flatten().any(|planes| planes[band as usize].is_some())
            })
            .collect();

        for (i, &band) in bands.iter().enumerate() {
            self.out.write_all(&[0x1B, b'K', b'0' + band])?;
            for s in 0..stripes {
                for pass in 0..self.pending[s].len() {
                    if let Some(column) = &self.pending[s][pass][band as usize] {
                        write!(self.out, "\x1BG{:04}", column.len())?;
                        self.out.write_all(column)?;
                    }
                    self.out.write_all(b"\r")?;
                    self.feed(pass)?;
                }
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
    /// Row `r` of the stripe is struck by pin `r / rows_per_pin` on pass
    /// `r % rows_per_pin`.
    fn stripe(&mut self, stripe: &Stripe) -> Result<()> {
        let width = stripe.width();
        let passes = self.setup.vertical.rows_per_pin();
        let mut planes: Vec<Planes> = (0..passes).map(|_| std::array::from_fn(|_| None)).collect();
        for (row_index, row) in stripe.rows().iter().enumerate() {
            let pass = &mut planes[row_index % passes];
            let bit = 1u8 << (row_index / passes);
            for (x, &dot) in row.iter().enumerate() {
                if let Some(dot) = dot {
                    for &position in dot.positions() {
                        pass[position as usize].get_or_insert_with(|| vec![0; width])[x] |= bit;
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
            for &dot in row {
                self.pixels.extend_from_slice(&self.palette.display_rgb(dot));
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
    use crate::setup::Pitch;

    const WIDTH: usize = 3;
    const SETUP: &[u8] = b"\x1BZ\x80\x00\x1Bn\x1BT16\x1Bf";

    /// Cuts rows into stripes, as the dither does.
    fn stripes_with(vertical: Vertical, rows: &[Vec<Option<Dot>>]) -> Vec<Stripe> {
        rows.chunks(vertical.stripe_rows())
            .map(|chunk| {
                let mut stripe = Stripe::new(rows[0].len(), vertical.stripe_rows());
                for row in chunk {
                    stripe.push_row().copy_from_slice(row);
                }
                stripe
            })
            .collect()
    }

    fn stripes_from(rows: &[Vec<Option<Dot>>]) -> Vec<Stripe> {
        stripes_with(Vertical::Standard, rows)
    }

    fn setup(pass_rows: Option<usize>) -> PrinterSetup {
        PrinterSetup { pitch: Pitch::DEFAULT, vertical: Vertical::Standard, pass_rows }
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
        let stripes = stripes_from(&[vec![Some(Dot::Black), None], vec![Some(Dot::Band1), Some(Dot::Black)]]);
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
    /// which bands were selected, and where the paper ends up. Paper moves
    /// are in 1/144 inch, as `ESC T` counts them.
    #[derive(Debug)]
    struct Decoded {
        /// Band selected by each `ESC K`, in order.
        shifts: Vec<u8>,
        /// (band, paper position the head is at, column bytes) for each `ESC G`.
        strikes: Vec<(u8, i32, Vec<u8>)>,
        /// Net paper position.
        paper: i32,
    }

    fn decode(bytes: &[u8]) -> Decoded {
        let (mut i, mut band, mut paper, mut dir, mut line_feed) = (0, None, 0i32, 1i32, 0i32);
        let mut out = Decoded { shifts: vec![], strikes: vec![], paper: 0 };
        while i < bytes.len() {
            match bytes[i] {
                0x1B => match bytes[i + 1] {
                    b'Z' => i += 4,
                    b'T' => {
                        line_feed = std::str::from_utf8(&bytes[i + 2..i + 4]).unwrap().parse().unwrap();
                        i += 4;
                    }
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
                    paper += dir * line_feed;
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
    fn sample_rows() -> Vec<Vec<Option<Dot>>> {
        (0..21usize)
            .map(|r| {
                (0..WIDTH)
                    .map(|x| match r / PINS {
                        0 if r == 5 && x == 2 => Some(Dot::Orange),
                        2 if r == 18 && x == 2 => Some(Dot::Purple),
                        0 if (x + r) % 3 == 0 => Some(Dot::Band1),
                        0 if r % 2 == 0 && x == 1 => Some(Dot::Black),
                        2 if x == 0 => Some(Dot::Band3),
                        2 if r % 2 == 1 => Some(Dot::Band1),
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
                    if row[x].is_some_and(|dot| dot.positions().contains(&band)) { byte | (1 << r) } else { byte }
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
                    expected.push((band, s as i32 * STRIPE_FEED as i32, column));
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
            assert_eq!(decoded.paper, 3 * STRIPE_FEED as i32, "pass_rows {pass_rows:?}");
            assert_eq!(decoded.shifts, shifts, "pass_rows {pass_rows:?}");
        }
    }

    /// A half (codes 7 to 9) is struck once at its parked `ESC K 4`..`6`
    /// position, not in the passes of its two bands, and struck after the
    /// yellow pass and before black.
    #[test]
    fn halves_are_struck_at_their_own_ribbon_position() {
        let stripes = stripes_from(&[vec![Some(Dot::Band1), Some(Dot::Half12), Some(Dot::Half23), Some(Dot::Black)]]);
        let decoded = decode(&print(&stripes, None));
        assert_eq!(decoded.shifts, vec![1, 4, 6, 0]);
        let columns: Vec<(u8, Vec<u8>)> = decoded.strikes.iter().map(|(band, _, col)| (*band, col.clone())).collect();
        assert_eq!(columns, vec![(1, vec![1, 0, 0, 0]), (4, vec![0, 1, 0, 0]), (6, vec![0, 0, 1, 0]), (0, vec![0, 0, 0, 1])]);
    }

    #[test]
    fn pitch_command_follows_the_setup() {
        let stripes = stripes_from(&sample_rows());
        let setup = PrinterSetup { pitch: Pitch::from_dpi(144).unwrap(), ..setup(None) };
        let bytes = print_with(&stripes, setup);
        assert!(bytes.starts_with(b"\x1BZ\x80\x00\x1Bp\x1BT16\x1Bf"));
    }

    fn interlaced(pass_rows: Option<usize>) -> PrinterSetup {
        PrinterSetup { vertical: Vertical::Interlaced, ..setup(pass_rows) }
    }

    /// Pins the interlaced byte layout (not checked against a real printer):
    /// a 16 row stripe is struck as its even rows, then its odd rows 1/144
    /// inch lower, and the line feed is back to a stripe afterwards.
    #[test]
    fn interlaced_stripe_is_struck_as_even_rows_then_odd_rows() {
        // Column 0 has dots on rows 0, 1, 14 and 15; column 1 only on row 2.
        let rows: Vec<Vec<Option<Dot>>> = (0..16)
            .map(|r| vec![matches!(r, 0 | 1 | 14 | 15).then_some(Dot::Black), (r == 2).then_some(Dot::Black)])
            .collect();
        let stripes = stripes_with(Vertical::Interlaced, &rows);
        let expected =
            [SETUP, b"\x1BK0\x1BG0002\x81\x02\r\x1BT01\n\x1BG0002\x81\x00\r\x1BT15\n\x1BT16"].concat();
        assert_eq!(print_with(&stripes, interlaced(None)), expected);
    }

    /// Odd rows are struck 1/144 inch below the even ones, every stripe still
    /// starts 1/9 inch after the last, and retracting still returns to the top
    /// of the run, also across a short last stripe.
    #[test]
    fn interlaced_passes_land_between_the_pins_and_retract_cleanly() {
        // Stripe 0: yellow on row 0, black on row 1. Stripe 1 (short): yellow on row 1.
        let rows: Vec<Vec<Option<Dot>>> = (0..18)
            .map(|r| vec![match r {
                0 | 17 => Some(Dot::Band1),
                1 => Some(Dot::Black),
                _ => None,
            }])
            .collect();
        let stripes = stripes_with(Vertical::Interlaced, &rows);
        assert_eq!(stripes.len(), 2);

        let decoded = decode(&print_with(&stripes, interlaced(None)));
        let mut strikes = decoded.strikes.clone();
        strikes.sort();
        // Paper positions in 1/144 inch: row 1 is one step below row 0; stripe 1 starts at 16.
        assert_eq!(strikes, vec![(0, 1, vec![1]), (1, 0, vec![1]), (1, 17, vec![1])]);
        assert_eq!(decoded.shifts, vec![1, 0]);
        assert_eq!(decoded.paper, 2 * STRIPE_FEED as i32);
    }

    /// A pass of 32 rows is one 16 row stripe when interlaced: rows per pass
    /// are counted in dithered rows, not pins.
    #[test]
    fn interlaced_pass_rows_count_dithered_rows() {
        let rows = vec![vec![Some(Dot::Band1)]; 48];
        let decoded = decode(&print_with(&stripes_with(Vertical::Interlaced, &rows), interlaced(Some(32))));
        // Runs of two stripes, then one; each run is one yellow pass.
        assert_eq!(decoded.shifts, vec![1, 1]);
        assert_eq!(decoded.paper, 3 * STRIPE_FEED as i32);
    }

    /// Records the row count of each stripe delivered and whether the sink was finished.
    #[derive(Default)]
    struct Count {
        stripes: Vec<usize>,
        finished: bool,
    }

    impl StripeSink for Count {
        fn stripe(&mut self, stripe: &Stripe) -> Result<()> {
            assert!(!self.finished, "stripe after finish");
            self.stripes.push(stripe.rows().len());
            Ok(())
        }
        fn finish(&mut self) -> Result<()> {
            self.finished = true;
            Ok(())
        }
    }

    /// Full stripes go out as they fill, the short last one on `finish`,
    /// which then finishes the sink; an exact multiple has no short stripe.
    #[test]
    fn writer_delivers_full_stripes_then_the_short_last_one() {
        for (rows, expected) in [(0, vec![]), (7, vec![7]), (16, vec![8, 8]), (19, vec![8, 8, 3])] {
            let mut sink = Count::default();
            let mut writer = StripeWriter::new(&mut sink, 4, 8);
            for _ in 0..rows {
                writer.push_row(|dots| dots.fill(None)).unwrap();
            }
            writer.finish().unwrap();
            assert_eq!(sink.stripes, expected, "{rows} rows");
            assert!(sink.finished);
        }
    }
}
