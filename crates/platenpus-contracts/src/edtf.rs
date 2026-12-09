use serde::{Deserialize, Serialize};

use crate::ContractError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Season {
    Spring,
    Summer,
    Autumn,
    Winter,
}

impl Season {
    pub const fn code(self) -> u8 {
        match self {
            Self::Spring => 21,
            Self::Summer => 22,
            Self::Autumn => 23,
            Self::Winter => 24,
        }
    }
}

impl TryFrom<u8> for Season {
    type Error = ContractError;

    fn try_from(code: u8) -> Result<Self, Self::Error> {
        match code {
            21 => Ok(Self::Spring),
            22 => Ok(Self::Summer),
            23 => Ok(Self::Autumn),
            24 => Ok(Self::Winter),
            other => Err(ContractError::InvalidEdtf(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum EdtfPrecision {
    #[serde(rename = "day")]
    Day,
    #[serde(rename = "month")]
    Month,
    #[serde(rename = "year")]
    Year,
    #[serde(rename = "season")]
    Season,
    #[serde(rename = "decade")]
    Decade,
    #[serde(rename = "circa_year")]
    CircaYear,
    #[serde(rename = "circa_month")]
    CircaMonth,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct EdtfDate {
    literal: String,
    precision: EdtfPrecision,
    year: u16,
    season: Option<Season>,
}

const MONTH_DAYS: [u8; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

fn invalid(value: &str) -> ContractError {
    ContractError::InvalidEdtf(value.to_owned())
}

fn fixed_digits(text: &str, width: usize) -> Result<u16, ContractError> {
    if text.len() != width || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid(text));
    }
    text.parse::<u16>().map_err(|_| invalid(text))
}

fn month_no(text: &str) -> Result<u8, ContractError> {
    match fixed_digits(text, 2) {
        Ok(month) if (1..=12).contains(&month) => Ok(month as u8),
        _ => Err(invalid(text)),
    }
}

fn is_leap(year: u16) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn day_valid(year: u16, month: u8, day: u8) -> bool {
    let index = usize::from(month) - 1;
    let max = MONTH_DAYS.get(index).copied().map_or(0, |days| {
        if month == 2 && is_leap(year) {
            29
        } else {
            days
        }
    });
    day >= 1 && day <= max
}

impl EdtfDate {
    pub fn parse(text: impl AsRef<str>) -> Result<Self, ContractError> {
        let literal = text.as_ref().to_owned();
        let value = literal.as_str();
        let build = |precision, year, season| Self {
            literal: literal.clone(),
            precision,
            year,
            season,
        };
        if let Some(rest) = value.strip_suffix('X') {
            let decade = fixed_digits(rest, 3)?
                .checked_mul(10)
                .ok_or_else(|| invalid(value))?;
            return Ok(build(EdtfPrecision::Decade, decade, None));
        }
        if let Some(rest) = value.strip_suffix('~') {
            let Some((year, month)) = rest.split_once('-') else {
                return Ok(build(
                    EdtfPrecision::CircaYear,
                    fixed_digits(rest, 4)?,
                    None,
                ));
            };
            let year = fixed_digits(year, 4)?;
            month_no(month)?;
            return Ok(build(EdtfPrecision::CircaMonth, year, None));
        }
        let (year, rest) = match value.split_once('-') {
            Some((_, "")) => return Err(invalid(value)),
            Some((year, rest)) => (year, rest),
            None => (value, ""),
        };
        let year = fixed_digits(year, 4)?;
        match rest {
            "" => Ok(build(EdtfPrecision::Year, year, None)),
            season if season.len() == 2 && season.starts_with('2') => {
                let season = Season::try_from(fixed_digits(season, 2)? as u8)?;
                Ok(build(EdtfPrecision::Season, year, Some(season)))
            }
            month if month.len() == 2 => {
                month_no(month)?;
                Ok(build(EdtfPrecision::Month, year, None))
            }
            day => {
                let (month, day) = day.split_once('-').ok_or_else(|| invalid(value))?;
                let month = month_no(month)?;
                let day = fixed_digits(day, 2)? as u8;
                if !day_valid(year, month, day) {
                    return Err(invalid(value));
                }
                Ok(build(EdtfPrecision::Day, year, None))
            }
        }
    }

    pub fn as_str(&self) -> &str {
        &self.literal
    }

    pub const fn precision(&self) -> EdtfPrecision {
        self.precision
    }

    pub const fn year(&self) -> u16 {
        self.year
    }

    pub const fn season(&self) -> Option<Season> {
        self.season
    }
}

impl std::fmt::Display for EdtfDate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.literal)
    }
}

impl TryFrom<String> for EdtfDate {
    type Error = ContractError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl From<EdtfDate> for String {
    fn from(value: EdtfDate) -> Self {
        value.literal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepted() -> [(&'static str, EdtfPrecision); 8] {
        [
            ("1986-09-04", EdtfPrecision::Day),
            ("1986-09", EdtfPrecision::Month),
            ("1986", EdtfPrecision::Year),
            ("1986-22", EdtfPrecision::Season),
            ("1986~", EdtfPrecision::CircaYear),
            ("1986-09~", EdtfPrecision::CircaMonth),
            ("198X", EdtfPrecision::Decade),
            ("2024-02-29", EdtfPrecision::Day),
        ]
    }

    #[test]
    fn parses_every_supported_form() {
        for (text, precision) in accepted() {
            assert_eq!(
                EdtfDate::parse(text).map(|d| d.precision()),
                Ok(precision),
                "{text}"
            );
        }
    }

    #[test]
    fn keeps_calendar_shape() {
        assert_eq!(
            EdtfDate::parse("1986-22").map(|d| d.season()),
            Ok(Some(Season::Summer))
        );
        assert_eq!(EdtfDate::parse("1986-22").map(|d| d.year()), Ok(1986));
        assert_eq!(EdtfDate::parse("198X").map(|d| d.year()), Ok(1980));
        assert_eq!(
            EdtfDate::parse("1986~").map(|d| d.as_str().to_owned()),
            Ok("1986~".to_owned())
        );
    }

    #[test]
    fn rejects_bad_edtf() {
        for bad in [
            "1986-13",
            "1986-02-30",
            "2023-02-29",
            "86",
            "1986-2",
            "1986-09-4",
            "1986-25",
            "1986-",
            "1X",
            "1986-09-04T10:00:00Z",
            "",
            "abc",
        ] {
            assert!(EdtfDate::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn round_trips_through_json() {
        let json = serde_json::to_string(&EdtfDate::parse("1986-22").ok());
        assert_eq!(json.ok(), Some("\"1986-22\"".to_owned()));
        let parsed = serde_json::from_str::<EdtfDate>("\"1986-22\"");
        assert_eq!(parsed.map(|d| d.year()).ok(), Some(1986));
        assert!(serde_json::from_str::<EdtfDate>("\"1986-xx\"").is_err());
        assert!(serde_json::from_str::<EdtfDate>("\"1986-02-30\"").is_err());
    }
}
