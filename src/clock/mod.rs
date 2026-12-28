//! The Clock tab: alarms, the time and temperature in other cities, a
//! stopwatch and a timer. Alarms and cities are kept in `data\clock.json`.

pub mod alarms;
pub mod numbers;
pub mod panel;
pub mod ring;
pub mod stopwatch;
pub mod world;

use serde::{Deserialize, Serialize};

use crate::widgets::weather::Trouble;

/// What the tab's background threads tell it.
#[derive(Debug)]
pub enum News {
    /// An alarm's time has come.
    AlarmDue,
    /// The wait for this run of the timer is over.
    TimerEnded(u64),
    /// This ringing went on for as long as it may.
    RingOver(u64),
    /// The cities by the name `asked`, or why there are none.
    Found { asked: String, answer: Result<Vec<world::City>, Trouble> },
    /// How it is outside, for each city asked for.
    Weather(Option<Vec<(world::City, world::Outside)>>),
}

/// What `clock.json` holds.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub alarms: Vec<alarms::Alarm>,
    pub cities: Vec<world::City>,
}
