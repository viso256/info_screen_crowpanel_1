use chrono::{DateTime, Local};
use minifb::{
    Key::{self, S},
    Window, WindowOptions,
};
use std::{
    ops::Add,
    path::{Path, PathBuf},
};
use ui::info_screen::{InfoConfig, PhysicalRegion, RequestHandler};

const WIDTH: usize = ui::info_screen::InfoScreen::WIDTH;
const HEIGHT: usize = ui::info_screen::InfoScreen::HEIGHT;
type MonochromeFramebuffer = [u8; ui::info_screen::InfoScreen::FRAMEBUFFER_LEN];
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

    let mut bool_buffer = [0u8; ui::info_screen::InfoScreen::FRAMEBUFFER_LEN];
    let mut buffer = [0; WIDTH * HEIGHT];

    let config = InfoConfig {
        bus_station_code: 600011,
        bus_route_group_number: 6,
        route_name: "BEŽIGRAD".to_owned(),
        odp_uprn: 53265,
    };

    let mut info_screen = ui::info_screen::InfoScreen::new(config, None, simulator_clock)
        .map_err(|e| e.to_string())?;

    if let Mode::Screenshot(path) = mode {
        render_frame(&mut info_screen, &mut bool_buffer, &mut buffer, None);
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
    window.set_target_fps(5);

    let mut now = chrono::Local::now();

    while window.is_open() && !window.is_key_down(Key::Escape) {
        let update_bounding_box =
            render_frame(&mut info_screen, &mut bool_buffer, &mut buffer, Some(now));
        let mut buffer_with_update = buffer.clone();
        if let Some(u_box) = update_bounding_box {
            buffer_with_update
                .iter_mut()
                .enumerate()
                .for_each(|(i, pixel)| {
                    for u_box in u_box.iter() {
                        let x = (i % WIDTH) as i32;
                        let y = (i / WIDTH) as i32;
                        if x >= u_box.0.x
                            && x < u_box.0.x + u_box.1.width as i32
                            && y >= u_box.0.y
                            && y < u_box.0.y + u_box.1.height as i32
                        {
                            *pixel = 0xFF0000; // Highlight updated pixels in red
                        }
                    }
                });
        }

        // We unwrap here as we want this code to exit if it fails. Real applications may want to handle this in a different way
        window
            .update_with_buffer(&buffer_with_update, WIDTH, HEIGHT)
            .unwrap();

        now += chrono::TimeDelta::seconds(15);
    }

    Ok(())
}

fn simulator_clock() -> std::time::Duration {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed()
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
    now: Option<DateTime<Local>>,
) -> Option<PhysicalRegion> {
    let now = now.unwrap_or(chrono::Local::now()).naive_local();
    let update_bounding_box = if info_screen.needs_full_update(now) {
        info_screen.full_update(monochrome, &ReqwestHandler, now)
    } else {
        info_screen.minute_update(monochrome, now)
    };
    let stride = ui::info_screen::InfoScreen::FRAMEBUFFER_STRIDE;
    for (i, pixel) in rgb.iter_mut().enumerate() {
        let (x, y) = (i % WIDTH, i / WIDTH);
        let is_white = monochrome[y * stride + x / 8] & (0x80 >> (x % 8)) != 0;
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
