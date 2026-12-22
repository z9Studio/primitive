# primitive

Reproduce images with geometric primitives. A Rust port of [fogleman/primitive](https://github.com/fogleman/primitive).

    cargo install --path .
    primitive -i input.jpg -o output.png -n 100

Run `primitive -h` for all options. They match the original, with these differences:

- GIF output needs no ImageMagick.
- Verbose logs go to stderr, so `-o -` writes clean SVG to stdout.
- Invalid options and output extensions are rejected before the search starts.
- The search was 15 to 68 times faster than the original on an Apple M2, depending on the shape
  type, with similar or better scores: errors come from running row totals instead of single pixels, and curved or
  free-form shapes are searched without anti-aliasing, then refined with it.
