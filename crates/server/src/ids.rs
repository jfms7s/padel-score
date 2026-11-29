//! Id shapes shared across modules. A board participant id is a user id or a guest id.

/// Guest ids start with this; user ids are bare UUIDs, so the two never clash.
pub const GUEST_ID_PREFIX: &str = "guest_";

/// Whether a board participant id belongs to a guest.
pub fn is_guest_id(id: &str) -> bool {
    id.starts_with(GUEST_ID_PREFIX)
}
