use chrono::{Datelike, NaiveDateTime, Timelike, Weekday};
use core::alloc;
use slint::{ComponentHandle as _, PhysicalSize, SharedString};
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
use std::rc::Rc;

use crate::{BusArrival, DateTime, Holiday, InfoDisplay, OdpItem, requests};

#[derive(Debug, Default)]
pub struct UpdateBoundingBox {
    pub origin: (usize, usize),
    pub size: (usize, usize),
}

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
        now.datetime.minute() != self.datetime.minute()
    }
    fn should_update_odp(&self, now: &Self) -> bool {
        now.datetime.day() != self.datetime.day()
    }
    fn should_update_holidays(&self, now: &Self) -> bool {
        now.datetime.day() != self.datetime.day()
    }
}

pub struct InfoConfig {
    pub bus_station_code: i32,
    pub bus_route_group_number: i32,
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
}

struct MonochromeLineBuffer<'a> {
    framebuffer: &'a mut [bool; InfoScreen::WIDTH * InfoScreen::HEIGHT],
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

        let line_start = line * InfoScreen::WIDTH;
        for x in range {
            self.framebuffer[line_start + x] = rgb565_is_white(self.rgb_line[x]);
        }
    }
}

impl Platform for InfoScreenPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.software_window.clone())
    }
}

impl InfoScreen {
    pub const WIDTH: usize = 792;
    pub const HEIGHT: usize = 272;
    pub fn new(config: InfoConfig, last_update: Option<UpdateTime>) -> Result<Self, PlatformError> {
        let software_window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        software_window.set_size(PhysicalSize::new(Self::WIDTH as u32, Self::HEIGHT as u32));

        platform::set_platform(Box::new(InfoScreenPlatform {
            software_window: software_window.clone(),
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

    pub fn update(
        &mut self,
        framebuffer: &mut [bool; Self::WIDTH * Self::HEIGHT],
        request_handler: &impl RequestHandler,
        now: chrono::DateTime<chrono::Local>,
    ) -> Option<UpdateBoundingBox> {
        let main_window = &mut self.main_window;

        Self::update_time(main_window, &now);

        let now_time: UpdateTime = now.naive_local().into();

        if let Some(update_time) = self.last_update {
            if update_time.should_update_bus(&now_time) {
                Self::update_bus(main_window, &self.config, request_handler, &now);
            }
            if update_time.should_update_holidays(&now_time) {
                Self::update_holidays(main_window, request_handler, &now);
            }
            if update_time.should_update_odp(&now_time) {
                Self::update_odp(main_window, &self.config, request_handler, &now);
            }
        } else {
            Self::update_bus(main_window, &self.config, request_handler, &now);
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
            update_bounding_box = Some(UpdateBoundingBox {
                origin: (
                    region.bounding_box_origin().x as usize,
                    region.bounding_box_origin().y as usize,
                ),
                size: (
                    region.bounding_box_size().width as usize,
                    region.bounding_box_size().height as usize,
                ),
            });
        });
        update_bounding_box
    }

    fn update_bus(
        window: &mut InfoDisplay,
        config: &InfoConfig,
        request_handler: &impl RequestHandler,
        now: &chrono::DateTime<chrono::Local>,
    ) {
        let bus_response = request_handler
            .handle_request(&requests::lpp::generate_request(
                config.bus_station_code,
                config.bus_route_group_number,
            ))
            .unwrap();

        let bus_response: requests::lpp::Response = serde_json::from_str(&bus_response)
            .inspect_err(|e| {
                dbg!(e);
            })
            .unwrap();

        let (bus_text, bus_arrivals) = requests::lpp::response_to_display_data(
            &bus_response,
            6,
            "",
            now.hour() as i32,
            now.minute() as i32,
        )
        .unwrap();
        window.set_bus_text(bus_text);
        window.set_bus_arrivals(ModelRc::new(bus_arrivals));
    }

    fn update_odp(
        window: &mut InfoDisplay,
        config: &InfoConfig,
        request_handler: &impl RequestHandler,
        now: &chrono::DateTime<chrono::Local>,
    ) {
        let odp_response = request_handler
            .handle_request(&requests::odp::generate_request(config.odp_uprn))
            .unwrap();

        let odp_items =
            requests::odp::response_to_display_data(&odp_response, now.date_naive()).unwrap();

        window.set_odp_items(odp_items);
    }

    fn update_time(window: &mut InfoDisplay, now: &chrono::DateTime<chrono::Local>) {
        let day = display_day(now.weekday()).into();
        let date = now.format("%d. %m. %Y").to_string().into();
        let time = now.format("%H:%M").to_string().into();

        let date_time = DateTime { date, day, time };

        window.set_date_time(date_time);
    }

    fn update_holidays(
        window: &mut InfoDisplay,
        request_handler: &impl RequestHandler,
        now: &chrono::DateTime<chrono::Local>,
    ) {
        let holidays_response = request_handler
            .handle_request(&requests::holidays::generate_request(
                "SI",
                "SL",
                now.date_naive(),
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
