use defmt::info;
use embassy_time::{Duration, Timer};
use esp_hal::{
    Async,
    gpio::{
        Input, InputConfig, InputPin, Output, OutputConfig, OutputPin, Pull,
        interconnect::PeripheralOutput,
    },
    spi::master as spi,
    time::Rate,
};

pub struct EPDisplay<'a, const SOURCE_BYTES: usize, const GATE_BITS: usize> {
    spi: spi::Spi<'a, Async>,
    epd_power_pin: Output<'a>,
    res_pin: Output<'a>,
    dc_pin: Output<'a>,
    cs_pin: Output<'a>,
    busy_pin: Input<'a>,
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
        Sclk: PeripheralOutput<'a>,
        Mosi: PeripheralOutput<'a>,
        Power: OutputPin + 'a,
        Res: OutputPin + 'a,
        Dc: OutputPin + 'a,
        Cs: OutputPin + 'a,
        Busy: InputPin + 'a,
        'p: 'a,
    {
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
