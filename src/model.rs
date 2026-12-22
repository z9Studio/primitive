//! The search: finds one shape at a time that brings the canvas closest to the target.

use std::{
    ops::Range,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use rand::{RngExt, rngs::SmallRng};
use serde::{Deserialize, Serialize};
use tiny_skia::{Color, FillRule, Paint, Pixmap, Transform};

use crate::raster::Rasterizer;
use crate::shape::{self, Scanline, Shape};

/// Hill climbs per step, shared between the workers.
const CLIMBS: usize = 16;
/// Random shapes tried to find the start of each climb.
const RANDOM_TRIES: usize = 1000;
/// The random tries of each climb are handed out in this many parts, so that fast cores do not
/// sit idle while slow ones finish.
const PARTS: usize = 4;
/// A climb ends after this many mutations in a row without improvement.
const MAX_AGE: usize = 100;
/// The same limit for the final climb of the winning shape, which runs on a single thread.
const FINAL_MAX_AGE: usize = 30;

type Rgba = [u8; 4];

/// Wider canvases could overflow the 32-bit row sums in [`Canvas::sums`].
const MAX_WIDTH: u32 = 10_000;

/// The target and what has been drawn so far, at working resolution (premultiplied RGBA).
struct Canvas {
    w: i32,
    h: i32,
    target: Vec<Rgba>,
    current: Vec<Rgba>,
    /// Sum of squared differences between `target` and `current`.
    error: i64,
    /// Running totals along each row, `w + 1` per row starting at zero, so that the total over
    /// any run of pixels is one subtraction. With `c` the current color and `d` what it lacks to
    /// reach the target: `d` (r, g, b), `c` (r, g, b), `d * c` and `c * c`.
    sums: Vec<[i32; 8]>,
}

impl Canvas {
    fn new(w: i32, h: i32, target: Vec<Rgba>, background: Rgba) -> Self {
        let current = vec![premultiply(background); target.len()];
        let error = target
            .iter()
            .zip(&current)
            .map(|(&t, &c)| i64::from(distance(t, c)))
            .sum();
        let sums = vec![[0; 8]; (w as usize + 1) * h as usize];
        let mut canvas = Self {
            w,
            h,
            target,
            current,
            error,
            sums,
        };
        canvas.update_sums(0..h as usize);
        canvas
    }

    fn update_sums(&mut self, rows: Range<usize>) {
        let w = self.w as usize;
        for y in rows {
            let pixels = y * w..(y + 1) * w;
            let sums = &mut self.sums[y * (w + 1) + 1..(y + 1) * (w + 1)];
            let mut total = [0; 8];
            for ((t, c), sum) in self.target[pixels.clone()]
                .iter()
                .zip(&self.current[pixels])
                .zip(sums)
            {
                for k in 0..3 {
                    let c = i32::from(c[k]);
                    let d = i32::from(t[k]) - c;
                    total[k] += d;
                    total[k + 3] += c;
                    total[6] += d * c;
                    total[7] += c * c;
                }
                *sum = total;
            }
        }
    }

    /// The color that best fits the target when painted over `lines` with `alpha`, and how much
    /// that changes the error (negative is better). Ignores rounding and the alpha channel.
    fn fit(&self, lines: &[Scanline], alpha: u8) -> (Rgba, f64) {
        // Painting `k` at opacity `a` leaves a difference of `(d + a * c) - a * k` per pixel.
        // Squared and summed, that is a quadratic in `k` with these coefficients.
        let mut linear = [0.0; 3];
        let (mut quadratic, mut constant) = (0.0, 0.0);
        let opacity = f64::from(alpha) / (255.0 * 65535.0);
        // Runs with the same coverage are added up as integers first, which is much faster.
        for lines in lines.chunk_by(|a, b| a.coverage == b.coverage) {
            let mut sum = [0i64; 8];
            let mut count = 0;
            for line in lines {
                let row = line.y as usize * (self.w as usize + 1);
                let from = &self.sums[row + line.x1 as usize];
                let to = &self.sums[row + line.x2 as usize + 1];
                for k in 0..8 {
                    sum[k] += i64::from(to[k] - from[k]);
                }
                count += line.x2 - line.x1 + 1;
            }
            let sum = sum.map(|s| s as f64);
            let a = opacity * f64::from(lines[0].coverage);
            for k in 0..3 {
                linear[k] += a * (sum[k] + a * sum[k + 3]);
            }
            constant += a * (2.0 * sum[6] + a * sum[7]);
            quadratic += a * a * f64::from(count);
        }
        if quadratic == 0.0 {
            return ([0; 4], 0.0);
        }
        let mut change = constant;
        let [r, g, b] = linear.map(|linear| {
            let color = (linear / quadratic).round().clamp(0.0, 255.0);
            change += color * (color * quadratic - 2.0 * linear);
            color as u8
        });
        ([r, g, b, alpha], change)
    }

    fn paint(&mut self, lines: &[Scanline], color: Rgba) {
        let w = self.w as usize;
        for line in lines {
            let over = blend(color, line.coverage);
            let row = line.y as usize * w;
            let run = row + line.x1 as usize..=row + line.x2 as usize;
            for (&t, c) in self.target[run.clone()].iter().zip(&mut self.current[run]) {
                let new = over(*c);
                self.error += i64::from(distance(t, new) - distance(t, *c));
                *c = new;
            }
        }
        let rows = lines.iter().map(|line| line.y as usize);
        if let (Some(first), Some(last)) = (rows.clone().min(), rows.max()) {
            self.update_sums(first..last + 1);
        }
    }
}

fn premultiply([r, g, b, a]: Rgba) -> Rgba {
    let scale = |c: u8| (u32::from(c) * u32::from(a) / 255) as u8;
    [scale(r), scale(g), scale(b), a]
}

/// Squared distance between two pixels.
fn distance(a: Rgba, b: Rgba) -> i32 {
    (0..4)
        .map(|k| (i32::from(a[k]) - i32::from(b[k])).pow(2))
        .sum()
}

/// Source-over compositing of `color` at 16-bit `coverage` onto a premultiplied pixel.
fn blend([r, g, b, a]: Rgba, coverage: u32) -> impl Fn(Rgba) -> Rgba {
    const M: u32 = 0xffff;
    let opacity = u32::from(a) * 0x101 * coverage / M;
    let source = [r, g, b, 255].map(|c| u32::from(c) * opacity + M / 2);
    move |pixel| {
        std::array::from_fn(|k| ((u32::from(pixel[k]) * (M - opacity) + source[k]) / M) as u8)
    }
}

#[derive(Clone, Copy)]
struct Candidate {
    shape: Shape,
    alpha: u8,
    /// How much painting it changes the error; negative is better.
    change: f64,
}

/// How carefully to measure a candidate.
#[derive(Clone, Copy)]
enum Detail {
    /// Without anti-aliasing, several times faster.
    Sketch,
    /// The way it will be painted.
    Exact,
}

/// What to search for in one step.
#[derive(Clone, Copy, Debug)]
pub struct Search {
    /// 0 for any shape, otherwise a single kind (see [`crate::MAX_MODE`]).
    pub mode: u8,
    /// `None` lets the search choose the opacity of each shape.
    pub alpha: Option<u8>,
    /// Extra shapes to derive from the one found, using a reduced search.
    pub repeat: usize,
}

struct Worker {
    rng: SmallRng,
    raster: Rasterizer,
    lines: Vec<Scanline>,
    evaluations: u64,
    trace: bool,
}

impl Worker {
    fn evaluate(&mut self, canvas: &Canvas, detail: Detail, shape: Shape, alpha: u8) -> Candidate {
        self.evaluations += 1;
        let (raster, lines) = (&mut self.raster, &mut self.lines);
        match detail {
            Detail::Sketch => shape.sketch(canvas.w, canvas.h, raster, lines),
            Detail::Exact => shape.rasterize(canvas.w, canvas.h, raster, lines),
        }
        let (_, change) = canvas.fit(lines, alpha);
        Candidate {
            shape,
            alpha,
            change,
        }
    }

    /// The best of one part of the random tries, ranked by their sketches.
    fn random(&mut self, canvas: &Canvas, search: Search) -> Option<Candidate> {
        let alpha = search.alpha.unwrap_or(128);
        best_of((0..RANDOM_TRIES / PARTS).map(|_| {
            let shape = Shape::random(search.mode, canvas.w, canvas.h, &mut self.rng);
            self.evaluate(canvas, Detail::Sketch, shape, alpha)
        }))
    }

    /// Mutates `best`, whose `change` must have been measured at the same `detail`, until it
    /// stops improving.
    fn climb(
        &mut self,
        canvas: &Canvas,
        detail: Detail,
        search: Search,
        max_age: usize,
        mut best: Candidate,
    ) -> Candidate {
        let mut age = 0;
        while age < max_age {
            let Candidate {
                mut shape,
                mut alpha,
                ..
            } = best;
            shape.mutate(canvas.w, canvas.h, &mut self.rng);
            if search.alpha.is_none() {
                let moved = i32::from(alpha) + self.rng.random_range(-10..=10);
                alpha = moved.clamp(1, 255) as u8;
            }
            let next = self.evaluate(canvas, detail, shape, alpha);
            if next.change < best.change {
                best = next;
                age = 0;
            } else {
                age += 1;
            }
        }
        best
    }

    /// Works on the queue until it is empty. Returns the best result, if any.
    fn search(&mut self, canvas: &Canvas, search: Search, queue: &Queue) -> Option<Candidate> {
        let mut best = None;
        loop {
            let part = queue.next.fetch_add(1, Ordering::Relaxed);
            let Some(starts) = queue.starts.get(part / PARTS) else {
                return best;
            };
            let found = self.random(canvas, search);
            let start = {
                let mut starts = starts.lock().expect("search thread panicked");
                starts.extend(found);
                if starts.len() < PARTS {
                    continue;
                }
                best_of(starts.drain(..)).expect("all parts are in")
            };
            // This was the last part, so the climb can begin.
            let Candidate { shape, alpha, .. } =
                self.climb(canvas, Detail::Sketch, search, MAX_AGE, start);
            let end = self.evaluate(canvas, Detail::Exact, shape, alpha);
            if self.trace {
                let score = |c: Candidate| rms(canvas, canvas.error + c.change as i64);
                let (from, to) = (score(start), score(end));
                eprintln!("  {RANDOM_TRIES}x random: {from:.6} -> {MAX_AGE}x hill climb: {to:.6}");
            }
            best = best_of(best.into_iter().chain([end]));
        }
    }
}

/// The work of one step, shared between the workers.
#[derive(Default)]
struct Queue {
    /// The next part to hand out, over all climbs.
    next: AtomicUsize,
    /// Where each climb could start: one candidate per finished part.
    starts: [Mutex<Vec<Candidate>>; CLIMBS],
}

fn best_of(candidates: impl Iterator<Item = Candidate>) -> Option<Candidate> {
    candidates.min_by(|a, b| a.change.total_cmp(&b.change))
}

/// Root-mean-square error, from 0 (identical) to 1.
fn rms(canvas: &Canvas, error: i64) -> f64 {
    (error.max(0) as f64 / (canvas.target.len() * 4) as f64).sqrt() / 255.0
}

/// A shape on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placed {
    pub shape: Shape,
    /// Red, green, blue and opacity.
    pub color: [u8; 4],
    /// The [`Model::score`] once the shape was added.
    pub score: f64,
}

/// A picture in progress.
pub struct Model {
    canvas: Canvas,
    background: Rgba,
    /// Output pixels per working pixel.
    scale: f32,
    /// The picture at output size, with the first `drawn` shapes on it.
    output: Pixmap,
    drawn: usize,
    shapes: Vec<Placed>,
    workers: Vec<Worker>,
}

impl Model {
    /// `background` defaults to the average color of `target`; `size` is the longer output side.
    ///
    /// # Errors
    ///
    /// Fails if `target` or the output is empty or too large.
    pub fn new(
        target: &RgbaImage,
        background: Option<Rgba>,
        size: u32,
        workers: usize,
        trace: bool,
    ) -> Result<Self> {
        let (w, h) = target.dimensions();
        ensure!(w > 0 && h > 0, "input image is empty");
        ensure!(workers > 0, "at least one worker is needed");
        ensure!(
            w <= MAX_WIDTH,
            "input is wider than {MAX_WIDTH} pixels, shrink it first (-r)"
        );
        let target: Vec<Rgba> = target.pixels().map(|p| premultiply(p.0)).collect();
        let background = background.unwrap_or_else(|| {
            let average = |k: usize| {
                (target.iter().map(|p| u64::from(p[k])).sum::<u64>() / target.len() as u64) as u8
            };
            [average(0), average(1), average(2), 255]
        });
        let scale = f64::from(size) / f64::from(w.max(h));
        let side = |s: u32| ((f64::from(s) * scale) as u32).max(1);
        let mut output = Pixmap::new(side(w), side(h)).context("output size is too large")?;
        fill(&mut output, background);

        let workers = (0..workers)
            .map(|_| Worker {
                rng: rand::make_rng(),
                raster: Rasterizer::new(w as usize, h as usize),
                lines: Vec::new(),
                evaluations: 0,
                trace,
            })
            .collect();
        Ok(Self {
            canvas: Canvas::new(w as i32, h as i32, target, background),
            background,
            scale: scale as f32,
            output,
            drawn: 0,
            shapes: Vec::new(),
            workers,
        })
    }

    /// How far the picture is from the target: 0 is identical, 1 the opposite.
    #[must_use]
    pub fn score(&self) -> f64 {
        rms(&self.canvas, self.canvas.error)
    }

    /// Adds the best shape found, plus up to `search.repeat` variations of it.
    /// Returns how many shapes were evaluated.
    pub fn step(&mut self, search: Search) -> u64 {
        let (canvas, queue) = (&self.canvas, &Queue::default());
        let mut best = thread::scope(|scope| {
            let searches: Vec<_> = self
                .workers
                .iter_mut()
                .map(|worker| scope.spawn(move || worker.search(canvas, search, queue)))
                .collect();
            let found = searches
                .into_iter()
                .filter_map(|s| s.join().expect("search thread panicked"));
            best_of(found).expect("some worker finishes each climb")
        });
        best = self.workers[0].climb(&self.canvas, Detail::Exact, search, FINAL_MAX_AGE, best);
        self.add(best);
        for _ in 0..search.repeat {
            // Painted already, so only a variation that lowers the error further will do.
            best.change = 0.0;
            best = self.workers[0].climb(&self.canvas, Detail::Exact, search, MAX_AGE, best);
            if best.change == 0.0 {
                break;
            }
            self.add(best);
        }
        self.workers
            .iter_mut()
            .map(|w| std::mem::take(&mut w.evaluations))
            .sum()
    }

    fn add(&mut self, Candidate { shape, alpha, .. }: Candidate) {
        let Worker { raster, lines, .. } = &mut self.workers[0];
        shape.rasterize(self.canvas.w, self.canvas.h, raster, lines);
        let (color, _) = self.canvas.fit(lines, alpha);
        self.place(shape, color);
    }

    /// Adds a known shape, such as one of [`Self::shapes`] from an earlier session.
    pub fn place(&mut self, shape: Shape, color: [u8; 4]) {
        let Worker { raster, lines, .. } = &mut self.workers[0];
        shape.rasterize(self.canvas.w, self.canvas.h, raster, lines);
        self.canvas.paint(lines, color);
        self.shapes.push(Placed {
            shape,
            color,
            score: self.score(),
        });
    }

    /// Everything drawn so far, bottom to top.
    #[must_use]
    pub fn shapes(&self) -> &[Placed] {
        &self.shapes
    }

    /// The picture so far, at output size.
    pub fn image(&mut self) -> RgbaImage {
        for placed in &self.shapes[self.drawn..] {
            draw(&mut self.output, &placed.shape, placed.color, self.scale);
        }
        self.drawn = self.shapes.len();
        to_image(&self.output)
    }

    /// Replays the drawing, skipping frames that improve the score by less than `min_delta`.
    pub fn frames(&self, min_delta: f64) -> impl Iterator<Item = RgbaImage> {
        let mut canvas = self.output.clone();
        fill(&mut canvas, self.background);
        let first = to_image(&canvas);
        let mut previous = f64::INFINITY;
        let rest = self.shapes.iter().filter_map(move |placed| {
            draw(&mut canvas, &placed.shape, placed.color, self.scale);
            (previous - placed.score >= min_delta).then(|| {
                previous = placed.score;
                to_image(&canvas)
            })
        });
        std::iter::once(first).chain(rest)
    }

    #[must_use]
    pub fn svg(&self) -> String {
        let (w, h) = (self.output.width(), self.output.height());
        let [r, g, b, _] = self.background;
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" version=\"1.1\" width=\"{w}\" height=\"{h}\">\n\
             <rect x=\"0\" y=\"0\" width=\"{w}\" height=\"{h}\" fill=\"#{r:02x}{g:02x}{b:02x}\" />\n\
             <g transform=\"scale({:.6}) translate(0.5 0.5)\">\n",
            self.scale
        );
        for placed in &self.shapes {
            svg += &placed.shape.svg(placed.color);
            svg.push('\n');
        }
        svg + "</g>\n</svg>\n"
    }
}

fn fill(pixmap: &mut Pixmap, [r, g, b, a]: Rgba) {
    pixmap.fill(Color::from_rgba8(r, g, b, a));
}

fn draw(pixmap: &mut Pixmap, shape: &Shape, [r, g, b, a]: Rgba, scale: f32) {
    let Some(path) = shape.path() else { return };
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, a);
    let transform = Transform::from_scale(scale, scale).pre_translate(0.5, 0.5);
    if let Shape::Quadratic(_) = shape {
        pixmap.stroke_path(&path, &paint, &shape::stroke(), transform, None);
    } else {
        pixmap.fill_path(&path, &paint, FillRule::Winding, transform, None);
    }
}

fn to_image(pixmap: &Pixmap) -> RgbaImage {
    let mut image = RgbaImage::new(pixmap.width(), pixmap.height());
    for (to, from) in image.pixels_mut().zip(pixmap.pixels()) {
        let c = from.demultiply();
        to.0 = [c.red(), c.green(), c.blue(), c.alpha()];
    }
    image
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;
    use crate::shape::MAX_MODE;

    fn model(w: u32, h: u32) -> Model {
        let target = RgbaImage::from_fn(w, h, |x, y| {
            Rgba([
                (x * 7) as u8,
                (y * 5) as u8,
                ((x / 8 + y / 8) % 2 * 200) as u8,
                255,
            ])
        });
        Model::new(&target, None, 64, 2, false).unwrap()
    }

    #[test]
    fn every_mode_lowers_the_error_and_tracks_it_exactly() {
        for mode in 0..=MAX_MODE {
            for alpha in [None, Some(128)] {
                let mut model = model(48, 30);
                let before = model.canvas.error;
                model.step(Search {
                    mode,
                    alpha,
                    repeat: 1,
                });
                let Canvas {
                    target,
                    current,
                    error,
                    ..
                } = &model.canvas;
                let recomputed: i64 = target
                    .iter()
                    .zip(current)
                    .map(|(&t, &c)| i64::from(distance(t, c)))
                    .sum();
                assert_eq!(*error, recomputed, "mode {mode}, alpha {alpha:?}");
                assert!(
                    *error < before,
                    "mode {mode}, alpha {alpha:?} did not improve"
                );
            }
        }
    }

    #[test]
    fn fit_predicts_what_painting_does() {
        let mut model = model(48, 30);
        let worker = &mut model.workers[0];
        for mode in 1..=MAX_MODE {
            let (mut predicted, mut actual, mut off) = (0.0, 0.0, 0.0);
            for _ in 0..200 {
                let mut canvas =
                    Canvas::new(48, 30, model.canvas.target.clone(), [90, 80, 70, 255]);
                for alpha in [128, 40, 255] {
                    let shape = Shape::random(mode, 48, 30, &mut worker.rng);
                    shape.rasterize(48, 30, &mut worker.raster, &mut worker.lines);
                    let (color, change) = canvas.fit(&worker.lines, alpha);
                    let before = canvas.error;
                    canvas.paint(&worker.lines, color);
                    let painted = (canvas.error - before) as f64;
                    predicted += change;
                    actual += painted;
                    off += (change - painted).abs();
                }
            }
            assert!(
                off < 0.01 * f64::abs(actual),
                "mode {mode}: {predicted} vs {actual}, off {off}"
            );
        }
    }

    #[test]
    fn one_pixel_wide_images_do_not_panic() {
        for (w, h) in [(1, 1), (1, 40), (40, 1)] {
            for mode in 0..=MAX_MODE {
                model(w, h).step(Search {
                    mode,
                    alpha: None,
                    repeat: 1,
                });
            }
        }
    }

    #[test]
    fn placing_the_same_shapes_rebuilds_the_picture() {
        let mut original = model(48, 30);
        for mode in 1..=MAX_MODE {
            original.step(Search {
                mode,
                alpha: None,
                repeat: 0,
            });
        }
        let mut copy = model(48, 30);
        for placed in original.shapes() {
            copy.place(placed.shape, placed.color);
        }
        assert_eq!(copy.shapes(), original.shapes());
        assert_eq!(copy.image(), original.image());
    }

    #[test]
    fn opaque_paint_replaces_the_pixel() {
        assert_eq!(
            blend([10, 20, 30, 255], 0xffff)([200, 100, 50, 255]),
            [10, 20, 30, 255]
        );
        assert_eq!(
            blend([10, 20, 30, 255], 0)([200, 100, 50, 255]),
            [200, 100, 50, 255]
        );
    }
}
