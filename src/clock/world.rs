//! Other cities: their time (from the time zones in the program), and their
//! weather from Open-Meteo, as in the Widgets tab. A name typed to find a
//! city, and the places of those kept, are all that is sent.

use chrono::{DateTime, NaiveDateTime, Offset, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::News;
use crate::calendar::dates::{Day, distance};
use crate::events::{AppEvent, EventSender};
use crate::i18n::{tr, trf};
use crate::log;
use crate::net::{Net, url_encode};
use crate::widgets::sky::Sky;
use crate::widgets::weather::{Trouble, describe};

/// The most cities kept.
pub const MOST: usize = 20;
/// Cities to choose from for one name.
const CHOICES: usize = 5;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct City {
    pub name: String,
    /// "Ontario, Canada": to tell those of the same name apart.
    pub region: String,
    /// Its country's two letters.
    pub country: String,
    /// Its time zone ("America/Toronto").
    pub zone: String,
    pub at: (f64, f64),
}

/// The weather there now, in °C.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outside {
    pub temp: f32,
    pub sky: Sky,
    pub is_day: bool,
}

/// The time in `zone`, and how many minutes it is ahead of UTC.
pub fn time_in(zone: &str, now: DateTime<Utc>) -> Option<(NaiveDateTime, i32)> {
    let there = now.with_timezone(&zone.parse::<chrono_tz::Tz>().ok()?);
    Some((there.naive_local(), there.offset().fix().local_minus_utc() / 60))
}

/// How many minutes this PC's clock is ahead of UTC.
pub fn offset_here(now: DateTime<Utc>) -> i32 {
    chrono::Local.offset_from_utc_datetime(&now.naive_utc()).local_minus_utc() / 60
}

pub fn minute_of_day(t: NaiveDateTime) -> u16 {
    (t.hour() * 60 + t.minute()) as u16
}

/// "Tomorrow · 9:30 h ahead": the day there and how far its clock is from
/// this one's.
pub fn compared(there: i32, here: i32, now: DateTime<Utc>) -> String {
    let day = |offset: i32| Day::from_number((now.timestamp().div_euclid(60) + i64::from(offset)).div_euclid(24 * 60));
    let apart = there - here;
    let (h, m) = (apart.abs() / 60, apart.abs() % 60);
    let hours = if m == 0 { h.to_string() } else { format!("{h}:{m:02}") };
    let how = match apart {
        0 => tr("Same time as here").to_string(),
        a if a > 0 => trf("{} h ahead", &[&hours]),
        _ => trf("{} h behind", &[&hours]),
    };
    format!("{} · {how}", distance(day(there), day(here)))
}

/// The cities in the service's answer whose time is known here.
fn parse_cities(v: &Value) -> Vec<City> {
    let hits = v.get("results").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    hits.iter()
        .filter_map(|hit| {
            let text = |key| hit.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
            let region = [text("admin1"), text("country")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
            let zone = text("timezone");
            zone.parse::<chrono_tz::Tz>().ok()?;
            Some(City { name: hit.get("name")?.as_str()?.into(), region, country: text("country_code"), zone, at: (hit.get("latitude")?.as_f64()?, hit.get("longitude")?.as_f64()?) })
        })
        .take(CHOICES)
        .collect()
}

/// One place's answer is an object, several places' a list of them.
fn parse_outside(cities: Vec<City>, v: &Value) -> Vec<(City, Outside)> {
    let one = |v: &Value| {
        let now = v.get("current")?;
        Some(Outside {
            temp: now.get("temperature_2m")?.as_f64()? as f32,
            sky: describe(now.get("weather_code")?.as_i64()?).0,
            is_day: now.get("is_day").and_then(Value::as_i64) != Some(0),
        })
    };
    let answers = v.as_array().map_or(std::slice::from_ref(v), Vec::as_slice);
    cities.into_iter().zip(answers).filter_map(|(c, v)| Some((c, one(v)?))).collect()
}

fn weather_url(cities: &[City]) -> String {
    let all = |f: fn(&City) -> f64| cities.iter().map(|c| format!("{:.2}", f(c))).collect::<Vec<_>>().join(",");
    format!("https://api.open-meteo.com/v1/forecast?latitude={}&longitude={}&current=temperature_2m,weather_code,is_day", all(|c| c.at.0), all(|c| c.at.1))
}

/// Looks for cities in the background; `News::Found` brings them.
pub fn find(asked: String, tx: EventSender) {
    let lang = crate::i18n::current().code();
    let lang = lang.split('-').next().unwrap_or(lang);
    crate::net::spawn("cities", move || {
        let url = format!("https://geocoding-api.open-meteo.com/v1/search?name={}&count={CHOICES}&language={lang}&format=json", url_encode(&asked));
        let answer = match Net::new().and_then(|net| net.json(&url)) {
            Ok(Some(v)) => Some(parse_cities(&v)).filter(|c| !c.is_empty()).ok_or(Trouble::NoSuchPlace),
            Ok(None) => Err(Trouble::Offline),
            Err(e) => {
                log::debug(&format!("finding a city failed: {:#010x}", e.code().0));
                Err(Trouble::Offline)
            }
        };
        tx.send(AppEvent::Clock(News::Found { asked, answer }));
    });
}

/// Asks for the weather in all of them at once; `News::Weather` brings it.
pub fn look_outside(cities: Vec<City>, tx: EventSender) {
    crate::net::spawn("weather", move || {
        let got = Net::new().and_then(|net| net.json(&weather_url(&cities))).unwrap_or_else(|e| {
            log::debug(&format!("weather failed: {:#010x}", e.code().0));
            None
        });
        tx.send(AppEvent::Clock(News::Weather(got.map(|v| parse_outside(cities, &v)))));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn city(name: &str, zone: &str, at: (f64, f64)) -> City {
        City { name: name.into(), region: String::new(), country: String::new(), zone: zone.into(), at }
    }

    fn utc(month: u32, day: u32, hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, month, day, hour, 0, 0).unwrap()
    }

    #[test]
    fn cities_have_their_own_time_also_in_summer() {
        let of = |zone, now| time_in(zone, now).map(|(t, off)| (minute_of_day(t), off));
        assert_eq!(of("Asia/Tokyo", utc(12, 7, 20)), Some((5 * 60, 540)));
        assert_eq!(of("America/Toronto", utc(12, 7, 20)), Some((15 * 60, -300)));
        assert_eq!(of("America/Toronto", utc(7, 7, 20)), Some((16 * 60, -240)));
        assert_eq!(of("Nowhere/Town", utc(7, 7, 20)), None);
    }

    #[test]
    fn the_day_and_the_hours_apart_are_said() {
        let now = utc(12, 7, 20);
        assert_eq!(compared(540, -300, now), "Tomorrow · 14 h ahead");
        assert_eq!(compared(-300, 330, now), "Yesterday · 10:30 h behind");
        assert_eq!(compared(60, 60, now), "Today · Same time as here");
    }

    #[test]
    fn cities_of_the_same_name_can_be_told_apart() {
        let v = serde_json::json!({ "results": [
            { "name": "Paris", "latitude": 48.85, "longitude": 2.35, "country_code": "FR", "country": "France", "admin1": "Île-de-France", "timezone": "Europe/Paris" },
            { "name": "Paris", "latitude": 33.66, "longitude": -95.56, "country_code": "US", "country": "United States", "admin1": "Texas", "timezone": "America/Chicago" },
            { "name": "Lost", "latitude": 0.0, "longitude": 0.0 },
        ] });
        let found = parse_cities(&v);
        assert_eq!(found.iter().map(|c| c.region.as_str()).collect::<Vec<_>>(), ["Île-de-France, France", "Texas, United States"]);
        assert_eq!((found[1].zone.as_str(), found[1].country.as_str()), ("America/Chicago", "US"));
        assert!(parse_cities(&serde_json::json!({ "generationtime_ms": 0.1 })).is_empty());
    }

    #[test]
    fn the_weather_of_one_city_or_several_is_read() {
        let (a, b) = (city("A", "Europe/Paris", (48.85, 2.35)), city("B", "Asia/Tokyo", (35.69, 139.69)));
        assert!(weather_url(&[a.clone(), b.clone()]).contains("latitude=48.85,35.69&longitude=2.35,139.69&"));
        let one = serde_json::json!({ "current": { "temperature_2m": -3.5, "weather_code": 71, "is_day": 0 } });
        let out = Outside { temp: -3.5, sky: Sky::Snow, is_day: false };
        assert_eq!(parse_outside(vec![a.clone()], &one), [(a.clone(), out)]);
        let two = serde_json::json!([{ "error": true }, one]);
        assert_eq!(parse_outside(vec![a, b.clone()], &two), [(b, out)], "one without an answer is left out");
    }

    /// Network check, run by hand: `cargo test cities_and_their_weather -- --ignored`.
    #[test]
    #[ignore]
    fn cities_and_their_weather() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let net = Net::new().unwrap();
        let cities = parse_cities(&net.json("https://geocoding-api.open-meteo.com/v1/search?name=Paris&count=5&language=fr&format=json").unwrap().unwrap());
        assert!(cities.len() > 1 && cities[0].zone == "Europe/Paris");
        assert_eq!(parse_outside(cities.clone(), &net.json(&weather_url(&cities)).unwrap().unwrap()).len(), cities.len());
    }
}
