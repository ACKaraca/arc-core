//! Raster images in the raster, SVG and PDF output: the same page in each.

#![allow(
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "tests"
)]

mod common;

use std::sync::Arc;

use arc_base::bitmap::Bitmap;
use arc_base::math::{Point2, Vector2};
use arc_draft::image::{Adjust, ImageSource, Placed};
use arc_draft::plot::{ItemKind, PlotStream};
use arc_draft::raster::{RasterOptions, render};
use arc_geom::{Polyline2, PolylineVertex};
use arc_io_pdf::{WriteOptions, write_pdf, write_svg};
use common::{PAPER, empty, ids, item};

struct Files;

impl ImageSource for Files {
    fn image(&self, path: &str) -> Option<Arc<Bitmap>> {
        // Red and green above, blue and a transparent pixel below.
        let rgba = [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [0, 0, 0, 0],
        ];
        (path == "plan.png").then(|| Arc::new(Bitmap::new(2, 2, rgba.concat()).unwrap()))
    }
}

/// An image 20 x 20 at (10, 10), turned a quarter to the left, without its corner at the green pixel.
fn page(path: &str) -> PlotStream {
    let corners = [
        (10.0, 10.0),
        (30.0, 10.0),
        (30.0, 30.0),
        (14.0, 30.0),
        (10.0, 26.0),
    ];
    let vertices = corners.map(|(x, y)| PolylineVertex::new(Point2::new(x, y), 0.0));
    let image = Placed {
        path: path.to_owned(),
        boundary: Polyline2::new(vertices.to_vec(), true).unwrap(),
        position: Point2::new(30.0, 10.0),
        width: Vector2::new(0.0, 20.0),
        height: Vector2::new(-20.0, 0.0),
        adjust: Adjust {
            transparent: true,
            ..Adjust::default()
        },
    };
    let mut s = empty(40.0, 40.0);
    s.items = vec![item(
        ids(1)[0],
        ItemKind::Image {
            image,
            opacity: 1.0,
            pixels: None,
        },
    )];
    s.load_images(&Files);
    s
}

const PAPER_COLOR: [u8; 3] = [PAPER[0], PAPER[1], PAPER[2]];

/// The colors at the middle of the pixels: turned to the left, the top row runs up at the left.
const EXPECTED: [((f64, f64), [u8; 3]); 5] = [
    ((13.0, 13.0), [255, 0, 0]),
    ((15.0, 26.0), [0, 255, 0]),
    ((27.0, 13.0), [0, 0, 255]),
    ((27.0, 27.0), PAPER_COLOR),
    ((11.0, 29.0), PAPER_COLOR),
];

#[test]
fn the_raster_shows_the_image_in_its_place() {
    let options = RasterOptions {
        dpi: 254.0,
        ..RasterOptions::default()
    };
    let raster = render(&page("plan.png"), &options).unwrap();
    for ((x, y), color) in EXPECTED {
        let at = raster
            .pixel((x * 10.0) as u32, ((40.0 - y) * 10.0) as u32)
            .unwrap();
        let near = at.iter().zip(color).all(|(a, b)| a.abs_diff(b) < 12);
        assert!(near, "({x}, {y}): {at:?} is not {color:?}");
    }
}

#[test]
fn an_svg_holds_the_pixels() {
    let svg = write_svg(&page("plan.png"), &mut WriteOptions::default()).unwrap();
    assert_eq!(svg.report.summary.failed, 0);
    let text = String::from_utf8(svg.bytes).unwrap();
    assert!(text.contains("href=\"data:image/png;base64,"), "{text}");
    if let Ok(path) = std::env::var("ARC_TEST_SVG") {
        std::fs::write(path, text).unwrap();
    }
}

#[test]
fn a_pdf_holds_the_pixels_and_their_opacity() {
    let pdf = write_pdf(&[&page("plan.png")], &mut WriteOptions::default()).unwrap();
    assert_eq!(pdf.report.summary.failed, 0);
    let holds = |text: &str| pdf.bytes.windows(text.len()).any(|w| w == text.as_bytes());
    assert!(holds("/Subtype /Image") && holds("/SMask"));
    if let Ok(path) = std::env::var("ARC_TEST_PDF") {
        std::fs::write(path, &pdf.bytes).unwrap();
    }
}

#[test]
fn an_image_without_pixels_is_reported() {
    let stream = page("missing.png");
    let pdf = write_pdf(&[&stream], &mut WriteOptions::default()).unwrap();
    let svg = write_svg(&stream, &mut WriteOptions::default()).unwrap();
    assert_eq!(pdf.report.summary.failed, 1);
    assert_eq!(svg.report.summary.failed, 1);
}
