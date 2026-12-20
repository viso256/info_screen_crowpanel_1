//! Mapping from the UI's 1-bit framebuffer to the CrowPanel's two-controller
//! e-paper layout.

use alloc::vec::Vec;
use ui::info_screen::{InfoScreen, PhysicalRegion};

use crate::display::Window;

/// Bytes per row of one SSD1683's RAM (400 columns).
pub const EPD_SOURCE_BYTES: usize = 400 / 8;
/// Bytes per row of the panel image: both controllers side by side.
pub const EPD_STRIDE: usize = EPD_SOURCE_BYTES * 2;
const EPD_HALF_WIDTH: usize = 396;
const EPD_SEAM_GAP: usize = 8;

/// Maps a UI x coordinate (after the 180° rotation) to a column of the
/// controller buffer: the panel is two SSD1683s, each showing 396 of its 400 RAM
/// columns, so the buffer is 800 wide with 8 invisible columns at the seam.
fn panel_x(ui_x: usize) -> usize {
    let x = InfoScreen::WIDTH - 1 - ui_x;
    if x < EPD_HALF_WIDTH { x } else { x + EPD_SEAM_GAP }
}

/// The controllers scan the panel upside down relative to the UI.
fn panel_y(ui_y: usize) -> usize {
    InfoScreen::HEIGHT - 1 - ui_y
}

/// Converts the UI framebuffer (1 bit per pixel, 1 = white) to the controller
/// layout `EPDisplay::display` and `EPDisplay::partial_update` take.
pub fn framebuffer_to_panel(
    framebuffer: &[u8; InfoScreen::FRAMEBUFFER_LEN],
    image: &mut [u8; EPD_STRIDE * InfoScreen::HEIGHT],
) {
    image.fill(0);
    for y in 0..InfoScreen::HEIGHT {
        for x in 0..InfoScreen::WIDTH {
            let source_byte = framebuffer[y * InfoScreen::FRAMEBUFFER_STRIDE + x / 8];
            if source_byte & (0x80 >> (x % 8)) != 0 {
                let target_x = panel_x(x);
                image[panel_y(y) * EPD_STRIDE + target_x / 8] |= 0x80 >> (target_x % 8);
            }
        }
    }
}

/// The panel windows covering Slint's dirty region, one per rectangle.
pub fn region_to_windows(region: &PhysicalRegion) -> Vec<Window> {
    region
        .iter()
        .filter_map(|(origin, size)| {
            let x = usize::try_from(origin.x).ok()?;
            let y = usize::try_from(origin.y).ok()?;
            let (width, height) = (size.width as usize, size.height as usize);
            (width > 0 && height > 0 && x < InfoScreen::WIDTH && y < InfoScreen::HEIGHT)
                .then(|| ui_rect_to_window(x, y, width, height))
        })
        .collect()
}

/// The panel window covering the UI rectangle at (`x`, `y`) of `width` x
/// `height` pixels, rounded out to whole bytes.
pub fn ui_rect_to_window(x: usize, y: usize, width: usize, height: usize) -> Window {
    let x_end = (x + width).min(InfoScreen::WIDTH);
    let y_end = (y + height).min(InfoScreen::HEIGHT);
    // The rotation swaps which UI edge ends up first in panel coordinates.
    let first_col = panel_x(x_end - 1);
    let last_col = panel_x(x);
    Window {
        col_start: first_col / 8,
        col_end: last_col / 8 + 1,
        line_start: panel_y(y_end - 1),
        line_end: panel_y(y) + 1,
    }
}
