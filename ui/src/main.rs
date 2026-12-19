use chrono::{Datelike, Timelike, Weekday};
use slint::ModelRc;

use ui::*;

mod requests;

fn main() -> Result<(), slint::PlatformError> {
    let main_window = InfoDisplay::new()?;

    let now = chrono::Local::now();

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

    main_window.run()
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
