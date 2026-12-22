<div align="center">

# primitive

**Turn any image into art made of simple shapes. Fast.**

<img src="docs/images/ship.jpg" width="49%" alt="Original painting of a galleon at sunset"> <img src="docs/images/ship.svg" width="49%" alt="The same painting rebuilt from 1000 geometric shapes">

<sub>Left: the original. Right: 1000 shapes, a 121 KB SVG, found in under 3 seconds on an Apple M2.</sub>

[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[![Made with Rust](https://img.shields.io/badge/made%20with-Rust-b7410e)](https://www.rust-lang.org)

[Quick start](#quick-start) · [Gallery](#gallery) · [Recipes](#recipes) · [Options](#options) · [Performance](#performance) · [How it works](#how-it-works)

</div>

---

`primitive` rebuilds a picture one shape at a time. At every step it tries thousands of triangles,
ellipses or curves, and keeps the one that brings the canvas closest to your image. A few dozen
shapes give you an abstract; a few hundred give you a painting.

It is a Rust port of Michael Fogleman's wonderful [primitive](https://github.com/fogleman/primitive),
with the same options and a new search engine.

- **Fast.** 15 to 68 times faster than the original in [our tests](#performance), with similar or better results.
- **Real vectors.** SVG output is small and stays sharp at any size.
- **Eight shapes, plus a mix of all of them.** Layer several styles in one picture.
- **PNG, JPG, SVG and animated GIF.** One self-contained binary, no ImageMagick.

## Quick start

You need a recent stable [Rust toolchain](https://rustup.rs).

```sh
cargo install --git https://github.com/z9Studio/primitive

primitive -i photo.jpg -o art.svg -n 200
```

That is all: input, output, number of shapes.

## Gallery

### Pick a shape

Every picture below is an SVG made of 200 shapes, except the beziers, which use 800.

| Original | `-m 0` combo | `-m 1` triangle | `-m 2` rectangle | `-m 3` ellipse |
| :---: | :---: | :---: | :---: | :---: |
| <img src="docs/images/portrait.jpg" width="160" alt="Original portrait"> | <img src="docs/images/combo.svg" width="160" alt="Portrait made of mixed shapes"> | <img src="docs/images/triangle.svg" width="160" alt="Portrait made of triangles"> | <img src="docs/images/rectangle.svg" width="160" alt="Portrait made of rectangles"> | <img src="docs/images/ellipse.svg" width="160" alt="Portrait made of ellipses"> |

| `-m 4` circle | `-m 5` rotated rectangle | `-m 6` bezier | `-m 7` rotated ellipse | `-m 8` polygon |
| :---: | :---: | :---: | :---: | :---: |
| <img src="docs/images/circle.svg" width="160" alt="Portrait made of circles"> | <img src="docs/images/rotated-rectangle.svg" width="160" alt="Portrait made of rotated rectangles"> | <img src="docs/images/bezier.svg" width="160" alt="Portrait made of bezier curves"> | <img src="docs/images/rotated-ellipse.svg" width="160" alt="Portrait made of rotated ellipses"> | <img src="docs/images/polygon.svg" width="160" alt="Portrait made of polygons"> |

### Pick a level of detail

| `-n 10` | `-n 50` | `-n 200` | `-n 1000` |
| :---: | :---: | :---: | :---: |
| <img src="docs/images/ship-10.svg" width="210" alt="Galleon in 10 triangles"> | <img src="docs/images/ship-50.svg" width="210" alt="Galleon in 50 triangles"> | <img src="docs/images/ship-200.svg" width="210" alt="Galleon in 200 triangles"> | <img src="docs/images/ship-1000.svg" width="210" alt="Galleon in 1000 triangles"> |

### Watch it paint

<img src="docs/images/progress.gif" alt="Animation of the galleon appearing triangle by triangle">

## Recipes

**Let it choose the opacity of each shape.** Often the best-looking setting.

```sh
primitive -i photo.jpg -o art.svg -n 500 -m 0 -a 0
```

**Save several formats at once.**

```sh
primitive -i photo.jpg -o art.svg -o art.png -o art.gif -n 150
```

**Layer styles.** Each `-n` uses the options given before it: large rectangles first, then triangles,
then fine curves on top.

```sh
primitive -i photo.jpg -o layers.png -m 2 -n 30 -m 1 -n 150 -m 6 -n 300
```

**Draw with lines.** `-rep` adds variations of each curve, for a hatched look.

```sh
primitive -i photo.jpg -o sketch.svg -m 6 -n 100 -rep 20 -bg ffffff
```

<img src="docs/images/sketch.svg" width="400" alt="Portrait drawn with thousands of fine curves">

**Use it in a pipe.** `-` stands for stdin and stdout, which gets an SVG.

```sh
cat photo.jpg | primitive -i - -o - -n 100 > art.svg
```

**Make a video** with [ffmpeg](https://ffmpeg.org), one frame per shape.

```sh
mkdir frames
primitive -i photo.jpg -o "frames/%04d.png" -n 300
ffmpeg -framerate 30 -i "frames/%04d.png" -vf "crop=trunc(iw/2)*2:trunc(ih/2)*2" -pix_fmt yuv420p art.mp4
```

## Options

| Option | Default | Description |
| --- | --- | --- |
| `-i PATH` | required | Input image (PNG, JPG, GIF, WebP or BMP), or `-` for stdin |
| `-o PATH` | required | Output image: `.png`, `.jpg`, `.svg`, `.gif`, or `-` for SVG on stdout. Repeatable. Put `%d` or `%03d` in the path to save every frame |
| `-n COUNT` | required | Number of shapes. Repeatable, each using the `-m`, `-a` and `-rep` given before it |
| `-m MODE` | `1` | `0` combo, `1` triangle, `2` rectangle, `3` ellipse, `4` circle, `5` rotated rectangle, `6` bezier, `7` rotated ellipse, `8` polygon |
| `-a ALPHA` | `128` | Opacity from 1 to 255, or `0` to choose the best one for each shape |
| `-rep N` | `0` | Add up to N variations of each shape, with a shorter search |
| `-nth N` | `1` | With `%d` in the path, save only every Nth frame |
| `-r SIZE` | `256` | Shrink the input to this size before searching, `0` to keep it |
| `-s SIZE` | `1024` | Longer side of the output |
| `-bg HEX` | average color | Background color |
| `-j N` | all cores | Number of threads |
| `-v`, `-vv` | off | Log progress to stderr |

**Want more detail?** Raise `-n` first. With many shapes, a larger `-r` lets the search see finer
detail, but makes it slower.

## Performance

Search time compared with the original Go version, on the same image with the default settings:

| Shape | Go | Rust | Speedup |
| --- | ---: | ---: | ---: |
| Combo | 3.56 s | 0.10 s | **34×** |
| Triangle | 2.09 s | 0.10 s | **21×** |
| Rectangle | 1.74 s | 0.05 s | **35×** |
| Ellipse | 3.53 s | 0.07 s | **48×** |
| Circle | 3.91 s | 0.06 s | **68×** |
| Rotated rectangle | 2.19 s | 0.11 s | **21×** |
| Bezier | 3.37 s | 0.21 s | **16×** |
| Rotated ellipse | 8.81 s | 0.13 s | **68×** |
| Polygon | 4.46 s | 0.16 s | **28×** |

<sub>40 shapes, 8 threads, Apple M2, best of 3 runs, taking turns on a machine that was also doing
other work. A second image gave 16× to 57×. Reading the image and starting up are not included, so
very short runs gain less. Run both with <code>-v</code> to compare them on your own images.</sub>

## How it works

1. **Start** with a canvas filled with the average color of the image.
2. **Guess.** Try 16,000 random shapes, in 16 groups, and keep the best of each group.
3. **Climb.** Nudge a corner, a radius or an angle. Keep the change if it helps, undo it if not, and
   stop after 100 failures in a row.
4. **Paint** the winner, then go back to step 2 for the next shape.

The best color of a shape is never guessed: it follows directly from the pixels underneath.

What makes this version fast:

- **Row totals instead of pixels.** Running sums along each row give the error of a whole run of
  pixels with one subtraction, so large shapes cost little more than small ones.
- **Sketch first, refine later.** Curves and polygons are compared without anti-aliasing. Only the
  winner is refined with exact coverage.
- **No idle cores.** Work is handed out in small pieces, so fast cores never wait long for slow ones.

The code is small enough to read in one sitting:

| File | What it does |
| --- | --- |
| [`src/shape.rs`](src/shape.rs) | The shapes: random, mutate, rasterize, SVG |
| [`src/raster.rs`](src/raster.rs) | Exact anti-aliased coverage |
| [`src/model.rs`](src/model.rs) | Scoring and the search |
| [`src/files.rs`](src/files.rs) | Reading and writing image files |
| [`src/main.rs`](src/main.rs) | Command line |

The search is also a library, `primitive::Model`, so you can build it into your own program.

## Differences from the original

- GIF output does not need ImageMagick.
- Photos taken with a rotated camera come out upright.
- Logs go to stderr, so `-o -` always writes clean SVG.
- Invalid options and file extensions are reported before the search starts, not after.
- Results differ from run to run, as they do in the original: the search is random.

## Contributing

Bug reports, ideas and pull requests are welcome. Before you send a change:

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test --release
```

A new shape needs a variant in `Shape` and an arm in each `match`; the compiler will point you to them.

## Credits

The idea, the algorithm and the original program are by
[Michael Fogleman](https://github.com/fogleman/primitive), who was inspired by Roger Johansson's
[Evolution of Mona Lisa](https://rogeralsing.com/2008/12/07/genetic-programming-evolution-of-mona-lisa/).
The sample paintings come from [Corsair Winds](https://github.com/z9Studio/corsair-winds).

## License

[MIT](LICENSE)
