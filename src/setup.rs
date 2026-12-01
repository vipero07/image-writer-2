//! The printer's dot grid and how it is driven: the horizontal density is
//! chosen with a character-pitch command, the vertical density with how many
//! passes the head makes over each stripe, and a pass may be limited to part
//! of the image.

/// Pins in the print head in graphics mode, 1/72 inch apart.
pub const PINS: usize = 8;

/// Vertical dot density. The pins are 1/72 inch apart, so one pass per stripe
/// prints 72 dpi. `Interlaced` makes a second pass with the paper shifted down
/// 1/144 inch, so its dots land between the first pass's: 144 dpi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vertical {
    Standard,
    Interlaced,
}

impl Vertical {
    pub const DEFAULT: Vertical = Vertical::Interlaced;

    pub fn from_dpi(dpi: u32) -> Option<Self> {
        match dpi {
            72 => Some(Self::Standard),
            144 => Some(Self::Interlaced),
            _ => None,
        }
    }

    pub fn dpi(self) -> u32 {
        match self {
            Self::Standard => 72,
            Self::Interlaced => 144,
        }
    }

    /// Dithered rows each pin covers in a stripe, and so passes of the head
    /// over it.
    pub fn rows_per_pin(self) -> usize {
        self.dpi() as usize / 72
    }

    /// Dithered rows in a full stripe, which is 1/9 inch tall either way.
    pub fn stripe_rows(self) -> usize {
        PINS * self.rows_per_pin()
    }
}

impl std::fmt::Display for Vertical {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.dpi())
    }
}

/// Horizontal dot density graphics are printed at. The printer sets it with a
/// character-pitch command (ImageWriter II Technical Reference, Table 8-2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pitch {
    dpi: u32,
    command: u8,
    max_dots: usize,
}

impl Pitch {
    /// Every density the printer offers.
    pub const ALL: [Pitch; 8] = [
        Pitch { dpi: 72, command: b'n', max_dots: 576 },
        Pitch { dpi: 80, command: b'N', max_dots: 640 },
        Pitch { dpi: 96, command: b'E', max_dots: 768 },
        Pitch { dpi: 107, command: b'e', max_dots: 856 },
        Pitch { dpi: 120, command: b'q', max_dots: 960 },
        Pitch { dpi: 136, command: b'Q', max_dots: 1088 },
        Pitch { dpi: 144, command: b'p', max_dots: 1152 },
        Pitch { dpi: 160, command: b'P', max_dots: 1280 },
    ];

    /// 72 dpi: dots are square with `Vertical::Standard`.
    pub const DEFAULT: Pitch = Self::ALL[0];

    pub fn from_dpi(dpi: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.dpi == dpi)
    }

    pub fn dpi(self) -> u32 {
        self.dpi
    }

    /// The letter that follows `ESC` to select this pitch.
    pub fn command(self) -> u8 {
        self.command
    }

    /// Most dots the printer fits on one line at this pitch.
    pub fn max_dots(self) -> usize {
        self.max_dots
    }
}

impl std::fmt::Display for Pitch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.dpi)
    }
}

/// How the printer is driven. The one description of the dot grid and the
/// pass length that the CLI hands to the job, and the job to the dither, the
/// calibration chart and the printer.
#[derive(Clone, Copy, Debug)]
pub struct PrinterSetup {
    /// Horizontal dot density, selected with a character-pitch command.
    pub pitch: Pitch,
    /// Vertical dot density: one pass of the head per stripe, or two.
    pub vertical: Vertical,
    /// Rows struck in one band before the paper is retracted for the next;
    /// rounded down to whole stripes, at least one. `None` for the whole image.
    pub pass_rows: Option<usize>,
}

impl PrinterSetup {
    /// Dots across and rows down that print an image of `width` x `height`
    /// pixels at its true size, given the image's `image_dpi`. Without one,
    /// each pixel column is one dot (the image is taken to be at this
    /// pitch's own density) and rows are scaled to keep the picture's
    /// proportions. At least one row and column.
    pub fn print_size(self, width: usize, height: usize, image_dpi: Option<u32>) -> (usize, usize) {
        let image_dpi = image_dpi.unwrap_or(self.pitch.dpi()) as f64;
        let dots = |pixels: usize, printer_dpi: u32| {
            ((pixels as f64 * printer_dpi as f64 / image_dpi).round() as usize).max(1)
        };
        (dots(width, self.pitch.dpi()), dots(height, self.vertical.dpi()))
    }

    /// Dithered rows in a full stripe.
    pub fn stripe_rows(self) -> usize {
        self.vertical.stripe_rows()
    }

    /// Stripes struck in one band before the paper is retracted; `None` for
    /// the whole image.
    pub fn run_stripes(self) -> Option<usize> {
        self.pass_rows.map(|rows| (rows / self.stripe_rows()).max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_printers_densities_are_accepted() {
        for pitch in Pitch::ALL {
            assert_eq!(Pitch::from_dpi(pitch.dpi()), Some(pitch));
            // A line is 8 inches wide.
            assert!(pitch.max_dots().abs_diff(pitch.dpi() as usize * 8) <= 1, "{pitch:?}");
        }
        assert_eq!(Pitch::from_dpi(100), None);
        assert_eq!(Pitch::from_dpi(0), None);
    }

    fn setup(pitch_dpi: u32, vertical: Vertical, pass_rows: Option<usize>) -> PrinterSetup {
        PrinterSetup { pitch: Pitch::from_dpi(pitch_dpi).unwrap(), vertical, pass_rows }
    }

    #[test]
    fn vertical_densities_are_one_or_two_passes_over_a_ninth_of_an_inch() {
        for vertical in [Vertical::Standard, Vertical::Interlaced] {
            assert_eq!(Vertical::from_dpi(vertical.dpi()), Some(vertical));
            assert_eq!(vertical.dpi() as usize, vertical.stripe_rows() * 9);
        }
        assert_eq!(Vertical::from_dpi(100), None);
    }

    #[test]
    fn square_dots_need_no_scaling() {
        assert_eq!(setup(72, Vertical::Standard, None).print_size(576, 400, None), (576, 400));
        assert_eq!(setup(144, Vertical::Interlaced, None).print_size(576, 400, None), (576, 400));
    }

    /// Dots are twice as tall as wide at 144 dpi across and 72 down, so rows
    /// halve to keep the picture's proportions while columns stay one per dot.
    #[test]
    fn denser_pitch_halves_the_rows() {
        assert_eq!(setup(144, Vertical::Standard, None).print_size(576, 400, None), (576, 200));
    }

    /// Twice as dense down as across at 72 dpi across, so rows double.
    #[test]
    fn denser_vertical_doubles_the_rows() {
        assert_eq!(setup(72, Vertical::Interlaced, None).print_size(576, 400, None), (576, 800));
    }

    #[test]
    fn image_dpi_sets_the_printed_size() {
        // 300 dpi image, 8 x 6 inches: 576 x 432 dots at 72 dpi square.
        assert_eq!(setup(72, Vertical::Standard, None).print_size(2400, 1800, Some(300)), (576, 432));
        // Same picture at 144 dpi horizontal: twice the columns, same rows.
        assert_eq!(setup(144, Vertical::Standard, None).print_size(2400, 1800, Some(300)), (1152, 432));
        // And at 144 dpi both ways: twice the rows too.
        assert_eq!(setup(144, Vertical::Interlaced, None).print_size(2400, 1800, Some(300)), (1152, 864));
    }

    #[test]
    fn tiny_images_keep_one_row_and_column() {
        assert_eq!(setup(72, Vertical::Standard, None).print_size(1, 1, Some(1000)), (1, 1));
    }

    /// Passes are counted in dithered rows but struck in whole stripes, at
    /// least one.
    #[test]
    fn runs_are_whole_stripes() {
        assert_eq!(setup(72, Vertical::Standard, None).run_stripes(), None);
        assert_eq!(setup(72, Vertical::Standard, Some(32)).run_stripes(), Some(4));
        assert_eq!(setup(72, Vertical::Interlaced, Some(32)).run_stripes(), Some(2));
        assert_eq!(setup(72, Vertical::Interlaced, Some(1)).run_stripes(), Some(1));
    }
}
