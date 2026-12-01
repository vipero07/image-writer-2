# Glossary

- **Band**: one of the four ribbon stripes, `ESC K 0`..`ESC K 3`. Uninked paper is the absent band.
- **Palette**: the eight colours a ribbon prints by default (paper, four bands, three overprints), plus three halves with `--halves`, with any user overrides, in the space dithering works in.
- **Gamut**: the convex hull of the palette; colours outside it are pulled in before dithering.
- **Row stream**: an input image delivered one row of RGB at a time.
- **Stripe**: 8 dithered rows, the unit the print head strikes in graphics mode.
- **Stripe sink**: consumer of stripes. The printer sink emits ImageWriter bytes; the preview sink draws a PNG.
- **Pass**: one `ESC K` ribbon position (a band, or with halves a parked position) struck across a whole run of stripes (the whole image by default); the page is retracted before the next.
- **Gamma**: display gamma the dithering decodes under; 1 means dither encoded values as-is.
- **Job**: one run of the program: an input, the palette to dither to, and an output (file, serial port or preview).
- **Pitch**: the horizontal dot density the printer prints graphics at (72 to 160 dpi), chosen with a character-pitch command. Vertical density is always 72 dpi.
- **Print size**: the dot grid an image prints on, from its pixel size, its dpi and the pitch. Images are resampled to it before dithering.
- **Ribbon**: `kcmy` (Apple's cyan, magenta, yellow, black) or `kbry` (blue, red, yellow, black). Both use the same `ESC K` codes, so a ribbon only selects the palette colours.
- **Overprint**: orange (bands 1 and 2), green (1 and 3) or purple (2 and 3): one dot struck twice, once in each band's pass. Not the printer's `ESC K 4`..`6`; those are the halves.
- **Test strip**: the calibration chart (`test-strip`): one solid inch-square patch per palette colour, struck with raw `ESC K` codes so its printed colours can be measured and given back as palette overrides.
- **Half**: an optional colour (`--halves`) made by parking the ribbon between two bands (`ESC K 4`..`6`) so one strike hits part of each ink. Its own pass, unlike an overprint's two.
