//! What photowalker's command and its app share: finding walks, on Strava or
//! in files, and reading and writing photos. Neither says anything to the user
//! from here; each has its own way to.

pub mod cache;
pub mod connect;
pub mod credentials;
pub mod files;
pub mod strava;
pub mod walks;
