use serde::{Deserialize, Deserializer, de};
use slint::{ModelRc, VecModel};

use crate::BusArrival;

#[derive(Deserialize)]
pub struct Response {
    success: bool,
    data: Data,
}

#[derive(Deserialize)]
pub struct Data {
    station: Station,
    route_groups: Vec<RouteGroup>,
}

#[derive(Deserialize)]
pub struct Station {
    ref_id: String,
    name: String,
}

#[derive(Deserialize)]
pub struct RouteGroup {
    #[serde(deserialize_with = "de_int32_from_str")]
    route_group_number: i32,
    routes: Vec<Route>,
}

#[derive(Deserialize)]
pub struct Route {
    timetable: Vec<Arrival>,
    name: String,
    group_name: String,
    route_number_suffix: String,
    is_garage: bool,
}

#[derive(Deserialize)]
pub struct Timetable {
    arrivals: Vec<Arrival>,
}

#[derive(Deserialize)]
pub struct Arrival {
    hour: i32,
    minutes: Vec<i32>,
    is_current: bool,
}

fn de_int32_from_str<'de, D>(deserializer: D) -> Result<i32, D::Error>
where
    D: Deserializer<'de>,
{
    let s = String::deserialize(deserializer)?;
    (&s).parse::<i32>().map_err(de::Error::custom)
}

pub fn generate_request(station_code: &str, route_group_number: i32) -> String {
    format!(
        "https://data.lpp.si/api/station/timetable?station-code={}&previous-hours=1&next-hours=11&route-group-number={}",
        station_code, route_group_number
    )
}

pub fn response_to_display_data(
    response: &Response,
    route_group_number: i32,
    route_number_suffix: &str,
    current_hour: i32,
    current_minute: i32,
) -> Option<(slint::SharedString, ModelRc<BusArrival>)> {
    let timetable = response
        .data
        .route_groups
        .iter()
        .find(|rg| rg.route_group_number == route_group_number)?
        .routes
        .iter()
        .find(|r| r.route_number_suffix == route_number_suffix && !r.is_garage)?;
    let arrivals = timetable
        .timetable
        .iter()
        .skip_while(|a| a.hour < current_hour);
    let ret = ModelRc::new(
        arrivals
            .take(8)
            .map(|a| BusArrival {
                active: a
                    .minutes
                    .iter()
                    .position(|m| a.hour == current_hour && *m >= current_minute)
                    .map(|pos| pos as i32)
                    .unwrap_or(-1),
                hour: if a.hour == 24 {
                    "00".into()
                } else {
                    format!("{:02}", a.hour).into()
                },
                minutes: ModelRc::new(
                    a.minutes
                        .iter()
                        .map(|m| format!("{:02}", m).into())
                        .collect::<VecModel<_>>(),
                ),
            })
            .collect::<VecModel<_>>(),
    );
    Some((response.data.station.name.clone().into(), ret))
}
