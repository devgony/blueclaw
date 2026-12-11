//! Draws the icons outside the tray.
//!
//! A contact sheet of the tray icon in its states and sizes, on a light and a
//! dark background, and the application icon:
//!
//! ```sh
//! cargo run --example icons -- sheet sheet.png
//! cargo run --example icons -- app assets/icon.png 512
//! ```

use blueclaw::config::Thresholds;
use blueclaw::icon::{Icon, render};
use tiny_skia::{FillRule, IntSize, LineCap, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};

/// The Windows tray at 100%, 125%, 150% and 200% scaling, and the macOS menu bar.
const SIZES: [(u32, u32); 5] = [(16, 16), (20, 20), (24, 24), (32, 32), (58, 36)];
/// Every icon is enlarged, without smoothing, to fit a cell of this size with
/// a margin around it.
const CELL: u32 = 150;
const MARGIN: u32 = 14;
const BACKGROUNDS: [[u8; 3]; 2] = [[236, 236, 236], [38, 38, 40]];

fn states() -> [Icon; 14] {
    let thresholds = Thresholds::default();
    let battery = |left, right, layer| Icon::Battery {
        left,
        right,
        thresholds,
        layer,
    };
    [
        Icon::Offline,
        battery(None, None, None),
        battery(Some(100), Some(100), None),
        // Ordinary ZMK fallback: only battery readings, no firmware badge.
        battery(Some(75), Some(40), None),
        battery(Some(70), Some(15), None),
        battery(Some(21), Some(20), None),
        battery(Some(11), Some(10), None),
        battery(Some(0), None, None),
        battery(Some(50), None, None),
        Icon::Battery {
            left: Some(35),
            right: Some(15),
            thresholds: Thresholds::new(35, 15).expect("the examples use valid thresholds"),
            layer: None,
        },
        battery(Some(80), Some(15), Some(4)),
        Icon::OtherProfile(0),
        Icon::OtherProfile(12),
        Icon::OtherProfile(255),
    ]
}

fn sheet(path: &str) {
    let states = states();
    let columns = (SIZES.len() * BACKGROUNDS.len()) as u32;
    let (width, height) = (columns * CELL, states.len() as u32 * CELL);
    let mut sheet = vec![0_u8; (width * height * 4) as usize];

    for (row, icon) in states.iter().enumerate() {
        for (column, &(icon_width, icon_height)) in SIZES.iter().enumerate() {
            let pixels = render(icon, icon_width, icon_height);
            let zoom = (CELL - 2 * MARGIN) / icon_width.max(icon_height);
            let (shown_width, shown_height) = (icon_width * zoom, icon_height * zoom);
            let (margin_x, margin_y) = ((CELL - shown_width) / 2, (CELL - shown_height) / 2);
            for (shade, background) in BACKGROUNDS.iter().enumerate() {
                let cell_x = (shade * SIZES.len() + column) as u32 * CELL;
                let cell_y = row as u32 * CELL;
                for y in 0..CELL {
                    for x in 0..CELL {
                        let inside = (margin_x..margin_x + shown_width).contains(&x)
                            && (margin_y..margin_y + shown_height).contains(&y);
                        let source = if inside {
                            let index = (((y - margin_y) / zoom * icon_width
                                + (x - margin_x) / zoom)
                                * 4) as usize;
                            [
                                pixels[index],
                                pixels[index + 1],
                                pixels[index + 2],
                                pixels[index + 3],
                            ]
                        } else {
                            [0; 4]
                        };
                        let alpha = u32::from(source[3]);
                        let target = (((cell_y + y) * width + cell_x + x) * 4) as usize;
                        for channel in 0..3 {
                            let blended = (u32::from(source[channel]) * alpha
                                + u32::from(background[channel]) * (255 - alpha))
                                / 255;
                            sheet[target + channel] = blended as u8;
                        }
                        sheet[target + 3] = 255;
                    }
                }
            }
        }
    }

    let size = IntSize::from_wh(width, height).expect("the sheet has cells");
    let sheet = Pixmap::from_vec(sheet, size).expect("the sheet buffer matches its size");
    sheet.save_png(path).expect("the sheet can be written");
    println!("wrote {path}");
}

/// The application icon: the whole crab, on a transparent background. The
/// tray shows only its claws; this is what Finder and the installer show.
fn app_icon(path: &str, size: u32) {
    /// The crab is laid out on a square of this many units.
    const GRID: f32 = 32.0;
    // Arms, eye stalks and legs of the left side; each is mirrored for the right.
    const LIMBS: [((f32, f32), (f32, f32)); 5] = [
        ((8.5, 14.0), (11.0, 19.5)),
        ((13.0, 15.0), (13.5, 18.0)),
        ((9.0, 23.5), (4.5, 24.5)),
        ((9.5, 26.0), (5.5, 28.5)),
        ((11.5, 27.5), (9.0, 30.5)),
    ];
    const CLAW_CENTRE: (f32, f32) = (7.0, 9.0);
    const CLAW_RADIUS: f32 = 6.0;
    /// The pincer's mouth, in degrees counter-clockwise from pointing at the crab's middle.
    const CLAW_MOUTH: (f32, f32) = (20.0, 75.0);

    let mut blue = Paint::default();
    blue.set_color_rgba8(30, 144, 255, 255);
    let scale = Transform::from_scale(size as f32 / GRID, size as f32 / GRID);
    let mut crab = Pixmap::new(size, size).expect("the icon size is not zero");

    let mut limbs = PathBuilder::new();
    for ((from_x, from_y), (to_x, to_y)) in LIMBS {
        limbs.move_to(from_x, from_y);
        limbs.line_to(to_x, to_y);
        limbs.move_to(GRID - from_x, from_y);
        limbs.line_to(GRID - to_x, to_y);
    }
    let limbs = limbs.finish().expect("the limbs have segments");
    let round = Stroke {
        width: 1.8,
        line_cap: LineCap::Round,
        ..Stroke::default()
    };
    crab.stroke_path(&limbs, &blue, &round, scale, None);

    let mut body = PathBuilder::new();
    body.push_oval(Rect::from_ltrb(7.5, 16.5, 24.5, 28.5).expect("the shell has an area"));
    body.push_circle(13.0, 15.0, 1.5);
    body.push_circle(19.0, 15.0, 1.5);
    crab.fill_path(
        &body.finish().expect("the body has shapes"),
        &blue,
        FillRule::Winding,
        scale,
        None,
    );

    for mirrored in [false, true] {
        let across = |x: f32| if mirrored { GRID - x } else { x };
        let mut claw = PathBuilder::new();
        claw.move_to(across(CLAW_CENTRE.0), CLAW_CENTRE.1);
        // Around the disc from one lip of the mouth to the other, the long way.
        for step in 0..=40_u8 {
            let turn = f32::from(step) / 40.0;
            let angle =
                (CLAW_MOUTH.1 + turn * (360.0 - (CLAW_MOUTH.1 - CLAW_MOUTH.0))).to_radians();
            claw.line_to(
                across(CLAW_CENTRE.0 + CLAW_RADIUS * angle.cos()),
                CLAW_CENTRE.1 - CLAW_RADIUS * angle.sin(),
            );
        }
        claw.close();
        crab.fill_path(
            &claw.finish().expect("the claw has points"),
            &blue,
            FillRule::Winding,
            scale,
            None,
        );
    }

    crab.save_png(path).expect("the icon can be written");
    println!("wrote {path}");
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["sheet", path] => sheet(path),
        ["app", path, size] => {
            app_icon(path, size.parse().expect("the size is a number of pixels"))
        }
        _ => panic!("usage: icons sheet <png> | icons app <png> <size>"),
    }
}
