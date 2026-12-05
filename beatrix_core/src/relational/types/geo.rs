use std::convert::TryInto;

use serde::{Deserialize, Serialize};
use sqlx::postgres::{PgArgumentBuffer, PgTypeInfo, PgValueFormat, PgValueRef};
use sqlx::{Decode, Encode, Postgres, Type};

/// PostgreSQL `POINT` geometric type `(x, y)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct PgPoint {
    pub x: f64,
    pub y: f64,
}

impl PgPoint {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

impl Type<Postgres> for PgPoint {
    fn type_info() -> PgTypeInfo {
        PgTypeInfo::with_name("point")
    }
}

impl<'q> Encode<'q, Postgres> for PgPoint {
    fn encode_by_ref(
        &self,
        buf: &mut PgArgumentBuffer,
    ) -> Result<sqlx::encode::IsNull, sqlx::error::BoxDynError> {
        buf.extend_from_slice(&self.x.to_be_bytes());
        buf.extend_from_slice(&self.y.to_be_bytes());
        Ok(sqlx::encode::IsNull::No)
    }
}

impl<'r> Decode<'r, Postgres> for PgPoint {
    fn decode(value: PgValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        match value.format() {
            PgValueFormat::Binary => {
                let bytes = value.as_bytes()?;
                if bytes.len() != 16 {
                    return Err(format!("Expected 16 bytes for point, got {}", bytes.len()).into());
                }
                let x = f64::from_be_bytes(bytes[0..8].try_into()?);
                let y = f64::from_be_bytes(bytes[8..16].try_into()?);
                Ok(Self { x, y })
            }
            PgValueFormat::Text => {
                let s = value.as_str()?.trim();
                let inner = s
                    .strip_prefix('(')
                    .and_then(|s| s.strip_suffix(')'))
                    .ok_or_else(|| format!("Invalid point text: {}", s))?;
                let (xs, ys) = inner
                    .split_once(',')
                    .ok_or_else(|| format!("Invalid point coordinates: {}", s))?;
                Ok(Self {
                    x: xs.trim().parse()?,
                    y: ys.trim().parse()?,
                })
            }
        }
    }
}

/// PostgreSQL `BOX` geometric type `((x1, y1), (x2, y2))`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct PgBox {
    pub high: PgPoint,
    pub low: PgPoint,
}

impl PgBox {
    pub fn new(high: PgPoint, low: PgPoint) -> Self {
        Self { high, low }
    }
}

impl Type<Postgres> for PgBox {
    fn type_info() -> PgTypeInfo {
        PgTypeInfo::with_name("box")
    }
}

impl<'q> Encode<'q, Postgres> for PgBox {
    fn encode_by_ref(
        &self,
        buf: &mut PgArgumentBuffer,
    ) -> Result<sqlx::encode::IsNull, sqlx::error::BoxDynError> {
        buf.extend_from_slice(&self.high.x.to_be_bytes());
        buf.extend_from_slice(&self.high.y.to_be_bytes());
        buf.extend_from_slice(&self.low.x.to_be_bytes());
        buf.extend_from_slice(&self.low.y.to_be_bytes());
        Ok(sqlx::encode::IsNull::No)
    }
}

impl<'r> Decode<'r, Postgres> for PgBox {
    fn decode(value: PgValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        match value.format() {
            PgValueFormat::Binary => {
                let bytes = value.as_bytes()?;
                if bytes.len() != 32 {
                    return Err(format!("Expected 32 bytes for box, got {}", bytes.len()).into());
                }
                Ok(Self {
                    high: PgPoint::new(
                        f64::from_be_bytes(bytes[0..8].try_into()?),
                        f64::from_be_bytes(bytes[8..16].try_into()?),
                    ),
                    low: PgPoint::new(
                        f64::from_be_bytes(bytes[16..24].try_into()?),
                        f64::from_be_bytes(bytes[24..32].try_into()?),
                    ),
                })
            }
            PgValueFormat::Text => parse_box_text(value.as_str()?),
        }
    }
}

fn parse_point_str(s: &str) -> Result<PgPoint, sqlx::error::BoxDynError> {
    let inner = s
        .trim()
        .strip_prefix('(')
        .and_then(|v| v.strip_suffix(')'))
        .ok_or_else(|| format!("Invalid point text: {}", s))?;
    let (xs, ys) = inner
        .split_once(',')
        .ok_or_else(|| format!("Invalid point coordinates: {}", s))?;
    Ok(PgPoint::new(xs.trim().parse()?, ys.trim().parse()?))
}

fn parse_box_text(s: &str) -> Result<PgBox, sqlx::error::BoxDynError> {
    let trimmed = s.trim();
    let inner = trimmed
        .strip_prefix("((")
        .and_then(|v| v.strip_suffix("))"))
        .map(|v| format!("({})", v))
        .unwrap_or_else(|| trimmed.to_string());
    let (p1, p2) = inner
        .split_once("),(")
        .ok_or_else(|| format!("Invalid box text: {}", s))?;
    let high = parse_point_str(&format!("{})", p1))?;
    let low = parse_point_str(&format!("({}", p2))?;
    Ok(PgBox::new(high, low))
}

fn parse_circle_text(s: &str) -> Result<PgCircle, sqlx::error::BoxDynError> {
    let inner = s
        .trim()
        .strip_prefix('<')
        .and_then(|v| v.strip_suffix('>'))
        .ok_or_else(|| format!("Invalid circle text: {}", s))?;
    let (pt_str, r_str) = inner
        .rsplit_once(',')
        .ok_or_else(|| format!("Invalid circle text: {}", s))?;
    Ok(PgCircle::new(
        parse_point_str(pt_str)?,
        r_str.trim().parse()?,
    ))
}

/// PostgreSQL `CIRCLE` geometric type `<(x, y), radius>`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct PgCircle {
    pub center: PgPoint,
    pub radius: f64,
}

impl PgCircle {
    pub fn new(center: PgPoint, radius: f64) -> Self {
        Self { center, radius }
    }
}

impl Type<Postgres> for PgCircle {
    fn type_info() -> PgTypeInfo {
        PgTypeInfo::with_name("circle")
    }
}

impl<'q> Encode<'q, Postgres> for PgCircle {
    fn encode_by_ref(
        &self,
        buf: &mut PgArgumentBuffer,
    ) -> Result<sqlx::encode::IsNull, sqlx::error::BoxDynError> {
        buf.extend_from_slice(&self.center.x.to_be_bytes());
        buf.extend_from_slice(&self.center.y.to_be_bytes());
        buf.extend_from_slice(&self.radius.to_be_bytes());
        Ok(sqlx::encode::IsNull::No)
    }
}

impl<'r> Decode<'r, Postgres> for PgCircle {
    fn decode(value: PgValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        match value.format() {
            PgValueFormat::Binary => {
                let bytes = value.as_bytes()?;
                if bytes.len() != 24 {
                    return Err(format!("Expected 24 bytes for circle, got {}", bytes.len()).into());
                }
                Ok(Self {
                    center: PgPoint::new(
                        f64::from_be_bytes(bytes[0..8].try_into()?),
                        f64::from_be_bytes(bytes[8..16].try_into()?),
                    ),
                    radius: f64::from_be_bytes(bytes[16..24].try_into()?),
                })
            }
            PgValueFormat::Text => parse_circle_text(value.as_str()?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_geo_text_parsing() {
        let b = parse_box_text("(10.5,20.5),(1,2)").unwrap();
        assert_eq!(
            b,
            PgBox::new(PgPoint::new(10.5, 20.5), PgPoint::new(1.0, 2.0))
        );

        let c = parse_circle_text("<(3.5,4.5),10>").unwrap();
        assert_eq!(c, PgCircle::new(PgPoint::new(3.5, 4.5), 10.0));
    }
}
