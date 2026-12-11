//! The authored claw outlines, compiled in as path commands.
//!
//! Every master holds the left claw only, in the coordinates of its whole
//! canvas; the right claw is its mirror about the canvas's vertical centre.

use std::sync::LazyLock;

use tiny_skia::{LineCap, LineJoin, Path, PathBuilder, Rect, Stroke};

pub(super) struct Edges {
    pub(super) keyline: Path,
    pub(super) rim: Path,
}

fn band(path: &Path, width: f32) -> Path {
    // Expand once in artwork coordinates. A subpixel line drawn as a hairline
    // can snap differently on the mirrored claw, hiding a low-charge colour.
    let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    path.stroke(&stroke, 4.0)
        .expect("an authored stroke has an area")
}

impl Edges {
    fn new(path: &Path, (keyline, rim): (f32, f32)) -> Self {
        Self {
            keyline: band(path, keyline),
            rim: band(path, rim),
        }
    }
}

/// One authored left claw.
pub(super) struct Artwork {
    /// The closed silhouette.
    pub(super) outline: Path,
    /// The actual tip-to-wrist bounds (not the off-curve control points).
    pub(super) bounds: Rect,
    /// Filled shape of the knuckle stroke, where there is room to show it.
    pub(super) hinge: Option<Path>,
    edges: Edges,
    full_edges: Option<Edges>,
}

impl Artwork {
    fn new(
        outline: Path,
        hinge: Option<Path>,
        widths: (f32, f32),
        full_widths: Option<(f32, f32)>,
    ) -> Self {
        let bounds = outline
            .compute_tight_bounds()
            .expect("an authored pincer has an area");
        let edges = Edges::new(&outline, widths);
        let full_edges = full_widths.map(|w| Edges::new(&outline, w));
        Self {
            outline,
            bounds,
            hinge,
            edges,
            full_edges,
        }
    }

    pub(super) fn edges(&self, full: bool) -> &Edges {
        if full {
            self.full_edges.as_ref().unwrap_or(&self.edges)
        } else {
            &self.edges
        }
    }
}

/// The macOS master, on its 58x36 canvas.
pub(super) fn macos() -> &'static Artwork {
    static ARTWORK: LazyLock<Artwork> = LazyLock::new(|| {
        Artwork::new(
            path(&[MACOS_OUTLINE]),
            Some(band(&path(&[MACOS_HINGE]), 1.269)),
            (2.864, 1.331),
            None,
        )
    });
    &ARTWORK
}

/// The Windows master and the right edge of its left claw's slot, on a 16x16 canvas.
///
/// Below 24 pixels the claw loses its outer spur, inner tooth and hinge, which
/// would only smear at that size.
pub(super) fn windows(size: u32) -> (&'static Artwork, f32) {
    static SMALL: LazyLock<Artwork> = LazyLock::new(|| windows_art(false));
    static LARGE: LazyLock<Artwork> = LazyLock::new(|| windows_art(true));
    if size < 24 {
        (&SMALL, 7.0)
    } else {
        (&LARGE, 7.35)
    }
}

fn windows_art(detailed: bool) -> Artwork {
    let (shoulder, tooth, hinge) = if detailed {
        (
            WINDOWS_LARGE_SPUR,
            WINDOWS_LARGE_TOOTH,
            Some(band(&path(&[WINDOWS_LARGE_HINGE]), 0.34)),
        )
    } else {
        (WINDOWS_SMALL_SHOULDER, WINDOWS_SMALL_NOTCH, None)
    };
    let outline = path(&[
        WINDOWS_WRIST,
        shoulder,
        WINDOWS_UPPER_JAW,
        tooth,
        WINDOWS_LOWER_JAW,
    ]);
    Artwork::new(outline, hinge, (1.25, 0.64), Some((0.98, 0.34)))
}

/// One path command, with the absolute coordinates of the authored curve.
#[derive(Clone, Copy)]
enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

use Seg::{Close, Cubic, Line, Move, Quad};

/// Chains `runs` into one path; each run continues from where the last ended.
fn path(runs: &[&[Seg]]) -> Path {
    let mut builder = PathBuilder::new();
    for &seg in runs.iter().copied().flatten() {
        match seg {
            Move(x, y) => builder.move_to(x, y),
            Line(x, y) => builder.line_to(x, y),
            Quad(x1, y1, x, y) => builder.quad_to(x1, y1, x, y),
            Cubic(x1, y1, x2, y2, x, y) => builder.cubic_to(x1, y1, x2, y2, x, y),
            Close => builder.close(),
        }
    }
    builder.finish().expect("authored artwork draws a path")
}

const MACOS_OUTLINE: &[Seg] = &[
    Move(7.363, 31.668),
    Cubic(6.693, 29.668, 5.129, 29.001, 4.012, 27.001),
    Cubic(2.002, 24.000, 1.779, 20.000, 2.672, 16.333),
    Line(4.012, 12.000),
    Quad(4.012, 10.999, 3.566, 9.666),
    Quad(3.342, 8.666, 4.012, 8.999),
    Line(5.352, 9.999),
    Cubic(8.703, 4.332, 13.840, 1.999, 18.754, 2.665),
    Quad(20.318, 2.665, 21.881, 3.332),
    Quad(22.551, 3.999, 21.658, 4.332),
    Cubic(18.977, 4.999, 16.297, 6.666, 14.287, 8.999),
    Quad(13.170, 10.333, 12.500, 12.000),
    Line(11.383, 12.333),
    Line(11.383, 13.666),
    Quad(9.820, 16.667, 11.160, 17.667),
    Quad(12.277, 18.667, 14.287, 15.666),
    Line(15.627, 12.666),
    Quad(16.074, 11.666, 16.520, 12.666),
    Line(16.967, 14.000),
    Cubic(19.424, 14.000, 21.211, 12.000, 22.551, 9.999),
    Quad(23.221, 8.999, 22.998, 10.666),
    Cubic(22.328, 15.000, 20.318, 18.333, 17.861, 20.667),
    Quad(16.297, 22.667, 15.627, 25.667),
    Cubic(14.734, 29.001, 13.170, 30.334, 11.160, 31.334),
    Line(10.043, 33.668),
    Quad(9.596, 34.335, 9.150, 33.668),
    Close,
];

const MACOS_HINGE: &[Seg] = &[Move(5.129, 11.333), Quad(6.916, 11.333, 8.703, 15.333)];

/// Wrist up the outer edge to the shoulder, shared by both Windows masters.
const WINDOWS_WRIST: &[Seg] = &[
    Move(2.13, 11.73),
    Cubic(1.16, 11.01, 0.39, 9.98, 0.38, 8.67),
    Quad(0.31, 7.35, 1.02, 6.11),
];

/// The small master's plain rounded shoulder.
const WINDOWS_SMALL_SHOULDER: &[Seg] = &[Line(1.17, 5.40), Quad(1.21, 5.11, 1.72, 5.24)];

/// The large master's outer spur.
const WINDOWS_LARGE_SPUR: &[Seg] = &[
    Line(1.14, 5.47),
    Quad(1.17, 5.20, 1.04, 4.89),
    Quad(0.99, 4.69, 1.27, 4.77),
    Line(1.75, 5.03),
];

/// Over the upper jaw, round its tip and back into the mouth.
const WINDOWS_UPPER_JAW: &[Seg] = &[
    Cubic(2.76, 3.63, 4.22, 2.47, 5.96, 2.46),
    Quad(6.51, 2.43, 6.64, 2.73),
    Quad(6.80, 2.99, 6.38, 3.20),
    Cubic(4.87, 3.71, 3.59, 4.72, 2.91, 5.81),
    Quad(2.27, 6.85, 2.59, 7.38),
    Quad(2.88, 7.90, 3.56, 7.65),
];

/// The small master's open mouth corner.
const WINDOWS_SMALL_NOTCH: &[Seg] = &[Line(4.66, 7.12), Quad(4.87, 7.01, 5.07, 7.27)];

/// The large master's inner tooth.
const WINDOWS_LARGE_TOOTH: &[Seg] = &[
    Line(4.35, 6.64),
    Quad(4.55, 6.31, 4.79, 6.55),
    Line(5.16, 7.15),
];

/// Out along the lower jaw and down the inner edge back to the wrist.
const WINDOWS_LOWER_JAW: &[Seg] = &[
    Cubic(5.73, 7.27, 6.12, 6.86, 6.47, 6.53),
    Quad(6.79, 6.26, 6.70, 6.81),
    Cubic(6.60, 8.05, 5.90, 9.07, 4.94, 9.85),
    Quad(4.36, 10.35, 4.12, 11.29),
    Quad(3.86, 12.16, 3.51, 12.60),
    Line(3.13, 13.06),
    Quad(2.88, 13.33, 2.51, 13.13),
    Line(1.97, 12.63),
    Quad(1.83, 12.45, 2.04, 12.11),
    Close,
];

const WINDOWS_LARGE_HINGE: &[Seg] = &[Move(1.63, 5.43), Quad(2.19, 5.47, 2.50, 6.16)];
