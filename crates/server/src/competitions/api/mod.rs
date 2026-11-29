//! The competitions HTTP layer: the coordinator's event routes, the court phone and spectator
//! routes, the tournament and non-stop clock routes, and sign-ups.

use axum::Router;

use crate::AppState;

pub mod court;
pub mod events;
pub mod non_stop;
pub mod signups;
pub mod tournament;

pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(events::routes())
        .merge(court::routes())
        .merge(tournament::routes())
        .merge(non_stop::routes())
        .merge(signups::routes())
}
