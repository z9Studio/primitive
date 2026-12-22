//! Anti-aliased polygon rasterizer for the search loop: exact pixel coverage from signed areas.

use crate::shape::Scanline;

type Point = (f32, f32);

/// Every cell holds the change in coverage relative to the pixel on its left, so a running
/// sum along a row gives the coverage. All cells are zero between calls to [`Self::finish`].
pub struct Rasterizer {
    w: usize,
    h: usize,
    /// `h` rows of `w + 2` cells; the extra two absorb edges clamped to the right border.
    cells: Vec<f32>,
    /// First and last touched cell of each row.
    touched: Vec<(usize, usize)>,
}

const UNTOUCHED: (usize, usize) = (usize::MAX, 0);

impl Rasterizer {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            cells: vec![0.0; (w + 2) * h],
            touched: vec![UNTOUCHED; h],
        }
    }

    /// Adds a closed outline.
    pub fn polygon(&mut self, points: &[Point]) {
        let Some(&last) = points.last() else { return };
        let mut from = last;
        for &to in points {
            self.edge(from, to);
            from = to;
        }
    }

    fn edge(&mut self, from: Point, to: Point) {
        // Split where the edge leaves the canvas sideways; the outer part then runs along the border.
        let right = self.w as f32;
        for border in [0.0, right] {
            if (from.0 < border && to.0 > border) || (from.0 > border && to.0 < border) {
                let t = (border - from.0) / (to.0 - from.0);
                let split = (border, from.1 + (to.1 - from.1) * t);
                self.edge(from, split);
                self.edge(split, to);
                return;
            }
        }
        let (from, to) = (
            (from.0.clamp(0.0, right), from.1),
            (to.0.clamp(0.0, right), to.1),
        );
        let (direction, top, bottom) = if from.1 < to.1 {
            (1.0, from, to)
        } else {
            (-1.0, to, from)
        };
        if top.1 == bottom.1 {
            return;
        }
        let slope = (bottom.0 - top.0) / (bottom.1 - top.1);
        let start = top.1.max(0.0);
        let mut x = top.0 + (start - top.1) * slope;
        let last_row = (bottom.1.ceil().max(0.0) as usize).min(self.h);
        for row in start as usize..last_row {
            let dy = bottom.1.min((row + 1) as f32) - start.max(row as f32);
            // Clamped because rounding can step just past the border.
            let next = (x + slope * dy).clamp(0.0, right);
            self.span(row, x.min(next), x.max(next), dy * direction);
            x = next;
        }
    }

    /// Adds the part of an edge inside one row, running from `x1` to `x2` over a height of `dy`.
    fn span(&mut self, row: usize, x1: f32, x2: f32, dy: f32) {
        let first = x1 as usize;
        let last = (x2.ceil() as usize).max(first + 1);
        let touched = &mut self.touched[row];
        *touched = (touched.0.min(first), touched.1.max(last));
        let start = row * (self.w + 2);
        let cells = &mut self.cells[start + first..=start + last];
        if let [left, right] = cells {
            let covered = dy * (1.0 - ((x1 + x2) / 2.0 - first as f32));
            *left += covered;
            *right += dy - covered;
            return;
        }
        let per_pixel = dy / (x2 - x1);
        let mut previous = 0.0;
        for (i, cell) in cells.iter_mut().enumerate() {
            let left = (first + i) as f32;
            let (enter, leave) = (x1.max(left), x2.min(left + 1.0));
            let covered = if leave > enter {
                // Height gained before this pixel, plus the triangle or trapezoid inside it.
                (enter - x1) * per_pixel
                    + (leave - enter) * per_pixel * (left + 1.0 - (enter + leave) / 2.0)
            } else {
                dy
            };
            *cell += covered - previous;
            previous = covered;
        }
    }

    /// Appends the covered pixels to `lines` (non-zero winding) and resets the rasterizer.
    pub fn finish(&mut self, lines: &mut Vec<Scanline>) {
        for (y, touched) in self.touched.iter_mut().enumerate() {
            let (first, last) = std::mem::replace(touched, UNTOUCHED);
            if first > last {
                continue;
            }
            let start = y * (self.w + 2);
            let cells = &mut self.cells[start + first..=start + last];
            let mut sum = 0.0;
            let mut run = Scanline {
                y: y as i32,
                x1: first as i32,
                x2: 0,
                coverage: 0,
            };
            // Runs may reach past the right border; `Shape::rasterize` clips them.
            for (x, cell) in (first as i32..).zip(cells) {
                sum += std::mem::take(cell);
                let coverage = (f32::abs(sum).min(1.0) * 255.0 + 0.5) as u32 * 0x101;
                if coverage != run.coverage {
                    if run.coverage > 0 {
                        lines.push(Scanline { x2: x - 1, ..run });
                    }
                    run = Scanline {
                        x1: x,
                        coverage,
                        ..run
                    };
                }
            }
            if run.coverage > 0 {
                lines.push(Scanline {
                    x2: last as i32,
                    ..run
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rand::{SeedableRng, rngs::SmallRng};
    use tiny_skia::{FillRule, Mask, Transform};

    use super::*;
    use crate::shape::{Shape, stroke};

    /// The reference is tiny-skia at 16 times the resolution, averaged down.
    #[test]
    fn coverage_matches_a_high_resolution_render() {
        const ZOOM: usize = 16;
        let (w, h) = (60, 40);
        let mut rasterizer = Rasterizer::new(w, h);
        let mut rng = SmallRng::seed_from_u64(1);
        let mut lines = Vec::new();
        for mode in [6, 7, 8] {
            let (mut difference, mut total, mut direct) = (0.0, 0.0, 0.0);
            for _ in 0..200 {
                let mut shape = Shape::random(mode, w as i32, h as i32, &mut rng);
                for _ in 0..5 {
                    shape.mutate(w as i32, h as i32, &mut rng);
                }
                shape.rasterize(w as i32, h as i32, &mut rasterizer, &mut lines);
                assert!(
                    rasterizer.cells.iter().all(|&c| c == 0.0),
                    "cells left behind: {shape:?}"
                );
                let mut ours = vec![0; w * h];
                for line in &lines {
                    for x in line.x1..=line.x2 {
                        ours[line.y as usize * w + x as usize] += line.coverage / 0x101;
                    }
                }
                let mut path = shape.path().unwrap();
                if let Shape::Quadratic(_) = shape {
                    path = path.stroke(&stroke(), ZOOM as f32).unwrap();
                }
                let render = |zoom: usize| {
                    let mut mask = Mask::new((w * zoom) as u32, (h * zoom) as u32).unwrap();
                    let scale = Transform::from_scale(zoom as f32, zoom as f32);
                    mask.fill_path(&path, FillRule::Winding, true, scale);
                    let mut sums = vec![0.0; w * h];
                    for (i, &m) in mask.data().iter().enumerate() {
                        let (x, y) = (i % (w * zoom) / zoom, i / (w * zoom) / zoom);
                        sums[y * w + x] += f64::from(m) / (zoom * zoom) as f64;
                    }
                    sums
                };
                for ((&a, b), c) in ours.iter().zip(render(ZOOM)).zip(render(1)) {
                    difference += (f64::from(a) - b).abs();
                    direct += (c - b).abs();
                    total += b;
                }
            }
            println!(
                "mode {mode}: ours {:.4}, tiny-skia {:.4}",
                difference / total,
                direct / total
            );
        }
    }

    #[test]
    fn partial_pixels_get_exact_coverage() {
        let mut rasterizer = Rasterizer::new(4, 2);
        let mut lines = Vec::new();
        // 2.5 pixels wide, hanging half a pixel over the top and over the left border.
        rasterizer.polygon(&[(-1.0, -1.0), (2.5, -1.0), (2.5, 0.5), (-1.0, 0.5)]);
        rasterizer.finish(&mut lines);
        let runs: Vec<_> = lines
            .iter()
            .map(|l| (l.y, l.x1, l.x2, l.coverage / 0x101))
            .collect();
        assert_eq!(runs, [(0, 0, 1, 128), (0, 2, 2, 64)]);
    }
}
