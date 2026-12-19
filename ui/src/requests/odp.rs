use alloc::{format, string::{String, ToString as _}, vec};
use chrono::Datelike;
use moji_odpadki_parser::calendar::{get_url, parse_html};
use slint::{ModelRc, VecModel};

use crate::OdpItem;

pub fn response_to_display_data(
    response: &str,
    today: chrono::NaiveDate,
) -> Option<ModelRc<OdpItem>> {
    let monthly = parse_html(response).ok()?;
    let mut mko = None;
    let mut emb = None;
    let mut bio = None;
    let mut pap = None;

    'months: for (month_i, calendar) in monthly.into_iter().enumerate() {
        let days = calendar.days.iter().enumerate();
        let days = if calendar.month as u32 + 1 == today.month() {
            days.skip(today.day() as usize - 1)
        } else {
            days.skip(0)
        };
        for (day_i, day) in days {
            let Some(day) = day else {
                continue;
            };
            let some_day = |str| Some((month_i, day_i, day.diaw.clone(), str));
            if day.bio && bio.is_none() {
                bio = some_day("BIO");
            }
            if day.emb && emb.is_none() {
                emb = some_day("EMB");
            }
            if day.mko && mko.is_none() {
                mko = some_day("MKO");
            }
            if day.pap && pap.is_none() {
                pap = some_day("PAP");
            }
            if mko.is_some() && emb.is_some() && bio.is_some() && pap.is_some() {
                break 'months;
            }
        }
    }
    match (mko, emb, bio, pap) {
        (Some(mko), Some(emb), Some(bio), Some(pap)) => {
            let mut ret = vec![mko, emb, bio, pap];
            ret.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
            let ret = ret
                .iter()
                .map(|i| OdpItem {
                    active: i.0 == 0 && i.1 as u32 + 1 == today.day(),
                    day: format!("{:.3} {:02}", i.2.to_string(), i.1 + 1).into(),
                    name: i.3.into(),
                })
                .collect::<VecModel<_>>();
            Some(ModelRc::new(ret))
        }
        _ => None,
    }
}

pub fn generate_request(uprn: u32) -> String {
    get_url(uprn)
}
