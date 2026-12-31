use defmt::info;
use embassy_time::{Duration, Timer};
use esp_hal::{
    Async,
    gpio::{AnyPin, Input, InputConfig, InputPin, Level, Output, OutputConfig, OutputPin, Pull},
    spi::master as spi,
    time::Rate,
};

/// A rectangle of the panel image, in the layout `display` takes: `cols` are
/// byte columns (8 pixels each, `0..2 * SOURCE_BYTES`, left controller first),
/// `lines` are image rows (`0..GATE_BITS`). Ends are exclusive.
#[derive(Clone, Copy, Debug, defmt::Format)]
pub struct Window {
    pub col_start: usize,
    pub col_end: usize,
    pub line_start: usize,
    pub line_end: usize,
}

#[derive(Clone, Copy)]
enum Ram {
    /// What the next refresh shows (0x24 / 0xA4).
    New,
    /// What mode 2 compares against (0x26 / 0xA6).
    Old,
}

pub struct EPDisplay<'a, const SOURCE_BYTES: usize, const GATE_BITS: usize> {
    spi: spi::Spi<'a, Async>,
    epd_power_pin: Output<'a>,
    res_pin: Output<'a>,
    dc_pin: Output<'a>,
    cs_pin: Output<'a>,
    busy_pin: Input<'a>,
    sclk_pin: u8,
    mosi_pin: u8,
}

pub fn prepare_for_deep_sleep<const SOURCE_BYTES: usize, const GATE_BITS: usize>(
    mut display: EPDisplay<'_, SOURCE_BYTES, GATE_BITS>,
) {
    display.cs_pin.set_high();
    display.res_pin.set_high();
    display.dc_pin.set_low();
    display.epd_power_pin.set_high();
    drop(display.spi);

    // SAFETY: dropping SPI releases its pin guards before these GPIOs are reclaimed.
    let mut sclk_pin = Output::new(
        unsafe { AnyPin::steal(display.sclk_pin) },
        Level::Low,
        OutputConfig::default(),
    );
    let mut mosi_pin = Output::new(
        unsafe { AnyPin::steal(display.mosi_pin) },
        Level::Low,
        OutputConfig::default(),
    );

    display.cs_pin.set_pad_hold(true);
    display.res_pin.set_pad_hold(true);
    display.dc_pin.set_pad_hold(true);
    display.epd_power_pin.set_pad_hold(true);
    sclk_pin.set_pad_hold(true);
    mosi_pin.set_pad_hold(true);
}

impl<'a, const SOURCE_BYTES: usize, const GATE_BITS: usize> EPDisplay<'a, SOURCE_BYTES, GATE_BITS> {
    fn source_bytes() -> impl Iterator<Item = usize> {
        0..SOURCE_BYTES
    }

    fn gate_bits() -> impl Iterator<Item = usize> {
        0..GATE_BITS
    }

    pub fn init<'p, Spi, Sclk, Mosi, Power, Res, Dc, Cs, Busy>(
        spi: Spi,
        sclk: Sclk,
        mosi: Mosi,
        epd_power_pin: Power,
        res_pin: Res,
        dc_pin: Dc,
        cs_pin: Cs,
        busy_pin: Busy,
    ) -> Result<Self, spi::ConfigError>
    where
        Spi: spi::Instance + 'a,
        Sclk: OutputPin + 'a,
        Mosi: OutputPin + 'a,
        Power: OutputPin + 'a,
        Res: OutputPin + 'a,
        Dc: OutputPin + 'a,
        Cs: OutputPin + 'a,
        Busy: InputPin + 'a,
        'p: 'a,
    {
        let sclk_pin = sclk.number();
        let mosi_pin = mosi.number();
        let spi = spi::Spi::new(
            spi,
            spi::Config::default()
                .with_frequency(Rate::from_mhz(1))
                .with_mode(esp_hal::spi::Mode::_0),
        )?
            .into_async()
            .with_sck(sclk)
            .with_mosi(mosi);
        Ok(Self {
            spi,
            epd_power_pin: Output::new(epd_power_pin, esp_hal::gpio::Level::High, OutputConfig::default()),
            res_pin: Output::new(res_pin, esp_hal::gpio::Level::Low, OutputConfig::default()),
            dc_pin: Output::new(dc_pin, esp_hal::gpio::Level::Low, OutputConfig::default()),
            cs_pin: Output::new(cs_pin, esp_hal::gpio::Level::High, OutputConfig::default()),
            busy_pin: Input::new(busy_pin, InputConfig::default().with_pull(Pull::Up)),
            sclk_pin,
            mosi_pin,
        })
    }

    pub async fn test(&mut self) {
        info!("Fast mode...");
        self.fast_mode_1_init().await;
        info!("Clear display...");
        self.clear_display().await;
        info!("Update...");
        self.update().await;
        info!("finished");
    }

    pub async fn init_display(&mut self) {
        self.fast_mode_1_init().await;
    }

    /// Deep sleep mode 1: RAM is kept as long as the panel stays powered.
    /// Leave it with `init_display` (the hardware reset wakes the controller).
    pub async fn deep_sleep(&mut self) {
        self.write_reg(0x10);
        self.write_data(0x01);
        Timer::after(Duration::from_millis(5)).await;
    }

    pub async fn update(&mut self) {
        self.write_reg(0x22);
        self.write_data(0xF7);
        self.write_reg(0x20);
        info!("Update wating busy...");
        self.wait_busy().await;
        info!("Update awaited...");
    }

    pub async fn part_update(&mut self) {
        // 0xDC: clock + analog on, load the mode 2 waveform, display. It keeps the
        // temperature `fast_mode_1_init` wrote; 0xFC (real temperature) drives
        // unchanged pixels harder on this panel.
        self.write_reg(0x22);
        self.write_data(0xDC);
        self.write_reg(0x20);
        self.wait_busy().await;
    }

    pub async fn fast_update(&mut self) {
        self.write_reg(0x22);
        self.write_data(0xC7);
        self.write_reg(0x20);
        self.wait_busy().await;
    }

    pub async fn fast_mode_1_init(&mut self) {
        self.hw_reset().await;
        self.wait_busy().await;
        self.write_reg(0x12);
        self.wait_busy().await;

        self.write_reg(0x18);
        self.write_data(0x80);

        self.write_reg(0x22);
        self.write_data(0xB1);
        self.write_reg(0x20);
        self.wait_busy().await;

        self.write_reg(0x1A);
        self.write_data(0x64);
        self.write_data(0x00);

        self.write_reg(0x22);
        self.write_data(0x91);
        self.write_reg(0x20);
        self.wait_busy().await;

        self.write_reg(0x3C);
        self.write_data(0x03);
        self.wait_busy().await;
    }

    pub async fn clear_display(&mut self) {
        self.display_clear().await;
    }

    /// Complete display clear to white background
    /// Clears all four display buffers (main and secondary)
    pub async fn display_clear(&mut self) {
        self.set_rammp();
        self.set_ramma();

        self.write_reg(0x24);
        for _ in Self::gate_bits() {
            for _ in Self::source_bytes() {
                self.write_data(0xFF);
            }
        }

        self.set_ramma();
        self.write_reg(0x26);
        for _ in Self::gate_bits() {
            for _ in Self::source_bytes() {
                self.write_data(0x00);
            }
        }

        self.set_ramsp();
        self.set_ramsa();

        self.write_reg(0xA4);
        for _ in Self::gate_bits() {
            for _ in Self::source_bytes() {
                self.write_data(0xFF);
            }
        }

        self.set_ramsa();
        self.write_reg(0xA6);
        for _ in Self::gate_bits() {
            for _ in Self::source_bytes() {
                self.write_data(0x00);
            }
        }
    }

    pub async fn display(&mut self, image_bw: &[u8]) {
        let total = SOURCE_BYTES * GATE_BITS;
        assert!(image_bw.len() >= total, "image buffer too small");

        let stride = SOURCE_BYTES * 2;
        let mut temp_col = 0usize;
        let mut temp_line = 0usize;

        self.set_rammp();
        self.set_ramma();
        self.write_reg(0x24);

        for _ in 0..total {
            let index = temp_line * stride + temp_col;
            self.write_data(image_bw[index]);
            temp_line += 1;
            if temp_line >= GATE_BITS {
                temp_col += 1;
                temp_line = 0;
            }
        }

        self.set_ramsp();
        self.set_ramsa();
        self.write_reg(0xA4);

        // Continue from column SOURCE_BYTES: the slave controller drives the right half.
        for _ in 0..total {
            let index = temp_line * stride + temp_col;
            self.write_data(image_bw[index]);
            temp_line += 1;
            if temp_line >= GATE_BITS {
                temp_col += 1;
                temp_line = 0;
            }
        }
    }

    /// Shows `image` with a full refresh and leaves both RAMs holding it, so
    /// `partial_update` can follow (also after `deep_sleep`, which keeps RAM).
    ///
    /// Call after `init_display`. `image` uses the layout `display` takes.
    pub async fn full_update(&mut self, image: &[u8]) {
        Self::check_image(image);
        let full = Self::full_window();
        self.write_window(image, &full, Ram::New, false);
        self.update().await;
        self.write_window(image, &full, Ram::Old, false);
    }

    /// Redraws only `windows` from `image`.
    ///
    /// A mode 2 refresh gives a full transition only to pixels whose old and
    /// new RAM differ; on this panel the rest are touched up towards their RAM
    /// value. Outside the windows this relies on both RAMs holding what the
    /// glass shows, as `full_update` and `partial_update` leave them (deep
    /// sleep mode 1 keeps them). Inside the windows old RAM is set to !image,
    /// so every pixel there gets a full transition: relying on old RAM there
    /// left the previous content ghosting through. Afterwards the windows are
    /// copied to old RAM. Windows may overlap: they all read from the same
    /// `image`.
    ///
    /// Call after `init_display`. `image` uses the layout `display` takes; only
    /// the windows of it are read.
    pub async fn partial_update(&mut self, image: &[u8], windows: &[Window]) {
        Self::check_image(image);
        let windows = || windows.iter().filter_map(Self::clamp_window);

        for window in windows() {
            self.write_window(image, &window, Ram::New, false);
            self.write_window(image, &window, Ram::Old, true);
        }
        self.part_update().await;
        for window in windows() {
            self.write_window(image, &window, Ram::Old, false);
        }
    }

    fn check_image(image: &[u8]) {
        assert!(
            image.len() >= SOURCE_BYTES * 2 * GATE_BITS,
            "image buffer too small"
        );
    }

    fn full_window() -> Window {
        Window {
            col_start: 0,
            col_end: SOURCE_BYTES * 2,
            line_start: 0,
            line_end: GATE_BITS,
        }
    }

    fn clamp_window(window: &Window) -> Option<Window> {
        let window = Window {
            col_start: window.col_start,
            col_end: window.col_end.min(SOURCE_BYTES * 2),
            line_start: window.line_start,
            line_end: window.line_end.min(GATE_BITS),
        };
        (window.col_start < window.col_end && window.line_start < window.line_end)
            .then_some(window)
    }

    fn write_window(&mut self, image: &[u8], window: &Window, ram: Ram, invert: bool) {
        let stride = SOURCE_BYTES * 2;
        self.write_window_with(window, ram, |col, line| {
            let byte = image[line * stride + col];
            if invert { !byte } else { byte }
        });
    }

    /// Writes `window` of one RAM, splitting it between the two controllers.
    /// Both scan Y downwards from row GATE_BITS - 1 with Y as the fast axis
    /// (data entry modes 0x05 / 0x04), and the slave's X runs right to left, so
    /// image (col, line) lands at master (col, last - line) or slave
    /// (2 * SOURCE_BYTES - 1 - col, last - line) - the same mapping as `display`.
    fn write_window_with(
        &mut self,
        window: &Window,
        ram: Ram,
        mut byte_at: impl FnMut(usize, usize) -> u8,
    ) {
        let last_line = GATE_BITS - 1;
        let y_start = last_line - window.line_start;
        let y_end = last_line - (window.line_end - 1);

        let master_cols = window.col_start..window.col_end.min(SOURCE_BYTES);
        if !master_cols.is_empty() {
            self.write_reg(0x11);
            self.write_data(0x05);
            self.write_reg(0x44);
            self.write_data(master_cols.start as u8);
            self.write_data((master_cols.end - 1) as u8);
            self.write_reg(0x45);
            self.write_u16(y_start);
            self.write_u16(y_end);
            self.write_reg(0x4E);
            self.write_data(master_cols.start as u8);
            self.write_reg(0x4F);
            self.write_u16(y_start);

            self.write_reg(match ram {
                Ram::New => 0x24,
                Ram::Old => 0x26,
            });
            for col in master_cols {
                for line in window.line_start..window.line_end {
                    self.write_data(byte_at(col, line));
                }
            }
        }

        let slave_cols = window.col_start.max(SOURCE_BYTES)..window.col_end;
        if !slave_cols.is_empty() {
            let x_start = SOURCE_BYTES * 2 - 1 - slave_cols.start;
            let x_end = SOURCE_BYTES * 2 - 1 - (slave_cols.end - 1);

            self.write_reg(0x91);
            self.write_data(0x04);
            self.write_reg(0xC4);
            self.write_data(x_start as u8);
            self.write_data(x_end as u8);
            self.write_reg(0xC5);
            self.write_u16(y_start);
            self.write_u16(y_end);
            self.write_reg(0xCE);
            self.write_data(x_start as u8);
            self.write_reg(0xCF);
            self.write_u16(y_start);

            self.write_reg(match ram {
                Ram::New => 0xA4,
                Ram::Old => 0xA6,
            });
            for col in slave_cols {
                for line in window.line_start..window.line_end {
                    self.write_data(byte_at(col, line));
                }
            }
        }
    }

    /// Writes a 9-bit RAM address, low byte first.
    fn write_u16(&mut self, value: usize) {
        self.write_data((value & 0xFF) as u8);
        self.write_data((value >> 8) as u8);
    }

    pub async fn white_screen_all_fast(&mut self, data: &[u8]) {
        let total = SOURCE_BYTES * GATE_BITS;
        assert!(data.len() >= total, "image buffer too small");

        self.set_rammp();
        self.set_ramma();
        self.write_reg(0x24);

        let mut temp_line = 0usize;
        let mut temp_col = 0usize;
        let stride = SOURCE_BYTES * 2;
        for _ in 0..total {
            let index = temp_line * stride + temp_col;
            self.write_data(data[index]);
            temp_line += 1;
            if temp_line >= GATE_BITS {
                temp_col += 1;
                temp_line = 0;
            }
        }
    }

    async fn hw_reset(&mut self) {
        Timer::after(Duration::from_millis(10)).await;
        self.res_pin.set_low();
        Timer::after(Duration::from_millis(10)).await;
        self.res_pin.set_high();
        Timer::after(Duration::from_millis(10)).await;
        self.wait_busy().await;
    }

    async fn wait_busy(&mut self) {
        self.busy_pin.wait_for_low().await;
    }

    fn write_reg(&mut self, reg: u8) {
        self.cs_pin.set_low();
        self.dc_pin.set_low();
        self.spi.write(&[reg]).unwrap();
        self.dc_pin.set_high();
        self.cs_pin.set_high();
    }

    fn write_data(&mut self, data: u8) {
        self.cs_pin.set_low();
        self.dc_pin.set_high();
        self.spi.write(&[data]).unwrap();
        self.dc_pin.set_high();
        self.cs_pin.set_high();
    }

    /// Set RAM Memory Pointer for main display buffer (mode MP)
    fn set_rammp(&mut self) {
        self.write_reg(0x11);
        self.write_data(0x05);

        self.write_reg(0x44);
        self.write_data(0x00);
        self.write_data(0x31);

        self.write_reg(0x45);
        self.write_data(0x0f);
        self.write_data(0x01);
        self.write_data(0x00);
        self.write_data(0x00);
    }

    /// Set current RAM Memory Address pointer for main buffer (mode MA)
    fn set_ramma(&mut self) {
        self.write_reg(0x4e);
        self.write_data(0x00);

        self.write_reg(0x4f);
        self.write_data(0x0f);
        self.write_data(0x01);
    }

    /// Set RAM Memory Pointer for secondary/partial buffer (mode SP)
    fn set_ramsp(&mut self) {
        self.write_reg(0x91);
        self.write_data(0x04);

        self.write_reg(0xc4);
        self.write_data(0x31);
        self.write_data(0x00);

        self.write_reg(0xc5);
        self.write_data(0x0f);
        self.write_data(0x01);
        self.write_data(0x00);
        self.write_data(0x00);
    }

    /// Set current RAM Memory Address pointer for secondary buffer (mode SA)
    fn set_ramsa(&mut self) {
        self.write_reg(0xce);
        self.write_data(0x31);

        self.write_reg(0xcf);
        self.write_data(0x0f);
        self.write_data(0x01);
    }
}
