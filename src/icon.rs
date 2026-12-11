//! The tray icon: just two pincers, each filled from the wrist up with the
//! charge of one half.

use tiny_skia::{FillRule, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapMut, Rect, Stroke, Transform};

use crate::config::Thresholds;

/// Everything the tray icon shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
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
const GRAY: [u8; 3] = [148; 3];
const KEYLINE: [u8; 3] = [28; 3];
const EMPTY_ALPHA: u8 = 136;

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

/// One pincer, in a unit box with y pointing down. Walking up from the
/// tapered wrist gives a broad palm, a long hooked finger, then the shorter
/// opposing finger. The deep, curved opening survives at tray size.
const PINCER: [[f32; 6]; 13] = [
    // From the wrist, follow the outside of the palm up into the long finger.
    [0.065, 0.990, 0.020, 0.953, 0.040, 0.905],
    [0.065, 0.800, 0.000, 0.735, 0.020, 0.550],
    [0.025, 0.335, 0.160, 0.172, 0.387, 0.075],
    [0.565, 0.002, 0.810, 0.000, 0.918, 0.037],
    // A pointed, downturned tip; the inside sweeps back to the hinge.
    [0.944, 0.047, 0.962, 0.077, 0.961, 0.100],
    [0.829, 0.071, 0.705, 0.121, 0.562, 0.226],
    [0.429, 0.321, 0.327, 0.430, 0.314, 0.493],
    // The shorter, opposing finger curves up and inward, leaving an open fork.
    [0.305, 0.589, 0.378, 0.644, 0.490, 0.619],
    [0.670, 0.592, 0.876, 0.478, 0.988, 0.413],
    [0.977, 0.535, 0.932, 0.641, 0.842, 0.713],
    [0.742, 0.803, 0.589, 0.815, 0.477, 0.860],
    [0.396, 0.895, 0.363, 0.965, 0.296, 0.984],
    [0.251, 0.998, 0.175, 0.991, 0.132, 0.984],
];

/// `edge` is the outer edge of the icon; a negative `direction` mirrors the
/// second claw. Inset just enough to fit the dark stroke around the path.
fn claw_path(width: f32, height: f32, inset: f32, edge: f32, direction: f32) -> Path {
    let (inner_width, inner_height) = (width - 2.0 * inset, height - 2.0 * inset);
    let x = |x| edge + direction * (inset + inner_width * x);
    let y = |y| inset + inner_height * y;
    let mut path = PathBuilder::with_capacity(2 + PINCER.len(), 1 + 3 * PINCER.len());
    path.move_to(x(0.132), y(0.984));
    for [x1, y1, x2, y2, x3, y3] in PINCER {
        path.cubic_to(x(x1), y(y1), x(x2), y(y2), x(x3), y(y3));
    }
    path.close();
    path.finish().expect("the pincer has an outline")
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

fn draw_claw(pixmap: &mut Pixmap, path: Path, percent: Option<u8>, colour: [u8; 3], ink: &Stroke) {
    let (width, height) = (pixmap.width(), pixmap.height());
    let filled = percent.map_or(0, |p| ((u64::from(height) * u64::from(p.min(100)) + 50) / 100) as u32);
    let empty = height - filled;
    // Whole-row views give a sharp fill level without a temporary mask.
    let split = empty as usize * width as usize * 4;
    if percent.is_some() && empty > 0 {
        // A dim tint, not just translucent white: on a light bar the fill
        // level would otherwise disappear.
        let dim = paint(colour.map(|channel| channel / 2), EMPTY_ALPHA);
        PixmapMut::from_bytes(&mut pixmap.data_mut()[..split], width, empty)
            .expect("the empty rows fit the pixmap")
            .fill_path(&path, &dim, FillRule::Winding, Transform::identity(), None);
    }
    // Keep the rim at full brightness even when the charge is less than a pixel high.
    let solid = paint(colour, 255);
    pixmap.stroke_path(&path, &solid, ink, Transform::identity(), None);
    if filled > 0 {
        let path = path
            .transform(Transform::from_translate(0.0, -(empty as f32)))
            .expect("a translated pincer has an outline");
        PixmapMut::from_bytes(&mut pixmap.data_mut()[split..], width, filled)
            .expect("the filled rows fit the pixmap")
            .fill_path(&path, &solid, FillRule::Winding, Transform::identity(), None);
    }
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
    let first = if number >= 100 { 0 } else if number >= 10 { 1 } else { 2 };
    let digits = &digits[first..];
    // Three columns per digit, one between digits and one on either side.
    let columns = 4 * digits.len() as u32 + 1;
    let (width, height) = (pixmap.width(), pixmap.height());
    let cell = (height / 12).min(width / 3 * 2 / columns).max(1);
    // Prefer whole pixels. Narrow the cells only below tray size, where the
    // full number may be wider than the canvas even at one pixel per cell.
    let cell_x = (cell as f32).min(width as f32 / columns as f32);
    let left = (width.saturating_sub(columns * cell) / 2) as f32;
    let spare = height - 7 * cell;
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
    pixmap.fill_rect(rect(0, 0, columns, 7), &paint(KEYLINE, 255), identity, None);
    let white = paint(WHITE, 255);
    for (digit, &number) in (0..).zip(digits) {
        for (row, bits) in (0..).zip(DIGITS[usize::from(number)]) {
            for column in 0..3 {
                if bits & (0b100 >> column) != 0 {
                    pixmap.fill_rect(rect(1 + digit * 4 + column, 1 + row, 1, 1), &white, identity, None);
                }
            }
        }
    }
}

/// Draws `icon` as `width` x `height` pixels of straight (not premultiplied)
/// RGBA, with the two claws side by side.
///
/// # Panics
///
/// Panics unless the image is at least 8 pixels high and at least as wide as
/// it is high: anything smaller or narrower leaves no room for two claws.
pub fn render(icon: &Icon, width: u32, height: u32) -> Vec<u8> {
    assert!(height >= 8 && width >= height, "a {width}x{height} icon has no room for two claws");
    let mut pixmap = Pixmap::new(width, height).expect("the icon has an area");
    let (charges, outline, badge) = match *icon {
        Icon::Offline => ([None; 2], GRAY, None),
        Icon::OtherProfile(index) => ([None; 2], WHITE, Some(Badge::Profile(index))),
        Icon::Battery { left, right, thresholds, layer } => {
            let charges = [left, right]
                .map(|reading| reading.map(|percent| (percent, battery_colour(percent, thresholds))));
            (charges, WHITE, layer.filter(|&number| number != 0).map(Badge::Layer))
        }
    };
    // The central gap leaves the claws separate on their own. The number, if
    // present, can overlap the inner edges without shrinking the claws.
    let gap = (width / 8).max(1);
    let gap = gap + (width - gap) % 2;
    let claw_width = ((width - gap) / 2) as f32;
    let ink = Stroke { width: (height as f32 / 20.0).max(0.7), line_join: LineJoin::Round, ..Stroke::default() };
    let keyline = Stroke { width: 1.75 * ink.width, line_join: LineJoin::Round, ..Stroke::default() };
    let dark = paint(KEYLINE, 255);
    let identity = Transform::identity();
    for ((edge, direction), charge) in [(0.0, 1.0), (width as f32, -1.0)].into_iter().zip(charges) {
        let path = claw_path(claw_width, height as f32, keyline.width / 2.0, edge, direction);
        let colour = charge.map_or(outline, |(_, colour)| colour);
        pixmap.stroke_path(&path, &dark, &keyline, identity, None);
        draw_claw(&mut pixmap, path, charge.map(|(percent, _)| percent), colour, &ink);
    }
    if let Some(badge) = badge {
        draw_badge(&mut pixmap, badge);
    }
    pixmap.take_demultiplied()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The Windows tray at common scaling factors and the macOS menu bar.
    const SIZES: [(u32, u32); 5] = [(16, 16), (20, 20), (24, 24), (32, 32), (58, 36)];

    fn battery(left: Option<u8>, right: Option<u8>) -> Icon {
        Icon::Battery { left, right, thresholds: Thresholds::default(), layer: None }
    }

    /// The pixels as (x, y, RGBA).
    fn pixels(image: &[u8], width: u32) -> impl Iterator<Item = (u32, u32, &[u8])> {
        image.chunks_exact(4).zip(0..).map(move |(pixel, index)| (index % width, index / width, pixel))
    }

    fn pixel(image: &[u8], width: u32, x: u32, y: u32) -> &[u8] {
        let start = ((y * width + x) * 4) as usize;
        &image[start..start + 4]
    }

    fn blend(channel: u8, alpha: u8, background: u8) -> i32 {
        let (channel, alpha, background) = (i32::from(channel), i32::from(alpha), i32::from(background));
        (channel * alpha + background * (255 - alpha)) / 255
    }

    #[test]
    fn the_claws_have_open_jaws_and_no_body() {
        for (width, height) in SIZES {
            let image = render(&battery(Some(100), Some(100)), width, height);
            // Find daylight between an upper and a lower jaw, open all the way
            // toward the other claw. The two tips need not sit on a grid column.
            for right in [false, true] {
                let alpha = |x, y| pixel(&image, width, if right { width - 1 - x } else { x }, y)[3];
                let open = (width / 5..width / 2).any(|x| {
                    (2..height * 2 / 3).any(|y| {
                        (x..width / 2).all(|s| alpha(s, y) < 64)
                            && (0..y).any(|above| alpha(x, above) > 128)
                            && (y + 1..height).any(|below| alpha(x, below) > 128)
                    })
                });
                assert!(open, "closed pincer on the {} at {width}x{height}", if right { "right" } else { "left" });
            }
            for x in [width / 2 - 1, width / 2] {
                assert!((0..height).all(|y| pixel(&image, width, x, y)[3] == 0), "body at {width}x{height}");
            }
        }
    }

    #[test]
    fn each_claw_has_contrast_on_light_and_dark_bars() {
        for (width, height) in SIZES {
            for icon in [Icon::Offline, battery(None, None), battery(Some(100), Some(100))] {
                let image = render(&icon, width, height);
                for right in [false, true] {
                    let side = || pixels(&image, width).filter(move |(x, _, _)| (*x >= width / 2) == right);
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
    fn the_charge_fills_each_side_from_the_bottom() {
        for (width, height) in SIZES {
            let low_left = render(&battery(Some(25), Some(75)), width, height);
            let high_both = render(&battery(Some(75), Some(75)), width, height);
            let low_right = render(&battery(Some(75), Some(25)), width, height);
            for (x, y, p) in pixels(&high_both, width) {
                let unchanged = if x < width / 2 { &low_right } else { &low_left };
                assert_eq!(p, pixel(unchanged, width, x, y), "the other reading changed this claw");
            }

            let top = height / 8;
            let palm = height * 2 / 3;
            let wrist = height * 4 / 5;
            for (right, low) in [(false, &low_left), (true, &low_right)] {
                let at = |column| if right { width - 1 - column } else { column };
                let (top_x, palm_x, wrist_x) = (at(width / 4), at(width / 5), at(width / 8));
                for background in [38, 236] {
                    let on_bar = |image: &[u8], x, y| {
                        let p = pixel(image, width, x, y);
                        blend(p[0], p[3], background)
                    };
                    // A fill in the wrong direction would leave the wrist
                    // dimmer than the region close to the mouth.
                    assert!(on_bar(low, wrist_x, wrist) > 230, "empty wrist at {width}x{height}");
                    assert!(
                        on_bar(&high_both, palm_x, palm) - on_bar(low, palm_x, palm) > 40,
                        "unreadable level at {width}x{height}"
                    );
                    assert!((on_bar(&high_both, top_x, top) - on_bar(low, top_x, top)).abs() < 10);
                }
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
                [(0, Ink::Red), (10, Ink::Red), (11, Ink::Yellow), (20, Ink::Yellow), (21, Ink::White)],
            ),
            (
                Thresholds::new(35, 15).unwrap(),
                [(14, Ink::Red), (15, Ink::Red), (16, Ink::Yellow), (35, Ink::Yellow), (36, Ink::White)],
            ),
            (
                Thresholds::new(2, 0).unwrap(),
                [(0, Ink::Red), (1, Ink::Yellow), (2, Ink::Yellow), (3, Ink::White), (100, Ink::White)],
            ),
        ] {
            for (width, height) in SIZES {
                for (percent, expected) in cases {
                    let icon = Icon::Battery { left: Some(percent), right: Some(percent), thresholds, layer: None };
                    let image = render(&icon, width, height);
                    for right in [false, true] {
                        let side = || {
                            pixels(&image, width)
                                .filter(move |(x, _, _)| (*x >= width / 2) == right)
                                .filter_map(|(_, _, p)| ink(p))
                        };
                        assert!(side().any(|colour| colour == expected), "{percent}% at {width}x{height}: no {expected:?}");
                        assert!(side().all(|colour| colour == expected), "{percent}% at {width}x{height}: wrong colour");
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
                x < width / 3 && y >= height / 2 && p[3] == 255
                    && [&offline, &other, &unknown].iter().all(|img| pixel(img, width, x, y)[3] == 0)
                    && pixel(&flat, width, x, y)[3] > 0
                    && pixel(&flat, width, width - 1 - x, y)[3] == 0
            });
            assert!(hollow, "no visible hollow palm at {width}x{height}");
            // Outside the badge, only the disconnected icon has muted ink.
            let brightness = |image: &[u8]| {
                pixels(image, width)
                    .filter(|(_, y, p)| *y < height / 2 && p[3] >= 128)
                    .map(|(_, _, p)| p[0])
                    .max()
                    .unwrap()
            };
            assert!(brightness(&other) > brightness(&offline) + 30);
            assert_eq!(brightness(&other), brightness(&unknown));
            assert!((0..height).all(|y| pixel(&offline, width, width / 2, y)[3] == 0));
        }
    }

    /// Look for the actual white digits on their dark backing, without
    /// pinning a badge's size or exact location.
    fn has_badge(image: &[u8], width: u32, height: u32, rows: [&str; 5]) -> bool {
        let columns = rows[0].len() as u32;
        (1..=height / 7).filter(|scale| (columns + 2) * scale <= width).any(|scale| {
            let x = (width - columns * scale) / 2;
            (scale..=height - 6 * scale).any(|y| {
                rows.iter().zip(0..).all(|(row, dy)| {
                    row.bytes().zip(0..).all(|(bit, dx)| {
                        let p = pixel(image, width, x + dx * scale, y + dy * scale);
                        p[3] == 255 && if bit == b'#' { p[..3] == [255; 3] } else { p[..3].iter().all(|&v| v < 64) }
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
                (255, ["###.###.###", "..#.#...#..", "###.###.###", "#.....#...#", "###.###.###"]),
            ] {
                let image = render(&Icon::OtherProfile(index), width, height);
                assert!(has_badge(&image, width, height, rows), "missing {index} at {width}x{height}");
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
            assert!(has_badge(&layer, width, height, ["#.#", "#.#", "###", "..#", "..#"]));
            for (x, y, p) in pixels(&no_layer, width).filter(|(x, _, _)| *x < width / 6 || *x >= width - width / 6) {
                assert_eq!(p, pixel(&layer, width, x, y), "layer hid a reading at {width}x{height}");
            }
        }
    }

    #[test]
    fn minimum_size_still_shows_both_halves() {
        for icon in [Icon::Offline, battery(Some(100), None), Icon::OtherProfile(255)] {
            let image = render(&icon, 8, 8);
            for right in [false, true] {
                assert!(pixels(&image, 8).any(|(x, y, p)| (x >= 4) == right && y == 0 && p[3] > 0), "{icon:?}");
            }
        }
    }
}
