//! How a pixel grid maps onto the ImageWriter II's dots: the horizontal
//! density is chosen with a character-pitch command, the vertical density is
//! fixed.

/// Vertical dot density in graphics mode: dots are 1/72 inch apart.
pub const VERTICAL_DPI: u32 = 72;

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

    /// 72 dpi: dots are square, since the vertical density is also 72.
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

    /// Dots across and rows down that print an image of `width` x `height`
    /// pixels at its true size, given the image's `image_dpi`. Without one,
    /// each pixel column is one dot (the image is taken to be at this
    /// pitch's own density) and rows are scaled to keep the picture's
    /// proportions. At least one row and column.
    pub fn print_size(self, width: usize, height: usize, image_dpi: Option<u32>) -> (usize, usize) {
        let image_dpi = image_dpi.unwrap_or(self.dpi) as f64;
        let dots = |pixels: usize, printer_dpi: u32| {
            ((pixels as f64 * printer_dpi as f64 / image_dpi).round() as usize).max(1)
        };
        (dots(width, self.dpi), dots(height, VERTICAL_DPI))
    }
}

impl std::fmt::Display for Pitch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.dpi)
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

    #[test]
    fn square_dots_need_no_scaling() {
        assert_eq!(Pitch::DEFAULT.print_size(576, 400, None), (576, 400));
    }

    /// Dots are twice as tall as wide at 144 dpi, so rows halve to keep the
    /// picture's proportions while columns stay one per dot.
    #[test]
    fn denser_pitch_halves_the_rows() {
        let pitch = Pitch::from_dpi(144).unwrap();
        assert_eq!(pitch.print_size(576, 400, None), (576, 200));
    }

    #[test]
    fn image_dpi_sets_the_printed_size() {
        // 300 dpi image, 8 x 6 inches: 576 x 432 dots at 72 dpi square.
        let (w, h) = Pitch::DEFAULT.print_size(2400, 1800, Some(300));
        assert_eq!((w, h), (576, 432));
        // Same picture at 144 dpi horizontal: twice the columns, same rows.
        let (w, h) = Pitch::from_dpi(144).unwrap().print_size(2400, 1800, Some(300));
        assert_eq!((w, h), (1152, 432));
    }

    #[test]
    fn tiny_images_keep_one_row_and_column() {
        assert_eq!(Pitch::DEFAULT.print_size(1, 1, Some(1000)), (1, 1));
    }
}
