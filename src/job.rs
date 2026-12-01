//! Runs one print job: opens the input (or builds the calibration chart),
//! fits it to the printer's dots, picks the stripe sink for the chosen
//! output, and sends the image into it.

use crate::chart;
use crate::dither::dither;
use crate::input;
use crate::palette::Palette;
use crate::setup::PrinterSetup;
use crate::stripe::{Preview, Printer, StripeSink};
use anyhow::{bail, Context, Result};
use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::time::Duration;

/// What to do with the dithered image.
pub enum Output {
    /// Render a PNG preview.
    Preview { path: PathBuf },
    /// Write raw printer bytes to a file.
    File { path: PathBuf, buf_size: usize },
    /// Stream printer bytes to a serial port, 8N1.
    Serial(Serial),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    None,
    XonXoff,
    Hardware,
}

pub struct Serial {
    pub port: String,
    pub baud: u32,
    pub flow: Flow,
    pub buf_size: usize,
    pub timeout_ms: u64,
}

pub struct Job {
    pub input: PathBuf,
    /// Width and height when `input` is headerless RGB.
    pub raw_dims: Option<(usize, usize)>,
    pub palette: Palette,
    /// The dot grid to print on and how long a pass over it is. Only
    /// printer outputs use the pass length.
    pub setup: PrinterSetup,
    /// Resolution of the input image, so it prints at its true size; `None`
    /// prints one pixel column per dot.
    pub dpi: Option<u32>,
    pub output: Output,
}

/// The calibration chart: one solid patch per colour the ribbon can print.
pub struct StripJob {
    /// Used for the preview's colours; the chart itself is struck with raw
    /// `ESC K` codes and isn't dithered.
    pub palette: Palette,
    pub setup: PrinterSetup,
    pub output: Output,
}

/// Runs `job` to completion. The input is opened before any output is
/// created, so a bad input path leaves no file behind.
pub fn run(job: Job) -> Result<()> {
    let stream = input::open(&job.input, job.raw_dims)?;

    // Resample to the printer's dots.
    let (dots, rows) = job.setup.print_size(stream.width(), stream.height(), job.dpi);
    let (max_dots, pitch_dpi) = (job.setup.pitch.max_dots(), job.setup.pitch.dpi());
    if dots > max_dots {
        bail!(
            "the image needs {dots} dots across, but a line holds {max_dots} at {pitch_dpi} dpi; use a higher --pitch or --dpi, or shrink the image"
        );
    }
    let mut stream = input::scaled(stream, dots, rows);

    with_sink(job.output, &job.palette, job.setup, |sink| dither(&mut *stream, &job.palette, job.setup, sink))
}

/// Prints the calibration chart to the chosen output.
pub fn run_test_strip(job: StripJob) -> Result<()> {
    with_sink(job.output, &job.palette, job.setup, |sink| chart::print(sink, job.setup, &job.palette))
}

/// Builds the stripe sink for `output` and hands it to `feed`, which sends
/// it a whole image.
fn with_sink(
    output: Output,
    palette: &Palette,
    setup: PrinterSetup,
    feed: impl FnOnce(&mut dyn StripeSink) -> Result<()>,
) -> Result<()> {
    match output {
        Output::Preview { path } => feed(&mut Preview::new(path, palette.clone())),
        Output::File { path, buf_size } => {
            let file = File::create(&path)
                .with_context(|| format!("failed to create output file {}", path.display()))?;
            feed(&mut Printer::new(BufWriter::with_capacity(buf_size, file), setup))
        }
        Output::Serial(serial) => {
            let port = open_serial(&serial)?;
            feed(&mut Printer::new(BufWriter::with_capacity(serial.buf_size, port), setup))
        }
    }
}

fn open_serial(serial: &Serial) -> Result<Box<dyn serialport::SerialPort>> {
    let flow = match serial.flow {
        Flow::None => serialport::FlowControl::None,
        Flow::XonXoff => serialport::FlowControl::Software,
        Flow::Hardware => serialport::FlowControl::Hardware,
    };
    serialport::new(serial.port.as_str(), serial.baud)
        .data_bits(serialport::DataBits::Eight)
        .parity(serialport::Parity::None)
        .stop_bits(serialport::StopBits::One)
        .flow_control(flow)
        .timeout(Duration::from_millis(serial.timeout_ms))
        .open()
        .with_context(|| format!("failed to open serial port {} at {} baud 8N1", serial.port, serial.baud))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::{PaletteMode, PaletteSettings};
    use crate::setup::{Pitch, Vertical};

    const SETUP: PrinterSetup = PrinterSetup { pitch: Pitch::DEFAULT, vertical: Vertical::Standard, pass_rows: None };

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("iw2_job_{}_{name}", std::process::id()))
    }

    fn kcmy() -> Palette {
        Palette::new(PaletteMode::Kcmy, &PaletteSettings::default(), 1.0)
    }

    /// A job over a raw RGB file at the default pitch, one pixel per dot.
    fn job(input: PathBuf, raw_dims: Option<(usize, usize)>, output: Output) -> Job {
        Job {
            input,
            raw_dims,
            palette: kcmy(),
            setup: SETUP,
            dpi: None,
            output,
        }
    }

    fn file_output(path: &PathBuf) -> Output {
        Output::File { path: path.clone(), buf_size: 16 }
    }

    fn preview_size(job: Job, preview: &PathBuf) -> (u32, u32) {
        run(job).unwrap();
        let img = image::open(preview).unwrap();
        (img.width(), img.height())
    }

    /// An image runs all the way to printer bytes: a column of black dots
    /// becomes one black pass with every bit set, then the line feed.
    #[test]
    fn raw_black_column_becomes_one_black_pass() {
        let input = temp_path("black.rgb");
        let output = temp_path("black.prn");
        std::fs::write(&input, [0u8; 8 * 3]).unwrap();

        run(job(input.clone(), Some((1, 8)), file_output(&output))).unwrap();

        assert_eq!(std::fs::read(&output).unwrap(), b"\x1BZ\x80\x00\x1Bn\x1BT16\x1Bf\x1BK0\x1BG0001\xFF\r\n");
        std::fs::remove_file(input).unwrap();
        std::fs::remove_file(output).unwrap();
    }

    #[test]
    fn preview_has_the_input_dimensions_at_square_dots() {
        let input = temp_path("size.rgb");
        let output = temp_path("size.png");
        std::fs::write(&input, [255u8; 3 * 22 * 3]).unwrap();

        let j = job(input.clone(), Some((3, 22)), Output::Preview { path: output.clone() });
        assert_eq!(preview_size(j, &output), (3, 22));
        std::fs::remove_file(input).unwrap();
        std::fs::remove_file(output).unwrap();
    }

    /// At 144 dpi across and 72 down, dots are twice as tall as wide, so
    /// the rows halve and the pitch command goes out ahead of the graphics.
    #[test]
    fn denser_pitch_halves_the_rows_and_is_selected() {
        let input = temp_path("dense.rgb");
        let output = temp_path("dense.prn");
        std::fs::write(&input, [0u8; 16 * 3]).unwrap();

        let setup = PrinterSetup { pitch: Pitch::from_dpi(144).unwrap(), ..SETUP };
        let j = Job { setup, ..job(input.clone(), Some((1, 16)), file_output(&output)) };
        run(j).unwrap();

        // 16 rows became 8: one stripe, one black pass.
        assert_eq!(std::fs::read(&output).unwrap(), b"\x1BZ\x80\x00\x1Bp\x1BT16\x1Bf\x1BK0\x1BG0001\xFF\r\n");
        std::fs::remove_file(input).unwrap();
        std::fs::remove_file(output).unwrap();
    }

    /// At 72 dpi across and 144 down, dots are half as tall as wide, so the
    /// rows double: 8 rows become one 16 row stripe, struck as two passes of
    /// the head with the paper shifted 1/144 inch between them.
    #[test]
    fn interlaced_vertical_doubles_the_rows_and_strikes_twice() {
        let input = temp_path("interlaced.rgb");
        let output = temp_path("interlaced.prn");
        std::fs::write(&input, [0u8; 8 * 3]).unwrap();

        let setup = PrinterSetup { vertical: Vertical::Interlaced, ..SETUP };
        let j = Job { setup, ..job(input.clone(), Some((1, 8)), file_output(&output)) };
        run(j).unwrap();

        assert_eq!(
            std::fs::read(&output).unwrap(),
            b"\x1BZ\x80\x00\x1Bn\x1BT16\x1Bf\x1BK0\x1BG0001\xFF\r\x1BT01\n\x1BG0001\xFF\r\x1BT15\n\x1BT16"
        );
        std::fs::remove_file(input).unwrap();
        std::fs::remove_file(output).unwrap();
    }

    /// A 300 dpi image prints at its true size: 100 px is a third of an
    /// inch, 24 dots at 72 dpi.
    #[test]
    fn image_dpi_sets_the_printed_size() {
        let input = temp_path("dpi.rgb");
        let output = temp_path("dpi.png");
        std::fs::write(&input, vec![255u8; 100 * 100 * 3]).unwrap();

        let j = Job { dpi: Some(300), ..job(input.clone(), Some((100, 100)), Output::Preview { path: output.clone() }) };
        assert_eq!(preview_size(j, &output), (24, 24));
        std::fs::remove_file(input).unwrap();
        std::fs::remove_file(output).unwrap();
    }

    #[test]
    fn too_wide_for_the_pitch_is_rejected_before_any_output() {
        let input = temp_path("wide.rgb");
        let output = temp_path("wide.prn");
        std::fs::write(&input, vec![0u8; 600 * 3]).unwrap();

        let err = run(job(input.clone(), Some((600, 1)), file_output(&output))).unwrap_err().to_string();
        assert!(err.contains("dots across"), "got: {err}");
        assert!(!output.exists());
        std::fs::remove_file(input).unwrap();
    }

    /// The chart is four passes, one per band, with the overprint patches
    /// struck in two of them and the page retracted between passes.
    #[test]
    fn test_strip_prints_each_band_once_and_retracts_between() {
        let output = temp_path("strip.prn");
        let strip = StripJob {
            palette: kcmy(),
            setup: SETUP,
            output: file_output(&output),
        };
        run_test_strip(strip).unwrap();

        let bytes = std::fs::read(&output).unwrap();
        // Column data in the chart is only 0x00 or 0xFF, so these markers can't occur inside it.
        let count = |needle: &[u8]| bytes.windows(needle.len()).filter(|w| *w == needle).count();
        assert_eq!(count(b"\x1BK"), 4);
        assert_eq!(count(b"\x1Br"), 3);
        // 9 stripes, each with ink in all 4 bands, 576 dots wide at 72 dpi.
        assert_eq!(count(b"\x1BG0576"), 36);
        std::fs::remove_file(output).unwrap();
    }

    /// With halves the chart gains a second row of three squares struck at
    /// `ESC K 4`..`6`: seven ribbon positions in all, and a retract between
    /// each. Row one still strikes 4 bands over 9 stripes, row two the 3
    /// parked positions over 9 stripes.
    #[test]
    fn test_strip_with_halves_adds_the_parked_positions() {
        let output = temp_path("strip_halves.prn");
        let palette = Palette::new(PaletteMode::Kcmy, &PaletteSettings { halves: true, ..Default::default() }, 1.0);
        let strip = StripJob {
            palette,
            setup: SETUP,
            output: file_output(&output),
        };
        run_test_strip(strip).unwrap();

        let bytes = std::fs::read(&output).unwrap();
        let count = |needle: &[u8]| bytes.windows(needle.len()).filter(|w| *w == needle).count();
        assert_eq!(count(b"\x1BK"), 7);
        assert_eq!(count(b"\x1Br"), 6);
        assert_eq!(count(b"\x1BG0576"), 36 + 27);
        std::fs::remove_file(output).unwrap();
    }

    #[test]
    fn bad_input_leaves_no_output_file() {
        let output = temp_path("never.prn");
        let result = run(job(temp_path("missing.png"), None, file_output(&output)));
        assert!(result.is_err());
        assert!(!output.exists());
    }
}
