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

/// Colours the printer makes with the ribbon parked between two bands,
/// `ESC K 4`..`ESC K 6`. Optional, since each costs extra ribbon moves.
pub const HALVES: usize = 3;

/// `ESC K` positions the ribbon is parked at: the bands and the halves.
pub const POSITIONS: usize = BANDS + HALVES;

/// What a dot is. `0` is black and `1`..=`3` the colour bands. `4`..=`6` are
/// the overprints (`4` orange, bands 1 and 2; `5` green, bands 1 and 3; `6`
/// purple, bands 2 and 3), struck twice, once by each band. `7`..=`9` are the
/// halves, struck once with the ribbon parked between the same pairs of bands
/// (`7`: 1 and 2, `8`: 1 and 3, `9`: 2 and 3), as `ESC K 4`..`6`. `None` is
/// uninked paper.
pub type Band = Option<u8>;

/// The `ESC K` positions a dot with code `code` is struck at: its band, the
/// two bands an overprint combines, or the half's parked position.
pub fn bands_of(code: u8) -> &'static [u8] {
    match code {
        0 => &[0],
        1 => &[1],
        2 => &[2],
        3 => &[3],
        4 => &[1, 2],
        5 => &[1, 3],
        6 => &[2, 3],
        7 => &[4],
        8 => &[5],
        9 => &[6],
        _ => unreachable!("dot codes run from 0 to 9"),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PaletteEntry {
    pub band: Band,
    pub rgb: Rgb,
}

/// How the palette is built: reference colours the user has replaced, and
/// whether the optional half colours are in use.
#[derive(Clone, Debug, Default)]
pub struct PaletteSettings {
    pub white: Option<Rgb>,
    pub black: Option<Rgb>,
    pub band1: Option<Rgb>,
    pub band2: Option<Rgb>,
    pub band3: Option<Rgb>,
    pub orange: Option<Rgb>,
    pub green: Option<Rgb>,
    pub purple: Option<Rgb>,
    /// Also print with the ribbon parked between bands (`ESC K 4`..`6`).
    pub halves: bool,
    /// Half between bands 1 and 2, 1 and 3, 2 and 3. Used only with `halves`.
    pub half12: Option<Rgb>,
    pub half13: Option<Rgb>,
    pub half23: Option<Rgb>,
}

/// Estimates the colour of a dot struck with the ribbon parked between two
/// bands, so part of the head hits each ink: the average of the two inks'
/// light. A rough guess; measure a real print and use `--half12`,
/// `--half13` and `--half23` to replace it.
fn half_mix(a: Rgb, b: Rgb) -> Rgb {
    const GAMMA: f32 = 2.2;
    let mix = |a: f32, b: f32| {
        decode_gamma((decode_gamma(a, GAMMA) + decode_gamma(b, GAMMA)) / 2.0, 1.0 / GAMMA)
    };
    Rgb { r: mix(a.r, b.r), g: mix(a.g, b.g), b: mix(a.b, b.b) }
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

/// The reference colours as 8-bit-scale RGB, settings applied: paper, black,
/// the three colour bands, then the three overprints, which follow the colour
/// bands unless overridden. With `halves`, the three halves come last.
fn reference_colours(mode: PaletteMode, settings: &PaletteSettings) -> Vec<PaletteEntry> {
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
            None => settings.white,
            Some(0) => settings.black,
            Some(1) => settings.band1,
            Some(2) => settings.band2,
            Some(3) => settings.band3,
            Some(_) => None,
        };
        if let Some(rgb) = replacement {
            entry.rgb = rgb;
        }
    }

    let ink = |band: u8| bands.iter().find(|e| e.band == Some(band)).expect("every band has a colour").rgb;
    let mut entries = bands.to_vec();
    let overprints = [(4, settings.orange), (5, settings.green), (6, settings.purple)];
    for (code, replacement) in overprints {
        let &[first, second] = bands_of(code) else { unreachable!("overprints combine two bands") };
        let rgb = replacement.unwrap_or_else(|| overprint(ink(first), ink(second)));
        entries.push(PaletteEntry { band: Some(code), rgb });
    }
    if settings.halves {
        // A half sits between the same two bands as the overprint 3 below it.
        let halves = [(7, settings.half12), (8, settings.half13), (9, settings.half23)];
        for (code, replacement) in halves {
            let &[first, second] = bands_of(code - 3) else { unreachable!("halves sit between two bands") };
            let rgb = replacement.unwrap_or_else(|| half_mix(ink(first), ink(second)));
            entries.push(PaletteEntry { band: Some(code), rgb });
        }
    }
    entries
}

/// Order to strike the `ESC K` positions in: lightest ink first, so a band
/// isn't contaminated by ink already on the paper (ImageWriter II Technical
/// Reference, "Color Printing"). Everything that uses yellow, then magenta or
/// red, then cyan or blue, then black, on either ribbon. Positions with no
/// dots are skipped, so without halves this is yellow, magenta or red, cyan or
/// blue, black.
pub const PASS_ORDER: [u8; POSITIONS] = [1, 4, 5, 2, 6, 3, 0];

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
    entries: Vec<PaletteEntry>,
    /// Entries as they should be drawn on screen.
    display: Vec<[u8; 3]>,
    /// Source channel value to working space.
    decode: [f32; 256],
    gamut: Gamut,
}

impl Palette {
    pub fn new(mode: PaletteMode, settings: &PaletteSettings, gamma: f32) -> Self {
        let reference = reference_colours(mode, settings);
        let display = reference
            .iter()
            .map(|e| [e.rgb.r, e.rgb.g, e.rgb.b].map(|c| c.round().clamp(0.0, 255.0) as u8))
            .collect();
        let entries: Vec<PaletteEntry> = reference
            .iter()
            .map(|e| PaletteEntry {
                band: e.band,
                rgb: Rgb {
                    r: decode_gamma(e.rgb.r, gamma),
                    g: decode_gamma(e.rgb.g, gamma),
                    b: decode_gamma(e.rgb.b, gamma),
                },
            })
            .collect();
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

    /// Whether this palette can print dots of `band`; the halves only when
    /// they are enabled.
    pub fn has(&self, band: Band) -> bool {
        self.entries.iter().any(|e| e.band == band)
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
        let palette = Palette::new(PaletteMode::Kcmy, &PaletteSettings::default(), 1.0);
        let p = mapped(&palette, [0, 255, 0]);
        // Nearest palette colour is black; the mapped colour must be far brighter.
        assert!(p.g > 150.0, "got {p:?}");
    }

    #[test]
    fn overrides_change_display_and_matching() {
        let overrides = PaletteSettings { band1: Some(Rgb::from_u8(10, 20, 30)), ..Default::default() };
        let palette = Palette::new(PaletteMode::Kbry, &overrides, 1.0);
        assert_eq!(palette.display_rgb(Some(1)), [10, 20, 30]);
        let hit = palette.nearest(Rgb::from_u8(10, 20, 30));
        assert_eq!(hit.band, Some(1));
    }

    #[test]
    fn gamma_decodes_matching_but_not_display() {
        let palette = Palette::new(PaletteMode::Kbry, &PaletteSettings::default(), 2.2);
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
            let base = Palette::new(mode, &PaletteSettings::default(), 1.0);
            let band1 = PaletteSettings { band1: Some(Rgb::from_u8(200, 200, 40)), ..Default::default() };
            let changed = Palette::new(mode, &band1, 1.0);
            assert_ne!(changed.display_rgb(Some(4)), base.display_rgb(Some(4)), "{mode:?}: orange uses band 1");
            assert_ne!(changed.display_rgb(Some(5)), base.display_rgb(Some(5)), "{mode:?}: green uses band 1");
            assert_eq!(changed.display_rgb(Some(6)), base.display_rgb(Some(6)), "{mode:?}: purple doesn't");

            let explicit = PaletteSettings { green: Some(Rgb::from_u8(17, 34, 51)), ..band1 };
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
            let palette = Palette::new(mode, &PaletteSettings::default(), 1.0);
            for code in 4..=6u8 {
                let [r, g, b] = palette.display_rgb(Some(code));
                assert_eq!(palette.nearest(Rgb::from_u8(r, g, b)).band, Some(code), "{mode:?} code {code}");
            }
        }
    }

    fn with_halves(overrides: PaletteSettings) -> PaletteSettings {
        PaletteSettings { halves: true, ..overrides }
    }

    /// The palette only has halves when asked: eight colours by default, and
    /// three more after `halves`. Overprints are the same either way.
    #[test]
    fn halves_are_off_by_default() {
        for mode in [PaletteMode::Kcmy, PaletteMode::Kbry] {
            let off = Palette::new(mode, &PaletteSettings::default(), 1.0);
            let on = Palette::new(mode, &with_halves(PaletteSettings::default()), 1.0);
            for code in 0..=6u8 {
                assert!(off.has(Some(code)) && on.has(Some(code)), "{mode:?} code {code}");
                assert_eq!(off.display_rgb(Some(code)), on.display_rgb(Some(code)), "{mode:?} code {code}");
            }
            assert!(off.has(None) && on.has(None));
            for code in 7..=9u8 {
                assert!(!off.has(Some(code)) && on.has(Some(code)), "{mode:?} code {code}");
            }
        }
    }

    /// A half is printed at the `ESC K 4`..`6` positions, not by two bands,
    /// and sits between its two inks in every channel; an override wins.
    #[test]
    fn halves_sit_between_their_inks_unless_overridden() {
        assert_eq!((bands_of(7), bands_of(8), bands_of(9)), (&[4][..], &[5][..], &[6][..]));
        for mode in [PaletteMode::Kcmy, PaletteMode::Kbry] {
            let palette = Palette::new(mode, &with_halves(PaletteSettings::default()), 1.0);
            for (half, [a, b]) in [(7u8, [1u8, 2]), (8, [1, 3]), (9, [2, 3])] {
                let (ink_a, ink_b) = (palette.display_rgb(Some(a)), palette.display_rgb(Some(b)));
                for (c, mixed) in palette.display_rgb(Some(half)).into_iter().enumerate() {
                    let (lo, hi) = (ink_a[c].min(ink_b[c]), ink_a[c].max(ink_b[c]));
                    assert!((lo..=hi).contains(&mixed), "{mode:?} half {half} channel {c}: {mixed} outside {lo}..={hi}");
                }
            }

            let explicit = with_halves(PaletteSettings { half13: Some(Rgb::from_u8(9, 8, 7)), ..Default::default() });
            let overridden = Palette::new(mode, &explicit, 1.0);
            assert_eq!(overridden.display_rgb(Some(8)), [9, 8, 7]);
            assert_eq!(overridden.display_rgb(Some(7)), palette.display_rgb(Some(7)));
        }
    }

    /// A colour on a half's reference colour is matched to that half, not to
    /// a band or overprint.
    #[test]
    fn colours_at_a_half_are_matched_to_it() {
        for mode in [PaletteMode::Kcmy, PaletteMode::Kbry] {
            let palette = Palette::new(mode, &with_halves(PaletteSettings::default()), 1.0);
            for code in 7..=9u8 {
                let [r, g, b] = palette.display_rgb(Some(code));
                assert_eq!(palette.nearest(Rgb::from_u8(r, g, b)).band, Some(code), "{mode:?} code {code}");
            }
        }
    }
}
