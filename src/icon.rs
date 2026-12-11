//! The tray icon: just two pincers, each filled from the wrist up with the
//! charge of one half.

mod artwork;

use artwork::Artwork;
use tiny_skia::{BlendMode, FillRule, Paint, Pixmap, PixmapMut, Rect, Transform};

use crate::config::Thresholds;

/// Everything the tray icon shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    /// No keyboard is connected: the outlined claws, see-through.
    Offline,
    Battery {
        left: Option<u8>,
        right: Option<u8>,
        thresholds: Thresholds,
        layer: Option<u8>,
    },
    /// The keyboard is reachable, but its selected profile is not this host.
    OtherProfile(u8),
}

const WHITE: [u8; 3] = [255; 3];
const YELLOW: [u8; 3] = [255, 215, 40];
const RED: [u8; 3] = [255, 69, 58];
/// How opaque the icon is while no keyboard is connected, out of 255.
const OFFLINE_ALPHA: u16 = 128;
const KEYLINE: [u8; 3] = [28; 3];
// Just enough shade to distinguish the uncharged part from white on a light menu bar.
const EMPTY_ALPHA: u8 = 36;

/// 3x5 digits, one row per byte, most significant of the three bits on the left.
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b001, 0b001, 0b001],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

fn paint(colour: [u8; 3], alpha: u8) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(colour[0], colour[1], colour[2], alpha);
    paint
}

fn battery_colour(percent: u8, thresholds: Thresholds) -> [u8; 3] {
    if percent <= thresholds.critical() {
        RED
    } else if percent <= thresholds.warning() {
        YELLOW
    } else {
        WHITE
    }
}

fn draw_claw(
    pixmap: &mut Pixmap,
    art: &Artwork,
    transform: Transform,
    square: bool,
    percent: Option<u8>,
    colour: [u8; 3],
) {
    let full = percent == Some(100);
    let edges = art.edges(full);
    pixmap.fill_path(
        &edges.keyline,
        &paint(KEYLINE, 255),
        FillRule::Winding,
        transform,
        None,
    );

    if let Some(percent) = percent {
        let (width, height) = (pixmap.width(), pixmap.height());
        // The square design has vertical padding. Measure charge from the wrist
        // to the tip, not from the bottom of the transparent icon canvas.
        let empty = match percent {
            0 => height,
            100 => 0,
            p => {
                let level = art.bounds.bottom() - art.bounds.height() * (f32::from(p) / 100.0);
                (level * transform.sy + transform.ty)
                    .round()
                    .clamp(0.0, height as f32) as u32
            }
        };
        let split = empty as usize * width as usize * 4;
        let (top, bottom) = pixmap.data_mut().split_at_mut(split);
        // Whole-row views clip both the fill and the hinge without allocating a mask.
        if let Some(mut rows) = PixmapMut::from_bytes(top, width, empty) {
            rows.fill_path(
                &art.outline,
                &paint(KEYLINE, EMPTY_ALPHA),
                FillRule::Winding,
                transform,
                None,
            );
        }
        if let Some(mut rows) = PixmapMut::from_bytes(bottom, width, height - empty) {
            let local = Transform {
                ty: transform.ty - empty as f32,
                ..transform
            };
            rows.fill_path(
                &art.outline,
                &paint(colour, 255),
                FillRule::Winding,
                local,
                None,
            );
            if let Some(path) = &art.hinge {
                rows.fill_path(
                    path,
                    &paint(KEYLINE, if square { 191 } else { 199 }),
                    FillRule::Winding,
                    local,
                    None,
                );
            }
        }
    }

    // The same line on every claw, so that the border does not change with
    // what the claw shows.
    pixmap.fill_path(
        &edges.rim,
        &paint(colour, 255),
        FillRule::Winding,
        transform,
        None,
    );
}

enum Badge {
    Layer(u8),
    Profile(u8),
}

fn draw_badge(pixmap: &mut Pixmap, badge: Badge) {
    let number = match badge {
        Badge::Layer(number) | Badge::Profile(number) => number,
    };
    let digits = [number / 100, number / 10 % 10, number % 10];
    let first = if number >= 100 {
        0
    } else if number >= 10 {
        1
    } else {
        2
    };
    let digits = &digits[first..];
    // Three columns per digit, one between digits and one on either side.
    let columns = 4 * digits.len() as u32 + 1;
    let (width, height) = (pixmap.width(), pixmap.height());
    let cell = (height / 12).min(width / 3 * 2 / columns).max(1);
    // Prefer whole pixels. Narrow the cells only below tray size, where the
    // full number may be wider than the canvas even at one pixel per cell.
    let cell_x = (cell as f32).min(width as f32 / columns as f32);
    let left = (width.saturating_sub(columns * cell) / 2) as f32;
    // Below tray size a three-digit badge may span both wrists. Keep the tips
    // visible by dropping vertical padding before dropping any digit pixels.
    let pad = u32::from(height >= 7 * cell + 3);
    let badge_rows = 5 + 2 * pad;
    let spare = height - badge_rows * cell;
    let top = match badge {
        Badge::Layer(_) => spare / 2,
        // Place wider profile numbers below the open jaws.
        Badge::Profile(_) => spare,
    };
    let rect = |column: u32, row: u32, columns: u32, rows: u32| {
        Rect::from_xywh(
            left + column as f32 * cell_x,
            (top + row * cell) as f32,
            columns as f32 * cell_x,
            (rows * cell) as f32,
        )
        .expect("the badge has an area")
    };

    let identity = Transform::identity();
    pixmap.fill_rect(
        rect(0, 0, columns, badge_rows),
        &paint(KEYLINE, 255),
        identity,
        None,
    );
    let white = paint(WHITE, 255);
    for (digit, &number) in (0..).zip(digits) {
        for (row, bits) in (0..).zip(DIGITS[usize::from(number)]) {
            for column in 0..3 {
                if bits & (0b100 >> column) != 0 {
                    pixmap.fill_rect(
                        rect(1 + digit * 4 + column, pad + row, 1, 1),
                        &white,
                        identity,
                        None,
                    );
                }
            }
        }
    }
}

/// Draws `icon` as `width` x `height` pixels of straight (not premultiplied)
/// RGBA. A square canvas uses the Windows artwork; a wide canvas uses the
/// macOS artwork. Both scale uniformly and keep the two claws side by side.
///
/// # Panics
///
/// Panics unless the image is at least 8 pixels high and at least as wide as
/// it is high: anything smaller or narrower leaves no room for two claws.
pub fn render(icon: &Icon, width: u32, height: u32) -> Vec<u8> {
    assert!(
        height >= 8 && width >= height,
        "a {width}x{height} icon has no room for two claws"
    );
    let mut pixmap = Pixmap::new(width, height).expect("the icon has an area");
    let (charges, badge) = match *icon {
        Icon::Offline => ([None; 2], None),
        Icon::OtherProfile(index) => ([None; 2], Some(Badge::Profile(index))),
        Icon::Battery {
            left,
            right,
            thresholds,
            layer,
        } => {
            let charges = [left, right].map(|reading| {
                reading.map(|percent| (percent, battery_colour(percent, thresholds)))
            });
            (
                charges,
                layer.filter(|&number| number != 0).map(Badge::Layer),
            )
        }
    };
    let (art, frame_width, frame_height, slot_edge) = if width == height {
        let (art, edge) = artwork::windows(width);
        (art, 16.0, 16.0, Some(edge))
    } else {
        (artwork::macos(), 58.0, 36.0, None)
    };
    let scale = (width as f32 / frame_width).min(height as f32 / frame_height);
    let x = (width as f32 - frame_width * scale) / 2.0;
    let y = (height as f32 - frame_height * scale) / 2.0;
    for ((sx, tx), charge) in [(scale, x), (-scale, width as f32 - x)]
        .into_iter()
        .zip(charges)
    {
        let transform = Transform::from_row(sx, 0.0, 0.0, scale, tx, y);
        let colour = charge.map_or(WHITE, |(_, colour)| colour);
        draw_claw(
            &mut pixmap,
            art,
            transform,
            slot_edge.is_some(),
            charge.map(|(p, _)| p.min(100)),
            colour,
        );
    }
    if let Some(edge) = slot_edge {
        // The square masters reserve a clear slot between the facing tips.
        // Clip the fringe of their dark stroke before overlaying a number.
        let edge = edge * scale;
        let gap = Rect::from_ltrb(edge, 0.0, width as f32 - edge, height as f32)
            .expect("separate pincer slots");
        let clear = Paint {
            blend_mode: BlendMode::Clear,
            ..Paint::default()
        };
        pixmap.fill_rect(gap, &clear, Transform::identity(), None);
    }
    if let Some(badge) = badge {
        draw_badge(&mut pixmap, badge);
    }
    if *icon == Icon::Offline {
        // The pixels are premultiplied: every channel gives up the same share.
        for channel in pixmap.data_mut() {
            *channel = (u16::from(*channel) * OFFLINE_ALPHA / 255) as u8;
        }
    }
    pixmap.take_demultiplied()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The Windows tray at common scaling factors and the macOS menu bar.
    const SIZES: [(u32, u32); 5] = [(16, 16), (20, 20), (24, 24), (32, 32), (58, 36)];

    fn battery(left: Option<u8>, right: Option<u8>) -> Icon {
        Icon::Battery {
            left,
            right,
            thresholds: Thresholds::default(),
            layer: None,
        }
    }

    /// The pixels as (x, y, RGBA).
    fn pixels(image: &[u8], width: u32) -> impl Iterator<Item = (u32, u32, &[u8; 4])> {
        let (rgba, _) = image.as_chunks::<4>();
        rgba.iter()
            .zip(0..)
            .map(move |(pixel, index)| (index % width, index / width, pixel))
    }

    fn pixel(image: &[u8], width: u32, x: u32, y: u32) -> &[u8] {
        let start = ((y * width + x) * 4) as usize;
        &image[start..start + 4]
    }

    fn blend(channel: u8, alpha: u8, background: u8) -> i32 {
        let (channel, alpha, background) =
            (i32::from(channel), i32::from(alpha), i32::from(background));
        (channel * alpha + background * (255 - alpha)) / 255
    }

    #[test]
    fn the_claws_have_open_jaws_and_no_body() {
        for (width, height) in SIZES {
            let image = render(&battery(Some(100), Some(100)), width, height);
            // Find daylight between an upper and a lower jaw, open all the way
            // toward the other claw. The two tips need not sit on a grid column.
            for right in [false, true] {
                let alpha =
                    |x, y| pixel(&image, width, if right { width - 1 - x } else { x }, y)[3];
                let open = (width / 5..width / 2).any(|x| {
                    (2..height * 2 / 3).any(|y| {
                        (x..width / 2).all(|s| alpha(s, y) < 64)
                            && (0..y).any(|above| alpha(x, above) > 128)
                            && (y + 1..height).any(|below| alpha(x, below) > 128)
                    })
                });
                assert!(
                    open,
                    "closed pincer on the {} at {width}x{height}",
                    if right { "right" } else { "left" }
                );
            }
            for x in [width / 2 - 1, width / 2] {
                assert!(
                    (0..height).all(|y| pixel(&image, width, x, y)[3] == 0),
                    "body at {width}x{height}"
                );
            }
        }
    }

    #[test]
    fn each_claw_has_contrast_on_light_and_dark_bars() {
        for (width, height) in SIZES {
            for icon in [
                Icon::Offline,
                battery(None, None),
                battery(Some(100), Some(100)),
            ] {
                let image = render(&icon, width, height);
                for right in [false, true] {
                    let side = || {
                        pixels(&image, width).filter(move |(x, _, _)| (*x >= width / 2) == right)
                    };
                    assert!(
                        side().any(|(_, _, p)| blend(p[0], p[3], 236) < 176),
                        "missing dark keyline: {icon:?} at {width}x{height}"
                    );
                    assert!(
                        side().any(|(_, _, p)| blend(p[0], p[3], 38) > 98),
                        "missing light ink: {icon:?} at {width}x{height}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_border_does_not_change_with_the_charge() {
        for (width, height) in SIZES {
            let outlined = render(&battery(None, None), width, height);
            let charged = render(&battery(Some(50), Some(50)), width, height);
            // Above the charge only a faint tint inside the claw tells the two
            // apart: a level or two on a dark bar.
            for (x, y, shown) in pixels(&charged, width).filter(|&(_, y, _)| y < height / 3) {
                let bare = pixel(&outlined, width, x, y);
                for channel in 0..3 {
                    let shown = blend(shown[channel], shown[3], 38);
                    let bare = blend(bare[channel], bare[3], 38);
                    assert!(
                        (shown - bare).abs() <= 3,
                        "{shown} with a charge, {bare} without at ({x},{y}) in {width}x{height}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_charge_fills_each_side_from_the_bottom() {
        for (width, height) in SIZES {
            let unfilled = render(&battery(None, None), width, height);
            let low_left = render(&battery(Some(25), Some(75)), width, height);
            let high_both = render(&battery(Some(75), Some(75)), width, height);
            let low_right = render(&battery(Some(75), Some(25)), width, height);
            for (x, y, p) in pixels(&high_both, width) {
                let unchanged = if x < width / 2 { &low_right } else { &low_left };
                assert_eq!(
                    p,
                    pixel(unchanged, width, x, y),
                    "the other reading changed this claw"
                );
            }

            for (right, low) in [(false, &low_left), (true, &low_right)] {
                for background in [38, 236] {
                    let on_bar = |p: &[u8]| blend(p[0], p[3], background);
                    let mut has_charged_wrist = false;
                    let mut has_changing_palm = false;
                    for (x, y, hi) in
                        pixels(&high_both, width).filter(|(x, _, _)| (*x >= width / 2) == right)
                    {
                        let lo = pixel(low, width, x, y);
                        let delta = on_bar(hi) - on_bar(lo);
                        if y < height / 4 {
                            assert!(
                                delta.abs() < 10,
                                "fill moved into a fingertip at {width}x{height}"
                            );
                        }
                        if y >= height / 3 && y < height * 3 / 4 && delta > 40 {
                            has_changing_palm = true;
                        }
                        // A narrow wrist can include antialiased rim AND fill
                        // in the same pixel. Make sure the fill itself is visible.
                        let dry = pixel(&unfilled, width, x, y);
                        if y >= height * 2 / 3
                            && on_bar(lo) > 230
                            && blend(lo[0], lo[3], 38) > blend(dry[0], dry[3], 38) + 80
                        {
                            has_charged_wrist = true;
                        }
                    }
                    assert!(
                        has_changing_palm && has_charged_wrist,
                        "unreadable bottom-up fill at {width}x{height}"
                    );
                }
            }
        }
    }

    #[test]
    fn square_claws_keep_their_proportions_and_show_low_charge_above_the_padding() {
        for n in [16, 20, 21, 22, 23, 24, 32] {
            let full = render(&battery(Some(100), Some(100)), n, n);
            let mut bounds = (n, n, 0, 0);
            for (x, y, _) in
                pixels(&full, n).filter(|(x, _, p)| *x < n / 2 && blend(p[0], p[3], 38) > 150)
            {
                bounds = (
                    bounds.0.min(x),
                    bounds.1.min(y),
                    bounds.2.max(x),
                    bounds.3.max(y),
                );
            }
            assert!(
                bounds.1 >= n / 10 && bounds.3 < n - n / 10,
                "lost vertical padding at {n}px"
            );
            let (w, h) = (bounds.2 + 1 - bounds.0, bounds.3 + 1 - bounds.1);
            assert!(
                w * 2 > h && h * 5 > n * 3,
                "squeezed or undersized silhouette at {n}px"
            );

            let zero = render(&battery(Some(0), None), n, n);
            let low = render(&battery(Some(10), None), n, n);
            assert!(
                pixels(&low, n).any(|(x, y, p)| {
                    let old = pixel(&zero, n, x, y);
                    x < n / 2 && y > n / 2 && blend(p[0], p[3], 38) > blend(old[0], old[3], 38) + 30
                }),
                "10% charge disappeared into square canvas padding at {n}px"
            );
        }
    }

    #[test]
    fn small_windows_icons_keep_the_two_unit_gap_between_the_claws() {
        for n in [16, 20, 21, 22, 23] {
            let hollow = render(&battery(None, None), n, n);
            for (x, y, rgba) in pixels(&hollow, n) {
                // Each claw gets 7/16 of the width. Where the edge falls
                // inside a pixel, only the fraction outside the gap may be ink.
                let from_side = x.min(n - 1 - x);
                let coverage = (7 * n).saturating_sub(16 * from_side).min(16);
                let max_alpha = (255 * coverage).div_ceil(16);
                assert!(
                    u32::from(rgba[3]) <= max_alpha,
                    "claw fringe in the centre gap at ({x},{y}) in a {n}px icon"
                );
            }
        }
    }

    #[test]
    fn battery_colours_include_both_thresholds() {
        // Ignore dark keylines and antialiasing; classify the visible ink by
        // hue rather than depending on the exact shade of either accent.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Ink {
            White,
            Yellow,
            Red,
        }
        let ink = |p: &[u8]| match (p[0], p[1], p[2], p[3]) {
            (175..=255, 175..=255, 175..=255, 128..=255) => Some(Ink::White),
            (150..=255, 125..=255, 0..=100, 128..=255) => Some(Ink::Yellow),
            (150..=255, 0..=105, 0..=105, 128..=255) => Some(Ink::Red),
            _ => None,
        };
        for (thresholds, cases) in [
            (
                Thresholds::default(),
                [
                    (0, Ink::Red),
                    (10, Ink::Red),
                    (11, Ink::Yellow),
                    (20, Ink::Yellow),
                    (21, Ink::White),
                ],
            ),
            (
                Thresholds::new(35, 15).unwrap(),
                [
                    (14, Ink::Red),
                    (15, Ink::Red),
                    (16, Ink::Yellow),
                    (35, Ink::Yellow),
                    (36, Ink::White),
                ],
            ),
            (
                Thresholds::new(2, 0).unwrap(),
                [
                    (0, Ink::Red),
                    (1, Ink::Yellow),
                    (2, Ink::Yellow),
                    (3, Ink::White),
                    (100, Ink::White),
                ],
            ),
        ] {
            for (width, height) in SIZES {
                for (percent, expected) in cases {
                    let icon = Icon::Battery {
                        left: Some(percent),
                        right: Some(percent),
                        thresholds,
                        layer: None,
                    };
                    let image = render(&icon, width, height);
                    for right in [false, true] {
                        let side = || {
                            pixels(&image, width)
                                .filter(move |(x, _, _)| (*x >= width / 2) == right)
                                .filter_map(|(_, _, p)| ink(p))
                        };
                        assert!(
                            side().any(|colour| colour == expected),
                            "{percent}% at {width}x{height}: no {expected:?}"
                        );
                        assert!(
                            side().all(|colour| colour == expected),
                            "{percent}% at {width}x{height}: wrong colour"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn offline_unknown_and_other_profile_are_hollow_but_zero_is_not() {
        for (width, height) in SIZES {
            let offline = render(&Icon::Offline, width, height);
            let other = render(&Icon::OtherProfile(0), width, height);
            let unknown = render(&battery(None, None), width, height);
            let flat = render(&battery(Some(0), None), width, height);
            let full = render(&battery(Some(100), Some(100)), width, height);
            // Inside (not on the antialiased rim), zero has battery ink, but a
            // missing reading and either outline-only state have transparent palms.
            let hollow = pixels(&full, width).any(|(x, y, p)| {
                x < width / 3
                    && y >= height / 2
                    && p[3] == 255
                    && [&offline, &other, &unknown]
                        .iter()
                        .all(|img| pixel(img, width, x, y)[3] == 0)
                    && pixel(&flat, width, x, y)[3] > 0
                    && pixel(&flat, width, width - 1 - x, y)[3] == 0
            });
            assert!(hollow, "no visible hollow palm at {width}x{height}");
            // Outside the badge, another profile shows the outlined claws as
            // they are.
            let brightness = |image: &[u8]| {
                pixels(image, width)
                    .filter(|(_, y, p)| *y < height / 2 && p[3] >= 128)
                    .map(|(_, _, p)| p[0])
                    .max()
                    .unwrap()
            };
            assert_eq!(brightness(&other), brightness(&unknown));
            assert!((0..height).all(|y| pixel(&offline, width, width / 2, y)[3] == 0));
            // Without a keyboard they are the same ink, see-through: clearly
            // less opaque, yet not gone.
            for (x, y, faded) in pixels(&offline, width) {
                let solid = pixel(&unknown, width, x, y);
                let (faded_alpha, solid_alpha) = (u32::from(faded[3]), u32::from(solid[3]));
                assert!(
                    faded_alpha <= solid_alpha,
                    "new ink at ({x},{y}) in {width}x{height}"
                );
                if solid_alpha >= 64 {
                    assert!(
                        faded_alpha * 4 <= solid_alpha * 3 && faded_alpha * 4 >= solid_alpha,
                        "{faded_alpha} of {solid_alpha} at ({x},{y}) in {width}x{height}"
                    );
                }
                if solid_alpha >= 128 {
                    for channel in 0..3 {
                        assert!(
                            faded[channel].abs_diff(solid[channel]) <= 8,
                            "another colour at ({x},{y}) in {width}x{height}"
                        );
                    }
                }
            }
        }
    }

    /// Look for the actual white digits on their dark backing, without
    /// pinning a badge's size or exact location.
    fn has_badge(image: &[u8], width: u32, height: u32, rows: [&str; 5]) -> bool {
        let columns = rows[0].len() as u32;
        (1..=height / 7)
            .filter(|scale| (columns + 2) * scale <= width)
            .any(|scale| {
                let x = (width - columns * scale) / 2;
                (scale..=height - 6 * scale).any(|y| {
                    rows.iter().zip(0..).all(|(row, dy)| {
                        row.bytes().zip(0..).all(|(bit, dx)| {
                            let p = pixel(image, width, x + dx * scale, y + dy * scale);
                            p[3] == 255
                                && if bit == b'#' {
                                    p[..3] == [255; 3]
                                } else {
                                    p[..3].iter().all(|&v| v < 64)
                                }
                        })
                    })
                })
            })
    }

    #[test]
    fn profile_badges_show_the_selected_decimal_index() {
        for (width, height) in SIZES {
            for (index, rows) in [
                (0, ["###", "#.#", "#.#", "#.#", "###"]),
                (12, [".#..###", "##....#", ".#..###", ".#..#..", "###.###"]),
                (
                    255,
                    [
                        "###.###.###",
                        "..#.#...#..",
                        "###.###.###",
                        "#.....#...#",
                        "###.###.###",
                    ],
                ),
            ] {
                let image = render(&Icon::OtherProfile(index), width, height);
                assert!(
                    has_badge(&image, width, height, rows),
                    "missing {index} at {width}x{height}"
                );
            }
        }
    }

    #[test]
    fn only_a_non_base_layer_overlays_a_battery_icon() {
        let with_layer = |layer| Icon::Battery {
            left: Some(10),
            right: Some(60),
            thresholds: Thresholds::default(),
            layer,
        };
        for (width, height) in SIZES {
            let no_layer = render(&with_layer(None), width, height);
            assert_eq!(no_layer, render(&with_layer(Some(0)), width, height));
            let layer = render(&with_layer(Some(4)), width, height);
            assert!(has_badge(
                &layer,
                width,
                height,
                ["#.#", "#.#", "###", "..#", "..#"]
            ));
            for (x, y, p) in pixels(&no_layer, width)
                .filter(|(x, _, _)| *x < width / 6 || *x >= width - width / 6)
            {
                assert_eq!(
                    p,
                    pixel(&layer, width, x, y),
                    "layer hid a reading at {width}x{height}"
                );
            }
        }
    }

    #[test]
    fn minimum_size_still_shows_both_halves() {
        let bare = render(&battery(None, None), 8, 8);
        for icon in [
            Icon::Offline,
            battery(Some(100), None),
            Icon::OtherProfile(255),
        ] {
            let image = render(&icon, 8, 8);
            for right in [false, true] {
                // The widest profile badge leaves a visible part of the real
                // claw above it; a white digit alone isn't a visible claw.
                assert!(
                    pixels(&image, 8).any(|(x, y, p)| {
                        (x >= 4) == right && y < 3 && p[3] > 32 && pixel(&bare, 8, x, y)[3] > 32
                    }),
                    "{icon:?}"
                );
            }
        }
    }
}
