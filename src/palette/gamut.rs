//! The set of colours a ribbon can approximate by dithering: the convex hull
//! of its palette. Internal to the palette module.

use super::{PaletteEntry, Rgb};

/// A simplex in 3-D colour space has at most 4 vertices.
const MAX_VERTICES: usize = 4;

/// One flat piece of the palette's convex hull: the simplex spanned by up to
/// four palette colours. Holds what's needed to project a colour onto the
/// affine hull of those colours and check the result lies inside the simplex.
#[derive(Clone)]
struct Simplex {
    base: [f64; 3],
    /// Vectors from `base` to the other vertices; only the first `n` are used.
    edges: [[f64; 3]; 3],
    /// Inverse of the Gram matrix of `edges` (top-left `n`x`n` block).
    inv_gram: [[f64; 3]; 3],
    n: usize,
}

/// `project` pulls a source colour into the hull, so that colours the ribbon
/// can't reach (e.g. saturated green on `kcmy`) dither between nearby palette
/// colours instead of collapsing to the single nearest one.
#[derive(Clone)]
pub struct Gamut {
    /// Ordered largest simplices first, so in-gamut colours exit early.
    simplices: Vec<Simplex>,
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Inverts the top-left `n`x`n` block of a symmetric Gram matrix, or `None`
/// if the vectors behind it are (nearly) linearly dependent.
fn invert_gram(g: [[f64; 3]; 3], n: usize) -> Option<[[f64; 3]; 3]> {
    const TOL: f64 = 1e-9;
    let mut inv = [[0.0; 3]; 3];
    match n {
        1 => {
            if g[0][0] <= 1e-12 {
                return None;
            }
            inv[0][0] = 1.0 / g[0][0];
        }
        2 => {
            let det = g[0][0] * g[1][1] - g[0][1] * g[1][0];
            if det <= TOL * g[0][0] * g[1][1] {
                return None;
            }
            inv[0][0] = g[1][1] / det;
            inv[0][1] = -g[0][1] / det;
            inv[1][0] = -g[1][0] / det;
            inv[1][1] = g[0][0] / det;
        }
        3 => {
            let c00 = g[1][1] * g[2][2] - g[1][2] * g[2][1];
            let c01 = g[1][2] * g[2][0] - g[1][0] * g[2][2];
            let c02 = g[1][0] * g[2][1] - g[1][1] * g[2][0];
            let det = g[0][0] * c00 + g[0][1] * c01 + g[0][2] * c02;
            if det <= TOL * g[0][0] * g[1][1] * g[2][2] {
                return None;
            }
            inv[0][0] = c00 / det;
            inv[0][1] = (g[0][2] * g[2][1] - g[0][1] * g[2][2]) / det;
            inv[0][2] = (g[0][1] * g[1][2] - g[0][2] * g[1][1]) / det;
            inv[1][0] = c01 / det;
            inv[1][1] = (g[0][0] * g[2][2] - g[0][2] * g[2][0]) / det;
            inv[1][2] = (g[0][2] * g[1][0] - g[0][0] * g[1][2]) / det;
            inv[2][0] = c02 / det;
            inv[2][1] = (g[0][1] * g[2][0] - g[0][0] * g[2][1]) / det;
            inv[2][2] = (g[0][0] * g[1][1] - g[0][1] * g[1][0]) / det;
        }
        _ => unreachable!("simplices have 1 to 3 edges"),
    }
    Some(inv)
}

impl Gamut {
    /// Builds a simplex for every affinely independent subset of 1 to 4
    /// palette colours. The nearest hull point to any outside colour is the
    /// projection onto one of them, so enumerating all of them is exact.
    pub fn new(palette: &[PaletteEntry]) -> Self {
        let pts: Vec<[f64; 3]> = palette
            .iter()
            .map(|e| [e.rgb.r as f64, e.rgb.g as f64, e.rgb.b as f64])
            .collect();

        let mut simplices = Vec::new();
        for mask in 1u32..(1 << palette.len()) {
            let idx: Vec<usize> = (0..palette.len()).filter(|i| mask >> i & 1 == 1).collect();
            if idx.len() > MAX_VERTICES {
                continue;
            }
            let base = pts[idx[0]];
            let n = idx.len() - 1;
            let mut edges = [[0.0; 3]; 3];
            for (e, &i) in edges.iter_mut().zip(&idx[1..]) {
                *e = [pts[i][0] - base[0], pts[i][1] - base[1], pts[i][2] - base[2]];
            }
            let mut gram = [[0.0; 3]; 3];
            for a in 0..n {
                for b in 0..n {
                    gram[a][b] = dot(edges[a], edges[b]);
                }
            }
            if n == 0 {
                simplices.push(Simplex { base, edges, inv_gram: [[0.0; 3]; 3], n });
            } else if let Some(inv_gram) = invert_gram(gram, n) {
                simplices.push(Simplex { base, edges, inv_gram, n });
            }
        }
        simplices.sort_by_key(|s| std::cmp::Reverse(s.n));
        Self { simplices }
    }

    /// The point of the palette's convex hull nearest to `c`; `c` itself if
    /// it is already inside.
    pub fn project(&self, c: Rgb) -> Rgb {
        const TOL: f64 = 1e-9;
        let x = [c.r as f64, c.g as f64, c.b as f64];
        let mut best = x;
        let mut best_dist = f64::INFINITY;

        for s in &self.simplices {
            let d = [x[0] - s.base[0], x[1] - s.base[1], x[2] - s.base[2]];
            let mut rhs = [0.0; 3];
            for (r, e) in rhs.iter_mut().zip(&s.edges[..s.n]) {
                *r = dot(*e, d);
            }
            // Barycentric weights of the projection (all but the base's).
            let mut lam = [0.0; 3];
            for i in 0..s.n {
                lam[i] = (0..s.n).map(|j| s.inv_gram[i][j] * rhs[j]).sum();
            }
            if lam[..s.n].iter().any(|&l| l < -TOL) || lam[..s.n].iter().sum::<f64>() > 1.0 + TOL {
                continue;
            }

            let mut q = s.base;
            for (l, e) in lam[..s.n].iter().zip(&s.edges) {
                for k in 0..3 {
                    q[k] += l * e[k];
                }
            }
            let dist = (0..3).map(|k| (x[k] - q[k]) * (x[k] - q[k])).sum::<f64>();
            if s.n == 3 && dist < 1e-6 {
                return c; // inside a tetrahedron, so inside the hull
            }
            if dist < best_dist {
                best_dist = dist;
                best = q;
            }
        }

        Rgb { r: best[0] as f32, g: best[1] as f32, b: best[2] as f32 }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{reference_colours, PaletteMode, PaletteSettings};
    use super::*;

    fn entries(mode: PaletteMode, halves: bool) -> Vec<PaletteEntry> {
        reference_colours(mode, &PaletteSettings { halves, ..Default::default() })
    }

    /// Reachable colours (palette entries and mixes of them) must pass
    /// through untouched; everything else must land on the hull no farther
    /// away than the nearest single palette colour.
    #[test]
    fn projection_is_nearest_point_of_palette_hull() {
        for (mode, halves) in [(PaletteMode::Kcmy, false), (PaletteMode::Kbry, false), (PaletteMode::Kcmy, true), (PaletteMode::Kbry, true)] {
            let palette = entries(mode, halves);
            let gamut = Gamut::new(&palette);

            for a in &palette {
                for b in &palette {
                    let mix = Rgb {
                        r: (a.rgb.r + b.rgb.r) / 2.0,
                        g: (a.rgb.g + b.rgb.g) / 2.0,
                        b: (a.rgb.b + b.rgb.b) / 2.0,
                    };
                    assert!(gamut.project(mix).dist_sq(mix) < 1e-3, "{mode:?} halves {halves}: reachable colour moved");
                }
            }

            for r in (0..=255).step_by(15) {
                for g in (0..=255).step_by(15) {
                    for b in (0..=255).step_by(15) {
                        let c = Rgb::from_u8(r, g, b);
                        let p = gamut.project(c);
                        let nearest = palette.iter().map(|e| c.dist_sq(e.rgb)).fold(f32::INFINITY, f32::min);
                        assert!(c.dist_sq(p) <= nearest + 1e-2, "{mode:?} halves {halves}: ({r},{g},{b}) projected farther than nearest palette colour");
                        assert!(gamut.project(p).dist_sq(p) < 1e-2, "{mode:?} halves {halves}: ({r},{g},{b}) projection is not inside the hull");
                    }
                }
            }
        }
    }
}
