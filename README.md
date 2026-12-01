# iw2_dither

Prints images on an Apple ImageWriter II colour ribbon, either Apple's cyan/magenta/yellow/black ribbon or a black/blue/red/yellow one. It resamples an image to the printer's dots, dithers it down to the colours the ribbon can print (paper, four bands and three overprints) and emits ImageWriter graphics commands. Write them to a `.prn` file, or stream them straight to a serial port.

## How it works

```
image ──► RGB rows ──► fit to dots ──► gamut map ──► Floyd–Steinberg ──► per-pixel band ──► 8-row stripe ──► 1-bit plane per band ──► bytes
 (PNG/JPEG/BMP/raw)   (pitch, --dpi)   (into palette hull)  (one row at a time)  (nearest palette colour)  (8 or 16 rows)    (one pass per band)     (file or serial)
```

1. **Decode to a raster.** PNG, JPEG and BMP are decoded to 8-bit RGB. Raw 24-bit RGB files are read as-is (see [Raw input](#raw-input)). Alpha is composited over white paper.
2. **Stream rows and fit the printer's dots.** PNGs and raw files are read one row at a time. JPEG and BMP are decoded fully into memory first, then fed row by row. Rows are resampled by area averaging to the printer's dot grid, whose horizontal and vertical densities differ (see [Size and pitch](#size-and-pitch)).
3. **Map into the gamut.** The ribbon can only approximate colours inside the convex hull of its palette colours (eight, or eleven with `--halves`) (what dithering can average to). Each source colour outside it is moved to the nearest point of the hull, so a colour like saturated green on `kcmy` dithers between cyan and yellow instead of collapsing to black. With `--gamma` set (see [Gamma](#gamma)), source and palette colours are first converted to light intensity, and steps 3 and 4 work on that.
4. **Quantize with Floyd–Steinberg.** Each pixel is snapped to the nearest palette colour by squared RGB distance. The error is pushed right (7/16) and to the three pixels below (3/16, 5/16, 1/16). Only the current row and the next row are held in memory. Diffusion runs left to right on every row (no serpentine scan).
5. **Cut into stripes.** The print head is 8 dots tall in graphics mode, 1/9 inch. At 72 dpi vertically (`--vertical-dpi 72`) every 8 dithered rows form one stripe; at the default 144 dpi every 16 do (see [Interlacing](#vertical-density-and-interlacing)).
6. **Split into 1-bit planes.** For each ribbon band (0–3) that has at least one dot in the stripe, the stripe becomes one byte per column: one bit per row, top row in the least significant bit (the Technical Reference: bit 0 is the top dot of the column, bit 7 the bottom). A set bit means "strike this dot with this band". Paper-coloured pixels set no bit in any plane; an overprint dot sets its bit in the planes of both its bands. A 16-row stripe splits into two such planes per band: row 2k goes to bit k of the first, row 2k+1 to bit k of the second.
7. **Print one band at a time.** The ribbon is not changed for every stripe. The stripes are kept, and each band is struck across the whole image (a pass) before the page is retracted for the next band. Bands go `ESC K 1`, `2`, `3`, then `0` (yellow, magenta or red, cyan or blue, black): the Technical Reference says to print yellow first so its band isn't contaminated by other inks. The byte stream is:

   | Bytes | Meaning |
   | --- | --- |
   | `ESC Z 80 00` | Once at the start: open the switch that adds a line feed after each carriage return |
   | `ESC T 16` | Once: line feed of 16/144 inch (8 dots), one stripe |
   | `ESC f` | Once: forward line feeding |
   | `ESC K n` | Per pass: select ribbon band `n` |
   | `ESC G nnnn` + `width` bytes | Per stripe (per head pass): graphics, `nnnn` = column count as 4 ASCII digits, then the column data for that band (skipped if the band has no ink in the pass) |
   | `CR` `LF` | Per stripe (per head pass): print the line and advance the paper |
   | `ESC T 01` after `CR`, then `LF` | 144 dpi vertical only: between a stripe's two passes, advance 1/144 inch |
   | `ESC T 15` after `CR`, then `LF` and `ESC T 16` | 144 dpi vertical only: after the second pass, advance the other 15/144 inch and restore the one-stripe line feed |
   | `ESC r`, one `LF` per stripe, `ESC f` | Between passes: retract the page to the top of the image |

An overprint (orange, green or purple) is made by striking one dot with two bands, one in each band's pass, so overprints cost no extra ribbon changes. See [Palettes](#palettes).

## Build

```
cargo build --release
```

The binary is `target/release/iw2_dither` (`.exe` on Windows).

## Usage

```
iw2_dither <input> <kcmy|kbry> [options] [raw_width raw_height]
```

`<input>` is a PNG, JPEG or BMP, or a headerless raw RGB file (see [Raw input](#raw-input)). `kcmy` or `kbry` is the ribbon loaded in the printer (see [Palettes](#palettes)); `krgb`, the name `kbry` was first documented under, still works.

`iw2_dither --help` is the option reference: every flag, its default and its conflicts. Options can go anywhere after the program name. The sections below explain what the options are for.

### Making a `.prn` file

```
iw2_dither photo.png kcmy -o photo.prn
```

With neither `-o` nor `--serial`, the bytes go to `out.prn`.

### Printing to a serial port

```
iw2_dither photo.png kcmy --serial COM3
iw2_dither photo.png kbry --serial /dev/ttyUSB0 --baud 9600 --hardware
```

`--serial` takes precedence over `-o`; when it is set, no file is written. The whole image is dithered first, then sent pass by pass.

The port is always opened as 8 data bits, no parity, 1 stop bit. Baud rate must match the printer. `--xon-xoff` and `--hardware` choose software or hardware flow control and are mutually exclusive; with neither there is no flow control, so the printer must keep up on its own. The tool does not set RTS/CTS or DTR itself beyond what the serial driver does.

#### Ribbon changes and retracting the page

Changing the ribbon band for every stripe would wear the mechanism, so the printer strikes one band across the whole image, retracts the page with reverse line feeds, and strikes the next band over the same rows. A photo needs about as many ribbon changes as it has bands (at most 4), not one per stripe.

This needs the paper to feed backwards accurately. The Technical Reference does not guarantee reverse feeding once the bottom edge of a form has left the tractor, or a cut sheet has passed the pressure roller. A SheetFeeder retracts at most 1/2 inch. For that case, `--pass-rows 32` strikes 32 rows (4 stripes at 72 dpi vertically, 2 at 144; under 1/2 inch either way) in one band, retracts, and repeats the passes for the next 32 rows; the ribbon then changes once per band per 32 rows. `--pass-rows` accepts any number of rows and rounds down to whole stripes (8 rows each at 72 dpi vertically, 16 at 144), at least one.

#### USB to RS-232/RS-422 adapters

The tool talks to whatever serial port the OS exposes, so a USB adapter works if the OS shows it as a port (`COMx` on Windows, `/dev/ttyUSB*` on Linux, `/dev/cu.*` on macOS). The ImageWriter II's serial connector is a Mini DIN-8, so you need an adapter and cable with the right wiring for it. Match the baud rate and flow control to the printer's configuration and the cable's handshake lines.

#### Sending an existing `.prn`

A `.prn` is plain printer bytes, so you can generate it once and send it later with any tool that writes raw bytes to the port, for example on Windows:

```
mode COM3 BAUD=9600 PARITY=N DATA=8 STOP=1
copy /b photo.prn COM3
```

### Palettes

The ribbon has four bands, selected with `ESC K 0`–`3`. Two ribbons are supported and both are driven with the same codes: `kcmy`, Apple's cyan/magenta/yellow/black ribbon, and `kbry`, a black/blue/red/yellow ribbon whose blue answers to the cyan code and red to the magenta code. Pixels are matched to the nearest of eight colours: unprinted paper, the four bands, and three overprints.

| Band (`ESC K n`) | `kcmy` | `kbry` |
| --- | --- | --- |
| – (paper) | white `255,255,255` | white `255,255,255` |
| 0 | black `20,20,20` | black `20,20,20` |
| 1 | yellow `255,242,0` | yellow `255,242,0` |
| 2 | magenta `236,0,140` | red `225,30,30` |
| 3 | cyan `0,174,239` | blue `30,85,235` |

**Overprints.** The program can strike one dot with two bands: orange (bands 1 and 2), green (bands 1 and 3) and purple (bands 2 and 3). They reach colours the bands alone can't: on `kcmy` real reds, oranges, greens and blues; on `kbry` oranges, greens and purples. The program makes them itself, by striking the dot in both bands' passes, so they cost no extra ribbon moves. (They are not the printer's `ESC K 4`–`6`, which park the ribbon between two bands; see [Halves](#halves---halves-optional).)

What an overprint looks like depends on the two inks, and the program only estimates it: the product of the two ink colours (as if each were a filter), lightened by 20% because the second ink only partly covers the first. With the default ink colours that gives:

| Overprint | `kcmy` | `kbry` |
| --- | --- | --- |
| orange (bands 1 + 2) | `240,51,51` | `231,74,51` |
| green (bands 1 + 3) | `51,183,51` | `75,116,51` |
| purple (bands 2 + 3) | `51,51,156` | `72,59,73` |

An overprint's two bands strike at different times, not together: the first band's pass puts down its half of the dot, the page is retracted, and the second band's pass strikes the same dot later (yellow first, then magenta or red, then cyan or blue). That keeps the ribbon changes at four per image, but the two halves line up only as well as the printer's reverse line feed does.

To replace the estimates with real colours, print the calibration chart and measure it (`test-strip`, below), then pass the results as `--orange`, `--green` and `--purple`. They apply to whichever ribbon you selected, like `--band1`–`--band3`. The `kbry` green and purple are the ones most worth measuring: with no cyan or green ink, greens and turquoise on that ribbon depend almost entirely on how bright yellow-over-blue really prints.

#### Halves: `--halves` (optional)

The printer can also park the ribbon between two bands (`ESC K 4`, `5` and `6`, between bands 1 and 2, 1 and 3, and 2 and 3) so a dot is struck by part of each ink. `--halves` adds those three positions to the palette as three more colours, which are lighter tints of the inks they sit between. They are **off by default**: with the flag absent the program sends exactly the same bytes as before, and never uses `ESC K 4`–`6`.

```
iw2_dither photo.png kcmy --halves -o photo.prn
```

What they do and cost, measured on the test photos:

- **Smoother dithering.** The halves add in-between tints, so the dithering needs fewer speckled dots, and the local average error dropped by 5–25% on most photos (it rose slightly on one `kbry` photo).
- **No new colours.** The halves lie inside the range the bands and overprints already reach, so colours that were unreachable before (kbry turquoise, say) stay unreachable.
- **More ribbon moves.** Each image uses up to seven ribbon positions instead of four, so a photo goes from 4 ribbon changes and 3 page retracts to 7 and 6. That is the extra ribbon movement `--halves` costs, and why it is opt-in. The printed file grows by about 70%.
- **Strike order.** Positions run in the order band 1, halves 1+2 and 1+3, band 2, half 2+3, band 3, black, so every position that uses yellow goes before the others.

The program only estimates what a half looks like: the average light of its two inks. With the default ink colours:

| Half | `kcmy` | `kbry` |
| --- | --- | --- |
| bands 1 + 2 | `246,177,102` | `241,177,22` |
| bands 1 + 3 | `186,211,174` | `187,184,171` |
| bands 2 + 3 | `172,127,197` | `165,65,172` |

Whether the head really lands midway, and what ink it picks up there, is unmeasured. `test-strip --halves` prints the three halves on a second row of the chart so you can measure them, and `--half12`, `--half13` and `--half23` replace the estimates (they are only accepted together with `--halves`).

The two ribbons differ only in reference colours; the commands emitted are identical. The dithering is the same too, but what each can reach is not: a `kbry` ribbon has no cyan, magenta or green band, so turquoise prints as a deeper blue and magentas lean red; a `kcmy` ribbon has no true red or blue band, so those come from overprints. In both cases colours the ribbon can't reach are pulled to the nearest reachable colour first, and the dots then average to that. Bands are struck lightest ink first so a band isn't contaminated by ink already on the paper: `ESC K 1`, `2`, `3`, then black (`0`). Real ribbons vary with age and ink, so `--white`, `--black` and `--band1`–`--band3` replace a reference colour (`R,G,B` or `#RRGGBB`) to make dithering match what the ribbon actually prints:

```
iw2_dither photo.png kcmy -o photo.prn --white "#f4f1e8" --band3 0,160,225 --green 40,170,60
```

#### Measuring your ribbon: `test-strip`

```
iw2_dither test-strip kbry --serial COM3
iw2_dither test-strip kcmy -o strip.prn
```

`test-strip` prints one solid one-inch patch for each colour the ribbon can print, left to right: paper (nothing printed), black, band 1, band 2, band 3, orange, green, purple. With `--halves` a second row follows with the three halves (between bands 1 and 2, 1 and 3, 2 and 3), after a gap. The patches are struck with the raw `ESC K` codes rather than dithered, so they show what each band, overprint and half really looks like whatever the palette says, and the overprint patches are printed the same way a photo's are (two passes with the page retracted between). It takes the same ribbon, output (`-o`, `--serial`, `--preview`), `--pitch`, `--pass-rows` and palette options as printing an image; `--preview` draws the palette's current estimates.

Scan or photograph the print under even light, read the colour in the middle of each patch, and give the three overprints (and any band that looks off) back as `--orange 240,60,50`, `--green 60,170,60`, `--purple 90,60,150`. If you use `--halves`, do the same for the halves with `--half12`, `--half13` and `--half23`.

### Raw input

Giving two numbers after the options treats the input as raw 24-bit RGB (no header, row-major, 3 bytes per pixel) of that size, whatever the file extension:

```
iw2_dither frame.rgb kcmy -o frame.prn 640 480
```

A `.rgb` file without dimensions is an error.

### Size and pitch

The printer's dots are not square unless you ask for it. Horizontally the density is set by a character-pitch command, one of 72, 80, 96, 107, 120, 136, 144 or 160 dpi (ImageWriter II Technical Reference, Table 8-2). `--pitch <DPI>` chooses it (default 72) and the matching command is sent before the graphics, so the printer is in the density the image was prepared for. A line holds 8 inches of dots: 576 at 72 dpi, 1152 at 144, 1280 at 160. An image that needs more is rejected. Vertically the density is 144 dpi by default or 72 dpi, set by `--vertical-dpi` (see [below](#vertical-density-and-interlacing)). Dots are square when the two match, for example `--pitch 144` with the default vertical density.

Before dithering, the image is resampled to the printer's dot grid:

- By default each pixel column becomes one dot and rows are scaled by vertical dpi / pitch, so the picture keeps its proportions (rows double at the defaults, 144 down against 72 across, and halve at `--pitch 144 --vertical-dpi 72`).
- `--dpi <DPI>` gives the image's own resolution so it prints at its true size: columns scale by pitch/dpi and rows by vertical dpi/dpi. A 300 dpi image 8 inches wide and 6 tall comes out as 576 x 864 dots at the defaults, or 576 x 432 with `--vertical-dpi 72`.

```
iw2_dither photo.png kcmy --pitch 144 -o photo.prn
iw2_dither scan.png kbry --dpi 300 --vertical-dpi 72 -o scan.prn
```

The resolution stored inside image files is not read; pass `--dpi`. Resampling averages the stored colour values, before any `--gamma` decoding. `--preview` draws one pixel per dot, so unless the pitch and vertical density match the preview looks stretched or squashed compared with the print.

#### Vertical density and interlacing

The head's 8 pins are 1/72 inch apart, so one pass over a stripe prints 72 dpi down. At the default `--vertical-dpi 144` each stripe is 16 rows and the head strikes it twice per ribbon band: first the even rows (one per pin), then, with the paper advanced 1/144 inch, the odd rows, which land halfway between the pins' first dots. The rest of the stripe's 1/9 inch is then fed (15/144 inch) and the line feed restored, so stripes, passes and retracts line up exactly as at 72 dpi.

Dither error then diffuses over twice the rows, and neighbouring dots of different inks can sit half a row apart, which mixes colours more finely than overprinting alone. The cost: twice the line feeds per pass, and the paper has to feed 1/144 inch accurately and repeatably. If you see banding or gaps between the two row sets, or printed dots overlap into mud on your paper, use `--vertical-dpi 72`, which sends the same bytes this program sent before the option existed. `--pass-rows` counts dithered rows, so a 144 dpi stripe is 16 of them.

### Gamma

By default the dithering averages the encoded RGB values straight from the file. Those values are roughly the light intensity raised to 1/2.2, so a mid gray is matched by printing about half the dots, which gives far more light than the source had, so midtones come out too pale. `--gamma <G>` converts source and palette colours to light intensity (`value^G`) before dithering, so the dots printed average the right amount of light. `2.2` approximates sRGB; the default, 1, does nothing.

```
iw2_dither photo.png kcmy --gamma 2.2 -o photo.prn
```

`--preview` shows the effect (it draws the palette colours as they are), so compare previews with and without. Real ink spreads and overlaps on paper, so a lower value than 2.2 may suit your printer better; I haven't tested this on paper.

### Previewing without a printer

```
iw2_dither photo.png kcmy --preview preview.png
```

Runs the same dithering pipeline as printing, but writes a PNG where every dot is drawn in its palette colour (paper, black, and the three band colours) instead of producing printer bytes. The preview is one pixel per dot, so it shows exactly which band strikes which dot. Palette overrides change the preview colours too, so you can tune them against a real print. `--preview` can't be combined with `--serial` or `-o`.

## Limits and caveats

- Images are resampled to the printer's dots (see [Size and pitch](#size-and-pitch)). A line holds 8 inches of dots at most; wider images are rejected.
- The output sets the pitch, the line feed to one stripe (briefly 1/144 inch and 15/144 inch within a stripe at 144 dpi vertically), forward feeding, and no line feed after a carriage return. It sends no printer reset, so the printer should be online with a colour ribbon installed.
- Passes line up through reverse line feeds, so a printer that slips when retracting will show colour fringes.
- Untested on real hardware. The command codes, the graphics byte layout (bit 0 is the top dot) and the colour and retract behaviour follow the ImageWriter II Technical Reference, but nothing has been printed. That includes the 1/144 inch `ESC T` feeds behind the default 144 dpi vertical density: whether the printer's paper feed lands them accurately enough is unmeasured, and `--vertical-dpi 72` avoids them. The reference defines only the cyan/magenta/yellow/black ribbon (`ESC K 0` black, `1` yellow, `2` magenta, `3` cyan); `kbry` is assumed to answer to the same codes, with blue in place of cyan and red in place of magenta.

## Source layout

| Module | Owns |
| --- | --- |
| `cli` | Flags and their conflict rules; produces one `Job`. |
| `job` | Runs a `Job`: opens the input, fits it to the printer's dots, builds the file, serial or preview stripe sink, and dithers into it. |
| `input` | Opening a file as rows of RGB: raw, PNG (streamed), other formats (decoded whole), alpha over white; area-averaging resampler. |
| `setup` | `PrinterSetup`: the horizontal pitch, the vertical density (72, or 144 by interlacing two passes) and the pass length; the dot grid an image of a given size and dpi prints on; stripe geometry. |
| `palette` | Reference colours for both ribbons, the `Dot` type (bands, overprints, halves) and the `ESC K` positions each is struck at, overrides, strike order, gamma decoding, the reachable gamut (`palette/gamut`), nearest colour. |
| `dither` | Floyd–Steinberg over a row stream, pushing rows into a `StripeWriter`. |
| `chart` | The calibration chart: one solid patch per palette colour, struck with raw `ESC K` codes. |
| `stripe` | The `Stripe` of dithered rows, the `StripeWriter` that cuts a row stream into stripes, and the stripe sinks: `Printer` (ImageWriter bytes) and `Preview` (PNG). |

## License

MIT; see `LICENSE`. The photos in `tests/data` are public domain or CC0 and are credited in `tests/data/README.md`.
