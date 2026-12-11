use serde::{Deserialize, Serialize};

use crate::ContractError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdtfPrecision {
    Day,
    Month,
    Season,
    Year,
    Decade,
    Interval,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdtfQualifier {
    None,
    Uncertain,
    Approximate,
    UncertainApproximate,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct EdtfDate {
    literal: String,
    precision: EdtfPrecision,
    qualifier: EdtfQualifier,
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

fn season_code(text: &str) -> Result<(), ContractError> {
    match fixed_digits(text, 2) {
        Ok(21..=24) => Ok(()),
        _ => Err(invalid(text)),
    }
}

fn month_no(text: &str) -> Result<u8, ContractError> {
    match fixed_digits(text, 2) {
        Ok(month) if (1..=12).contains(&month) => Ok(month as u8),
        _ => Err(invalid(text)),
    }
}

fn is_leap(year: u16) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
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

fn split_qualifier(value: &str) -> (&str, EdtfQualifier) {
    let qualifier = match value.as_bytes().last() {
        Some(b'?') => EdtfQualifier::Uncertain,
        Some(b'~') => EdtfQualifier::Approximate,
        Some(b'%') => EdtfQualifier::UncertainApproximate,
        _ => return (value, EdtfQualifier::None),
    };
    (&value[..value.len() - 1], qualifier)
}

fn date_precision(value: &str) -> Result<EdtfPrecision, ContractError> {
    let (date, _) = split_qualifier(value);
    if let Some(decade) = date.strip_suffix('X') {
        fixed_digits(decade, 3)?;
        return Ok(EdtfPrecision::Decade);
    }
    let (year, rest) = match date.split_once('-') {
        Some((_, "")) => return Err(invalid(value)),
        Some(parts) => parts,
        None => (date, ""),
    };
    let year = fixed_digits(year, 4)?;
    match rest {
        "" => Ok(EdtfPrecision::Year),
        season if season.len() == 2 && season.starts_with('2') => {
            season_code(season)?;
            Ok(EdtfPrecision::Season)
        }
        month if month.len() == 2 => {
            month_no(month)?;
            Ok(EdtfPrecision::Month)
        }
        day => {
            let (month, day) = day.split_once('-').ok_or_else(|| invalid(value))?;
            let month = month_no(month)?;
            let day = fixed_digits(day, 2)? as u8;
            if !day_valid(year, month, day) {
                return Err(invalid(value));
            }
            Ok(EdtfPrecision::Day)
        }
    }
}

fn endpoint(value: &str, latest: bool) -> Result<Option<(u16, u8, u8)>, ContractError> {
    if value == ".." || value.is_empty() {
        return Ok(None);
    }
    let (date, _) = split_qualifier(value);
    let precision = date_precision(value)?;
    let year = if let Some(decade) = date.strip_suffix('X') {
        fixed_digits(decade, 3)? * 10 + if latest { 9 } else { 0 }
    } else {
        fixed_digits(date.get(..4).ok_or_else(|| invalid(value))?, 4)?
    };
    let month = match precision {
        EdtfPrecision::Month | EdtfPrecision::Day => {
            month_no(date.get(5..7).ok_or_else(|| invalid(value))?)?
        }
        _ => {
            if latest {
                12
            } else {
                1
            }
        }
    };
    let day = match precision {
        EdtfPrecision::Day => fixed_digits(date.get(8..).ok_or_else(|| invalid(value))?, 2)? as u8,
        _ => {
            if latest {
                31
            } else {
                1
            }
        }
    };
    Ok(Some((year, month, day)))
}

impl EdtfDate {
    pub fn parse(text: impl AsRef<str>) -> Result<Self, ContractError> {
        let value = text.as_ref();
        let precision = if let Some((start, end)) = value.split_once('/') {
            match (endpoint(start, false)?, endpoint(end, true)?) {
                (None, None) => return Err(invalid(value)),
                (Some(start), Some(end)) if start > end => return Err(invalid(value)),
                _ => EdtfPrecision::Interval,
            }
        } else {
            date_precision(value)?
        };
        Ok(Self {
            literal: value.to_owned(),
            precision,
            qualifier: split_qualifier(value).1,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.literal
    }

    pub const fn precision(&self) -> EdtfPrecision {
        self.precision
    }

    pub const fn qualifier(&self) -> EdtfQualifier {
        self.qualifier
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

    #[test]
    fn parses_every_supported_form() {
        use EdtfPrecision as Precision;
        use EdtfQualifier as Qualifier;

        for (text, precision, qualifier) in [
            ("1986-09-04", Precision::Day, Qualifier::None),
            ("1986-09-04~", Precision::Day, Qualifier::Approximate),
            ("1986-09", Precision::Month, Qualifier::None),
            ("1986-07?", Precision::Month, Qualifier::Uncertain),
            ("1986-09~", Precision::Month, Qualifier::Approximate),
            ("1986", Precision::Year, Qualifier::None),
            ("1984~", Precision::Year, Qualifier::Approximate),
            ("1986-22", Precision::Season, Qualifier::None),
            (
                "1986-22%",
                Precision::Season,
                Qualifier::UncertainApproximate,
            ),
            ("198X", Precision::Decade, Qualifier::None),
            ("198X~", Precision::Decade, Qualifier::Approximate),
            ("2024-02-29", Precision::Day, Qualifier::None),
            ("1984~/1986", Precision::Interval, Qualifier::None),
            ("1984/1986?", Precision::Interval, Qualifier::Uncertain),
        ] {
            assert_eq!(
                EdtfDate::parse(text).map(|d| (d.precision(), d.qualifier())),
                Ok((precision, qualifier)),
                "{text}"
            );
        }
    }

    #[test]
    fn keeps_calendar_shape() {
        assert_eq!(
            EdtfDate::parse("1986-22").map(|d| d.precision()),
            Ok(EdtfPrecision::Season)
        );
        assert_eq!(
            EdtfDate::parse("198X").map(|d| d.as_str().to_owned()),
            Ok("198X".to_owned())
        );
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
        assert_eq!(
            parsed.map(|d| d.as_str().to_owned()).ok(),
            Some("1986-22".to_owned())
        );
        assert!(serde_json::from_str::<EdtfDate>("\"1986-xx\"").is_err());
        assert!(serde_json::from_str::<EdtfDate>("\"1986-02-30\"").is_err());
    }
}
