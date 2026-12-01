//! The ribbon's eight colours and everything derived from them: user
//! overrides, gamma decoding, the reachable gamut, nearest-colour lookup and
//! what each band looks like on screen.

mod gamut;

use gamut::Gamut;

/// Which ribbon is loaded. Both are driven with the same `ESC K` codes, so
/// only the reference colours differ: `0` black, `1` yellow, `2` magenta
/// (`Kcmy`) or red (`Kbry`), `3` cyan (`Kcmy`) or blue (`Kbry`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteMode {
    Kcmy,
    Kbry,
}

#[derive(Clone, Copy, Debug)]
pub struct Rgb {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Rgb {
    pub const WHITE: Self = Self { r: 255.0, g: 255.0, b: 255.0 };

    pub fn from_u8(r: u8, g: u8, b: u8) -> Self {
        Self { r: r as f32, g: g as f32, b: b as f32 }
    }

    pub fn dist_sq(self, other: Self) -> f32 {
        let dr = self.r - other.r;
        let dg = self.g - other.g;
        let db = self.b - other.b;
        dr * dr + dg * dg + db * db
    }
}

/// Ribbon bands, `ESC K 0`..`ESC K 3`.
pub const BANDS: usize = 4;

/// Colours made by striking one dot with two bands: orange, green, purple.
pub const OVERPRINTS: usize = 3;

/// Colours a ribbon can print: paper, one per band, and the overprints.
pub const COLOURS: usize = 1 + BANDS + OVERPRINTS;

/// An `ESC K` code: `0` black, `1`..=`3` the colour bands, and `4`..=`6` the
/// overprints the printer defines (`4` orange, bands 1 and 2; `5` green,
/// bands 1 and 3; `6` purple, bands 2 and 3). `None` is uninked paper.
pub type Band = Option<u8>;

/// The ribbon bands a dot with `ESC K` code `code` is struck by: the band
/// itself, or the two bands an overprint combines.
pub fn bands_of(code: u8) -> &'static [u8] {
    match code {
        0 => &[0],
        1 => &[1],
        2 => &[2],
        3 => &[3],
        4 => &[1, 2],
        5 => &[1, 3],
        6 => &[2, 3],
        _ => unreachable!("ESC K codes run from 0 to 6"),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PaletteEntry {
    pub band: Band,
    pub rgb: Rgb,
}

/// Reference colours the user has replaced.
#[derive(Clone, Debug, Default)]
pub struct PaletteOverrides {
    pub white: Option<Rgb>,
    pub black: Option<Rgb>,
    pub band1: Option<Rgb>,
    pub band2: Option<Rgb>,
    pub band3: Option<Rgb>,
    pub orange: Option<Rgb>,
    pub green: Option<Rgb>,
    pub purple: Option<Rgb>,
}

/// Estimates the colour of two inks struck on the same dot: their product, as
/// if each were a filter, lightened because the second ink only partly covers
/// the first. A rough guess; measure a real print and use `--orange`,
/// `--green` and `--purple` to replace it.
fn overprint(a: Rgb, b: Rgb) -> Rgb {
    const LIGHTEN: f32 = 0.2;
    let mix = |a: f32, b: f32| {
        let product = a * b / 255.0;
        product + (255.0 - product) * LIGHTEN
    };
    Rgb { r: mix(a.r, b.r), g: mix(a.g, b.g), b: mix(a.b, b.b) }
}

/// The reference colours as 8-bit-scale RGB, overrides applied: paper, black,
/// the three colour bands, then the three overprints, which follow the colour
/// bands unless overridden.
fn reference_colours(mode: PaletteMode, overrides: &PaletteOverrides) -> [PaletteEntry; COLOURS] {
    let mut bands = match mode {
        PaletteMode::Kcmy => [
            PaletteEntry { band: None, rgb: Rgb::from_u8(255, 255, 255) },
            PaletteEntry { band: Some(0), rgb: Rgb::from_u8(20, 20, 20) },
            PaletteEntry { band: Some(3), rgb: Rgb::from_u8(0, 174, 239) },
            PaletteEntry { band: Some(2), rgb: Rgb::from_u8(236, 0, 140) },
            PaletteEntry { band: Some(1), rgb: Rgb::from_u8(255, 242, 0) },
        ],
        PaletteMode::Kbry => [
            PaletteEntry { band: None, rgb: Rgb::from_u8(255, 255, 255) },
            PaletteEntry { band: Some(0), rgb: Rgb::from_u8(20, 20, 20) },
            PaletteEntry { band: Some(3), rgb: Rgb::from_u8(30, 85, 235) },
            PaletteEntry { band: Some(2), rgb: Rgb::from_u8(225, 30, 30) },
            PaletteEntry { band: Some(1), rgb: Rgb::from_u8(255, 242, 0) },
        ],
    };

    for entry in &mut bands {
        let replacement = match entry.band {
            None => overrides.white,
            Some(0) => overrides.black,
            Some(1) => overrides.band1,
            Some(2) => overrides.band2,
            Some(3) => overrides.band3,
            Some(_) => None,
        };
        if let Some(rgb) = replacement {
            entry.rgb = rgb;
        }
    }

    let ink = |band: u8| bands.iter().find(|e| e.band == Some(band)).expect("every band has a colour").rgb;
    let mut entries = [bands[0]; COLOURS];
    entries[..bands.len()].copy_from_slice(&bands);
    let overprints = [(4, overrides.orange), (5, overrides.green), (6, overrides.purple)];
    for (slot, (code, replacement)) in entries[bands.len()..].iter_mut().zip(overprints) {
        let &[first, second] = bands_of(code) else { unreachable!("overprints combine two bands") };
        let rgb = replacement.unwrap_or_else(|| overprint(ink(first), ink(second)));
        *slot = PaletteEntry { band: Some(code), rgb };
    }
    entries
}

/// Order to strike the bands in: lightest ink first, so a band isn't
/// contaminated by ink already on the paper (ImageWriter II Technical
/// Reference, "Color Printing"). Yellow, magenta or red, cyan or blue, then
/// black, on either ribbon.
pub const PASS_ORDER: [u8; BANDS] = [1, 2, 3, 0];

/// Maps a channel value on the 0..=255 scale to light intensity for a display
/// `gamma`, staying on the same scale. 1.0 leaves it unchanged (dither the
/// encoded values directly); 2.2 approximates sRGB.
fn decode_gamma(c: f32, gamma: f32) -> f32 {
    if gamma == 1.0 {
        c
    } else {
        255.0 * (c / 255.0).powf(gamma)
    }
}

/// A ribbon's palette in the colour space dithering works in.
///
/// With a gamma other than 1, source and palette colours are decoded to light
/// intensity so error diffusion averages light rather than encoded values.
/// `display_rgb` always reports the undecoded reference colour.
#[derive(Clone)]
pub struct Palette {
    /// Entries in the working (gamma-decoded) space.
    entries: [PaletteEntry; COLOURS],
    /// Entries as they should be drawn on screen.
    display: [[u8; 3]; COLOURS],
    /// Source channel value to working space.
    decode: [f32; 256],
    gamut: Gamut,
}

impl Palette {
    pub fn new(mode: PaletteMode, overrides: &PaletteOverrides, gamma: f32) -> Self {
        let reference = reference_colours(mode, overrides);
        let display = reference.map(|e| [e.rgb.r, e.rgb.g, e.rgb.b].map(|c| c.round().clamp(0.0, 255.0) as u8));
        let entries = reference.map(|e| PaletteEntry {
            band: e.band,
            rgb: Rgb {
                r: decode_gamma(e.rgb.r, gamma),
                g: decode_gamma(e.rgb.g, gamma),
                b: decode_gamma(e.rgb.b, gamma),
            },
        });
        Self {
            gamut: Gamut::new(&entries),
            decode: std::array::from_fn(|i| decode_gamma(i as f32, gamma)),
            entries,
            display,
        }
    }

    /// Loads a row of 8-bit RGB into `dst`, decoding it to the working space
    /// and pulling colours the ribbon can't reach into its gamut.
    pub fn load_row(&self, raw_rgb: &[u8], dst: &mut [Rgb]) {
        let mut last: Option<([u8; 3], Rgb)> = None;
        for (px, out) in raw_rgb.chunks_exact(3).zip(dst) {
            let key = [px[0], px[1], px[2]];
            *out = match last {
                Some((k, mapped)) if k == key => mapped,
                _ => {
                    let decoded = Rgb {
                        r: self.decode[key[0] as usize],
                        g: self.decode[key[1] as usize],
                        b: self.decode[key[2] as usize],
                    };
                    let mapped = self.gamut.project(decoded);
                    last = Some((key, mapped));
                    mapped
                }
            };
        }
    }

    /// The palette entry nearest to a working-space colour; its `rgb` is in
    /// the same working space.
    pub fn nearest(&self, pixel: Rgb) -> PaletteEntry {
        let mut best = self.entries[0];
        let mut best_dist = pixel.dist_sq(best.rgb);
        for &entry in &self.entries[1..] {
            let d = pixel.dist_sq(entry.rgb);
            if d < best_dist {
                best_dist = d;
                best = entry;
            }
        }
        best
    }

    /// The colour a dot of `band` (or bare paper) should be drawn in.
    pub fn display_rgb(&self, band: Band) -> [u8; 3] {
        let i = self
            .entries
            .iter()
            .position(|e| e.band == band)
            .expect("palette has an entry for paper and every band");
        self.display[i]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapped(palette: &Palette, rgb: [u8; 3]) -> Rgb {
        let mut out = [Rgb::WHITE];
        palette.load_row(&rgb, &mut out);
        out[0]
    }

    #[test]
    fn saturated_green_on_kcmy_is_not_pulled_toward_black() {
        let palette = Palette::new(PaletteMode::Kcmy, &PaletteOverrides::default(), 1.0);
        let p = mapped(&palette, [0, 255, 0]);
        // Nearest palette colour is black; the mapped colour must be far brighter.
        assert!(p.g > 150.0, "got {p:?}");
    }

    #[test]
    fn overrides_change_display_and_matching() {
        let overrides = PaletteOverrides { band1: Some(Rgb::from_u8(10, 20, 30)), ..Default::default() };
        let palette = Palette::new(PaletteMode::Kbry, &overrides, 1.0);
        assert_eq!(palette.display_rgb(Some(1)), [10, 20, 30]);
        let hit = palette.nearest(Rgb::from_u8(10, 20, 30));
        assert_eq!(hit.band, Some(1));
    }

    #[test]
    fn gamma_decodes_matching_but_not_display() {
        let palette = Palette::new(PaletteMode::Kbry, &PaletteOverrides::default(), 2.2);
        assert_eq!(palette.display_rgb(None), [255, 255, 255]);
        // A mid gray decodes to far less light than its encoded value.
        let gray = mapped(&palette, [128, 128, 128]);
        assert!(gray.r < 80.0, "got {gray:?}");
    }

    #[test]
    fn overprint_codes_combine_the_bands_the_printer_defines() {
        assert_eq!(bands_of(4), [1, 2]); // orange
        assert_eq!(bands_of(5), [1, 3]); // green
        assert_eq!(bands_of(6), [2, 3]); // purple
        assert_eq!(bands_of(3), [3]);
    }

    /// An overprint's colour comes from the two inks it combines, so
    /// changing one ink moves only the overprints that use it, and an
    /// explicit override wins.
    #[test]
    fn overprints_follow_their_inks_unless_overridden() {
        for mode in [PaletteMode::Kcmy, PaletteMode::Kbry] {
            let base = Palette::new(mode, &PaletteOverrides::default(), 1.0);
            let band1 = PaletteOverrides { band1: Some(Rgb::from_u8(200, 200, 40)), ..Default::default() };
            let changed = Palette::new(mode, &band1, 1.0);
            assert_ne!(changed.display_rgb(Some(4)), base.display_rgb(Some(4)), "{mode:?}: orange uses band 1");
            assert_ne!(changed.display_rgb(Some(5)), base.display_rgb(Some(5)), "{mode:?}: green uses band 1");
            assert_eq!(changed.display_rgb(Some(6)), base.display_rgb(Some(6)), "{mode:?}: purple doesn't");

            let explicit = PaletteOverrides { green: Some(Rgb::from_u8(17, 34, 51)), ..band1 };
            let overridden = Palette::new(mode, &explicit, 1.0);
            assert_eq!(overridden.display_rgb(Some(5)), [17, 34, 51]);
            assert_eq!(overridden.display_rgb(Some(4)), changed.display_rgb(Some(4)));
        }
    }

    /// A colour sitting on an overprint's reference colour is matched to
    /// that overprint, not to one of its two bands.
    #[test]
    fn colours_at_an_overprint_are_matched_to_it() {
        for mode in [PaletteMode::Kcmy, PaletteMode::Kbry] {
            let palette = Palette::new(mode, &PaletteOverrides::default(), 1.0);
            for code in 4..=6u8 {
                let [r, g, b] = palette.display_rgb(Some(code));
                assert_eq!(palette.nearest(Rgb::from_u8(r, g, b)).band, Some(code), "{mode:?} code {code}");
            }
        }
    }
}
