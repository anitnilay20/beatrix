use crate::impl_comparison_for_column;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, Utc};

impl_comparison_for_column!(
    NaiveDate,
    NaiveTime,
    NaiveDateTime,
    DateTime<Utc>,
    DateTime<Local>
);
