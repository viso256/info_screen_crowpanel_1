use chrono::{Datelike, Timelike, Weekday};
use core::alloc;
use slint::platform::{
    self,
    software_renderer::{LineBufferProvider, RepaintBufferType, Rgb565Pixel},
};
use slint::{ComponentHandle as _, PhysicalSize};
use slint::{
    ModelRc, PlatformError,
    platform::{Platform, WindowAdapter, software_renderer::MinimalSoftwareWindow},
};
use std::rc::Rc;

use crate::{BusArrival, DateTime, Holiday, InfoDisplay, OdpItem, requests};

pub trait RequestHandler {
    fn handle_request(&self, url: &str) -> Option<String>;
}

#[derive(Debug, Default)]
pub struct InfoData {
    pub bus_text: String,
    pub bus_arrivals: Vec<BusArrival>,
    pub odp_items: Vec<OdpItem>,
    pub datetime: DateTime,
    pub holidays: Vec<Holiday>,
}

pub struct InfoScreen {
    software_window: Rc<MinimalSoftwareWindow>,
    main_window: InfoDisplay,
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
    pub fn new(data: Option<InfoData>) -> Result<Self, PlatformError> {
        let software_window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        software_window.set_size(PhysicalSize::new(Self::WIDTH as u32, Self::HEIGHT as u32));

        platform::set_platform(Box::new(InfoScreenPlatform {
            software_window: software_window.clone(),
        }))
        .map_err(|error| PlatformError::from(error.to_string()))?;

        let data = data.unwrap_or_default();

        let main_window = InfoDisplay::new()?;

        Ok(Self {
            software_window,
            main_window,
        })
    }

    pub fn update(
        &self,
        framebuffer: &mut [bool; Self::WIDTH * Self::HEIGHT],
        //request_handler: impl RequestHandler,
        now: chrono::DateTime<chrono::Local>,
    ) {
        let main_window = &self.main_window;
        let day = display_day(now.weekday()).into();
        let date = now.format("%d. %m. %Y").to_string().into();
        let time = now.format("%H:%M").to_string().into();

        let odp_items: [OdpItem; _] = [OdpItem {
            active: false,
            day: "pet 29".into(),
            name: "EMB".into(),
        }];

        let bus_response =
            reqwest::blocking::get(requests::lpp::generate_request("600011", 6)).unwrap();

        let bus_response: requests::lpp::Response = serde_json::from_reader(bus_response)
            .inspect_err(|e| {
                dbg!(e);
            })
            .unwrap();
        main_window.set_odp_items(odp_items.into());

        let (bus_text, bus_arrivals) = requests::lpp::response_to_display_data(
            &bus_response,
            6,
            "",
            now.hour() as i32,
            now.minute() as i32,
        )
        .unwrap();

        let holidays_response = reqwest::blocking::get(requests::holidays::generate_request(
            "SI",
            "SL",
            now.date_naive(),
        ))
        .unwrap();

        let holidays_response: requests::holidays::Response =
            serde_json::from_reader(holidays_response).unwrap();

        let holidays = requests::holidays::response_to_display_data(&holidays_response).unwrap();

        main_window.set_holidays(holidays);

        main_window.set_bus_text(bus_text);
        main_window.set_bus_arrivals(bus_arrivals.into());

        let odp_response = reqwest::blocking::get(requests::odp::generate_request(30517)).unwrap();

        let odp_response = odp_response.text().unwrap();

        let odp_items =
            requests::odp::response_to_display_data(&odp_response, now.date_naive()).unwrap();

        main_window.set_odp_items(odp_items);

        let date_time = DateTime { date, day, time };

        main_window.set_date_time(date_time);

        main_window.window().show().unwrap();
        platform::update_timers_and_animations();

        let line_buffer = MonochromeLineBuffer {
            framebuffer,
            rgb_line: [Rgb565Pixel::default(); Self::WIDTH],
        };
        self.software_window.draw_if_needed(|renderer| {
            renderer.render_by_line(line_buffer);
            println!("Rendered line buffer");
        });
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
