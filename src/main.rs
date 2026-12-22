//! Command line front end; flags follow <https://github.com/fogleman/primitive>.

mod model;
mod raster;
mod shape;

use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::Path,
    str::FromStr,
    thread,
    time::Instant,
};

use anyhow::{Context, Result, bail, ensure};
use image::{
    Delay, DynamicImage, Frame, ImageFormat,
    codecs::{
        gif::{GifEncoder, Repeat},
        jpeg::JpegEncoder,
    },
    imageops::FilterType,
};

use crate::model::{Model, Search};

const USAGE: &str = "\
Usage: primitive [OPTIONS] -i input -o output -n count

  -i PATH    input image, or - for stdin
  -o PATH    output image: .png .jpg .svg .gif, or - for SVG on stdout (repeatable);
             put %d or %03d in the path to save every frame
  -n COUNT   number of shapes (repeatable, each using the -m -a -rep given before it)
  -m MODE    0=combo 1=triangle 2=rect 3=ellipse 4=circle 5=rotatedrect 6=beziers
             7=rotatedellipse 8=polygon (default 1)
  -a ALPHA   color alpha, 0 to choose one for each shape (default 128)
  -rep N     add N extra shapes per iteration with reduced search (default 0)
  -nth N     save every Nth frame, with %d in the path (default 1)
  -r SIZE    resize large input images to this size, 0 to keep (default 256)
  -s SIZE    output image size (default 1024)
  -bg HEX    background color (default: average color)
  -j N       number of parallel workers, 0 for all cores (default 0)
  -v, -vv    verbose, very verbose";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Format {
    Png,
    Jpeg,
    Svg,
    Gif,
}

#[derive(Debug)]
struct Output {
    path: String,
    format: Format,
}

impl FromStr for Output {
    type Err = anyhow::Error;

    fn from_str(path: &str) -> Result<Self> {
        let extension = Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        let format = match extension.to_ascii_lowercase().as_str() {
            _ if path == "-" => Format::Svg,
            "png" => Format::Png,
            "jpg" | "jpeg" => Format::Jpeg,
            "svg" => Format::Svg,
            "gif" => Format::Gif,
            _ => bail!("unrecognized file extension: {path}"),
        };
        Ok(Self {
            path: path.to_owned(),
            format,
        })
    }
}

#[derive(Debug)]
struct Args {
    input: String,
    outputs: Vec<Output>,
    /// Shape counts, each with the search settings that apply to it.
    runs: Vec<(usize, Search)>,
    background: Option<[u8; 4]>,
    input_size: u32,
    output_size: u32,
    workers: usize,
    nth: usize,
    verbosity: u8,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args> {
    let mut search = Search {
        mode: 1,
        alpha: Some(128),
        repeat: 0,
    };
    let mut parsed = Args {
        input: String::new(),
        outputs: Vec::new(),
        runs: Vec::new(),
        background: None,
        input_size: 256,
        output_size: 1024,
        workers: 0,
        nth: 1,
        verbosity: 0,
    };
    while let Some(arg) = args.next() {
        let flag = arg
            .strip_prefix("--")
            .or_else(|| arg.strip_prefix('-'))
            .with_context(|| format!("unexpected argument: {arg}"))?;
        match flag {
            "v" => parsed.verbosity = parsed.verbosity.max(1),
            "vv" => parsed.verbosity = 2,
            _ => {
                let (name, value) = match flag.split_once('=') {
                    Some((name, value)) => (name, Some(value.to_owned())),
                    None => (flag, None),
                };
                let mut value = || {
                    value
                        .clone()
                        .or_else(|| args.next())
                        .with_context(|| format!("-{name} needs a value"))
                };
                match name {
                    "i" => parsed.input = value()?,
                    "o" => parsed.outputs.push(value()?.parse()?),
                    "n" => parsed.runs.push((number(name, &value()?)?, search)),
                    "m" => search.mode = number(name, &value()?)?,
                    "a" => search.alpha = Some(number(name, &value()?)?).filter(|&a| a > 0),
                    "rep" => search.repeat = number(name, &value()?)?,
                    "nth" => parsed.nth = number(name, &value()?)?,
                    "r" => parsed.input_size = number(name, &value()?)?,
                    "s" => parsed.output_size = number(name, &value()?)?,
                    "bg" => parsed.background = Some(parse_color(&value()?)?),
                    "j" => parsed.workers = number(name, &value()?)?,
                    _ => bail!("unknown flag: {arg}"),
                }
            }
        }
    }
    // With a single -n, flags apply wherever they appear.
    if let [(_, only)] = parsed.runs.as_mut_slice() {
        *only = search;
    }
    ensure!(!parsed.input.is_empty(), "input argument (-i) required");
    ensure!(!parsed.outputs.is_empty(), "output argument (-o) required");
    ensure!(!parsed.runs.is_empty(), "number argument (-n) required");
    for (count, search) in &parsed.runs {
        ensure!(*count > 0, "-n must be > 0");
        ensure!(
            search.mode <= shape::MAX_MODE,
            "-m must be 0 to {}",
            shape::MAX_MODE
        );
    }
    ensure!(parsed.nth > 0, "-nth must be > 0");
    ensure!(parsed.output_size > 0, "-s must be > 0");
    Ok(parsed)
}

fn number<T: FromStr>(name: &str, value: &str) -> Result<T>
where
    T::Err: std::error::Error + Send + Sync + 'static,
{
    value
        .parse()
        .with_context(|| format!("invalid value for -{name}: {value}"))
}

/// Parses `rgb`, `rgba`, `rrggbb` or `rrggbbaa`, with an optional leading `#`.
fn parse_color(text: &str) -> Result<[u8; 4]> {
    let hex = text.trim_start_matches('#');
    let digits: Option<Vec<u8>> = hex
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect();
    match digits.as_deref() {
        Some(&[r, g, b]) => Ok([r * 17, g * 17, b * 17, 255]),
        Some(&[r, g, b, a]) => Ok([r * 17, g * 17, b * 17, a * 17]),
        Some(&[r, r2, g, g2, b, b2]) => Ok([r * 16 + r2, g * 16 + g2, b * 16 + b2, 255]),
        Some(&[r, r2, g, g2, b, b2, a, a2]) => {
            Ok([r * 16 + r2, g * 16 + g2, b * 16 + b2, a * 16 + a2])
        }
        _ => bail!("invalid color: {text}"),
    }
}

/// Fills in a `%d` or `%03d` placeholder; `None` if the path has none.
fn numbered_path(path: &str, frame: usize) -> Option<String> {
    let (head, rest) = path.split_once('%')?;
    let (width, tail) = rest.split_once('d')?;
    if !width.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let width = usize::from(width.parse::<u8>().unwrap_or(0));
    Some(format!("{head}{frame:0width$}{tail}"))
}

fn load(path: &str) -> Result<DynamicImage> {
    let bytes = if path == "-" {
        let mut bytes = Vec::new();
        io::stdin().read_to_end(&mut bytes)?;
        bytes
    } else {
        fs::read(path)?
    };
    Ok(image::load_from_memory(&bytes)?)
}

fn save(model: &mut Model, format: Format, path: &str) -> Result<()> {
    match format {
        Format::Svg if path == "-" => io::stdout().write_all(model.svg().as_bytes())?,
        Format::Svg => fs::write(path, model.svg())?,
        Format::Png => model.image().save_with_format(path, ImageFormat::Png)?,
        Format::Jpeg => {
            let mut file = BufWriter::new(File::create(path)?);
            let image = DynamicImage::from(model.image()).into_rgb8();
            JpegEncoder::new_with_quality(&mut file, 95).encode_image(&image)?;
            file.flush()?;
        }
        Format::Gif => {
            let mut file = BufWriter::new(File::create(path)?);
            let mut encoder = GifEncoder::new_with_speed(&mut file, 10);
            encoder.set_repeat(Repeat::Infinite)?;
            let mut frames = model.frames(0.001).peekable();
            while let Some(image) = frames.next() {
                let millis = if frames.peek().is_some() { 500 } else { 2500 };
                let delay = Delay::from_numer_denom_ms(millis, 1);
                encoder.encode_frame(Frame::from_parts(image, 0, 0, delay))?;
            }
            drop(encoder);
            file.flush()?;
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    if std::env::args()
        .skip(1)
        .any(|a| matches!(a.as_str(), "-h" | "-help" | "--help"))
    {
        println!("{USAGE}");
        return Ok(());
    }
    let args = parse_args(std::env::args().skip(1)).context("see primitive -h")?;
    let verbose = args.verbosity > 0;

    if verbose {
        eprintln!("reading {}", args.input);
    }
    let mut input = load(&args.input).with_context(|| format!("reading {}", args.input))?;
    let size = args.input_size;
    if size > 0 && input.width().max(input.height()) > size {
        input = input.resize(size, size, FilterType::Triangle);
    }
    let workers = match args.workers {
        0 => thread::available_parallelism()?.get(),
        n => n,
    };
    let trace = args.verbosity > 1;
    let mut model = Model::new(
        &input.into_rgba8(),
        args.background,
        args.output_size,
        workers,
        trace,
    )?;

    if verbose {
        eprintln!("0: t=0.000, score={:.6}", model.score());
    }
    let start = Instant::now();
    let total: usize = args.runs.iter().map(|(count, _)| count).sum();
    let searches = args
        .runs
        .iter()
        .flat_map(|&(n, search)| std::iter::repeat_n(search, n));
    for (frame, search) in (1..).zip(searches) {
        let step = Instant::now();
        let n = model.step(search);
        if verbose {
            let rate = n as f64 / step.elapsed().as_secs_f64() / 1000.0;
            let (t, score) = (start.elapsed().as_secs_f64(), model.score());
            eprintln!("{frame}: t={t:.3}, score={score:.6}, n={n}, n/s={rate:.1}k");
        }
        for output in &args.outputs {
            let numbered = numbered_path(&output.path, frame);
            let due = numbered.is_some() && output.format != Format::Gif && frame % args.nth == 0;
            if due || frame == total {
                let path = numbered.as_deref().unwrap_or(&output.path);
                if verbose {
                    eprintln!("writing {path}");
                }
                save(&mut model, output.format, path).with_context(|| format!("writing {path}"))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Args> {
        parse_args(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn flags_apply_to_the_counts_that_follow_them() {
        let args = parse("-i a.png -o - -m 2 -n 10 -m=3 -a 0 --n 20 -vv").unwrap();
        let runs: Vec<_> = args
            .runs
            .iter()
            .map(|(n, s)| (*n, s.mode, s.alpha))
            .collect();
        assert_eq!(runs, [(10, 2, Some(128)), (20, 3, None)]);
        assert_eq!(args.verbosity, 2);
    }

    #[test]
    fn a_single_count_takes_flags_from_anywhere() {
        let args = parse("-n 10 -i a.png -o b.SVG -m 5 -rep 2").unwrap();
        assert_eq!((args.runs[0].1.mode, args.runs[0].1.repeat), (5, 2));
        assert_eq!(args.outputs[0].format, Format::Svg);
    }

    #[test]
    fn bad_arguments_are_rejected() {
        for line in [
            "",
            "-i a.png -o b.png",
            "-i a.png -o b.png -n 0",
            "-i a.png -o b.png -n 1 -m 9",
            "-i a.png -o b.png -n 1 -a 256",
            "-i a.png -o b.png -n 1 -nth 0",
            "-i a.png -o b.png -n 1 -bg xyz",
            "-i a.png -o b.txt -n 1",
            "-i a.png -o b.png -n 1 extra",
            "-i a.png -o b.png -n",
        ] {
            assert!(parse(line).is_err(), "accepted: {line}");
        }
    }

    #[test]
    fn colors_and_numbered_paths() {
        assert_eq!(parse_color("#f80").unwrap(), [255, 136, 0, 255]);
        assert_eq!(parse_color("01020304").unwrap(), [1, 2, 3, 4]);
        assert_eq!(numbered_path("f%03d.png", 7).as_deref(), Some("f007.png"));
        assert_eq!(numbered_path("f%d.png", 12).as_deref(), Some("f12.png"));
        assert_eq!(numbered_path("100%.png", 1), None);
    }
}
