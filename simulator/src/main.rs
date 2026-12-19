use minifb::{Key, Window, WindowOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut bool_buffer: [bool; ui::info_screen::InfoScreen::WIDTH * ui::info_screen::InfoScreen::HEIGHT] = [false; ui::info_screen::InfoScreen::WIDTH * ui::info_screen::InfoScreen::HEIGHT];
    let mut buffer: [u32; ui::info_screen::InfoScreen::WIDTH * ui::info_screen::InfoScreen::HEIGHT] = [0; ui::info_screen::InfoScreen::WIDTH * ui::info_screen::InfoScreen::HEIGHT];

    let info_screen = ui::info_screen::InfoScreen::new(None)?;

    let mut window = Window::new(
        "Test - ESC to exit",
        ui::info_screen::InfoScreen::WIDTH,
        ui::info_screen::InfoScreen::HEIGHT,
        WindowOptions::default(),
    )
    .unwrap_or_else(|e| {
        panic!("{}", e);
    });

    // Limit to max ~60 fps update rate
    window.set_target_fps(1);

    while window.is_open() && !window.is_key_down(Key::Escape) {
        info_screen.update(&mut bool_buffer, chrono::Local::now());
        buffer.iter_mut()
            .zip(bool_buffer.iter())
            .for_each(|(b, &p)| *b = if p { 0xFFFFFF } else { 0x000000 });

        // We unwrap here as we want this code to exit if it fails. Real applications may want to handle this in a different way
        window
            .update_with_buffer(&buffer, ui::info_screen::InfoScreen::WIDTH, ui::info_screen::InfoScreen::HEIGHT)
            .unwrap();
    }

    Ok(())
}