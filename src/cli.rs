//! Command line: parses flags into the [`Command`] to run: print an image, or
//! print the calibration chart.

use crate::job::{Flow, Job, Output, Serial, StripJob};
use crate::palette::{Palette, PaletteMode, PaletteSettings, Rgb};
use crate::setup::{Pitch, PrinterSetup, Vertical};
use anyhow::{bail, Context, Result};
use clap::{Args as ClapArgs, Parser, ValueEnum};
use std::path::PathBuf;

/// What the program was asked to do.
pub enum Command {
    Print(Job),
    TestStrip(StripJob),
}

/// The ribbon choices as the command line spells them.
#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    Kcmy,
    /// `krgb` is the name this ribbon was first documented under.
    #[value(alias = "krgb")]
    Kbry,
}

impl From<Mode> for PaletteMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Kcmy => PaletteMode::Kcmy,
            Mode::Kbry => PaletteMode::Kbry,
        }
    }
}

/// Dither an image for an Apple ImageWriter II colour ribbon and write it to
/// a file, a serial port, or a PNG preview.
#[derive(Parser)]
#[command(name = "iw2_dither", version)]
#[command(after_help = "To measure what your ribbon prints, run `iw2_dither test-strip --help`.")]
struct Args {
    /// Input image: PNG, JPEG or BMP, or headerless 24-bit RGB with RAW_WIDTH and RAW_HEIGHT
    input: PathBuf,

    /// Ribbon loaded: kcmy (Apple's cyan, magenta, yellow, black) or kbry (blue, red, yellow, black on the same bands; krgb also works)
    #[arg(value_enum, ignore_case = true)]
    mode: Mode,

    /// Width in pixels of a raw RGB input
    #[arg(requires = "raw_height", value_parser = clap::value_parser!(u32).range(1..))]
    raw_width: Option<u32>,

    /// Height in pixels of a raw RGB input
    #[arg(requires = "raw_width", value_parser = clap::value_parser!(u32).range(1..))]
    raw_height: Option<u32>,

    /// Resolution of the input image in dpi, so it prints at its true size [default: one pixel per dot across]
    #[arg(long, value_name = "DPI", value_parser = clap::value_parser!(u32).range(1..), help_heading = "Size")]
    dpi: Option<u32>,

    /// Dither in light intensity for display gamma G (1 = off; 2.2 approximates sRGB)
    #[arg(long, default_value_t = 1.0, value_name = "G", value_parser = parse_gamma, help_heading = "Dithering")]
    gamma: f32,

    #[command(flatten)]
    printing: PrintingArgs,

    #[command(flatten)]
    palette: PaletteArgs,
}

/// Print a calibration chart: one solid one-inch patch for every colour the
/// ribbon can print (paper, black, the three bands, and the orange, green and
/// purple overprints), struck with the raw ESC K codes rather than dithered.
/// Measure the patches in a scan or photo, then give the results to the
/// printing command as --band1..3, --orange, --green and --purple.
///
/// Patches run left to right: paper, black, band 1, band 2, band 3, orange,
/// green, purple.
#[derive(Parser)]
#[command(name = "iw2_dither test-strip", version)]
struct StripArgs {
    /// Ribbon loaded: kcmy (Apple's cyan, magenta, yellow, black) or kbry (blue, red, yellow, black on the same bands; krgb also works)
    #[arg(value_enum, ignore_case = true)]
    mode: Mode,

    #[command(flatten)]
    printing: PrintingArgs,

    #[command(flatten)]
    palette: PaletteArgs,
}

/// Where the printer bytes go and how the printer is driven.
#[derive(ClapArgs)]
struct PrintingArgs {
    /// Horizontal dot density in dpi: 72, 80, 96, 107, 120, 136, 144 or 160. An image is resampled to keep its proportions when this differs from --vertical-dpi
    #[arg(long, default_value_t = Pitch::DEFAULT, value_name = "DPI", value_parser = parse_pitch, help_heading = "Size")]
    pitch: Pitch,

    /// Vertical dot density in dpi: 144 strikes each stripe in two passes, the second with the paper shifted down 1/144 inch so its dots land between the first's, for finer dithering and colour mixing at the cost of twice the line feeds and the paper feeding 1/144 inch accurately; 72 strikes it once
    #[arg(long, default_value_t = Vertical::DEFAULT, value_name = "DPI", value_parser = parse_vertical, help_heading = "Size")]
    vertical_dpi: Vertical,

    /// Write raw printer bytes to this file [default: out.prn]
    #[arg(short, long, value_name = "FILE", help_heading = "Output")]
    output: Option<PathBuf>,

    /// Render the result to a PNG instead of printing
    #[arg(long, value_name = "FILE", conflicts_with_all = ["serial", "output"], help_heading = "Output")]
    preview: Option<PathBuf>,

    /// Write buffer capacity in bytes [default: 4096 serial, 65536 file]
    #[arg(long, value_name = "BYTES", value_parser = clap::value_parser!(u64).range(1..), help_heading = "Output")]
    buf_size: Option<u64>,

    /// Rows struck in one ribbon colour before the page is retracted for the next [default: the whole image]; a SheetFeeder retracts at most 1/2 inch, so use 32 or less with one
    #[arg(long, value_name = "ROWS", value_parser = clap::value_parser!(u32).range(1..), help_heading = "Output")]
    pass_rows: Option<u32>,

    /// Send directly to a serial port, e.g. COM3 or /dev/ttyUSB0; always 8N1 (takes precedence over --output)
    #[arg(long, value_name = "PORT", help_heading = "Serial")]
    serial: Option<String>,

    /// Baud rate; must match the printer
    #[arg(long, default_value_t = 9600, value_name = "RATE", help_heading = "Serial")]
    baud: u32,

    /// XON/XOFF software flow control
    #[arg(long, conflicts_with = "hardware", help_heading = "Serial")]
    xon_xoff: bool,

    /// RTS/CTS hardware flow control
    #[arg(long, help_heading = "Serial")]
    hardware: bool,

    /// Serial I/O timeout in milliseconds
    #[arg(long, default_value_t = 2000, value_name = "MS", help_heading = "Serial")]
    timeout_ms: u64,
}

/// Reference colours to replace.
#[derive(ClapArgs)]
struct PaletteArgs {
    /// Uninked paper reference colour, R,G,B or #RRGGBB
    #[arg(long, value_name = "RGB", value_parser = parse_colour, help_heading = "Palette")]
    white: Option<Rgb>,

    /// Black (band 0) reference colour
    #[arg(long, value_name = "RGB", value_parser = parse_colour, help_heading = "Palette")]
    black: Option<Rgb>,

    /// Band 1 reference colour (yellow)
    #[arg(long, value_name = "RGB", value_parser = parse_colour, help_heading = "Palette")]
    band1: Option<Rgb>,

    /// Band 2 reference colour (magenta on kcmy, red on kbry)
    #[arg(long, value_name = "RGB", value_parser = parse_colour, help_heading = "Palette")]
    band2: Option<Rgb>,

    /// Band 3 reference colour (cyan on kcmy, blue on kbry)
    #[arg(long, value_name = "RGB", value_parser = parse_colour, help_heading = "Palette")]
    band3: Option<Rgb>,

    /// Orange overprint (bands 1 and 2) reference colour; defaults to an estimate from the two inks
    #[arg(long, value_name = "RGB", value_parser = parse_colour, help_heading = "Palette")]
    orange: Option<Rgb>,

    /// Green overprint (bands 1 and 3) reference colour; defaults to an estimate from the two inks
    #[arg(long, value_name = "RGB", value_parser = parse_colour, help_heading = "Palette")]
    green: Option<Rgb>,

    /// Purple overprint (bands 2 and 3) reference colour; defaults to an estimate from the two inks
    #[arg(long, value_name = "RGB", value_parser = parse_colour, help_heading = "Palette")]
    purple: Option<Rgb>,

    /// Also print with the ribbon parked between two bands (ESC K 4-6): three more colours, off by default because each adds a ribbon move to every pass; the three half colours below are estimates until you measure them with test-strip
    #[arg(long, help_heading = "Palette")]
    halves: bool,

    /// Half between bands 1 and 2 reference colour (needs --halves)
    #[arg(long, value_name = "RGB", value_parser = parse_colour, requires = "halves", help_heading = "Palette")]
    half12: Option<Rgb>,

    /// Half between bands 1 and 3 reference colour (needs --halves)
    #[arg(long, value_name = "RGB", value_parser = parse_colour, requires = "halves", help_heading = "Palette")]
    half13: Option<Rgb>,

    /// Half between bands 2 and 3 reference colour (needs --halves)
    #[arg(long, value_name = "RGB", value_parser = parse_colour, requires = "halves", help_heading = "Palette")]
    half23: Option<Rgb>,
}

/// Parses `#RRGGBB` or `R,G,B` (0-255 each).
fn parse_colour(s: &str) -> Result<Rgb> {
    let trimmed = s.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.len() != 6 || !hex.is_ascii() {
            bail!("expected #RRGGBB hex color, got '{s}'");
        }
        let r = u8::from_str_radix(&hex[0..2], 16)?;
        let g = u8::from_str_radix(&hex[2..4], 16)?;
        let b = u8::from_str_radix(&hex[4..6], 16)?;
        return Ok(Rgb::from_u8(r, g, b));
    }

    let parts: Vec<&str> = trimmed.split(',').collect();
    if parts.len() != 3 {
        bail!("expected R,G,B or #RRGGBB, got '{s}'");
    }
    let r: u8 = parts[0].trim().parse().context("invalid red channel")?;
    let g: u8 = parts[1].trim().parse().context("invalid green channel")?;
    let b: u8 = parts[2].trim().parse().context("invalid blue channel")?;
    Ok(Rgb::from_u8(r, g, b))
}

fn parse_gamma(s: &str) -> Result<f32, String> {
    let gamma: f32 = s.parse().map_err(|_| format!("'{s}' is not a number"))?;
    if gamma.is_finite() && gamma > 0.0 {
        Ok(gamma)
    } else {
        Err("must be a positive number".to_string())
    }
}

fn parse_pitch(s: &str) -> Result<Pitch, String> {
    let dpi: u32 = s.parse().map_err(|_| format!("'{s}' is not a number"))?;
    Pitch::from_dpi(dpi).ok_or_else(|| {
        let all: Vec<String> = Pitch::ALL.iter().map(|p| p.dpi().to_string()).collect();
        format!("the printer offers {}", all.join(", "))
    })
}

fn parse_vertical(s: &str) -> Result<Vertical, String> {
    let dpi: u32 = s.parse().map_err(|_| format!("'{s}' is not a number"))?;
    Vertical::from_dpi(dpi).ok_or_else(|| "choose 72 or 144".to_string())
}

/// Where to send the bytes, and the printer setup to drive it with.
struct Printing {
    output: Output,
    setup: PrinterSetup,
}

impl From<PrintingArgs> for Printing {
    fn from(a: PrintingArgs) -> Self {
        let flow = if a.hardware {
            Flow::Hardware
        } else if a.xon_xoff {
            Flow::XonXoff
        } else {
            Flow::None
        };

        let output = if let Some(path) = a.preview {
            Output::Preview { path }
        } else if let Some(port) = a.serial {
            Output::Serial(Serial {
                port,
                baud: a.baud,
                flow,
                buf_size: a.buf_size.map_or(4096, |b| b as usize),
                timeout_ms: a.timeout_ms,
            })
        } else {
            Output::File {
                path: a.output.unwrap_or_else(|| PathBuf::from("out.prn")),
                buf_size: a.buf_size.map_or(64 * 1024, |b| b as usize),
            }
        };

        let setup = PrinterSetup {
            pitch: a.pitch,
            vertical: a.vertical_dpi,
            pass_rows: a.pass_rows.map(|rows| rows as usize),
        };
        Printing { output, setup }
    }
}

impl From<PaletteArgs> for PaletteSettings {
    fn from(a: PaletteArgs) -> Self {
        PaletteSettings {
            white: a.white,
            black: a.black,
            band1: a.band1,
            band2: a.band2,
            band3: a.band3,
            orange: a.orange,
            green: a.green,
            purple: a.purple,
            halves: a.halves,
            half12: a.half12,
            half13: a.half13,
            half23: a.half23,
        }
    }
}

impl From<Args> for Job {
    fn from(a: Args) -> Self {
        let printing = Printing::from(a.printing);
        Job {
            input: a.input,
            raw_dims: a.raw_width.zip(a.raw_height).map(|(w, h)| (w as usize, h as usize)),
            palette: Palette::new(a.mode.into(), &a.palette.into(), a.gamma),
            setup: printing.setup,
            dpi: a.dpi,
            output: printing.output,
        }
    }
}

impl From<StripArgs> for StripJob {
    fn from(a: StripArgs) -> Self {
        let printing = Printing::from(a.printing);
        StripJob {
            palette: Palette::new(a.mode.into(), &a.palette.into(), 1.0),
            setup: printing.setup,
            output: printing.output,
        }
    }
}

/// Parses the process arguments, exiting with usage help on error. A first
/// argument of `test-strip` selects the calibration chart.
pub fn parse() -> Command {
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == "test-strip") {
        args.remove(1);
        args[0] = "iw2_dither test-strip".into();
        return Command::TestStrip(StripArgs::parse_from(args).into());
    }
    Command::Print(Args::parse().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::Dot;

    const HALVES: [Dot; 3] = [Dot::Half12, Dot::Half13, Dot::Half23];

    fn job(args: &[&str]) -> Result<Job, clap::Error> {
        Args::try_parse_from(std::iter::once("iw2_dither").chain(args.iter().copied())).map(Job::from)
    }

    fn strip(args: &[&str]) -> Result<StripJob, clap::Error> {
        StripArgs::try_parse_from(std::iter::once("iw2_dither test-strip").chain(args.iter().copied())).map(StripJob::from)
    }

    #[test]
    fn defaults_write_out_prn() {
        let j = job(&["a.png", "kcmy"]).unwrap();
        assert!(matches!(&j.output, Output::File { path, buf_size: 65536 } if path == &PathBuf::from("out.prn")));
        assert!(j.raw_dims.is_none());
        let setup = j.setup;
        assert_eq!((setup.pitch, setup.vertical, setup.pass_rows, j.dpi), (Pitch::DEFAULT, Vertical::Interlaced, None, None));
        // kcmy: band 3 is cyan.
        assert_eq!(j.palette.display_rgb(Some(Dot::Band3)), [0, 174, 239]);
    }

    #[test]
    fn options_may_precede_the_raw_dimensions() {
        let j = job(&["a.rgb", "KBRY", "-o", "x.prn", "--band1", "#102030", "640", "480"]).unwrap();
        assert_eq!(j.raw_dims, Some((640, 480)));
        // kbry (the mode name is case-insensitive): band 3 is blue, band 1 is overridden.
        assert_eq!(j.palette.display_rgb(Some(Dot::Band3)), [30, 85, 235]);
        assert_eq!(j.palette.display_rgb(Some(Dot::Band1)), [0x10, 0x20, 0x30]);
    }

    #[test]
    fn krgb_still_selects_the_kbry_ribbon() {
        // Same ESC K codes as kcmy: 1 yellow, 2 red (magenta), 3 blue (cyan).
        let j = job(&["a.png", "krgb"]).unwrap();
        assert_eq!(j.palette.display_rgb(Some(Dot::Band1)), [255, 242, 0]);
        assert_eq!(j.palette.display_rgb(Some(Dot::Band2)), [225, 30, 30]);
        assert_eq!(j.palette.display_rgb(Some(Dot::Band3)), [30, 85, 235]);
    }

    #[test]
    fn overprint_colours_can_be_overridden() {
        let j = job(&["a.png", "kcmy", "--orange", "#ff8000", "--green", "0,128,0", "--purple", "10,20,30"]).unwrap();
        assert_eq!(j.palette.display_rgb(Some(Dot::Orange)), [255, 128, 0]);
        assert_eq!(j.palette.display_rgb(Some(Dot::Green)), [0, 128, 0]);
        assert_eq!(j.palette.display_rgb(Some(Dot::Purple)), [10, 20, 30]);
    }

    /// The in-between ribbon positions are an opt-in: the default palette has
    /// no halves, and the half colour flags are refused without `--halves`.
    #[test]
    fn halves_are_opt_in() {
        let off = job(&["a.png", "kcmy"]).unwrap();
        assert!(HALVES.iter().all(|&half| !off.palette.has(Some(half))));

        let on = job(&["a.png", "kcmy", "--halves", "--half13", "10,20,30"]).unwrap();
        assert!(HALVES.iter().all(|&half| on.palette.has(Some(half))));
        assert_eq!(on.palette.display_rgb(Some(Dot::Half13)), [10, 20, 30]);

        assert!(job(&["a.png", "kcmy", "--half12", "10,20,30"]).is_err());
        assert!(strip(&["kbry", "--halves"]).unwrap().palette.has(Some(Dot::Half23)));
    }

    #[test]
    fn pitch_and_dpi_are_validated() {
        let j = job(&["a.png", "kcmy", "--pitch", "144", "--dpi", "300"]).unwrap();
        assert_eq!((j.setup.pitch.dpi(), j.dpi), (144, Some(300)));
        assert!(job(&["a.png", "kcmy", "--pitch", "100"]).is_err());
        assert!(job(&["a.png", "kcmy", "--dpi", "0"]).is_err());
    }

    /// 144 dpi down (interlaced) is the default; 72 is the single pass the
    /// program used to print, and the chart takes the same flag.
    #[test]
    fn vertical_dpi_defaults_to_144_and_accepts_72() {
        assert_eq!(job(&["a.png", "kcmy", "--vertical-dpi", "72"]).unwrap().setup.vertical, Vertical::Standard);
        assert_eq!(job(&["a.png", "kcmy", "--vertical-dpi", "144"]).unwrap().setup.vertical, Vertical::Interlaced);
        assert!(job(&["a.png", "kcmy", "--vertical-dpi", "100"]).is_err());
        assert_eq!(strip(&["kcmy"]).unwrap().setup.vertical, Vertical::Interlaced);
        assert_eq!(strip(&["kcmy", "--vertical-dpi", "72"]).unwrap().setup.vertical, Vertical::Standard);
    }

    #[test]
    fn serial_takes_precedence_over_output_file() {
        let j = job(&["a.png", "kcmy", "-o", "x.prn", "--serial", "COM3", "--hardware"]).unwrap();
        match j.output {
            Output::Serial(s) => {
                assert_eq!(s.port, "COM3");
                assert_eq!(s.flow, Flow::Hardware);
                assert_eq!(s.buf_size, 4096);
            }
            _ => panic!("expected serial output"),
        }
    }

    #[test]
    fn conflicting_or_incomplete_options_are_rejected() {
        assert!(job(&["a.png", "kcmy", "--preview", "p.png", "--serial", "COM3"]).is_err());
        assert!(job(&["a.png", "kcmy", "--preview", "p.png", "-o", "x.prn"]).is_err());
        assert!(job(&["a.png", "kcmy", "--xon-xoff", "--hardware"]).is_err());
        assert!(job(&["a.rgb", "kcmy", "640"]).is_err());
        assert!(job(&["a.png", "kcmy", "--gamma", "0"]).is_err());
        assert!(job(&["a.png", "kcmy", "--buf-size", "0"]).is_err());
        assert!(job(&["a.png", "cmyk"]).is_err());
        assert!(job(&["a.png", "kcmy", "--gamma", "2.2"]).is_ok());
        assert!(job(&["a.png", "kcmy", "--pass-rows", "0"]).is_err());
    }

    #[test]
    fn pass_rows_defaults_to_the_whole_image() {
        assert_eq!(job(&["a.png", "kcmy"]).unwrap().setup.pass_rows, None);
        assert_eq!(job(&["a.png", "kcmy", "--pass-rows", "32"]).unwrap().setup.pass_rows, Some(32));
    }

    /// The calibration chart takes the same ribbon, output, pitch and colour
    /// options as printing an image, minus the image-only ones.
    #[test]
    fn test_strip_shares_the_printing_options() {
        let s = strip(&["kbry", "-o", "strip.prn", "--pitch", "144", "--green", "0,128,0", "--serial", "COM4"]).unwrap();
        assert_eq!(s.setup.pitch.dpi(), 144);
        assert_eq!(s.palette.display_rgb(Some(Dot::Green)), [0, 128, 0]);
        assert!(matches!(&s.output, Output::Serial(serial) if serial.port == "COM4"));
        assert!(strip(&["kcmy", "--gamma", "2.2"]).is_err());
        assert!(strip(&["kcmy", "photo.png"]).is_err());
    }

    #[test]
    fn colours_parse_as_hex_or_csv() {
        for (text, want) in [
            ("#102030", (16, 32, 48)),
            ("#FFffFF", (255, 255, 255)),
            ("16,32,48", (16, 32, 48)),
            (" 1 , 2 ,3 ", (1, 2, 3)),
        ] {
            let c = parse_colour(text).unwrap();
            assert_eq!((c.r as u8, c.g as u8, c.b as u8), want, "{text}");
        }
    }

    #[test]
    fn malformed_colours_are_rejected() {
        // "#aéaaa" is six bytes, so only a non-ASCII check keeps it from slicing mid-character.
        for text in ["#12345", "#1234567", "#gg0000", "#aéaaa", "1,2", "1,2,3,4", "256,0,0", "red", ""] {
            assert!(parse_colour(text).is_err(), "{text}");
        }
    }
}
