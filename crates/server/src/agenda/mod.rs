//! The agenda area: one calendar and one Organise read over boards, events and scheduled
//! matches, plus starting a match from a board game or a scheduled match. It depends on
//! `boards`, `competitions` and `scheduled`; they never import it.

pub mod calendar;
pub mod calendar_api;
pub mod organised;
pub mod organised_api;
pub mod starting;
