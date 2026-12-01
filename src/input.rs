//! Turns an input file into a stream of 8-bit RGB rows, whatever its format.

use anyhow::{bail, Context, Result};
use png::{ColorType, Decoder, Reader, Transformations};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

/// An image delivered one row of RGB at a time (3 bytes per pixel, top row
/// first).
pub trait RowStream {
    fn width(&self) -> usize;
    fn height(&self) -> usize;
    /// Fills `out` (at least `width * 3` bytes) with the next row. `false`
    /// once all rows have been delivered.
    fn next_rgb_row(&mut self, out: &mut [u8]) -> Result<bool>;
}

/// Opens `path` as a row stream.
///
/// With `raw_dims`, the file is headerless 24-bit RGB of that width and
/// height. Otherwise the format follows the extension: `.png` is decoded row
/// by row, other formats the `image` crate knows are decoded whole first.
/// Transparency is composited over white paper.
pub fn open(path: &Path, raw_dims: Option<(usize, usize)>) -> Result<Box<dyn RowStream>> {
    if let Some((w, h)) = raw_dims {
        return Ok(Box::new(RawRgb24::open(path, w, h)?));
    }
    let ext = path.extension().and_then(|s| s.to_str()).map(|s| s.to_lowercase());
    match ext.as_deref() {
        Some("png") => Ok(Box::new(StreamingPng::open(path)?)),
        Some("rgb") => bail!("raw .rgb input requires <raw_width> and <raw_height>"),
        _ => Ok(Box::new(DecodedImage::open(path)?)),
    }
}

/// Resamples `src` to `width` x `height` by area averaging: each output pixel
/// is the average of the source area it covers, so shrinking blends detail
/// and enlarging repeats pixels. Streams one row at a time, holding a single
/// source row. Returns `src` untouched if the size already matches.
pub fn scaled(src: Box<dyn RowStream>, width: usize, height: usize) -> Box<dyn RowStream> {
    if (src.width(), src.height()) == (width, height) {
        return src;
    }
    Box::new(Scaled::new(src, width, height))
}

/// Composites one channel over white paper given its alpha.
fn over_white(c: u8, a: u8) -> u8 {
    let a = a as f32 / 255.0;
    ((c as f32 * a) + (255.0 * (1.0 - a))).round() as u8
}

struct RawRgb24 {
    reader: BufReader<File>,
    width: usize,
    height: usize,
    rows_read: usize,
}

impl RawRgb24 {
    fn open(path: &Path, width: usize, height: usize) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
        Ok(Self { reader: BufReader::with_capacity(64 * 1024, file), width, height, rows_read: 0 })
    }
}

impl RowStream for RawRgb24 {
    fn width(&self) -> usize {
        self.width
    }

    fn height(&self) -> usize {
        self.height
    }

    fn next_rgb_row(&mut self, out: &mut [u8]) -> Result<bool> {
        if self.rows_read >= self.height {
            return Ok(false);
        }
        let expected = self.width * 3;
        if out.len() < expected {
            bail!("row buffer too small");
        }
        self.reader.read_exact(&mut out[..expected])?;
        self.rows_read += 1;
        Ok(true)
    }
}

/// Row-by-row PNG reader. Palette, low-bit-depth gray and 16-bit images are
/// expanded to 8-bit by the decoder, so only four output layouts remain.
struct StreamingPng {
    reader: Reader<BufReader<File>>,
    width: usize,
    height: usize,
    color_type: ColorType,
}

impl StreamingPng {
    fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
        let mut decoder = Decoder::new(BufReader::with_capacity(64 * 1024, file));
        decoder.set_transformations(Transformations::EXPAND | Transformations::STRIP_16);
        let reader = decoder.read_info()?;
        let (color_type, _) = reader.output_color_type();
        let info = reader.info();
        Ok(Self {
            width: info.width as usize,
            height: info.height as usize,
            color_type,
            reader,
        })
    }
}

impl RowStream for StreamingPng {
    fn width(&self) -> usize {
        self.width
    }

    fn height(&self) -> usize {
        self.height
    }

    fn next_rgb_row(&mut self, out: &mut [u8]) -> Result<bool> {
        let Some(row) = self.reader.next_row()? else {
            return Ok(false);
        };
        let src = row.data();

        match self.color_type {
            ColorType::Rgb => out[..self.width * 3].copy_from_slice(&src[..self.width * 3]),
            ColorType::Rgba => {
                for (px, d) in src.chunks_exact(4).zip(out.chunks_exact_mut(3)) {
                    d[0] = over_white(px[0], px[3]);
                    d[1] = over_white(px[1], px[3]);
                    d[2] = over_white(px[2], px[3]);
                }
            }
            ColorType::Grayscale => {
                for (&v, d) in src.iter().zip(out.chunks_exact_mut(3)) {
                    d.fill(v);
                }
            }
            ColorType::GrayscaleAlpha => {
                for (px, d) in src.chunks_exact(2).zip(out.chunks_exact_mut(3)) {
                    d.fill(over_white(px[0], px[1]));
                }
            }
            ColorType::Indexed => bail!("PNG palette was not expanded"),
        }
        Ok(true)
    }
}

/// Any other format the `image` crate decodes (JPEG, BMP), held in memory.
struct DecodedImage {
    data: Vec<u8>,
    width: usize,
    height: usize,
    row: usize,
}

impl DecodedImage {
    fn open(path: &Path) -> Result<Self> {
        let img = image::ImageReader::open(path)?.decode()?;
        let rgba = img.to_rgba8();
        let (width, height) = (rgba.width() as usize, rgba.height() as usize);
        let data = rgba
            .pixels()
            .flat_map(|p| [over_white(p[0], p[3]), over_white(p[1], p[3]), over_white(p[2], p[3])])
            .collect();
        Ok(Self { data, width, height, row: 0 })
    }
}

impl RowStream for DecodedImage {
    fn width(&self) -> usize {
        self.width
    }

    fn height(&self) -> usize {
        self.height
    }

    fn next_rgb_row(&mut self, out: &mut [u8]) -> Result<bool> {
        if self.row >= self.height {
            return Ok(false);
        }
        let start = self.row * self.width * 3;
        out[..self.width * 3].copy_from_slice(&self.data[start..start + self.width * 3]);
        self.row += 1;
        Ok(true)
    }
}

/// See [`scaled`].
struct Scaled {
    src: Box<dyn RowStream>,
    width: usize,
    height: usize,
    src_height: usize,
    /// Per output column: its first source column and the weights of the
    /// consecutive source columns it averages (summing to 1).
    columns: Vec<(usize, Vec<f32>)>,
    raw: Vec<u8>,
    /// The source row at `cur_index`, already scaled to `width` (RGB, 0..=255).
    cur: Vec<f32>,
    cur_index: Option<usize>,
    /// Next output row to produce.
    next: usize,
    acc: Vec<f32>,
}

impl Scaled {
    fn new(src: Box<dyn RowStream>, width: usize, height: usize) -> Self {
        let (src_width, src_height) = (src.width(), src.height());
        let step = src_width as f64 / width as f64;
        let columns = (0..width)
            .map(|x| {
                let (lo, hi) = (x as f64 * step, (x + 1) as f64 * step);
                let first = lo.floor() as usize;
                let last = (hi.ceil() as usize).min(src_width);
                let weights = (first..last)
                    .map(|sx| ((hi.min((sx + 1) as f64) - lo.max(sx as f64)) / step) as f32)
                    .collect();
                (first, weights)
            })
            .collect();
        Self {
            raw: vec![0; src_width * 3],
            cur: vec![0.0; width * 3],
            acc: vec![0.0; width * 3],
            src,
            width,
            height,
            src_height,
            columns,
            cur_index: None,
            next: 0,
        }
    }

    /// Advances to source row `y` and scales it horizontally.
    fn load(&mut self, y: usize) -> Result<()> {
        while self.cur_index.map_or(true, |i| i < y) {
            if !self.src.next_rgb_row(&mut self.raw)? {
                bail!("image ended before its stated height");
            }
            self.cur_index = Some(self.cur_index.map_or(0, |i| i + 1));
        }
        for (out, (first, weights)) in self.cur.chunks_exact_mut(3).zip(&self.columns) {
            let mut sum = [0.0f32; 3];
            for (i, weight) in weights.iter().enumerate() {
                let px = &self.raw[(first + i) * 3..(first + i) * 3 + 3];
                for c in 0..3 {
                    sum[c] += px[c] as f32 * weight;
                }
            }
            out.copy_from_slice(&sum);
        }
        Ok(())
    }
}

impl RowStream for Scaled {
    fn width(&self) -> usize {
        self.width
    }

    fn height(&self) -> usize {
        self.height
    }

    fn next_rgb_row(&mut self, out: &mut [u8]) -> Result<bool> {
        if self.next >= self.height {
            return Ok(false);
        }
        let step = self.src_height as f64 / self.height as f64;
        let lo = self.next as f64 * step;
        let hi = if self.next + 1 == self.height { self.src_height as f64 } else { (self.next + 1) as f64 * step };

        self.acc.fill(0.0);
        let mut y = lo.floor() as usize;
        loop {
            // The same source row serves consecutive output rows when
            // enlarging, so only reload when the cursor moves on.
            if self.cur_index != Some(y) {
                self.load(y)?;
            }
            let overlap = (hi.min((y + 1) as f64) - lo.max(y as f64)).max(0.0) as f32;
            for (a, c) in self.acc.iter_mut().zip(&self.cur) {
                *a += c * overlap;
            }
            if (y + 1) as f64 >= hi - 1e-9 || y + 1 >= self.src_height {
                break;
            }
            y += 1;
        }

        let span = (hi - lo) as f32;
        for (o, a) in out.iter_mut().zip(&self.acc) {
            *o = (a / span + 0.5).clamp(0.0, 255.0) as u8;
        }
        self.next += 1;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufWriter;
    use std::path::PathBuf;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("iw2_input_{}_{name}", std::process::id()))
    }

    fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
        let path = temp_path(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Opens `path` through the public interface and reads every row.
    fn read_all(path: &Path, dims: Option<(usize, usize)>) -> (usize, usize, Vec<u8>) {
        let mut stream = open(path, dims).unwrap();
        let (w, h) = (stream.width(), stream.height());
        let mut row = vec![0u8; w * 3];
        let mut all = Vec::new();
        while stream.next_rgb_row(&mut row).unwrap() {
            all.extend_from_slice(&row);
        }
        (w, h, all)
    }

    struct PngCase {
        name: &'static str,
        width: u32,
        color: png::ColorType,
        depth: png::BitDepth,
        palette: Option<Vec<u8>>,
        data: Vec<u8>,
        expected: Vec<u8>,
    }

    fn write_png(case: &PngCase) -> PathBuf {
        let path = temp_path(case.name);
        let mut encoder = png::Encoder::new(BufWriter::new(File::create(&path).unwrap()), case.width, 1);
        encoder.set_color(case.color);
        encoder.set_depth(case.depth);
        if let Some(palette) = &case.palette {
            encoder.set_palette(palette.clone());
        }
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&case.data).unwrap();
        writer.finish().unwrap();
        path
    }

    #[test]
    fn every_png_colour_type_decodes_to_rgb() {
        use png::{BitDepth, ColorType};
        let cases = [
            PngCase {
                name: "rgb.png",
                width: 2,
                color: ColorType::Rgb,
                depth: BitDepth::Eight,
                palette: None,
                data: vec![10, 20, 30, 40, 50, 60],
                expected: vec![10, 20, 30, 40, 50, 60],
            },
            // Upper-case extension; the second pixel is fully transparent, so white paper.
            PngCase {
                name: "rgba.PNG",
                width: 2,
                color: ColorType::Rgba,
                depth: BitDepth::Eight,
                palette: None,
                data: vec![10, 20, 30, 255, 10, 20, 30, 0],
                expected: vec![10, 20, 30, 255, 255, 255],
            },
            PngCase {
                name: "gray.png",
                width: 2,
                color: ColorType::Grayscale,
                depth: BitDepth::Eight,
                palette: None,
                data: vec![0, 200],
                expected: vec![0, 0, 0, 200, 200, 200],
            },
            PngCase {
                name: "gray_alpha.png",
                width: 2,
                color: ColorType::GrayscaleAlpha,
                depth: BitDepth::Eight,
                palette: None,
                data: vec![100, 255, 100, 0],
                expected: vec![100, 100, 100, 255, 255, 255],
            },
            PngCase {
                name: "indexed.png",
                width: 2,
                color: ColorType::Indexed,
                depth: BitDepth::Eight,
                palette: Some(vec![255, 0, 0, 0, 0, 255]),
                data: vec![1, 0],
                expected: vec![0, 0, 255, 255, 0, 0],
            },
            // 16-bit keeps the high byte.
            PngCase {
                name: "gray16.png",
                width: 1,
                color: ColorType::Grayscale,
                depth: BitDepth::Sixteen,
                palette: None,
                data: vec![0x80, 0x00],
                expected: vec![0x80, 0x80, 0x80],
            },
            // 1-bit gray expands to full black and white.
            PngCase {
                name: "gray1.png",
                width: 2,
                color: ColorType::Grayscale,
                depth: BitDepth::One,
                palette: None,
                data: vec![0b1000_0000],
                expected: vec![255, 255, 255, 0, 0, 0],
            },
        ];

        for case in &cases {
            let path = write_png(case);
            let (w, h, rows) = read_all(&path, None);
            assert_eq!((w, h), (case.width as usize, 1), "{}", case.name);
            assert_eq!(rows, case.expected, "{}", case.name);
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn bmp_rows_come_out_top_first() {
        let path = temp_path("rows.bmp");
        // Top pixel red, bottom pixel blue (BMP stores rows bottom-up).
        let mut img = image::RgbImage::new(1, 2);
        img.put_pixel(0, 0, image::Rgb([255, 0, 0]));
        img.put_pixel(0, 1, image::Rgb([0, 0, 255]));
        img.save(&path).unwrap();

        let (w, h, rows) = read_all(&path, None);
        assert_eq!((w, h), (1, 2));
        assert_eq!(rows, [255, 0, 0, 0, 0, 255]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn jpeg_is_decoded_whole() {
        let path = temp_path("flat.jpg");
        image::RgbImage::from_pixel(8, 8, image::Rgb([200, 60, 60])).save(&path).unwrap();

        let (w, h, rows) = read_all(&path, None);
        assert_eq!((w, h), (8, 8));
        for px in rows.chunks_exact(3) {
            for (got, want) in px.iter().zip([200u8, 60, 60]) {
                assert!(got.abs_diff(want) <= 12, "pixel {px:?} too far from the source");
            }
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn raw_rgb_is_read_row_by_row() {
        let path = temp_file("rows.rgb", &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        let (w, h, rows) = read_all(&path, Some((2, 2)));
        assert_eq!((w, h), (2, 2));
        assert_eq!(rows, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn rgb_without_dimensions_is_rejected() {
        let path = temp_file("nodims.rgb", &[0; 3]);
        let err = open(&path, None).err().expect("should fail").to_string();
        assert!(err.contains("raw_width"), "got: {err}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn missing_file_is_an_error() {
        assert!(open(&temp_path("missing.png"), None).is_err());
    }

    /// Rows of gray pixels (one value per pixel) served as a row stream.
    struct Gray {
        rows: Vec<Vec<u8>>,
        next: usize,
    }

    impl RowStream for Gray {
        fn width(&self) -> usize {
            self.rows[0].len()
        }
        fn height(&self) -> usize {
            self.rows.len()
        }
        fn next_rgb_row(&mut self, out: &mut [u8]) -> Result<bool> {
            let Some(row) = self.rows.get(self.next) else { return Ok(false) };
            for (px, &v) in out.chunks_exact_mut(3).zip(row) {
                px.fill(v);
            }
            self.next += 1;
            Ok(true)
        }
    }

    /// Scales gray rows and returns the gray value of each output pixel.
    fn scale(rows: &[&[u8]], width: usize, height: usize) -> Vec<Vec<u8>> {
        let src = Box::new(Gray { rows: rows.iter().map(|r| r.to_vec()).collect(), next: 0 });
        let mut stream = scaled(src, width, height);
        assert_eq!((stream.width(), stream.height()), (width, height));
        let mut buf = vec![0u8; width * 3];
        let mut out = Vec::new();
        while stream.next_rgb_row(&mut buf).unwrap() {
            assert!(buf.chunks_exact(3).all(|px| px[0] == px[1] && px[1] == px[2]));
            out.push(buf.chunks_exact(3).map(|px| px[0]).collect());
        }
        out
    }

    #[test]
    fn same_size_is_passed_through() {
        assert_eq!(scale(&[&[1, 2], &[3, 4]], 2, 2), vec![vec![1, 2], vec![3, 4]]);
    }

    #[test]
    fn shrinking_averages_the_area_covered() {
        assert_eq!(scale(&[&[0, 200]], 1, 1), vec![vec![100]]);
        assert_eq!(scale(&[&[0], &[200]], 1, 1), vec![vec![100]]);
        // 3 -> 2 pixels: each output covers 1.5 source pixels.
        assert_eq!(scale(&[&[30, 60, 90]], 2, 1), vec![vec![40, 80]]);
        assert_eq!(scale(&[&[30], &[60], &[90]], 1, 2), vec![vec![40], vec![80]]);
    }

    #[test]
    fn enlarging_repeats_pixels() {
        assert_eq!(scale(&[&[10, 20]], 4, 1), vec![vec![10, 10, 20, 20]]);
        assert_eq!(scale(&[&[10], &[20]], 1, 4), vec![vec![10], vec![10], vec![20], vec![20]]);
    }

    #[test]
    fn rows_are_scaled_both_ways_at_once() {
        // 2x2 -> 1x1 averages all four pixels.
        assert_eq!(scale(&[&[0, 100], &[100, 200]], 1, 1), vec![vec![100]]);
    }
}
