use crate::Holiday as SHoliday;
use alloc::{format, string::String, vec::Vec};
use chrono::Datelike;
use serde::Deserialize;
use slint::{ModelRc, ToSharedString, VecModel};

#[derive(Deserialize)]
pub struct Response(Vec<Holiday>);

#[derive(Deserialize)]
pub struct Holiday {
    startDate: chrono::NaiveDate,
    endDate: chrono::NaiveDate,
    r#type: HolidayType,
    name: Vec<HolidayName>,
    nationwide: bool,
}

#[derive(Deserialize)]
pub enum HolidayType {
    Public,
    Bank,
    Optional,
    School,
    BackToSchool,
    EndOfLessons,
}

#[derive(Deserialize)]
pub struct HolidayName {
    language: String,
    text: String,
}

pub fn generate_request(
    country_code: &str,
    language_code: &str,
    today: chrono::NaiveDate,
) -> String {
    const FORMAT: &str = "%Y-%m-%d";
    let from = today.format(FORMAT);
    let to = today.with_year(today.year() + 1).unwrap().format(FORMAT);
    format!(
        "https://openholidaysapi.org/PublicHolidays?countryIsoCode={country_code}&validFrom={}&validTo={}&languageIsoCode={language_code}",
        from, to
    )
}

pub fn response_to_display_data(response: &Response) -> Option<ModelRc<SHoliday>> {
    Some(ModelRc::new(
        response
            .0
            .iter()
            .take(6)
            .map(|h| SHoliday {
                date: h.startDate.format("%d. %m.").to_shared_string(),
                name: h.name.get(0).map_or("-", |h| &h.text).into(),
            })
            .collect::<VecModel<_>>(),
    ))
}
