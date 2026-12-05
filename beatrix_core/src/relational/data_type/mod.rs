#[cfg(feature = "chrono")]
mod chrono;

pub(crate) mod bind;
mod macros;

use crate::impl_sql_for_character;
impl_sql_for_character!(char);
