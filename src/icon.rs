//! The tray icon: two claws, each filled with one half's charge.
//!
//! There is nothing else in it on purpose. At tray size every pixel row a
//! claw gets is a step of charge that can be told apart.

use tiny_skia::{FillRule, LineJoin, Mask, Paint, Path, PathBuilder, Pixmap, Rect, Stroke, Transform};

/// One claw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claw {
    /// No reading for this half.
    Unknown,
    Level { percent: u8, charging: bool },
}

/// Everything the icon shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Icon {
    pub left: Claw,
    pub right: Claw,
    /// Whether a keyboard is connected. Without one the claws are grey.
    pub connected: bool,
    /// Layer number, on a badge between the claws.
    pub layer: Option<u8>,
}

impl Icon {
    pub const OFFLINE: Self = Self { left: Claw::Unknown, right: Claw::Unknown, connected: false, layer: None };
}

const BLUE: [u8; 3] = [30, 144, 255];
const RED: [u8; 3] = [255, 69, 58];
const GREEN: [u8; 3] = [48, 209, 88];
const GRAY: [u8; 3] = [142, 142, 142];
const WHITE: [u8; 3] = [255, 255, 255];
/// The layer badge: darker than a claw, so that it stands apart on a full one.
const NAVY: [u8; 3] = [0, 64, 150];

/// At or below this charge a claw turns red.
const LOW_PERCENT: u8 = 20;
/// Opacity of the part of a claw that is not filled.
const EMPTY_ALPHA: u8 = 70;

/// The pincer's mouth opens between these angles (degrees, counter-clockwise
/// from pointing at the other claw).
const MOUTH: (f32, f32) = (22.0, 68.0);
/// Where the mouth ends: this far above the claw's middle, as a share of half
/// its height. Below it the claw is whole, so low charges have area to show in.
const MOUTH_DEPTH: f32 = 0.2;
/// How square the claw's outline is: 2 is an ellipse, more is boxier. A
/// little boxier than an ellipse keeps the bottom rows wide enough to see.
const SQUARENESS: f32 = 2.8;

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
/// Stands for any layer above 9.
const PLUS: [u8; 5] = [0b000, 0b010, 0b111, 0b010, 0b000];

fn paint(colour: [u8; 3], alpha: u8) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(colour[0], colour[1], colour[2], alpha);
    paint
}

/// The point of the claw's rim at `angle` degrees, on a claw two units wide
/// and high around the origin, y pointing up.
fn rim(angle: f32) -> (f32, f32) {
    let (sin, cos) = angle.to_radians().sin_cos();
    let bulge = |along: f32| along.signum() * along.abs().powf(2.0 / SQUARENESS);
    (bulge(cos), bulge(sin))
}

/// Where a claw is drawn, in pixels.
#[derive(Clone, Copy)]
struct Frame {
    left: f32,
    width: f32,
    height: f32,
    /// The right claw: the left one's mirror image.
    mirrored: bool,
}

/// A rounded body with a wedge cut out of its top, towards the other claw.
/// `inset` pulls the outline in from the frame on every side.
fn claw_path(frame: Frame, inset: f32) -> Path {
    let (centre_x, centre_y) = (frame.left + frame.width / 2.0, frame.height / 2.0);
    let (radius_x, radius_y) = (frame.width / 2.0 - inset, frame.height / 2.0 - inset);
    let place = |(x, y): (f32, f32)| {
        let x = if frame.mirrored { -x } else { x };
        (centre_x + radius_x * x, centre_y - radius_y * y)
    };

    let mut outline = PathBuilder::new();
    let (x, y) = place((0.0, MOUTH_DEPTH));
    outline.move_to(x, y);
    // Around the rim from one lip of the mouth to the other, the long way.
    const STEPS: u8 = 48;
    for step in 0..=STEPS {
        let turn = f32::from(step) / f32::from(STEPS);
        let (x, y) = place(rim(MOUTH.1 + turn * (360.0 - (MOUTH.1 - MOUTH.0))));
        outline.line_to(x, y);
    }
    outline.close();
    outline.finish().expect("the claw outline has points")
}

fn draw_claw(pixmap: &mut Pixmap, claw: Claw, frame: Frame, connected: bool) {
    let Claw::Level { percent, charging } = claw else {
        let stroke = Stroke { width: (frame.height / 16.0).max(1.0), line_join: LineJoin::Round, ..Stroke::default() };
        // The line straddles the outline: keep its outer half inside the icon.
        let path = claw_path(frame, stroke.width / 2.0);
        let colour = if connected { BLUE } else { GRAY };
        pixmap.stroke_path(&path, &paint(colour, 255), &stroke, Transform::identity(), None);
        return;
    };

    let path = claw_path(frame, 0.0);
    let colour = match (charging, percent <= LOW_PERCENT) {
        (true, _) => GREEN,
        (false, true) => RED,
        (false, false) => BLUE,
    };
    if percent >= 100 {
        // Full is the whole claw, its soft edge included.
        pixmap.fill_path(&path, &paint(colour, 255), FillRule::Winding, Transform::identity(), None);
        return;
    }
    pixmap.fill_path(&path, &paint(colour, EMPTY_ALPHA), FillRule::Winding, Transform::identity(), None);

    // The filled part ends on a whole pixel row, so a small icon shows crisp
    // steps instead of a blurred edge.
    let rows = (frame.height * f32::from(percent) / 100.0).round();
    let (width, height) = (pixmap.width(), pixmap.height());
    let filled = Rect::from_ltrb(0.0, frame.height - rows, width as f32, frame.height).and_then(|filled| {
        let mut mask = Mask::new(width, height)?;
        mask.fill_path(&PathBuilder::from_rect(filled), FillRule::Winding, false, Transform::identity());
        Some(mask)
    });
    // With no row to fill the mask is blank and this draws nothing.
    if let Some(mask) = filled {
        pixmap.fill_path(&path, &paint(colour, 255), FillRule::Winding, Transform::identity(), Some(&mask));
    }
}

/// A badge in the middle of the icon, over the inner edges of the claws. It
/// takes no room of its own: the claws stay as large as without it, and what
/// it hides of them is the part nearest the other claw.
fn draw_layer(pixmap: &mut Pixmap, layer: u8) {
    let glyph = DIGITS.get(usize::from(layer)).unwrap_or(&PLUS);
    // Glyph pixels are whole device pixels: one on a 16 px icon, three on the
    // 36 px of the macOS menu bar.
    let cell = (pixmap.height() / 12).max(1);
    let left = pixmap.width().saturating_sub(5 * cell) / 2;
    let top = pixmap.height().saturating_sub(7 * cell) / 2;
    let square = |x: u32, y: u32, width: u32, height: u32| {
        Rect::from_xywh(x as f32, y as f32, width as f32, height as f32).expect("the badge has an area")
    };
    let crisp = |colour| {
        let mut paint = paint(colour, 255);
        paint.anti_alias = false;
        paint
    };

    pixmap.fill_rect(square(left, top, 5 * cell, 7 * cell), &crisp(NAVY), Transform::identity(), None);
    let white = crisp(WHITE);
    for (row, bits) in (0..).zip(glyph) {
        for column in 0..3 {
            if bits & (0b100 >> column) != 0 {
                let dot = square(left + (1 + column) * cell, top + (1 + row) * cell, cell, cell);
                pixmap.fill_rect(dot, &white, Transform::identity(), None);
            }
        }
    }
}

/// Draws `icon` as `width` x `height` pixels of straight (not premultiplied)
/// RGBA, the claws side by side and as tall as the image.
///
/// # Panics
///
/// Panics unless the image is at least 8 pixels high and at least as wide as
/// it is high: anything smaller or narrower leaves no room for two claws.
pub fn render(icon: &Icon, width: u32, height: u32) -> Vec<u8> {
    assert!(height >= 8 && width >= height, "a {width}x{height} icon has no room for two claws");
    let mut pixmap = Pixmap::new(width, height).expect("the icon has an area");
    // A gap of about an eighth of the width, widened by a pixel where that
    // makes both claws a whole number of pixels wide.
    let gap = (width / 8).max(1);
    let gap = gap + (width - gap) % 2;
    let claw_width = ((width - gap) / 2) as f32;

    let left = Frame { left: 0.0, width: claw_width, height: height as f32, mirrored: false };
    let right = Frame { left: width as f32 - claw_width, mirrored: true, ..left };
    draw_claw(&mut pixmap, icon.left, left, icon.connected);
    draw_claw(&mut pixmap, icon.right, right, icon.connected);
    if let Some(layer) = icon.layer {
        draw_layer(&mut pixmap, layer);
    }
    pixmap.take_demultiplied()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Windows tray at 100% and 200% scaling, and the macOS menu bar.
    const SIZES: [(u32, u32); 3] = [(16, 16), (32, 32), (58, 36)];

    fn icon(left: Claw, right: Claw) -> Icon {
        Icon { left, right, connected: true, layer: None }
    }

    fn level(percent: u8) -> Claw {
        Claw::Level { percent, charging: false }
    }

    /// The pixels as (x, y, RGBA).
    fn pixels(image: &[u8], width: u32) -> impl Iterator<Item = (u32, u32, &[u8])> {
        image.chunks_exact(4).zip(0..).map(move |(pixel, index)| (index % width, index / width, pixel))
    }

    /// Fully opaque pixels in the left or right half of the icon.
    fn solid(image: &[u8], width: u32, right: bool) -> usize {
        pixels(image, width).filter(|(x, _, pixel)| (*x >= width / 2) == right && pixel[3] == 255).count()
    }

    fn count(image: &[u8], matches: impl Fn(&[u8]) -> bool) -> usize {
        image.chunks_exact(4).filter(|pixel| pixel[3] > 0 && matches(pixel)).count()
    }

    fn reddish(pixel: &[u8]) -> bool {
        pixel[0] > 200 && pixel[1] < 120 && pixel[2] < 120
    }

    fn greenish(pixel: &[u8]) -> bool {
        pixel[1] > 180 && pixel[0] < 100 && pixel[2] < 140
    }

    #[test]
    fn each_claw_is_as_large_as_the_icon_allows() {
        // Width, height and the width of one claw.
        for (width, height, claw_width) in [(16, 16, 7), (32, 32, 14), (58, 36, 25)] {
            let image = render(&icon(level(100), level(100)), width, height);
            for (columns, side) in [(0..claw_width, "left"), (width - claw_width..width, "right")] {
                let inked: Vec<(u32, u32)> = pixels(&image, width)
                    .filter(|(x, _, pixel)| columns.contains(x) && pixel[3] >= 128)
                    .map(|(x, y, _)| (x, y))
                    .collect();
                let xs = || inked.iter().map(|&(x, _)| x);
                let ys = || inked.iter().map(|&(_, y)| y);
                let at = format!("{side} claw at {width}x{height}");
                assert_eq!((xs().min(), xs().max()), (Some(columns.start), Some(columns.end - 1)), "{at}");
                assert_eq!((ys().min(), ys().max()), (Some(0), Some(height - 1)), "{at}");
            }
            // Nothing but the two claws: the columns between them are empty.
            let between = claw_width..width - claw_width;
            assert!(pixels(&image, width).all(|(x, _, pixel)| !between.contains(&x) || pixel[3] == 0));
        }
    }

    #[test]
    fn the_smallest_icon_still_has_two_claws() {
        for claw in [level(100), Claw::Unknown] {
            let image = render(&icon(claw, claw), 8, 8);
            for right in [false, true] {
                assert!(pixels(&image, 8).any(|(x, _, pixel)| (x >= 4) == right && pixel[3] > 0), "{claw:?}");
            }
        }
    }

    #[test]
    fn more_charge_fills_more_of_the_claw() {
        for (width, height) in SIZES {
            let mut previous = 0;
            for percent in [10, 25, 50, 75, 100] {
                let image = render(&icon(level(percent), Claw::Unknown), width, height);
                let solid = solid(&image, width, false);
                assert!(solid > previous, "{percent}% at {width}x{height}: {solid} <= {previous}");
                previous = solid;
            }
            assert_eq!(solid(&render(&icon(level(0), Claw::Unknown), width, height), width, false), 0);
        }
    }

    #[test]
    fn each_claw_shows_its_own_half() {
        for (width, height) in SIZES {
            let half = |image: &[u8], right: bool| -> Vec<Vec<u8>> {
                pixels(image, width).filter(|(x, _, _)| (*x >= width / 2) == right).map(|(_, _, p)| p.to_vec()).collect()
            };
            let low_left = render(&icon(level(10), level(90)), width, height);
            let high_left = render(&icon(level(90), level(90)), width, height);
            assert_ne!(half(&low_left, false), half(&high_left, false));
            assert_eq!(half(&low_left, true), half(&high_left, true));
            assert!(solid(&low_left, width, false) < solid(&low_left, width, true));
        }
    }

    #[test]
    fn low_is_red_and_charging_is_green() {
        for (width, height) in SIZES {
            let healthy = render(&icon(level(21), Claw::Unknown), width, height);
            assert_eq!((count(&healthy, reddish), count(&healthy, greenish)), (0, 0));

            let low = render(&icon(level(20), Claw::Unknown), width, height);
            assert!(count(&low, reddish) > 0);
            assert_eq!(count(&low, greenish), 0);

            let charging = Claw::Level { percent: 20, charging: true };
            let charging = render(&icon(charging, Claw::Unknown), width, height);
            assert!(count(&charging, greenish) > 0);
            assert_eq!(count(&charging, reddish), 0);
        }
    }

    #[test]
    fn an_unknown_claw_is_hollow() {
        for (width, height) in SIZES {
            // Inside the left claw, below its mouth.
            let inside = ((height * 2 / 3) * width + width / 4) as usize * 4 + 3;
            assert_eq!(render(&icon(Claw::Unknown, level(50)), width, height)[inside], 0);
            assert!(render(&icon(level(0), level(50)), width, height)[inside] > 0);
        }
    }

    #[test]
    fn the_layer_is_written_between_the_claws() {
        for (width, height) in SIZES {
            let white = |image: &[u8]| -> Vec<u32> {
                pixels(image, width).filter(|(_, _, pixel)| pixel[..] == [255; 4]).map(|(x, _, _)| x).collect()
            };
            let plain = icon(level(50), level(50));
            let one = white(&render(&Icon { layer: Some(1), ..plain }, width, height));
            let eight = white(&render(&Icon { layer: Some(8), ..plain }, width, height));
            assert!(white(&render(&plain, width, height)).is_empty());
            assert!(!one.is_empty());
            assert!(eight.len() > one.len(), "8 lights more pixels than 1 at {width}x{height}");
            assert!(eight.iter().all(|x| (width / 4..width * 3 / 4).contains(x)));
        }
    }

    #[test]
    fn a_layer_badge_leaves_the_charge_readable() {
        // The badge sits on the claws' inner edges; their outer edges still
        // show where the charge ends.
        for (width, height) in SIZES {
            let plain = icon(level(50), level(50));
            let with_badge = render(&Icon { layer: Some(4), ..plain }, width, height);
            let without = render(&plain, width, height);
            for (edge, right) in [(0..width / 8, false), (width - width / 8..width, true)] {
                let column = |image: &[u8]| -> Vec<Vec<u8>> {
                    pixels(image, width).filter(|(x, _, _)| edge.contains(x)).map(|(_, _, p)| p.to_vec()).collect()
                };
                assert_eq!(column(&with_badge), column(&without), "right: {right} at {width}x{height}");
            }
        }
    }

    #[test]
    fn without_a_keyboard_the_claws_are_grey_outlines() {
        for (width, height) in SIZES {
            let image = render(&Icon::OFFLINE, width, height);
            assert!(image.chunks_exact(4).all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2]));
            assert!(image.chunks_exact(4).any(|pixel| pixel[3] == 255));
            let connected = render(&icon(Claw::Unknown, Claw::Unknown), width, height);
            assert!(connected.chunks_exact(4).any(|pixel| pixel[3] > 0 && pixel[2] > pixel[0]));
        }
    }
}
