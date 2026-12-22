//! The input and result of logging a shot from a frame counter reading.

/// What a caller knows when logging a shot from a frame counter.
///
/// Only `roll_id` is required. An omitted lens takes the roll's default lens, an
/// omitted date takes today's date, and an omitted reading takes the next
/// expected frame.
#[derive(Debug, Default)]
pub struct LogShot {
    pub roll_id: i32,
    /// The number the counter shows after the shot. The shot's frame is one less.
    pub counter_reading: Option<i32>,
    /// Allows a frame that skips ahead of the next expected one.
    pub confirm_gap: bool,
    pub lens_id: Option<i32>,
    pub aperture: Option<String>,
    pub shutter_speed: Option<String>,
    pub date: Option<String>,
    pub time: Option<String>,
    pub location: Option<String>,
    pub notes: Option<String>,
}

/// The shot that logging created.
#[derive(Debug)]
pub struct LoggedShot {
    pub shot_id: i32,
    pub frame_number: String,
    /// The date the shot was stored with, `YYYY-MM-DD`.
    pub date: String,
    /// The lens the shot was linked to, if any.
    pub lens_id: Option<i32>,
}
