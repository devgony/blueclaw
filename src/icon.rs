//! The tray icon: a crab whose claws fill with each half's charge.

use tiny_skia::{FillRule, LineCap, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, Transform};

/// One claw of the crab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claw {
    /// No reading for this half.
    Unknown,
    Level { percent: u8, charging: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body {
    Normal,
    /// The keyboard is typing to another host.
    Away,
    /// No keyboard is connected.
    Offline,
}

/// Everything the icon shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Icon {
    pub left: Claw,
    pub right: Claw,
    pub body: Body,
    /// Layer number drawn on the shell.
    pub layer: Option<u8>,
}

impl Icon {
    pub const OFFLINE: Self = Self { left: Claw::Unknown, right: Claw::Unknown, body: Body::Offline, layer: None };
}

/// Shapes are laid out on a square of this many units and scaled to the icon.
const GRID: f32 = 32.0;

const BLUE: [u8; 3] = [30, 144, 255];
const RED: [u8; 3] = [255, 69, 58];
const GREEN: [u8; 3] = [48, 209, 88];
const GRAY: [u8; 3] = [142, 142, 142];
const WHITE: [u8; 3] = [255, 255, 255];

/// At or below this charge a claw turns red.
const LOW_PERCENT: u8 = 20;
/// Opacity of the part of a claw that is not filled.
const EMPTY_ALPHA: u8 = 70;
/// Opacity of the body while the keyboard types elsewhere.
const AWAY_OPACITY: f32 = 0.4;

const CLAW_CENTER: (f32, f32) = (7.0, 9.0);
const CLAW_RADIUS: f32 = 6.0;
/// The pincer's mouth opens between these angles (degrees, counter-clockwise
/// from pointing at the crab's middle).
const CLAW_MOUTH: (f32, f32) = (20.0, 75.0);
const SHELL_CENTER: (f32, f32) = (16.0, 22.5);
const SHELL_RADII: (f32, f32) = (8.5, 6.0);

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

fn paint(color: [u8; 3], alpha: u8) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], alpha);
    paint
}

/// A disc with a wedge cut out towards the top and the crab's middle. The
/// left claw as drawn; `mirrored` gives the right one.
fn claw_path(mirrored: bool) -> Path {
    let (center_x, center_y) = CLAW_CENTER;
    let across = |x: f32| if mirrored { GRID - x } else { x };
    let (mouth_start, mouth_end) = CLAW_MOUTH;

    let mut outline = PathBuilder::new();
    outline.move_to(across(center_x), center_y);
    // Around the disc from one lip of the mouth to the other, the long way.
    const STEPS: u8 = 40;
    for step in 0..=STEPS {
        let turn = f32::from(step) / f32::from(STEPS);
        let angle = (mouth_end + turn * (360.0 - (mouth_end - mouth_start))).to_radians();
        outline.line_to(across(center_x + CLAW_RADIUS * angle.cos()), center_y - CLAW_RADIUS * angle.sin());
    }
    outline.close();
    outline.finish().expect("the claw outline has points")
}

/// Shell and eyes.
fn body_path() -> Path {
    let (center_x, center_y) = SHELL_CENTER;
    let (radius_x, radius_y) = SHELL_RADII;
    let mut body = PathBuilder::new();
    let shell = Rect::from_ltrb(center_x - radius_x, center_y - radius_y, center_x + radius_x, center_y + radius_y)
        .expect("the shell has an area");
    body.push_oval(shell);
    body.push_circle(13.0, 15.0, 1.5);
    body.push_circle(19.0, 15.0, 1.5);
    body.finish().expect("the body has shapes")
}

/// Arms, legs and eye stalks, stroked.
fn limbs_path() -> Path {
    // Left side; each is mirrored for the right.
    const LIMBS: [((f32, f32), (f32, f32)); 5] = [
        ((8.5, 14.0), (11.0, 19.5)),  // arm
        ((13.0, 15.0), (13.5, 18.0)), // eye stalk
        ((9.0, 23.5), (4.5, 24.5)),   // legs
        ((9.5, 26.0), (5.5, 28.5)),
        ((11.5, 27.5), (9.0, 30.5)),
    ];
    let mut limbs = PathBuilder::new();
    for ((from_x, from_y), (to_x, to_y)) in LIMBS {
        limbs.move_to(from_x, from_y);
        limbs.line_to(to_x, to_y);
        limbs.move_to(GRID - from_x, from_y);
        limbs.line_to(GRID - to_x, to_y);
    }
    limbs.finish().expect("the limbs have segments")
}

/// Shell, eyes and limbs in one colour. Drawn opaque and then faded as a
/// whole, so overlapping parts do not show through each other.
fn draw_body(pixmap: &mut Pixmap, body: Body, scale: f32) {
    let size = pixmap.width();
    let mut layer = Pixmap::new(size, size).expect("the icon size is not zero");
    let transform = Transform::from_scale(scale, scale);
    let colour = paint(if body == Body::Offline { GRAY } else { BLUE }, 255);
    let limbs = Stroke { width: 1.8, line_cap: LineCap::Round, ..Stroke::default() };
    layer.stroke_path(&limbs_path(), &colour, &limbs, transform, None);
    layer.fill_path(&body_path(), &colour, FillRule::Winding, transform, None);

    let opacity = if body == Body::Away { AWAY_OPACITY } else { 1.0 };
    let fade = PixmapPaint { opacity, ..PixmapPaint::default() };
    pixmap.draw_pixmap(0, 0, layer.as_ref(), &fade, Transform::identity(), None);
}

fn draw_claw(pixmap: &mut Pixmap, claw: Claw, mirrored: bool, offline: bool, scale: f32) {
    let path = claw_path(mirrored);
    let transform = Transform::from_scale(scale, scale);

    let Claw::Level { percent, charging } = claw else {
        let stroke = Stroke { width: (1.4_f32).max(1.0 / scale), ..Stroke::default() };
        let colour = if offline { GRAY } else { BLUE };
        pixmap.stroke_path(&path, &paint(colour, 255), &stroke, transform, None);
        return;
    };

    let colour = match (charging, percent <= LOW_PERCENT) {
        (true, _) => GREEN,
        (false, true) => RED,
        (false, false) => BLUE,
    };
    if percent >= 100 {
        // Full is the whole claw, its soft edge included.
        pixmap.fill_path(&path, &paint(colour, 255), FillRule::Winding, transform, None);
        return;
    }
    pixmap.fill_path(&path, &paint(colour, EMPTY_ALPHA), FillRule::Winding, transform, None);

    // The filled part ends on a whole pixel row, so a small icon shows crisp
    // steps instead of a blurred edge.
    let top = ((CLAW_CENTER.1 - CLAW_RADIUS) * scale).round();
    let bottom = ((CLAW_CENTER.1 + CLAW_RADIUS) * scale).round();
    let rows = ((bottom - top) * f32::from(percent) / 100.0).round();
    let size = pixmap.width();
    let filled = Rect::from_ltrb(0.0, bottom - rows, size as f32, bottom).and_then(|filled| {
        let mut mask = Mask::new(size, size)?;
        mask.fill_path(&PathBuilder::from_rect(filled), FillRule::Winding, false, Transform::identity());
        Some(mask)
    });
    // No mask when no row is filled: the rectangle is empty.
    if let Some(mask) = filled {
        pixmap.fill_path(&path, &paint(colour, 255), FillRule::Winding, transform, Some(&mask));
    }
}

fn draw_layer(pixmap: &mut Pixmap, layer: u8, scale: f32) {
    let glyph = DIGITS.get(usize::from(layer)).unwrap_or(&PLUS);
    // Glyph pixels are whole device pixels: one at 16 px, two at 32 px.
    let cell = (pixmap.width() / 16).max(1) as f32;
    let left = (SHELL_CENTER.0 * scale - 1.5 * cell).round();
    let top = (SHELL_CENTER.1 * scale - 2.5 * cell).round();
    let mut white = paint(WHITE, 255);
    white.anti_alias = false;
    for (row, bits) in glyph.iter().enumerate() {
        for column in 0..3 {
            if bits & (0b100 >> column) == 0 {
                continue;
            }
            let x = left + column as f32 * cell;
            let y = top + row as f32 * cell;
            if let Some(pixel) = Rect::from_xywh(x, y, cell, cell) {
                pixmap.fill_rect(pixel, &white, Transform::identity(), None);
            }
        }
    }
}

/// Draws `icon` as `size` x `size` pixels of straight (not premultiplied)
/// RGBA. `size` must not be zero.
pub fn render(icon: &Icon, size: u32) -> Vec<u8> {
    let mut pixmap = Pixmap::new(size, size).expect("the icon size is not zero");
    let scale = size as f32 / GRID;

    draw_body(&mut pixmap, icon.body, scale);
    let offline = icon.body == Body::Offline;
    draw_claw(&mut pixmap, icon.left, false, offline, scale);
    draw_claw(&mut pixmap, icon.right, true, offline, scale);
    if let Some(layer) = icon.layer {
        draw_layer(&mut pixmap, layer, scale);
    }
    pixmap.take_demultiplied()
}

/// Places a `size` x `size` image in the middle of a transparent `canvas` x
/// `canvas` one. `canvas` must not be smaller than `size`.
pub fn centered(pixels: &[u8], size: u32, canvas: u32) -> Vec<u8> {
    let (size, canvas) = (size as usize, canvas as usize);
    let margin = (canvas - size) / 2;
    let mut padded = vec![0; canvas * canvas * 4];
    for (row, line) in pixels.chunks_exact(size * 4).enumerate() {
        let start = ((row + margin) * canvas + margin) * 4;
        padded[start..start + line.len()].copy_from_slice(line);
    }
    padded
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZES: [u32; 3] = [16, 32, 36];

    #[test]
    fn centering_keeps_the_image_and_adds_an_even_margin() {
        let image: Vec<u8> = (1..=16).collect();
        let padded = centered(&image, 2, 6);
        assert_eq!(padded.len(), 6 * 6 * 4);
        let pixel = |x: usize, y: usize| &padded[(y * 6 + x) * 4..][..4];
        assert_eq!(pixel(2, 2), [1, 2, 3, 4]);
        assert_eq!(pixel(3, 2), [5, 6, 7, 8]);
        assert_eq!(pixel(2, 3), [9, 10, 11, 12]);
        assert_eq!(pixel(3, 3), [13, 14, 15, 16]);
        assert_eq!(padded.iter().filter(|&&byte| byte != 0).count(), 16);
    }

    fn icon(left: Claw, right: Claw) -> Icon {
        Icon { left, right, body: Body::Normal, layer: None }
    }

    fn level(percent: u8) -> Claw {
        Claw::Level { percent, charging: false }
    }

    /// Pixels of the left (`x < size / 2`) or right half, as RGBA.
    fn half(pixels: &[u8], size: u32, right: bool) -> Vec<[u8; 4]> {
        pixels
            .chunks_exact(4)
            .enumerate()
            .filter(|(index, _)| (*index as u32 % size >= size / 2) == right)
            .map(|(_, pixel)| [pixel[0], pixel[1], pixel[2], pixel[3]])
            .collect()
    }

    /// Fully opaque pixels in the rows the claws occupy.
    fn solid_claw_pixels(pixels: &[u8], size: u32, right: bool) -> usize {
        let claw_rows = ((CLAW_CENTER.1 + CLAW_RADIUS) * size as f32 / GRID).round() as usize;
        half(pixels, size, right)
            .chunks_exact(size as usize / 2)
            .take(claw_rows)
            .flatten()
            .filter(|pixel| pixel[3] == 255)
            .count()
    }

    fn alpha_at(pixels: &[u8], size: u32, (x, y): (u32, u32)) -> u8 {
        pixels[((y * size + x) * 4 + 3) as usize]
    }

    /// A point on the 32 px icon inside the left claw: below its mouth and
    /// clear of the arm.
    const IN_LEFT_CLAW: (u32, u32) = (4, 11);

    #[test]
    fn more_charge_fills_more_of_the_claw() {
        for size in SIZES {
            let mut previous = 0;
            for percent in [0, 25, 50, 75, 100] {
                let pixels = render(&icon(level(percent), Claw::Unknown), size);
                let solid = solid_claw_pixels(&pixels, size, false);
                assert!(solid > previous || percent == 0, "{percent}% at {size}px: {solid} <= {previous}");
                previous = solid;
            }
        }
    }

    #[test]
    fn each_claw_shows_its_own_half() {
        for size in SIZES {
            let low_left = render(&icon(level(10), level(90)), size);
            let high_left = render(&icon(level(90), level(90)), size);
            assert_ne!(half(&low_left, size, false), half(&high_left, size, false));
            assert_eq!(half(&low_left, size, true), half(&high_left, size, true));
            assert!(solid_claw_pixels(&low_left, size, false) < solid_claw_pixels(&low_left, size, true));
        }
    }

    fn count(pixels: &[u8], matches: impl Fn(&[u8]) -> bool) -> usize {
        pixels.chunks_exact(4).filter(|pixel| pixel[3] > 0 && matches(pixel)).count()
    }

    fn reddish(pixel: &[u8]) -> bool {
        pixel[0] > 200 && pixel[1] < 120 && pixel[2] < 120
    }

    fn greenish(pixel: &[u8]) -> bool {
        pixel[1] > 180 && pixel[0] < 100 && pixel[2] < 140
    }

    #[test]
    fn low_is_red_and_charging_is_green() {
        for size in SIZES {
            let healthy = render(&icon(level(21), Claw::Unknown), size);
            assert_eq!((count(&healthy, reddish), count(&healthy, greenish)), (0, 0));

            let low = render(&icon(level(20), Claw::Unknown), size);
            assert!(count(&low, reddish) > 0);
            assert_eq!(count(&low, greenish), 0);

            let charging = render(&icon(Claw::Level { percent: 20, charging: true }, Claw::Unknown), size);
            assert!(count(&charging, greenish) > 0);
            assert_eq!(count(&charging, reddish), 0);
        }
    }

    #[test]
    fn an_unknown_claw_is_hollow() {
        let size = 32;
        let unknown = render(&icon(Claw::Unknown, level(50)), size);
        let empty = render(&icon(level(0), level(50)), size);
        assert_eq!(alpha_at(&unknown, size, IN_LEFT_CLAW), 0);
        assert!(alpha_at(&empty, size, IN_LEFT_CLAW) > 0);
    }

    #[test]
    fn the_layer_is_written_on_the_shell() {
        for size in SIZES {
            let white = |pixels: &[u8]| count(pixels, |pixel| pixel[..3] == WHITE);
            let plain = render(&icon(level(50), level(50)), size);
            let one = render(&Icon { layer: Some(1), ..icon(level(50), level(50)) }, size);
            let eight = render(&Icon { layer: Some(8), ..icon(level(50), level(50)) }, size);
            assert_eq!(white(&plain), 0);
            assert!(white(&one) > 0);
            assert!(white(&eight) > white(&one), "8 lights more pixels than 1 at {size}px");
        }
    }

    #[test]
    fn offline_has_no_colour() {
        for size in SIZES {
            let pixels = render(&Icon::OFFLINE, size);
            assert!(pixels.chunks_exact(4).all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2]));
            assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] == 255));
        }
    }

    #[test]
    fn away_fades_the_body_but_not_the_claws() {
        let size = 32;
        let shell = (SHELL_CENTER.0 as u32, SHELL_CENTER.1 as u32);
        let normal = render(&icon(level(100), level(100)), size);
        let away = render(&Icon { body: Body::Away, ..icon(level(100), level(100)) }, size);
        assert_eq!(alpha_at(&normal, size, shell), 255);
        assert!(alpha_at(&away, size, shell) < 128);
        assert_eq!(alpha_at(&away, size, IN_LEFT_CLAW), 255);
    }
}
