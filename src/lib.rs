//! Rebuilds images from geometric primitives.
//!
//! [`Model`] holds a picture in progress: every [`Model::step`] adds the shape that brings it
//! closest to the target. Read images with [`decode`] and [`shrink`], write them with [`save`].

mod files;
mod model;
mod raster;
mod shape;

pub use files::{Format, decode, save, shrink};
pub use model::{Model, Placed, Search};
pub use shape::{MAX_MODE, Shape};
