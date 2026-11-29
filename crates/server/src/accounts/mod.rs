//! The accounts area: accounts, sign-in and invites ([`api`]), their store code ([`store`]),
//! auth extractors, cookies and CSRF ([`auth`]), watch device sign-in ([`device`]) and match
//! visibility ([`privacy`]).

pub mod api;
pub mod auth;
pub mod device;
pub mod privacy;
pub mod store;

// Keeps the old `accounts::…` paths for tests, main.rs and the many `accounts::secret_headers`
// doc links.
pub use api::{MAX_DISPLAY_NAME_CHARS, MAX_EMAIL_CHARS, MIN_EMAIL_CHARS, Me, init_setup_code};
pub(crate) use api::{fragment_url, secret_headers};
