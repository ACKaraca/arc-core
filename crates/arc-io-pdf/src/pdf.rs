//! PDF output of plot streams (CORE-IO-037). The rules are stated in the crate specification,
//! section "SVG and PDF output as implemented".

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{FRAC_PI_2, TAU};

use arc_base::bitmap::Bitmap;
use arc_base::math::Transform2;
use arc_base::math::{Point2, Vector2};
use arc_base::{Color, ObjectId, Result};
use arc_draft::image::Placed;
use arc_draft::plot::{Item, ItemKind, PlotStream};
use arc_draft::plot_style::{EndStyle, JoinStyle, Pen};
use arc_draft::text_layout::PositionedGlyph;

use crate::common::{
    Gate, OutlineEntry, Output, WriteOptions, check_count, check_stream, pdf_date_of, push_num,
    srgb,
};
use crate::error::reasons;
use crate::font::{Fonts, OBJECTS_PER_FONT, Program, Refusal};
use crate::loss::{Argument, Direction, LossHeader, LossLog, Source};
use crate::path::{
    ArcSeg, Counts, Cx, FillRule, Seg, SubPath, polyline_path, range, region_loops, stroke_paths,
    stroke_width,
};
use crate::svg::{kind, tolerance_text, visible};

/// The most Bezier pieces of one arc.
const MAX_ARC_PIECES: f64 = 1024.0;
/// The largest page edge: 14400 points, the limit of common viewers, in millimeters.
const MAX_PAGE_MM: f64 = 14400.0 * 25.4 / 72.0;
/// The largest radial error of one cubic piece of a quarter circle, relative to the radius.
const QUARTER_ERROR: f64 = 2.7e-4;

/// The compression level of the streams, fixed so that equal documents give equal bytes.
const LEVEL: u8 = 6;

struct Content {
    out: Vec<u8>,
    bad: bool,
    chord: f64,
    arcs: u64,
    alphas: BTreeSet<u8>,
    /// The fonts (indices of the document's font list) the content draws with.
    fonts: BTreeSet<usize>,
    /// The images the content draws, in order: `/I0` is the first.
    images: Vec<Bitmap>,
    /// The operators that set the graphics state in force, by [`Slot`]; empty: not set yet.
    state: [Vec<u8>; 3],
    /// The states that the open `q` operators saved.
    saved: Vec<[Vec<u8>; 3]>,
}

/// The parts of the graphics state that are written only when they change.
#[derive(Clone, Copy)]
enum Slot {
    Fill = 0,
    Stroke = 1,
    Pen = 2,
}

fn pt(mm: f64) -> f64 {
    mm * 72.0 / 25.4
}

impl Content {
    fn new(chord: f64) -> Self {
        Self {
            out: Vec::new(),
            bad: false,
            chord,
            arcs: 0,
            alphas: BTreeSet::new(),
            fonts: BTreeSet::new(),
            images: Vec::new(),
            state: Default::default(),
            saved: Vec::new(),
        }
    }

    /// Keeps the operators written since `start` only when they change `slot`.
    fn changed(&mut self, slot: Slot, start: usize) {
        let new = self.out.split_off(start);
        let held = &mut self.state[slot as usize];
        if *held != new {
            self.out.extend_from_slice(&new);
            *held = new;
        }
    }

    /// Saves the graphics state (`q`).
    fn save(&mut self) {
        self.s("q\n");
        self.saved.push(self.state.clone());
    }

    /// Restores the graphics state of the matching [`save`](Self::save) (`Q`).
    fn restore(&mut self) {
        self.s("Q\n");
        self.state = self.saved.pop().unwrap_or_default();
    }

    fn s(&mut self, text: &str) {
        self.out.extend_from_slice(text.as_bytes());
    }

    /// A length in millimeters, written in points.
    fn n(&mut self, mm: f64) {
        push_num(&mut self.out, pt(mm), &mut self.bad);
        self.s(" ");
    }

    fn raw(&mut self, v: f64) {
        push_num(&mut self.out, v, &mut self.bad);
        self.s(" ");
    }

    fn xy(&mut self, p: Point2) {
        self.n(p.x);
        self.n(p.y);
    }

    fn pieces(&self, a: &ArcSeg) -> u32 {
        let base = (a.dt.abs() / FRAC_PI_2).ceil().max(1.0);
        let ratio = (QUARTER_ERROR * a.radius() / self.chord).max(1.0);
        let n = (a.dt.abs() / FRAC_PI_2 * ratio.powf(1.0 / 6.0)).ceil();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 1..=1024"
        )]
        let n = n.clamp(base, MAX_ARC_PIECES.max(base)) as u32;
        n.max(1)
    }

    /// Cubic pieces from `cur`; the last piece ends at the exact end point.
    fn arc(&mut self, a: &ArcSeg, cur: Point2) {
        let n = self.pieces(a);
        let mut from = cur;
        for i in 0..n {
            let (ta, tb, end) = a.piece(i, n);
            let k: f64 = 4.0 / 3.0 * ((tb - ta) / 4.0).tan();
            let c1: Point2 = from + a.tangent(ta) * k;
            let c2: Point2 = end - a.tangent(tb) * k;
            self.xy(c1);
            self.xy(c2);
            self.xy(end);
            self.s("c\n");
            from = end;
        }
    }

    fn path(&mut self, p: &SubPath) {
        self.xy(p.start);
        self.s("m\n");
        let mut cur = p.start;
        for seg in &p.segs {
            match seg {
                Seg::Line(q) => {
                    self.xy(*q);
                    self.s("l\n");
                    cur = *q;
                }
                Seg::Arc(a) => {
                    self.arcs += 1;
                    self.arc(a, cur);
                    cur = a.to;
                }
            }
        }
        if p.closed {
            self.s("h\n");
        }
    }

    fn rgb(&mut self, color: Color, slot: Slot) {
        let start = self.out.len();
        let [r, g, b, _] = srgb(color);
        for c in [r, g, b] {
            self.raw(f64::from(c) / 255.0);
        }
        self.s(if matches!(slot, Slot::Fill) {
            "rg\n"
        } else {
            "RG\n"
        });
        self.changed(slot, start);
    }

    /// Opens a graphics state for a color with alpha; returns whether `Q` must follow.
    fn state(&mut self, color: Color) -> bool {
        let alpha = srgb(color)[3];
        if alpha == 255 {
            return false;
        }
        self.alphas.insert(alpha);
        self.save();
        self.s(&format!("/A{alpha} gs\n"));
        true
    }

    /// Fills closed loops, which combine by `rule`.
    fn fill(&mut self, paths: &[SubPath], color: Color, rule: FillRule) {
        let q = self.state(color);
        self.rgb(color, Slot::Fill);
        for p in paths {
            self.path(p);
        }
        self.s(match rule {
            FillRule::NonZero => "f\n",
            FillRule::EvenOdd => "f*\n",
        });
        if q {
            self.restore();
        }
    }

    /// Draws `pixels` in the parallelogram of `image`, cut to `boundary`.
    fn image(&mut self, image: &Placed, boundary: &SubPath, pixels: Bitmap) {
        self.save();
        self.path(boundary);
        self.s("W n\n");
        for v in [image.width, image.height, image.position.coords] {
            self.n(v.x);
            self.n(v.y);
        }
        self.s(&format!("cm /I{} Do\n", self.images.len()));
        self.images.push(pixels);
        self.restore();
    }

    fn dot(&mut self, at: Point2, pen: &Pen) {
        let r = 0.5 * visible(pen.width);
        let start = at + Vector2::new(r, 0.0);
        let circle = ArcSeg {
            from: start,
            to: start,
            c: at,
            a: Vector2::new(r, 0.0),
            b: Vector2::new(0.0, r),
            t0: 0.0,
            dt: TAU,
        };
        let path = SubPath {
            start,
            segs: vec![Seg::Arc(circle)],
            closed: true,
        };
        let before = self.arcs;
        self.fill(&[path], pen.color, FillRule::NonZero);
        self.arcs = before;
    }

    fn stroke(&mut self, paths: &[SubPath], width: f64, pen: &Pen) {
        let q = self.state(pen.color);
        self.rgb(pen.color, Slot::Stroke);
        let start = self.out.len();
        self.n(width.max(0.0));
        self.s("w ");
        self.s(match pen.cap {
            EndStyle::Butt => "0 J ",
            EndStyle::Round => "1 J ",
            EndStyle::Square => "2 J ",
        });
        self.s(match pen.join {
            JoinStyle::Miter => "0 j\n",
            JoinStyle::Round => "1 j\n",
            JoinStyle::Bevel => "2 j\n",
        });
        self.changed(Slot::Pen, start);
        for p in paths {
            self.path(p);
        }
        self.s("S\n");
        if q {
            self.restore();
        }
    }
}

/// Writes a document of one page per stream.
///
/// The bytes depend only on the streams and the options (no date unless
/// [`WriteOptions::creation_date`] is set). Streams are deflated; layers are optional content
/// groups; circular and elliptical arcs are cubic Bezier curves within [`WriteOptions::chord_mm`];
/// fills use the nonzero rule; masks are filled in the paper color; outline glyph runs are
/// reported and not written. The size limit counts page content before compression, which bounds
/// the memory as well as the file.
///
/// # Errors
///
/// `io.pdf.option_invalid`, `io.pdf.stream_invalid`, `io.limit_exceeded` and `base.cancelled`.
#[expect(
    clippy::too_many_lines,
    reason = "one pass over the streams, the fonts and the objects of the file"
)]
pub fn write_pdf(streams: &[&PlotStream], options: &mut WriteOptions<'_>) -> Result<Output> {
    options.validate()?;
    if streams.is_empty() {
        return Err(crate::error::option("streams"));
    }
    for s in streams {
        check_stream(s, MAX_PAGE_MM)?;
    }
    options.validate_outline(streams.len())?;
    let total = check_count(options, streams, false)?;
    let cx = options.cx();
    let (title, date) = (options.title.clone(), pdf_date_of(options));
    let outline = options.outline.clone();
    let layers: Vec<ObjectId> = streams
        .iter()
        .flat_map(|s| s.items.iter().filter_map(|i| i.layer))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let index: BTreeMap<ObjectId, usize> = layers.iter().copied().zip(0..).collect();
    let fonts = Fonts::collect(streams, &options.limits);

    let mut gate = Gate::new(options, total);
    let mut loss = LossLog::bounded();
    let mut pages = Vec::with_capacity(streams.len());
    let mut written = 0usize;
    for stream in streams {
        gate.tick(written)?;
        let page = page_content(stream, &cx, &index, &fonts, &mut gate, &mut loss, written)?;
        written += page.0.out.len();
        pages.push(page);
    }
    let failed: u64 = streams.iter().map(|s| s.failed.len() as u64).sum();
    let first = streams.iter().find_map(|s| s.failed.first());
    loss.add(
        reasons::SOURCES_FAILED,
        "entity",
        first.map(ToString::to_string).as_deref().map(Source::Text),
        failed,
    );
    if pages.iter().any(|(c, _)| c.bad) {
        return Err(range());
    }

    let mut file = File::default();
    file.out.extend_from_slice(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n");
    let first_layer = 4;
    let refs = |ids: &mut dyn Iterator<Item = usize>| {
        ids.map(|n| format!("{n} 0 R"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let ocgs = refs(&mut (first_layer..first_layer + layers.len()));
    let first_page = first_layer + layers.len();
    let kids = refs(&mut (0..pages.len()).map(|p| first_page + 2 * p));
    let mut catalog = String::from("<< /Type /Catalog /Pages 2 0 R");
    // The outline objects follow the fonts: the root, then the entries in document order.
    let outline_root = first_page + 2 * pages.len() + OBJECTS_PER_FONT * fonts.embedded().count();
    if !outline.is_empty() {
        catalog += &format!(" /Outlines {outline_root} 0 R /PageMode /UseOutlines");
    }
    if !layers.is_empty() {
        catalog +=
            &format!(" /OCProperties << /OCGs [{ocgs}] /D << /Order [{ocgs}] /ON [{ocgs}] >> >>");
    }
    file.object(1, format!("{catalog} >>").as_bytes());
    file.object(
        2,
        format!("<< /Type /Pages /Count {} /Kids [{kids}] >>", pages.len()).as_bytes(),
    );
    let mut info = String::from("<< /Producer (Arc arc-io-pdf)");
    if let Some(t) = &title {
        info += &format!(" /Title {}", pdf_string(t));
    }
    if let Some(d) = &date {
        info += &format!(" /CreationDate ({d})");
    }
    file.object(3, format!("{info} >>").as_bytes());
    for (i, id) in layers.iter().enumerate() {
        file.object(
            first_layer + i,
            format!("<< /Type /OCG /Name {} >>", pdf_string(&id.to_string())).as_bytes(),
        );
    }
    // The objects of the embedded fonts follow the pages, in list order.
    let first_font = first_page + 2 * pages.len();
    let bases: BTreeMap<usize, usize> = fonts
        .embedded()
        .zip(0..)
        .map(|((at, _), n)| (at, first_font + OBJECTS_PER_FONT * n))
        .collect();
    // The images, each with its mask, follow the outline.
    let mut size = outline_root;
    if !outline.is_empty() {
        size = file.outline(outline_root, &outline, first_page);
    }
    let mut next_image = size;
    for (p, (content, used)) in pages.iter().enumerate() {
        if let Some(stream) = streams.get(p) {
            file.page(
                first_page + 2 * p,
                stream,
                content,
                used,
                (first_layer, next_image),
                &bases,
            );
            for image in &content.images {
                file.image(next_image, image);
                next_image += 2;
            }
        }
    }
    for (at, program) in fonts.embedded() {
        if let Some(base) = bases.get(&at) {
            file.font(*base, program);
        }
    }
    file.trailer(next_image);
    gate.finish(file.out.len())?;
    Ok(Output {
        bytes: file.out,
        report: loss.finish(LossHeader::new("pdf", "1.7", Direction::Export, None)),
    })
}

/// A PDF text string: a literal for printable ASCII, UTF-16 in hexadecimal otherwise.
fn pdf_string(text: &str) -> String {
    if text.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        let mut out = String::from("(");
        for c in text.chars() {
            if matches!(c, '(' | ')' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out + ")"
    } else {
        let mut out = String::from("<FEFF");
        for unit in text.encode_utf16() {
            out += &format!("{unit:04X}");
        }
        out + ">"
    }
}

/// One outline entry with its object number and links.
struct OutlineItem<'e> {
    entry: &'e OutlineEntry,
    number: usize,
    parent: usize,
    prev: Option<usize>,
    next: Option<usize>,
    first: Option<usize>,
    last: Option<usize>,
    /// The descendants, open (positive).
    count: usize,
}

#[derive(Default)]
struct File {
    out: Vec<u8>,
    /// The byte offset of each written object, with its number.
    offsets: BTreeMap<usize, usize>,
}

impl File {
    fn object(&mut self, number: usize, body: &[u8]) {
        self.offsets.insert(number, self.out.len());
        self.out
            .extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        self.out.extend_from_slice(body);
        self.out.extend_from_slice(b"\nendobj\n");
    }

    fn trailer(&mut self, size: usize) {
        let xref = self.out.len();
        self.out
            .extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
        for n in 1..size {
            let at = self.offsets.get(&n).copied().unwrap_or(0);
            self.out
                .extend_from_slice(format!("{at:010} 00000 n \n").as_bytes());
        }
        self.out.extend_from_slice(
            format!(
                "trailer\n<< /Size {size} /Root 1 0 R /Info 3 0 R >>\nstartxref\n{xref}\n%%EOF\n"
            )
            .as_bytes(),
        );
    }
}

impl File {
    /// The outline: the root at `root` and one item per entry after it, in document order.
    /// Returns the number after the last object. `first_page` is the object of page 0. The depth
    /// was bounded by [`WriteOptions::validate_outline`].
    fn outline(&mut self, root: usize, entries: &[OutlineEntry], first_page: usize) -> usize {
        let mut items = Vec::new();
        let (first, last, _) = Self::flatten(entries, root, root, &mut items);
        self.object(
            root,
            format!(
                "<< /Type /Outlines /First {} 0 R /Last {} 0 R /Count {} >>",
                first.unwrap_or(root),
                last.unwrap_or(root),
                items.len()
            )
            .as_bytes(),
        );
        for item in &items {
            let mut body = format!(
                "<< /Title {} /Parent {} 0 R /Dest [{} 0 R /Fit]",
                pdf_string(&item.entry.title),
                item.parent,
                first_page + 2 * item.entry.page
            );
            for (key, n) in [
                ("Prev", item.prev),
                ("Next", item.next),
                ("First", item.first),
                ("Last", item.last),
            ] {
                if let Some(n) = n {
                    body += &format!(" /{key} {n} 0 R");
                }
            }
            if item.count > 0 {
                body += &format!(" /Count {}", item.count);
            }
            self.object(item.number, format!("{body} >>").as_bytes());
        }
        root + 1 + items.len()
    }

    /// Numbers `entries` after `items` (document order) and links siblings; returns the numbers
    /// of the first and last entry of the level and how many items it added.
    fn flatten<'e>(
        entries: &'e [OutlineEntry],
        parent: usize,
        root: usize,
        items: &mut Vec<OutlineItem<'e>>,
    ) -> (Option<usize>, Option<usize>, usize) {
        let start = items.len();
        let (mut first, mut previous) = (None, None::<usize>);
        for entry in entries {
            let number = root + 1 + items.len();
            items.push(OutlineItem {
                entry,
                number,
                parent,
                prev: previous,
                next: None,
                first: None,
                last: None,
                count: 0,
            });
            if let Some(p) = previous
                && let Some(item) = items.get_mut(p - root - 1)
            {
                item.next = Some(number);
            }
            let (kid_first, kid_last, added) = Self::flatten(&entry.children, number, root, items);
            if let Some(item) = items.get_mut(number - root - 1) {
                (item.first, item.last, item.count) = (kid_first, kid_last, added);
            }
            first = first.or(Some(number));
            previous = Some(number);
        }
        (first, previous, items.len() - start)
    }

    /// The objects of one embedded font from `base`: the composite font, its descendant font,
    /// the font descriptor, the font file and the ToUnicode map.
    fn font(&mut self, base: usize, program: &Program) {
        let name = &program.name;
        self.object(
            base,
            format!(
                "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >>",
                base + 1,
                base + 4
            )
            .as_bytes(),
        );
        self.object(
            base + 1,
            format!(
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {} 0 R /W [{}] /CIDToGIDMap /Identity >>",
                base + 2,
                program.widths
            )
            .as_bytes(),
        );
        self.object(
            base + 2,
            format!(
                "<< /Type /FontDescriptor /FontName /{name} {} /FontFile2 {} 0 R >>",
                program.descriptor,
                base + 3
            )
            .as_bytes(),
        );
        self.stream(
            base + 3,
            &format!("/Length1 {} ", program.file.len()),
            &program.file,
        );
        self.stream(base + 4, "", &program.to_unicode);
    }

    /// The image object `number` and its mask of opacity `number + 1`.
    fn image(&mut self, number: usize, image: &Bitmap) {
        let entries = |space: &str| {
            format!(
                "/Type /XObject /Subtype /Image /Width {} /Height {} /BitsPerComponent 8 /ColorSpace /{space} ",
                image.width(),
                image.height()
            )
        };
        let (mut colors, mut alphas) = (Vec::new(), Vec::new());
        for pixel in image.rgba().chunks_exact(4) {
            if let [color @ .., alpha] = pixel {
                colors.extend(color);
                alphas.push(*alpha);
            }
        }
        self.stream(
            number,
            &format!("{}/SMask {} 0 R ", entries("DeviceRGB"), number + 1),
            &colors,
        );
        self.stream(number + 1, &entries("DeviceGray"), &alphas);
    }

    /// A stream object `number` with the entries `extra` and the bytes `data`, deflated.
    fn stream(&mut self, number: usize, extra: &str, data: &[u8]) {
        let data = miniz_oxide::deflate::compress_to_vec_zlib(data, LEVEL);
        let mut body = format!(
            "<< /Length {} /Filter /FlateDecode {extra}>>\nstream\n",
            data.len()
        )
        .into_bytes();
        body.extend_from_slice(&data);
        body.extend_from_slice(b"\nendstream");
        self.object(number, &body);
    }

    /// The page object `number` and its content stream `number + 1`.
    fn page(
        &mut self,
        number: usize,
        stream: &PlotStream,
        content: &Content,
        used: &BTreeSet<usize>,
        (first_layer, first_image): (usize, usize),
        bases: &BTreeMap<usize, usize>,
    ) {
        let mut resources = String::from("<< ");
        if !content.alphas.is_empty() {
            resources += "/ExtGState << ";
            for a in &content.alphas {
                let mut v = Vec::new();
                push_num(&mut v, f64::from(*a) / 255.0, &mut false);
                let v = String::from_utf8(v).unwrap_or_default();
                resources += &format!("/A{a} << /Type /ExtGState /CA {v} /ca {v} >> ");
            }
            resources += ">> ";
        }
        if !used.is_empty() {
            resources += "/Properties << ";
            for l in used {
                resources += &format!("/L{l} {} 0 R ", first_layer + l);
            }
            resources += ">> ";
        }
        if !content.fonts.is_empty() {
            resources += "/Font << ";
            for at in &content.fonts {
                if let Some(base) = bases.get(at) {
                    resources += &format!("/F{at} {base} 0 R ");
                }
            }
            resources += ">> ";
        }
        if !content.images.is_empty() {
            resources += "/XObject << ";
            for i in 0..content.images.len() {
                resources += &format!("/I{i} {} 0 R ", first_image + 2 * i);
            }
            resources += ">> ";
        }
        resources += ">>";
        let mut media = Content::new(0.0);
        media.n(stream.width);
        media.n(stream.height);
        let media = String::from_utf8(media.out).unwrap_or_default();
        self.object(
            number,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {}] /Resources {resources} /Contents {} 0 R >>",
                media.trim_end(),
                number + 1
            )
            .as_bytes(),
        );
        self.stream(number + 1, "", &content.out);
    }
}

/// The content stream of one page and the indices of the layers it uses.
fn page_content(
    stream: &PlotStream,
    cx: &Cx,
    index: &BTreeMap<ObjectId, usize>,
    fonts: &Fonts,
    gate: &mut Gate<'_, '_>,
    loss: &mut LossLog,
    written: usize,
) -> Result<(Content, BTreeSet<usize>)> {
    let mut c = Content::new(cx.chord);
    let paper = Color::new(
        stream.paper_color.r,
        stream.paper_color.g,
        stream.paper_color.b,
        1.0,
    );
    c.rgb(paper, Slot::Fill);
    c.s("0 0 ");
    c.n(stream.width);
    c.n(stream.height);
    c.s("re f\n");
    c.save();
    c.s("4 M\n");
    let [lo, hi] = stream.area;
    c.xy(lo);
    c.n(hi.x - lo.x);
    c.n(hi.y - lo.y);
    c.s("re W n\n");
    let mut used = BTreeSet::new();
    let mut open: Option<(Option<usize>, Option<usize>)> = None;
    for item in &stream.items {
        gate.tick(written + c.out.len())?;
        let key = (item.clip, item.layer.and_then(|l| index.get(&l).copied()));
        if open != Some(key) {
            close_run(&mut c, open);
            if let Some(clip) = key.0.and_then(|i| stream.clips.get(i)) {
                c.save();
                let path = polyline_path(clip, cx)?;
                c.path(&path);
                c.s("W n\n");
            }
            if let Some(l) = key.1 {
                used.insert(l);
                c.s(&format!("/OC /L{l} BDC\n"));
            }
            open = Some(key);
        }
        item_out(&mut c, item, paper, cx, fonts, loss)?;
    }
    close_run(&mut c, open);
    c.restore();
    Ok((c, used))
}

/// Writes the glyphs of one run as text: one text object per glyph, whose text matrix carries the
/// placement, the size and the glyph's pen position, so the outlines are positioned exactly.
fn glyphs_out(
    c: &mut Content,
    font: usize,
    size: f64,
    glyphs: &[PositionedGlyph],
    placement: &Transform2,
    pen: &Pen,
) -> usize {
    let closes = c.state(pen.color);
    c.rgb(pen.color, Slot::Fill);
    c.fonts.insert(font);
    let m = placement.matrix();
    let linear = [
        m[(0, 0)] * size,
        m[(1, 0)] * size,
        m[(0, 1)] * size,
        m[(1, 1)] * size,
    ];
    let mut written = 0;
    for g in glyphs {
        let Ok(code) = u16::try_from(g.id) else {
            continue;
        };
        let origin = placement * g.position;
        c.s(&format!("BT /F{font} 1 Tf "));
        for v in linear {
            c.raw(pt(v));
            c.s(" ");
        }
        c.xy(origin);
        c.s(&format!("Tm <{code:04X}> Tj ET\n"));
        written += 1;
    }
    if closes {
        c.restore();
    }
    written
}

fn close_run(c: &mut Content, open: Option<(Option<usize>, Option<usize>)>) {
    if let Some((clip, layer)) = open {
        if layer.is_some() {
            c.s("EMC\n");
        }
        if clip.is_some() {
            c.restore();
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one match over the item kinds, as the other writers"
)]
fn item_out(
    c: &mut Content,
    item: &Item,
    paper: Color,
    cx: &Cx,
    fonts: &Fonts,
    loss: &mut LossLog,
) -> Result<()> {
    let source = || item.source.to_string();
    let name = kind(item);
    let mut counts = Counts::default();
    let arcs_before = c.arcs;
    match &item.kind {
        ItemKind::Point { at, pen } => c.dot(*at, pen),
        ItemKind::Stroke { curve, pieces, pen } => {
            match stroke_paths(curve, pieces.as_deref(), cx, &mut counts)? {
                Some((paths, dots)) => {
                    let (width, tapered) = stroke_width(curve, pen.width);
                    counts.widths += u64::from(tapered);
                    if !paths.is_empty() {
                        c.stroke(&paths, width, pen);
                    }
                    for d in dots {
                        c.dot(d, pen);
                    }
                }
                None => {
                    loss.add(
                        reasons::ITEMS_FAILED,
                        name,
                        Some(Source::Text(&source())),
                        1,
                    );
                    return Ok(());
                }
            }
        }
        ItemKind::Fill { region, pen } => {
            let path = polyline_path(region, cx)?;
            c.fill(&[path], pen.color, FillRule::NonZero);
        }
        ItemKind::RegionFill { region, pen } => match region_loops(region, cx, &mut counts)? {
            Some(loops) => c.fill(&loops, pen.color, FillRule::EvenOdd),
            None => {
                loss.add(
                    reasons::ITEMS_FAILED,
                    name,
                    Some(Source::Text(&source())),
                    1,
                );
                return Ok(());
            }
        },
        ItemKind::Mask { region } => {
            let path = polyline_path(region, cx)?;
            c.fill(&[path], paper, FillRule::NonZero);
        }
        ItemKind::Image {
            image,
            opacity,
            pixels,
        } => match pixels {
            Some(pixels) => {
                let path = polyline_path(&image.boundary, cx)?;
                c.image(image, &path, image.adjust.apply(pixels, *opacity));
            }
            None => {
                loss.add(
                    reasons::ITEMS_FAILED,
                    name,
                    Some(Source::Text(&source())),
                    1,
                );
                return Ok(());
            }
        },
        ItemKind::Glyphs {
            font,
            size,
            glyphs,
            placement,
            pen,
        } => {
            let Some((at, used)) = fonts.get(font) else {
                loss.add(
                    reasons::FONT_INVALID,
                    name,
                    Some(Source::Text(&source())),
                    1,
                );
                return Ok(());
            };
            match &used.program {
                Ok(_) => {
                    // A run counts as written only with a glyph drawn; the others are lost.
                    let drawn = glyphs_out(c, at, *size, glyphs, placement, pen);
                    if drawn > 0 {
                        loss.add(
                            reasons::ITEMS_WRITTEN,
                            name,
                            Some(Source::Text(&source())),
                            1,
                        );
                    }
                    let skipped = u64::try_from(glyphs.len() - drawn).unwrap_or(u64::MAX);
                    if skipped > 0 {
                        loss.add(
                            reasons::FONT_INVALID,
                            name,
                            Some(Source::Text(&source())),
                            skipped,
                        );
                    }
                }
                Err(refusal) => {
                    let reason = match refusal {
                        Refusal::Restricted => reasons::FONT_RESTRICTED,
                        Refusal::Unsupported => reasons::FONT_UNSUPPORTED,
                        Refusal::Invalid => reasons::FONT_INVALID,
                    };
                    loss.add(reason, name, Some(Source::Text(&source())), 1);
                }
            }
            return Ok(());
        }
    }
    let arcs = c.arcs - arcs_before;
    let argument = |v: f64| vec![("tolerance_mm".to_owned(), Argument::Text(tolerance_text(v)))];
    loss.add_with(
        reasons::NURBS_FLATTENED,
        name,
        Some(Source::Text(&source())),
        counts.nurbs,
        argument(cx.chord),
    );
    loss.add_with(
        reasons::ARCS_APPROXIMATED,
        name,
        Some(Source::Text(&source())),
        arcs,
        argument(cx.chord),
    );
    loss.add(
        reasons::POLYLINE_WIDTH_APPROXIMATED,
        name,
        Some(Source::Text(&source())),
        counts.widths,
    );
    if counts.nurbs + counts.widths + arcs == 0 {
        loss.add(
            reasons::ITEMS_WRITTEN,
            name,
            Some(Source::Text(&source())),
            1,
        );
    }
    Ok(())
}
