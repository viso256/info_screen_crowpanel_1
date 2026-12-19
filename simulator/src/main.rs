use minifb::{
    Key::{self, S},
    Window, WindowOptions,
};
use std::path::{Path, PathBuf};
use ui::info_screen::{InfoConfig, RequestHandler};

const WIDTH: usize = ui::info_screen::InfoScreen::WIDTH;
const HEIGHT: usize = ui::info_screen::InfoScreen::HEIGHT;
type MonochromeFramebuffer = [bool; WIDTH * HEIGHT];
type RgbFramebuffer = [u32; WIDTH * HEIGHT];

enum Mode {
    Interactive,
    Screenshot(PathBuf),
    Help,
}

struct ReqwestHandler;

impl RequestHandler for ReqwestHandler {
    fn handle_request(&self, url: &str) -> Option<String> {
        reqwest::blocking::get(url).unwrap().text().ok()
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mode = parse_arguments()?;
    if matches!(&mode, Mode::Help) {
        println!("Usage: simulator [--screenshot <path.png>]");
        return Ok(());
    }

    let mut bool_buffer = [false; WIDTH * HEIGHT];
    let mut buffer = [0; WIDTH * HEIGHT];

    let config = InfoConfig {
        bus_station_code: 600011,
        bus_route_group_number: 6,
        odp_uprn: 30517,
    };

    let mut info_screen = ui::info_screen::InfoScreen::new(config, None)?;

    if let Mode::Screenshot(path) = mode {
        render_frame(&mut info_screen, &mut bool_buffer, &mut buffer);
        save_screenshot(&path, &buffer)?;
        println!("Saved simulator screenshot to {}", path.display());
        return Ok(());
    }

    let mut window = Window::new(
        "Test - ESC to exit",
        WIDTH,
        HEIGHT,
        WindowOptions::default(),
    )
    .unwrap_or_else(|e| {
        panic!("{}", e);
    });

    // Limit to max ~60 fps update rate
    window.set_target_fps(1);

    while window.is_open() && !window.is_key_down(Key::Escape) {
        let update_bounding_box = render_frame(&mut info_screen, &mut bool_buffer, &mut buffer);
        let mut buffer_with_update = buffer.clone();
        dbg!("Update bounding box: {:?}", &update_bounding_box);
        if let Some(u_box) = update_bounding_box {
            buffer_with_update
                .iter_mut()
                .enumerate()
                .for_each(|(i, pixel)| {
                    let x = i % WIDTH;
                    let y = i / WIDTH;
                    if x >= u_box.origin.0
                        && x < u_box.origin.0 + u_box.size.0
                        && y >= u_box.origin.1
                        && y < u_box.origin.1 + u_box.size.1
                    {
                        *pixel = 0xFF0000; // Highlight updated pixels in red
                    }
                });
        }

        // We unwrap here as we want this code to exit if it fails. Real applications may want to handle this in a different way
        window
            .update_with_buffer(&buffer_with_update, WIDTH, HEIGHT)
            .unwrap();
    }

    Ok(())
}

fn parse_arguments() -> Result<Mode, Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let Some(argument) = args.next() else {
        return Ok(Mode::Interactive);
    };

    if argument.to_str() == Some("--help") {
        return Ok(Mode::Help);
    }

    if argument.to_str() != Some("--screenshot") {
        return Err("Usage: simulator [--screenshot <path.png>]".into());
    }

    let path = args.next().ok_or("--screenshot requires an output path")?;
    if args.next().is_some() {
        return Err("Usage: simulator [--screenshot <path.png>]".into());
    }

    Ok(Mode::Screenshot(PathBuf::from(path)))
}

fn render_frame(
    info_screen: &mut ui::info_screen::InfoScreen,
    monochrome: &mut MonochromeFramebuffer,
    rgb: &mut RgbFramebuffer,
) -> Option<ui::info_screen::UpdateBoundingBox> {
    let update_bounding_box = info_screen.update(monochrome, &ReqwestHandler, chrono::Local::now());
    for (pixel, &is_white) in rgb.iter_mut().zip(monochrome.iter()) {
        *pixel = if is_white { 0xFFFFFF } else { 0x000000 };
    }
    update_bounding_box
}

fn save_screenshot(
    path: &Path,
    framebuffer: &RgbFramebuffer,
) -> Result<(), Box<dyn std::error::Error>> {
    let file = std::fs::File::create(path)?;
    let mut encoder = png::Encoder::new(file, WIDTH as u32, HEIGHT as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    let pixels = framebuffer
        .iter()
        .flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8])
        .collect::<Vec<_>>();
    writer.write_image_data(&pixels)?;
    Ok(())
}
