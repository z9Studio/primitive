//! Shapes: random generation, mutation, rasterization for scoring, and path/SVG output.

use std::f64::consts::{PI, TAU};

use rand::{RngExt, rngs::SmallRng};
use serde::{Deserialize, Serialize};
use tiny_skia::{LineCap, LineJoin, Path, PathBuilder, Rect, Stroke, Transform};

use crate::raster::Rasterizer;

/// How far outside the canvas a vertex may wander.
const MARGIN: i32 = 16;

/// Highest valid `mode`; 0 picks a random kind, 1..=8 follow the order of [`Shape`].
pub const MAX_MODE: u8 = 8;

/// A horizontal run of pixels, `x2` inclusive, with 16-bit coverage.
#[derive(Clone, Copy, Debug)]
pub struct Scanline {
    pub y: i32,
    pub x1: i32,
    pub x2: i32,
    pub coverage: u32,
}

/// One primitive, in pixels of the target image.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Shape {
    Triangle([(i32, i32); 3]),
    Rectangle([(i32, i32); 2]),
    Ellipse {
        x: i32,
        y: i32,
        rx: i32,
        ry: i32,
    },
    Circle {
        x: i32,
        y: i32,
        r: i32,
    },
    RotatedRectangle {
        x: i32,
        y: i32,
        sx: i32,
        sy: i32,
        angle: i32,
    },
    Quadratic([(f64, f64); 3]),
    RotatedEllipse {
        x: f64,
        y: f64,
        rx: f64,
        ry: f64,
        angle: f64,
    },
    Polygon([(f64, f64); 4]),
}

fn nudge(v: &mut i32, lo: i32, hi: i32, rng: &mut SmallRng) {
    // `hi.max(lo)`: on 1px-wide images the upper bound can fall below the lower one.
    *v = (*v + (normal(rng) * 16.0) as i32).clamp(lo, hi.max(lo));
}

fn nudge_f(v: &mut f64, lo: i32, hi: i32, rng: &mut SmallRng) {
    *v = (*v + normal(rng) * 16.0).clamp(f64::from(lo), f64::from(hi.max(lo)));
}

/// Close to a standard normal: the sum of four uniform numbers, scaled to a variance of one.
/// Much faster than the real distribution, and the search does not need its tails.
fn normal(rng: &mut SmallRng) -> f64 {
    let bits: u64 = rng.random();
    let sum: u64 = (0..4).map(|i| (bits >> (16 * i)) & 0xffff).sum();
    (sum as f64 / 65535.0 - 2.0) * 1.732_050_807_568_877_2
}

impl Shape {
    pub(crate) fn random(mode: u8, w: i32, h: i32, rng: &mut SmallRng) -> Self {
        let mode = if mode == 0 {
            rng.random_range(1..=MAX_MODE)
        } else {
            mode
        };
        let (x, y) = (rng.random_range(0..w), rng.random_range(0..h));
        let (fx, fy) = (
            rng.random::<f64>() * f64::from(w),
            rng.random::<f64>() * f64::from(h),
        );
        let mut near = |(x, y): (f64, f64)| {
            (
                x + rng.random_range(-20.0..20.0),
                y + rng.random_range(-20.0..20.0),
            )
        };
        let mut shape = match mode {
            1 => {
                let mut vertex = || {
                    (
                        x + rng.random_range(-15..=15),
                        y + rng.random_range(-15..=15),
                    )
                };
                Shape::Triangle([(x, y), vertex(), vertex()])
            }
            2 => {
                let x2 = (x + rng.random_range(1..=32)).min(w - 1);
                let y2 = (y + rng.random_range(1..=32)).min(h - 1);
                return Shape::Rectangle([(x, y), (x2, y2)]);
            }
            3 => {
                let (rx, ry) = (rng.random_range(1..=32), rng.random_range(1..=32));
                return Shape::Ellipse { x, y, rx, ry };
            }
            4 => {
                return Shape::Circle {
                    x,
                    y,
                    r: rng.random_range(1..=32),
                };
            }
            5 => Shape::RotatedRectangle {
                x,
                y,
                sx: rng.random_range(1..=32),
                sy: rng.random_range(1..=32),
                angle: rng.random_range(0..360),
            },
            6 => {
                let p2 = near((fx, fy));
                Shape::Quadratic([(fx, fy), p2, near(p2)])
            }
            7 => {
                return Shape::RotatedEllipse {
                    x: fx,
                    y: fy,
                    rx: rng.random_range(1.0..33.0),
                    ry: rng.random_range(1.0..33.0),
                    angle: rng.random_range(0.0..360.0),
                };
            }
            8 => {
                let p = (fx, fy);
                Shape::Polygon([p, near(p), near(p), near(p)])
            }
            _ => unreachable!("mode {mode} is validated by the command line parser"),
        };
        shape.mutate(w, h, rng);
        shape
    }

    pub(crate) fn mutate(&mut self, w: i32, h: i32, rng: &mut SmallRng) {
        match self {
            Shape::Triangle(points) => loop {
                let (x, y) = &mut points[rng.random_range(0..3)];
                nudge(x, -MARGIN, w - 1 + MARGIN, rng);
                nudge(y, -MARGIN, h - 1 + MARGIN, rng);
                if triangle_is_valid(points) {
                    break;
                }
            },
            Shape::Rectangle(corners) => {
                let (x, y) = &mut corners[rng.random_range(0..2)];
                nudge(x, 0, w - 1, rng);
                nudge(y, 0, h - 1, rng);
            }
            Shape::Ellipse { x, y, rx, ry } => match rng.random_range(0..3) {
                0 => {
                    nudge(x, 0, w - 1, rng);
                    nudge(y, 0, h - 1, rng);
                }
                1 => nudge(rx, 1, w - 1, rng),
                _ => nudge(ry, 1, h - 1, rng),
            },
            Shape::Circle { x, y, r } => match rng.random_range(0..3) {
                0 => {
                    nudge(x, 0, w - 1, rng);
                    nudge(y, 0, h - 1, rng);
                }
                1 => nudge(r, 1, w - 1, rng),
                _ => nudge(r, 1, h - 1, rng),
            },
            Shape::RotatedRectangle {
                x,
                y,
                sx,
                sy,
                angle,
            } => match rng.random_range(0..3) {
                0 => {
                    nudge(x, 0, w - 1, rng);
                    nudge(y, 0, h - 1, rng);
                }
                1 => {
                    nudge(sx, 1, w - 1, rng);
                    nudge(sy, 1, h - 1, rng);
                }
                _ => *angle += (normal(rng) * 32.0) as i32,
            },
            Shape::Quadratic(points) => loop {
                let (x, y) = &mut points[rng.random_range(0..3)];
                nudge_f(x, -MARGIN, w - 1 + MARGIN, rng);
                nudge_f(y, -MARGIN, h - 1 + MARGIN, rng);
                if quadratic_is_valid(points) {
                    break;
                }
            },
            Shape::RotatedEllipse {
                x,
                y,
                rx,
                ry,
                angle,
            } => match rng.random_range(0..3) {
                0 => {
                    nudge_f(x, 0, w - 1, rng);
                    nudge_f(y, 0, h - 1, rng);
                }
                1 => {
                    nudge_f(rx, 1, w - 1, rng);
                    nudge_f(ry, 1, w - 1, rng);
                }
                _ => *angle += normal(rng) * 32.0,
            },
            Shape::Polygon(points) => {
                if rng.random_bool(0.25) {
                    points.swap(rng.random_range(0..4), rng.random_range(0..4));
                } else {
                    let (x, y) = &mut points[rng.random_range(0..4)];
                    nudge_f(x, -MARGIN, w - 1 + MARGIN, rng);
                    nudge_f(y, -MARGIN, h - 1 + MARGIN, rng);
                }
            }
        }
    }

    /// Replaces `lines` with the pixels this shape covers, clipped to the canvas.
    pub(crate) fn rasterize(
        &self,
        w: i32,
        h: i32,
        raster: &mut Rasterizer,
        lines: &mut Vec<Scanline>,
    ) {
        lines.clear();
        let solid = |y, x1, x2| Scanline {
            y,
            x1,
            x2,
            coverage: 0xffff,
        };
        match *self {
            Shape::Triangle(points) => rasterize_triangle(points, lines),
            Shape::Rectangle(corners) => {
                let [(x1, y1), (x2, y2)] = ordered(corners);
                lines.extend((y1..=y2).map(|y| solid(y, x1, x2)));
            }
            Shape::Ellipse { x, y, rx, ry } => rasterize_ellipse(x, y, rx, ry, lines),
            Shape::Circle { x, y, r } => rasterize_ellipse(x, y, r, r, lines),
            Shape::RotatedRectangle {
                x,
                y,
                sx,
                sy,
                angle,
            } => {
                let (x, y, sx, sy) = (f64::from(x), f64::from(y), f64::from(sx), f64::from(sy));
                rasterize_solid(
                    rotated_corners((x, y), (sx, sy), f64::from(angle)),
                    h,
                    lines,
                );
            }
            Shape::Quadratic(points) => {
                raster.polygon(&stroke_outline(points));
                raster.finish(lines);
            }
            Shape::RotatedEllipse {
                x,
                y,
                rx,
                ry,
                angle,
            } => {
                raster.polygon(&ellipse_outline((x, y), (rx, ry), angle));
                raster.finish(lines);
            }
            Shape::Polygon(points) => {
                raster.polygon(&points.map(|(x, y)| (x as f32, y as f32)));
                raster.finish(lines);
            }
        }
        clip(w, h, lines);
    }

    /// A cheaper [`Self::rasterize`] without anti-aliasing, good enough to compare shapes.
    pub(crate) fn sketch(
        &self,
        w: i32,
        h: i32,
        raster: &mut Rasterizer,
        lines: &mut Vec<Scanline>,
    ) {
        lines.clear();
        // The precise version samples pixels at their centre, half a pixel in.
        match *self {
            Shape::Quadratic(points) => sketch_stroke(points, lines),
            Shape::RotatedEllipse {
                x,
                y,
                rx,
                ry,
                angle,
            } => {
                rasterize_solid_ellipse((x - 0.5, y - 0.5), (rx, ry), angle, h, lines);
            }
            Shape::Polygon(points) => {
                rasterize_solid(points.map(|(x, y)| (x - 0.5, y - 0.5)), h, lines);
            }
            _ => return self.rasterize(w, h, raster, lines),
        }
        clip(w, h, lines);
    }

    /// The outline to fill, or the centre line to [`stroke`] for [`Shape::Quadratic`].
    pub(crate) fn path(&self) -> Option<Path> {
        let oval = |x: f32, y: f32, rx: f32, ry: f32| {
            PathBuilder::from_oval(Rect::from_ltrb(x - rx, y - ry, x + rx, y + ry)?)
        };
        match *self {
            Shape::Triangle(points) => polygon(points.map(|(x, y)| (f64::from(x), f64::from(y)))),
            Shape::Polygon(points) => polygon(points),
            Shape::Rectangle(corners) => {
                let [(x1, y1), (x2, y2)] = ordered(corners);
                let (w, h) = (x2 - x1 + 1, y2 - y1 + 1);
                let rect = Rect::from_xywh(x1 as f32, y1 as f32, w as f32, h as f32)?;
                Some(PathBuilder::from_rect(rect))
            }
            Shape::Ellipse { x, y, rx, ry } => oval(x as f32, y as f32, rx as f32, ry as f32),
            Shape::Circle { x, y, r } => oval(x as f32, y as f32, r as f32, r as f32),
            Shape::RotatedRectangle {
                x,
                y,
                sx,
                sy,
                angle,
            } => {
                let (x, y, sx, sy) = (x as f32, y as f32, sx as f32, sy as f32);
                let rect = Rect::from_xywh(x - sx / 2.0, y - sy / 2.0, sx, sy)?;
                PathBuilder::from_rect(rect).transform(Transform::from_rotate_at(
                    angle as f32,
                    x,
                    y,
                ))
            }
            Shape::RotatedEllipse {
                x,
                y,
                rx,
                ry,
                angle,
            } => {
                let (x, y) = (x as f32, y as f32);
                oval(x, y, rx as f32, ry as f32)?.transform(Transform::from_rotate_at(
                    angle as f32,
                    x,
                    y,
                ))
            }
            Shape::Quadratic([p1, p2, p3]) => {
                let mut path = PathBuilder::new();
                path.move_to(p1.0 as f32, p1.1 as f32);
                path.quad_to(p2.0 as f32, p2.1 as f32, p3.0 as f32, p3.1 as f32);
                path.finish()
            }
        }
    }

    pub(crate) fn svg(&self, [r, g, b, a]: [u8; 4]) -> String {
        let color = format!("#{r:02x}{g:02x}{b:02x}");
        let opacity = f64::from(a) / 255.0;
        let fill = format!("fill=\"{color}\" fill-opacity=\"{opacity:.6}\"");
        match *self {
            Shape::Triangle([(x1, y1), (x2, y2), (x3, y3)]) => {
                format!("<polygon {fill} points=\"{x1},{y1} {x2},{y2} {x3},{y3}\" />")
            }
            Shape::Rectangle(corners) => {
                let [(x1, y1), (x2, y2)] = ordered(corners);
                let (w, h) = (x2 - x1 + 1, y2 - y1 + 1);
                format!("<rect {fill} x=\"{x1}\" y=\"{y1}\" width=\"{w}\" height=\"{h}\" />")
            }
            Shape::Ellipse { x, y, rx, ry } => {
                format!("<ellipse {fill} cx=\"{x}\" cy=\"{y}\" rx=\"{rx}\" ry=\"{ry}\" />")
            }
            Shape::Circle { x, y, r } => {
                format!("<ellipse {fill} cx=\"{x}\" cy=\"{y}\" rx=\"{r}\" ry=\"{r}\" />")
            }
            Shape::RotatedRectangle {
                x,
                y,
                sx,
                sy,
                angle,
            } => format!(
                "<g transform=\"translate({x} {y}) rotate({angle}) scale({sx} {sy})\">\
                 <rect {fill} x=\"-0.5\" y=\"-0.5\" width=\"1\" height=\"1\" /></g>"
            ),
            Shape::Quadratic([(x1, y1), (x2, y2), (x3, y3)]) => format!(
                "<path stroke=\"{color}\" stroke-opacity=\"{opacity:.6}\" fill=\"none\" \
                 d=\"M {x1:.6} {y1:.6} Q {x2:.6} {y2:.6}, {x3:.6} {y3:.6}\" stroke-width=\"{}\" />",
                stroke().width
            ),
            Shape::RotatedEllipse {
                x,
                y,
                rx,
                ry,
                angle,
            } => format!(
                "<g transform=\"translate({x:.6} {y:.6}) rotate({angle:.6}) scale({rx:.6} {ry:.6})\">\
                 <ellipse {fill} cx=\"0\" cy=\"0\" rx=\"1\" ry=\"1\" /></g>"
            ),
            Shape::Polygon(points) => {
                let points = points.map(|(x, y)| format!("{x:.6},{y:.6}")).join(" ");
                format!("<polygon {fill} points=\"{points}\" />")
            }
        }
    }
}

/// Cuts off or drops whatever lies outside the canvas.
fn clip(w: i32, h: i32, lines: &mut Vec<Scanline>) {
    lines.retain_mut(|line| {
        line.x1 = line.x1.max(0);
        line.x2 = line.x2.min(w - 1);
        (0..h).contains(&line.y) && line.x1 <= line.x2
    });
}

/// The pen used for [`Shape::Quadratic`].
pub fn stroke() -> Stroke {
    Stroke {
        width: 0.5,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    }
}

/// Top-left and bottom-right corners.
fn ordered([(x1, y1), (x2, y2)]: [(i32, i32); 2]) -> [(i32, i32); 2] {
    [(x1.min(x2), y1.min(y2)), (x1.max(x2), y1.max(y2))]
}

fn polygon<const N: usize>(points: [(f64, f64); N]) -> Option<Path> {
    let mut path = PathBuilder::new();
    path.move_to(points[0].0 as f32, points[0].1 as f32);
    for (x, y) in &points[1..] {
        path.line_to(*x as f32, *y as f32);
    }
    path.close();
    path.finish()
}

/// Rejects slivers: every angle must exceed 15 degrees.
fn triangle_is_valid(&[p1, p2, p3]: &[(i32, i32); 3]) -> bool {
    /// cos(15 degrees) squared.
    const LIMIT: f64 = 0.933_012_701_892_219_3;
    let side = |a: (i32, i32), b: (i32, i32)| (f64::from(b.0 - a.0), f64::from(b.1 - a.1));
    let dot = |a: (f64, f64), b: (f64, f64)| a.0 * b.0 + a.1 * b.1;
    let (a, b, c) = (side(p1, p2), side(p2, p3), side(p3, p1));
    let (aa, bb, cc) = (dot(a, a), dot(b, b), dot(c, c));
    // Consecutive sides point head to tail, hence the minus. Coinciding vertices give 0 < 0.
    let wide = |cos: f64, lengths: f64| {
        if cos < 0.0 {
            lengths > 0.0
        } else {
            cos * cos < LIMIT * lengths
        }
    };
    wide(-dot(a, b), aa * bb) && wide(-dot(b, c), bb * cc) && wide(-dot(c, a), cc * aa)
}

/// Rejects hairpins: the end points must be farther apart than either is from the control point.
fn quadratic_is_valid(&[p1, p2, p3]: &[(f64, f64); 3]) -> bool {
    let distance = |a: (f64, f64), b: (f64, f64)| {
        let (dx, dy) = ((a.0 - b.0) as i64, (a.1 - b.1) as i64);
        dx * dx + dy * dy
    };
    let d13 = distance(p1, p3);
    d13 > distance(p1, p2) && d13 > distance(p2, p3)
}

fn rasterize_triangle(mut points: [(i32, i32); 3], lines: &mut Vec<Scanline>) {
    points.sort_by_key(|p| p.1);
    let [(x1, y1), (x2, y2), (x3, y3)] = points;
    let slope = |xa: i32, ya: i32, xb: i32, yb: i32| f64::from(xb - xa) / f64::from(yb - ya);
    let mut push = |y, a: f64, b: f64| {
        let (a, b) = (a as i32, b as i32);
        lines.push(Scanline {
            y,
            x1: a.min(b),
            x2: a.max(b),
            coverage: 0xffff,
        });
    };
    // Where the long edge crosses the middle vertex's row.
    let x4 = if y2 == y3 {
        x3
    } else {
        x1 + (slope(x1, y1, x3, y3) * f64::from(y2 - y1)) as i32
    };
    if y2 > y1 {
        let (s1, s2) = (slope(x1, y1, x2, y2), slope(x1, y1, x4, y2));
        for y in y1..=y2 {
            let dy = f64::from(y - y1);
            push(y, f64::from(x1) + s1 * dy, f64::from(x1) + s2 * dy);
        }
    }
    if y3 > y2 {
        let (s1, s2) = (slope(x2, y2, x3, y3), slope(x4, y2, x3, y3));
        for y in y2 + 1..=y3 {
            let dy = f64::from(y3 - y + 1);
            push(y, f64::from(x3) - s1 * dy, f64::from(x3) - s2 * dy);
        }
    }
}

fn rasterize_ellipse(x: i32, y: i32, rx: i32, ry: i32, lines: &mut Vec<Scanline>) {
    let aspect = f64::from(rx) / f64::from(ry);
    for dy in 1 - ry..ry {
        let half = (f64::from(ry * ry - dy * dy).sqrt() * aspect) as i32;
        lines.push(Scanline {
            y: y + dy,
            x1: x - half,
            x2: x + half,
            coverage: 0xffff,
        });
    }
}

/// Corners of a rectangle turned by `angle` degrees around its centre.
fn rotated_corners((x, y): (f64, f64), (sx, sy): (f64, f64), angle: f64) -> [(f64, f64); 4] {
    let (sin, cos) = angle.to_radians().sin_cos();
    let (hx, hy) = (sx / 2.0, sy / 2.0);
    [(-hx, -hy), (hx, -hy), (hx, hy), (-hx, hy)]
        .map(|(cx, cy)| (x + cx * cos - cy * sin, y + cx * sin + cy * cos))
}

/// Pixels whose sample point lies between `left` and `right`; empty if there are none.
fn solid_run(y: i32, left: f64, right: f64) -> Scanline {
    Scanline {
        y,
        x1: left.ceil() as i32,
        x2: right.ceil() as i32 - 1,
        coverage: 0xffff,
    }
}

/// Fills a quadrilateral without anti-aliasing, sampling pixel `(x, y)` at `(x, y)`.
fn rasterize_solid(points: [(f64, f64); 4], h: i32, lines: &mut Vec<Scanline>) {
    let edges: [_; 4] = std::array::from_fn(|i| {
        let (a, b) = (points[i], points[(i + 1) % 4]);
        let (a, b) = if a.1 < b.1 { (a, b) } else { (b, a) };
        (a, b.1, (b.0 - a.0) / (b.1 - a.1))
    });
    let top = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let bottom = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    for y in (top.ceil() as i32).max(0)..(bottom.ceil() as i32).min(h) {
        let row = f64::from(y);
        let mut crossings = [f64::INFINITY; 4];
        let mut count = 0;
        for ((x, top), bottom, slope) in edges {
            if top <= row && row < bottom {
                crossings[count] = x + (row - top) * slope;
                count += 1;
            }
        }
        if count > 2 {
            crossings.sort_unstable_by(f64::total_cmp);
        }
        for pair in crossings[..count].as_chunks::<2>().0 {
            lines.push(solid_run(y, pair[0].min(pair[1]), pair[0].max(pair[1])));
        }
    }
}

/// Fills a rotated ellipse without anti-aliasing, sampling pixel `(x, y)` at `(x, y)`.
fn rasterize_solid_ellipse(
    (x, y): (f64, f64),
    (rx, ry): (f64, f64),
    angle: f64,
    h: i32,
    lines: &mut Vec<Scanline>,
) {
    let (sin, cos) = angle.to_radians().sin_cos();
    // Half the height, and per unit of height the shift of a row's middle.
    let square = (rx * sin).powi(2) + (ry * cos).powi(2);
    let shift = (rx * rx - ry * ry) * sin * cos / square;
    let half_height = square.sqrt();
    let top = ((y - half_height).ceil() as i32).max(0);
    let bottom = ((y + half_height).ceil() as i32).min(h);
    for row in top..bottom {
        let dy = f64::from(row) - y;
        let half = rx * ry * (square - dy * dy).max(0.0).sqrt() / square;
        let middle = x + dy * shift;
        lines.push(solid_run(row, middle - half, middle + half));
    }
}

/// Approximates a stroked curve by the pixels under it, all covered equally so that the total
/// matches the area of the stroke.
fn sketch_stroke([p1, p2, p3]: [(f64, f64); 3], lines: &mut Vec<Scanline>) {
    let distance = |a: (f64, f64), b: (f64, f64)| (b.0 - a.0).hypot(b.1 - a.1);
    // A close estimate of the arc length, from the chord and the control polygon.
    let length = (2.0 * distance(p1, p3) + distance(p1, p2) + distance(p2, p3)) / 3.0;
    let steps = length.ceil().max(1.0);
    let pixel = |step: f64| {
        let t = (step + 0.5) / steps;
        let mix = |a: f64, b: f64, c: f64| a + t * (2.0 * (b - a) + t * (a - 2.0 * b + c));
        (
            mix(p1.0, p2.0, p3.0).floor() as i32,
            mix(p1.1, p2.1, p3.1).floor() as i32,
        )
    };
    let (x, y) = pixel(0.0);
    let mut run = Scanline {
        y,
        x1: x,
        x2: x,
        coverage: 0,
    };
    let mut pixels = 0;
    for step in 1..steps as usize {
        let (x, y) = pixel(step as f64);
        if y == run.y {
            run.x1 = run.x1.min(x);
            run.x2 = run.x2.max(x);
        } else {
            pixels += run.x2 - run.x1 + 1;
            lines.push(run);
            run = Scanline {
                y,
                x1: x,
                x2: x,
                coverage: 0,
            };
        }
    }
    pixels += run.x2 - run.x1 + 1;
    lines.push(run);
    let area = f64::from(stroke().width) * length;
    let coverage = (area / f64::from(pixels)).min(1.0) * 65535.0;
    for line in lines {
        line.coverage = coverage as u32;
    }
}

/// How far, in pixels, a flattened curve may stray from the real one.
const FLATNESS: f64 = 0.03;

/// The outline of a quadratic curve drawn with [`stroke`].
fn stroke_outline([p1, p2, p3]: [(f64, f64); 3]) -> Vec<(f32, f32)> {
    let radius = f64::from(stroke().width) / 2.0;
    let bend = (p1.0 - 2.0 * p2.0 + p3.0).hypot(p1.1 - 2.0 * p2.1 + p3.1);
    let steps = (bend / (4.0 * FLATNESS)).sqrt().ceil().max(1.0) as usize;
    let mut outline = Vec::with_capacity(2 * steps + 4);
    let mut other_side = Vec::with_capacity(steps + 2);
    for step in 0..=steps {
        let t = step as f64 / steps as f64;
        let mix = |a: f64, b: f64, c: f64| {
            (1.0 - t) * (1.0 - t) * a + 2.0 * t * (1.0 - t) * b + t * t * c
        };
        let (x, y) = (mix(p1.0, p2.0, p3.0), mix(p1.1, p2.1, p3.1));
        let mut dx = (1.0 - t) * (p2.0 - p1.0) + t * (p3.0 - p2.0);
        let mut dy = (1.0 - t) * (p2.1 - p1.1) + t * (p3.1 - p2.1);
        if dx == 0.0 && dy == 0.0 {
            // The control point sits on an end point, so the curve is a straight line.
            (dx, dy) = (p3.0 - p1.0, p3.1 - p1.1);
        }
        let scale = radius / dx.hypot(dy);
        let (dx, dy) = (dx * scale, dy * scale);
        let mut push = |x: f64, y: f64| outline.push((x as f32, y as f32));
        // The round caps, a quarter pixel in radius, are close enough to a single point.
        if step == 0 {
            push(x - dx, y - dy);
        }
        push(x + dy, y - dx);
        if step == steps {
            push(x + dx, y + dy);
        }
        other_side.push(((x - dy) as f32, (y + dx) as f32));
    }
    outline.extend(other_side.into_iter().rev());
    outline
}

fn ellipse_outline((x, y): (f64, f64), (rx, ry): (f64, f64), angle: f64) -> Vec<(f32, f32)> {
    let (sin, cos) = angle.to_radians().sin_cos();
    let steps = (PI / (1.0 - FLATNESS / rx.max(ry).max(1.0)).acos()).ceil();
    (0..steps as usize)
        .map(|step| {
            let (s, c) = (step as f64 / steps * TAU).sin_cos();
            let (px, py) = (rx * c, ry * s);
            (
                (x + px * cos - py * sin) as f32,
                (y + px * sin + py * cos) as f32,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use rand::SeedableRng;

    use super::*;

    #[test]
    fn sketches_cover_about_the_same_area() {
        let (w, h) = (100, 80);
        let mut rng = SmallRng::seed_from_u64(1);
        let mut raster = Rasterizer::new(w as usize, h as usize);
        let mut lines = Vec::new();
        for mode in 1..=MAX_MODE {
            let (mut exact, mut off) = (0.0, 0.0);
            for _ in 0..500 {
                let shape = Shape::random(mode, w, h, &mut rng);
                // Totals weighted by position, so that misplaced shapes are caught as well.
                let total = |lines: &[Scanline]| -> f64 {
                    let run = |l: &Scanline| {
                        let (n, middle) = (l.x2 - l.x1 + 1, f64::from(l.x1 + l.x2) / 2.0);
                        f64::from(n) * f64::from(l.coverage) * (middle + f64::from(l.y))
                    };
                    lines.iter().map(run).sum()
                };
                shape.rasterize(w, h, &mut raster, &mut lines);
                let precise = total(&lines);
                shape.sketch(w, h, &mut raster, &mut lines);
                exact += precise;
                off += (total(&lines) - precise).abs();
            }
            assert!(
                off < 0.1 * exact,
                "mode {mode} is off by {:.4}",
                off / exact
            );
        }
    }

    #[test]
    fn normal_has_zero_mean_and_unit_variance() {
        let mut rng = SmallRng::seed_from_u64(1);
        let samples: Vec<f64> = (0..100_000).map(|_| normal(&mut rng)).collect();
        let mean = |f: fn(f64) -> f64| samples.iter().map(|&x| f(x)).sum::<f64>() / 100_000.0;
        assert!(mean(|x| x).abs() < 0.02);
        assert!((mean(|x| x * x) - 1.0).abs() < 0.02);
    }

    #[test]
    fn slivers_are_rejected() {
        assert!(triangle_is_valid(&[(0, 0), (10, 0), (0, 10)]));
        assert!(triangle_is_valid(&[(0, 0), (100, 0), (0, 28)]));
        assert!(!triangle_is_valid(&[(0, 0), (100, 0), (0, 26)]));
        assert!(!triangle_is_valid(&[(0, 0), (50, 1), (100, 0)]));
        assert!(!triangle_is_valid(&[(5, 5), (5, 5), (9, 0)]));
    }
}
