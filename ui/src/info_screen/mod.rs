use ::alloc::borrow::ToOwned as _;
use ::alloc::boxed::Box;
use ::alloc::rc::Rc;
use ::alloc::string::{String, ToString as _};
use chrono::{Datelike, Duration, DurationRound, NaiveDateTime, TimeDelta, Timelike, Weekday};
pub use slint::platform::software_renderer::PhysicalRegion;
use slint::{ComponentHandle as _, Model, PhysicalSize, SharedString};
use slint::{
    ModelRc, PlatformError,
    platform::{Platform, WindowAdapter, software_renderer::MinimalSoftwareWindow},
};
use slint::{
    VecModel,
    platform::{
        self,
        software_renderer::{LineBufferProvider, RepaintBufferType, Rgb565Pixel},
    },
};

use crate::{ActiveBusArrival, BusArrival, DateTime, Holiday, InfoDisplay, OdpItem, requests};

pub trait RequestHandler {
    fn handle_request(&self, url: &str) -> Option<String>;
}

#[derive(Debug, Clone, Copy)]
pub struct UpdateTime {
    datetime: chrono::NaiveDateTime,
}

impl<T> From<T> for UpdateTime
where
    T: Into<NaiveDateTime>,
{
    fn from(value: T) -> Self {
        Self {
            datetime: value.into(),
        }
    }
}

impl UpdateTime {
    fn should_update_bus(&self, now: &Self) -> bool {
        !self.equal_to(now, chrono::Duration::hours(1)).unwrap()
    }
    fn should_update_bus_next_arrival(&self, now: &Self) -> bool {
        !self.equal_to(now, chrono::Duration::minutes(1)).unwrap()
    }
    fn should_update_odp(&self, now: &Self) -> bool {
        !self.equal_to(now, chrono::Duration::days(1)).unwrap()
    }
    fn should_update_holidays(&self, now: &Self) -> bool {
        !self.equal_to(now, chrono::Duration::days(1)).unwrap()
    }
    pub fn same_day(&self, other: &Self) -> bool {
        self.equal_to(other, chrono::Duration::days(1)).unwrap()
    }

    fn equal_to(
        &self,
        now: &Self,
        duration: Duration,
    ) -> Result<bool, <NaiveDateTime as DurationRound>::Err> {
        Ok(now.datetime.duration_trunc(duration)? == self.datetime.duration_trunc(duration)?)
    }

    pub fn needs_full_update(&self, now: &Self) -> bool {
        self.should_update_bus(now)
            || self.should_update_holidays(now)
            || self.should_update_odp(now)
    }

    pub fn datetime(&self) -> NaiveDateTime {
        self.datetime
    }
}

pub struct InfoConfig {
    pub bus_station_code: i32,
    pub bus_route_group_number: i32,
    pub route_name: String,
    pub odp_uprn: u32,
}

pub struct InfoScreen {
    software_window: Rc<MinimalSoftwareWindow>,
    main_window: InfoDisplay,
    config: InfoConfig,
    last_update: Option<UpdateTime>,
}

struct InfoScreenPlatform {
    software_window: Rc<MinimalSoftwareWindow>,
    clock: fn() -> core::time::Duration,
}

struct MonochromeLineBuffer<'a> {
    framebuffer: &'a mut [u8; InfoScreen::FRAMEBUFFER_LEN],
    rgb_line: [Rgb565Pixel; InfoScreen::WIDTH],
}

impl LineBufferProvider for MonochromeLineBuffer<'_> {
    type TargetPixel = Rgb565Pixel;

    fn process_line(
        &mut self,
        line: usize,
        range: core::ops::Range<usize>,
        render_fn: impl FnOnce(&mut [Self::TargetPixel]),
    ) {
        render_fn(&mut self.rgb_line[range.clone()]);

        let line_start = line * InfoScreen::FRAMEBUFFER_STRIDE;
        for x in range {
            let byte = &mut self.framebuffer[line_start + x / 8];
            let mask = 0x80 >> (x % 8);
            if rgb565_is_white(self.rgb_line[x]) {
                *byte |= mask;
            } else {
                *byte &= !mask;
            }
        }
    }
}

impl Platform for InfoScreenPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.software_window.clone())
    }

    fn duration_since_start(&self) -> core::time::Duration {
        (self.clock)()
    }
}

impl InfoScreen {
    pub const WIDTH: usize = 792;
    pub const HEIGHT: usize = 272;
    /// Bytes per framebuffer row: 1 bit per pixel, MSB first, 1 = white.
    pub const FRAMEBUFFER_STRIDE: usize = Self::WIDTH.div_ceil(8);
    pub const FRAMEBUFFER_LEN: usize = Self::FRAMEBUFFER_STRIDE * Self::HEIGHT;
    /// `clock` returns a monotonic time since program start; Slint needs it for
    /// timers and animations because this crate is `no_std`.
    pub fn new(
        config: InfoConfig,
        last_update: Option<UpdateTime>,
        clock: fn() -> core::time::Duration,
    ) -> Result<Self, PlatformError> {
        let software_window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        software_window.set_size(PhysicalSize::new(Self::WIDTH as u32, Self::HEIGHT as u32));

        platform::set_platform(Box::new(InfoScreenPlatform {
            software_window: software_window.clone(),
            clock,
        }))
        .map_err(|error| PlatformError::from(error.to_string()))?;

        let main_window = InfoDisplay::new()?;

        Ok(Self {
            software_window,
            main_window,
            config,
            last_update,
        })
    }

    pub fn needs_full_update(&self, now: NaiveDateTime) -> bool {
        let now_time: UpdateTime = now.into();
        if let Some(update_time) = self.last_update {
            update_time.needs_full_update(&now_time)
        } else {
            true
        }
    }

    pub fn minute_update(
        &mut self,
        framebuffer: &mut [u8; Self::FRAMEBUFFER_LEN],
        now: NaiveDateTime,
    ) -> Option<PhysicalRegion> {
        let main_window = &mut self.main_window;

        Self::update_time(main_window, &now);

        let now_time: UpdateTime = now.into();

        Self::update_bus_next_arrival(main_window, &now);

        self.last_update = Some(now_time);

        main_window.window().show().unwrap();
        platform::update_timers_and_animations();

        let line_buffer = MonochromeLineBuffer {
            framebuffer,
            rgb_line: [Rgb565Pixel::default(); Self::WIDTH],
        };
        let mut update_bounding_box = None;
        self.software_window.draw_if_needed(|renderer| {
            let region = renderer.render_by_line(line_buffer);
            update_bounding_box = Some(region);
        });
        update_bounding_box
    }

    pub fn full_update(
        &mut self,
        framebuffer: &mut [u8; Self::FRAMEBUFFER_LEN],
        request_handler: &impl RequestHandler,
        now: NaiveDateTime,
    ) -> Option<PhysicalRegion> {
        let main_window = &mut self.main_window;

        Self::update_time(main_window, &now);

        let now_time: UpdateTime = now.into();

        if let Some(update_time) = self.last_update {
            if update_time.should_update_bus(&now_time) {
                Self::update_bus(main_window, &self.config, request_handler, &now);
            }
            if update_time.should_update_bus_next_arrival(&now_time) {
                Self::update_bus_next_arrival(main_window, &now);
            }
            if update_time.should_update_holidays(&now_time) {
                Self::update_holidays(main_window, request_handler, &now);
            }
            if update_time.should_update_odp(&now_time) {
                Self::update_odp(main_window, &self.config, request_handler, &now);
            }
        } else {
            Self::update_bus(main_window, &self.config, request_handler, &now);
            Self::update_bus_next_arrival(main_window, &now);
            Self::update_odp(main_window, &self.config, request_handler, &now);
            Self::update_holidays(main_window, request_handler, &now);
        }

        self.last_update = Some(now_time);

        main_window.window().show().unwrap();
        platform::update_timers_and_animations();

        let line_buffer = MonochromeLineBuffer {
            framebuffer,
            rgb_line: [Rgb565Pixel::default(); Self::WIDTH],
        };
        let mut update_bounding_box = None;
        self.software_window.draw_if_needed(|renderer| {
            let region = renderer.render_by_line(line_buffer);
            update_bounding_box = Some(region);
        });
        update_bounding_box
    }

    fn update_bus(
        window: &mut InfoDisplay,
        config: &InfoConfig,
        request_handler: &impl RequestHandler,
        now: &NaiveDateTime,
    ) {
        let bus_response = request_handler
            .handle_request(&requests::lpp::generate_request(
                config.bus_station_code,
                config.bus_route_group_number,
            ))
            .unwrap();

        let bus_response: requests::lpp::Response = serde_json::from_str(&bus_response).unwrap();

        let (bus_text, bus_arrivals) = requests::lpp::response_to_display_data(
            &bus_response,
            config.bus_route_group_number,
            &config.route_name,
            now.hour() as i32,
            now.minute() as i32,
        )
        .unwrap();
        window.set_bus_text(bus_text);
        window.set_bus_arrivals(ModelRc::new(bus_arrivals));
    }

    fn update_bus_next_arrival(window: &mut InfoDisplay, now: &NaiveDateTime) {
        let bus_arrivals = window.get_bus_arrivals();
        let active_bus_arrival = if let Some(next_arrival) = bus_arrivals.iter().find_map(|arr| {
            if arr.hour == now.hour() as i32 {
                arr.minutes.iter().enumerate().find_map(|(i, min)| {
                    if min > now.minute() as i32 {
                        Some((arr.hour, i as i32))
                    } else {
                        None
                    }
                })
            } else if arr.hour > now.hour() as i32 && arr.minutes.iter().next().is_some() {
                Some((arr.hour, 0))
            } else {
                None
            }
        }) {
            ActiveBusArrival {
                hour: next_arrival.0,
                index: next_arrival.1,
            }
        } else {
            ActiveBusArrival { hour: 0, index: -1 }
        };

        window.set_active_bus_arrival(active_bus_arrival);
    }

    fn update_odp(
        window: &mut InfoDisplay,
        config: &InfoConfig,
        request_handler: &impl RequestHandler,
        now: &NaiveDateTime,
    ) {
        let odp_response = request_handler
            .handle_request(&requests::odp::generate_request(config.odp_uprn))
            .unwrap();

        let odp_items = requests::odp::response_to_display_data(&odp_response, now.date()).unwrap();

        window.set_odp_items(odp_items);
    }

    fn update_time(window: &mut InfoDisplay, now: &NaiveDateTime) {
        let day = display_day(now.weekday()).into();
        let date = now.format("%d. %m. %Y").to_string().into();

        let date_time = DateTime {
            date,
            day,
            hour: now.hour() as i32,
            minute: now.minute() as i32,
        };

        window.set_date_time(date_time);
    }

    fn update_holidays(
        window: &mut InfoDisplay,
        request_handler: &impl RequestHandler,
        now: &NaiveDateTime,
    ) {
        let holidays_response = request_handler
            .handle_request(&requests::holidays::generate_request(
                "SI",
                "SL",
                now.date(),
            ))
            .unwrap();

        let holidays_response: requests::holidays::Response =
            serde_json::from_str(&holidays_response).unwrap();

        let holidays = requests::holidays::response_to_display_data(&holidays_response).unwrap();
        window.set_holidays(holidays);
    }
}

fn rgb565_is_white(pixel: Rgb565Pixel) -> bool {
    let red = ((pixel.0 >> 11) & 0x1f) as u32 * 255 / 31;
    let green = ((pixel.0 >> 5) & 0x3f) as u32 * 255 / 63;
    let blue = (pixel.0 & 0x1f) as u32 * 255 / 31;

    299 * red + 587 * green + 114 * blue >= 128_000
}

fn display_day(day: Weekday) -> String {
    match day {
        Weekday::Mon => "ponedeljek",
        Weekday::Tue => "torek",
        Weekday::Wed => "sreda",
        Weekday::Thu => "četrtek",
        Weekday::Fri => "petek",
        Weekday::Sat => "sobota",
        Weekday::Sun => "nedelja",
    }
    .to_owned()
}
