//! Draws the crab outside the tray.
//!
//! A contact sheet of the tray icon in its states and sizes, on a light and a
//! dark background, and the application icon:
//!
//! ```sh
//! cargo run --example icons -- sheet sheet.png
//! cargo run --example icons -- app assets/icon.png 512
//! ```

use blueclaw::icon::{Body, Claw, Icon, render};
use tiny_skia::{IntSize, Pixmap};

const SIZES: [u32; 6] = [16, 20, 24, 32, 36, 48];
/// Every icon is enlarged, without smoothing, to fit a cell of this size.
const CELL: u32 = 100;
const BACKGROUNDS: [[u8; 3]; 2] = [[236, 236, 236], [38, 38, 40]];

fn level(percent: u8) -> Claw {
    Claw::Level { percent, charging: false }
}

fn states() -> Vec<Icon> {
    let normal = |left, right| Icon { left, right, body: Body::Normal, layer: None };
    vec![
        Icon::OFFLINE,
        normal(Claw::Unknown, Claw::Unknown),
        normal(level(100), level(100)),
        normal(level(75), level(40)),
        normal(level(20), level(5)),
        normal(level(1), level(99)),
        normal(Claw::Level { percent: 60, charging: true }, level(0)),
        normal(level(50), Claw::Unknown),
        Icon { layer: Some(1), ..normal(level(80), level(60)) },
        Icon { layer: Some(8), ..normal(level(80), level(60)) },
        Icon { body: Body::Away, ..normal(level(80), level(60)) },
    ]
}

fn sheet(path: &str) {
    let states = states();
    let columns = (SIZES.len() * BACKGROUNDS.len()) as u32;
    let (width, height) = (columns * CELL, states.len() as u32 * CELL);
    let mut sheet = vec![0_u8; (width * height * 4) as usize];

    for (row, icon) in states.iter().enumerate() {
        for (shade, background) in BACKGROUNDS.iter().enumerate() {
            for (column, size) in SIZES.iter().enumerate() {
                let pixels = render(icon, *size);
                let zoom = CELL / size;
                let margin = (CELL - size * zoom) / 2;
                let cell_x = (shade * SIZES.len() + column) as u32 * CELL;
                let cell_y = row as u32 * CELL;
                for y in 0..CELL {
                    for x in 0..CELL {
                        let inside = x >= margin && y >= margin && x < margin + size * zoom && y < margin + size * zoom;
                        let source = if inside {
                            let index = (((y - margin) / zoom * size + (x - margin) / zoom) * 4) as usize;
                            [pixels[index], pixels[index + 1], pixels[index + 2], pixels[index + 3]]
                        } else {
                            [0; 4]
                        };
                        let alpha = u32::from(source[3]);
                        let target = (((cell_y + y) * width + cell_x + x) * 4) as usize;
                        for channel in 0..3 {
                            let blended =
                                (u32::from(source[channel]) * alpha + u32::from(background[channel]) * (255 - alpha)) / 255;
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
    sheet.save_png(&path).expect("the sheet can be written");
    println!("wrote {path}");
}

/// The crab with both claws full, on a transparent background.
fn app_icon(path: &str, size: u32) {
    let full = Claw::Level { percent: 100, charging: false };
    let crab = Icon { left: full, right: full, body: Body::Normal, layer: None };
    let mut pixels = render(&crab, size);
    // `render` gives straight alpha; the PNG encoder expects premultiplied.
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = (u32::from(*channel) * alpha / 255) as u8;
        }
    }
    let size = IntSize::from_wh(size, size).expect("the icon size is not zero");
    let icon = Pixmap::from_vec(pixels, size).expect("the icon buffer matches its size");
    icon.save_png(path).expect("the icon can be written");
    println!("wrote {path}");
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["sheet", path] => sheet(path),
        ["app", path, size] => app_icon(path, size.parse().expect("the size is a number of pixels")),
        _ => panic!("usage: icons sheet <png> | icons app <png> <size>"),
    }
}
