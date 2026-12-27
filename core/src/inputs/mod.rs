pub mod lab_dev;
pub mod log_shot;
pub mod rolls;
pub mod shots;

pub use lab_dev::{CreateLabDev, UpdateLabDev};
pub use log_shot::{LogShot, LoggedShot};
pub use rolls::{CreateRoll, LoadRoll, LoadedRoll, UpdateRoll};
pub use shots::{CreateShot, ShotCorrection, UpdateShot};
