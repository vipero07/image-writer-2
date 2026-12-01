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

/// What an inked dot is; `None` (an `Option<Dot>`) is uninked paper.
///
/// Bands are struck once at their own `ESC K` position. Overprints are struck
/// twice, once by each of two bands. Halves are struck once with the ribbon
/// parked between two bands, at `ESC K 4`..`6`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    /// Band 0.
    Black,
    /// Bands 1 to 3: yellow, then magenta or red, then cyan or blue.
    Band1,
    Band2,
    Band3,
    /// Overprint of bands 1 and 2.
    Orange,
    /// Overprint of bands 1 and 3.
    Green,
    /// Overprint of bands 2 and 3.
    Purple,
    /// Half between bands 1 and 2, 1 and 3, 2 and 3.
    Half12,
    Half13,
    Half23,
}

impl Dot {
    /// Every dot, in the order the calibration chart prints them.
    pub const ALL: [Dot; 10] = [
        Dot::Black,
        Dot::Band1,
        Dot::Band2,
        Dot::Band3,
        Dot::Orange,
        Dot::Green,
        Dot::Purple,
        Dot::Half12,
        Dot::Half13,
        Dot::Half23,
    ];

    /// The `ESC K` positions this dot is struck at: its band, the two bands
    /// an overprint combines, or the half's parked position.
    pub fn positions(self) -> &'static [u8] {
        match self {
            Dot::Black => &[0],
            Dot::Band1 => &[1],
            Dot::Band2 => &[2],
            Dot::Band3 => &[3],
            Dot::Orange => &[1, 2],
            Dot::Green => &[1, 3],
            Dot::Purple => &[2, 3],
            Dot::Half12 => &[4],
            Dot::Half13 => &[5],
            Dot::Half23 => &[6],
        }
    }

    /// The two colour bands an overprint combines or a half sits between;
    /// `None` for black and the bands themselves.
    pub fn inks(self) -> Option<[Dot; 2]> {
        match self {
            Dot::Orange | Dot::Half12 => Some([Dot::Band1, Dot::Band2]),
            Dot::Green | Dot::Half13 => Some([Dot::Band1, Dot::Band3]),
            Dot::Purple | Dot::Half23 => Some([Dot::Band2, Dot::Band3]),
            Dot::Black | Dot::Band1 | Dot::Band2 | Dot::Band3 => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PaletteEntry {
    pub dot: Option<Dot>,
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
    let entry = |dot: Option<Dot>, r, g, b| PaletteEntry { dot, rgb: Rgb::from_u8(r, g, b) };
    let mut bands = match mode {
        PaletteMode::Kcmy => [
            entry(None, 255, 255, 255),
            entry(Some(Dot::Black), 20, 20, 20),
            entry(Some(Dot::Band3), 0, 174, 239),
            entry(Some(Dot::Band2), 236, 0, 140),
            entry(Some(Dot::Band1), 255, 242, 0),
        ],
        PaletteMode::Kbry => [
            entry(None, 255, 255, 255),
            entry(Some(Dot::Black), 20, 20, 20),
            entry(Some(Dot::Band3), 30, 85, 235),
            entry(Some(Dot::Band2), 225, 30, 30),
            entry(Some(Dot::Band1), 255, 242, 0),
        ],
    };

    for e in &mut bands {
        let replacement = match e.dot {
            None => settings.white,
            Some(Dot::Black) => settings.black,
            Some(Dot::Band1) => settings.band1,
            Some(Dot::Band2) => settings.band2,
            Some(Dot::Band3) => settings.band3,
            Some(_) => None,
        };
        if let Some(rgb) = replacement {
            e.rgb = rgb;
        }
    }

    let ink = |band: Dot| bands.iter().find(|e| e.dot == Some(band)).expect("every band has a colour").rgb;
    let mut entries = bands.to_vec();
    let overprints = [(Dot::Orange, settings.orange), (Dot::Green, settings.green), (Dot::Purple, settings.purple)];
    for (dot, replacement) in overprints {
        let [first, second] = dot.inks().expect("overprints combine two bands");
        let rgb = replacement.unwrap_or_else(|| overprint(ink(first), ink(second)));
        entries.push(PaletteEntry { dot: Some(dot), rgb });
    }
    if settings.halves {
        let halves = [(Dot::Half12, settings.half12), (Dot::Half13, settings.half13), (Dot::Half23, settings.half23)];
        for (dot, replacement) in halves {
            let [first, second] = dot.inks().expect("halves sit between two bands");
            let rgb = replacement.unwrap_or_else(|| half_mix(ink(first), ink(second)));
            entries.push(PaletteEntry { dot: Some(dot), rgb });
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
                dot: e.dot,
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

    /// Whether this palette can print `dot` (`None` is bare paper); the
    /// halves only when they are enabled.
    pub fn has(&self, dot: Option<Dot>) -> bool {
        self.entries.iter().any(|e| e.dot == dot)
    }

    /// The colour `dot` (or bare paper) should be drawn in.
    pub fn display_rgb(&self, dot: Option<Dot>) -> [u8; 3] {
        let i = self
            .entries
            .iter()
            .position(|e| e.dot == dot)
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

    const OVERPRINTS: [Dot; 3] = [Dot::Orange, Dot::Green, Dot::Purple];
    const HALVES: [Dot; 3] = [Dot::Half12, Dot::Half13, Dot::Half23];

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
        assert_eq!(palette.display_rgb(Some(Dot::Band1)), [10, 20, 30]);
        let hit = palette.nearest(Rgb::from_u8(10, 20, 30));
        assert_eq!(hit.dot, Some(Dot::Band1));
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
    fn overprints_combine_the_bands_the_printer_defines() {
        assert_eq!(Dot::Orange.positions(), [1, 2]);
        assert_eq!(Dot::Green.positions(), [1, 3]);
        assert_eq!(Dot::Purple.positions(), [2, 3]);
        assert_eq!(Dot::Band3.positions(), [3]);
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
            let orange = Some(Dot::Orange);
            let green = Some(Dot::Green);
            let purple = Some(Dot::Purple);
            assert_ne!(changed.display_rgb(orange), base.display_rgb(orange), "{mode:?}: orange uses band 1");
            assert_ne!(changed.display_rgb(green), base.display_rgb(green), "{mode:?}: green uses band 1");
            assert_eq!(changed.display_rgb(purple), base.display_rgb(purple), "{mode:?}: purple doesn't");

            let explicit = PaletteSettings { green: Some(Rgb::from_u8(17, 34, 51)), ..band1 };
            let overridden = Palette::new(mode, &explicit, 1.0);
            assert_eq!(overridden.display_rgb(green), [17, 34, 51]);
            assert_eq!(overridden.display_rgb(orange), changed.display_rgb(orange));
        }
    }

    /// A colour sitting on an overprint's reference colour is matched to
    /// that overprint, not to one of its two bands.
    #[test]
    fn colours_at_an_overprint_are_matched_to_it() {
        for mode in [PaletteMode::Kcmy, PaletteMode::Kbry] {
            let palette = Palette::new(mode, &PaletteSettings::default(), 1.0);
            for dot in OVERPRINTS {
                let [r, g, b] = palette.display_rgb(Some(dot));
                assert_eq!(palette.nearest(Rgb::from_u8(r, g, b)).dot, Some(dot), "{mode:?} {dot:?}");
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
            for dot in Dot::ALL.into_iter().filter(|d| !HALVES.contains(d)) {
                assert!(off.has(Some(dot)) && on.has(Some(dot)), "{mode:?} {dot:?}");
                assert_eq!(off.display_rgb(Some(dot)), on.display_rgb(Some(dot)), "{mode:?} {dot:?}");
            }
            assert!(off.has(None) && on.has(None));
            for dot in HALVES {
                assert!(!off.has(Some(dot)) && on.has(Some(dot)), "{mode:?} {dot:?}");
            }
        }
    }

    /// A half is printed at the `ESC K 4`..`6` positions, not by two bands,
    /// and sits between its two inks in every channel; an override wins.
    #[test]
    fn halves_sit_between_their_inks_unless_overridden() {
        assert_eq!((Dot::Half12.positions(), Dot::Half13.positions(), Dot::Half23.positions()), (&[4][..], &[5][..], &[6][..]));
        for mode in [PaletteMode::Kcmy, PaletteMode::Kbry] {
            let palette = Palette::new(mode, &with_halves(PaletteSettings::default()), 1.0);
            for half in HALVES {
                let [a, b] = half.inks().unwrap();
                let (ink_a, ink_b) = (palette.display_rgb(Some(a)), palette.display_rgb(Some(b)));
                for (c, mixed) in palette.display_rgb(Some(half)).into_iter().enumerate() {
                    let (lo, hi) = (ink_a[c].min(ink_b[c]), ink_a[c].max(ink_b[c]));
                    assert!((lo..=hi).contains(&mixed), "{mode:?} {half:?} channel {c}: {mixed} outside {lo}..={hi}");
                }
            }

            let explicit = with_halves(PaletteSettings { half13: Some(Rgb::from_u8(9, 8, 7)), ..Default::default() });
            let overridden = Palette::new(mode, &explicit, 1.0);
            assert_eq!(overridden.display_rgb(Some(Dot::Half13)), [9, 8, 7]);
            assert_eq!(overridden.display_rgb(Some(Dot::Half12)), palette.display_rgb(Some(Dot::Half12)));
        }
    }

    /// A colour on a half's reference colour is matched to that half, not to
    /// a band or overprint.
    #[test]
    fn colours_at_a_half_are_matched_to_it() {
        for mode in [PaletteMode::Kcmy, PaletteMode::Kbry] {
            let palette = Palette::new(mode, &with_halves(PaletteSettings::default()), 1.0);
            for dot in HALVES {
                let [r, g, b] = palette.display_rgb(Some(dot));
                assert_eq!(palette.nearest(Rgb::from_u8(r, g, b)).dot, Some(dot), "{mode:?} {dot:?}");
            }
        }
    }
}
