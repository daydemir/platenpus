use serde::{Deserialize, Serialize};

use crate::ContractError;

macro_rules! bounded_f64_newtype {
    ($name:ident, $valid:expr, $error:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
        #[serde(try_from = "f64", into = "f64")]
        pub struct $name(f64);

        impl $name {
            pub fn new(value: f64) -> Result<Self, ContractError> {
                let valid: fn(f64) -> bool = $valid;
                if valid(value) {
                    Ok(Self(value))
                } else {
                    Err(ContractError::$error)
                }
            }

            pub const fn get(self) -> f64 {
                self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(formatter)
            }
        }

        impl TryFrom<f64> for $name {
            type Error = ContractError;

            fn try_from(value: f64) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl std::str::FromStr for $name {
            type Err = ContractError;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                text.parse::<f64>()
                    .map_err(|_| ContractError::$error)
                    .and_then(Self::new)
            }
        }

        impl From<$name> for f64 {
            fn from(value: $name) -> Self {
                value.get()
            }
        }
    };
}

bounded_f64_newtype!(
    UnitInterval,
    |value| value.is_finite() && (0.0..=1.0).contains(&value),
    InvalidUnitInterval
);

bounded_f64_newtype!(
    Latitude,
    |value| value.is_finite() && (-90.0..=90.0).contains(&value),
    InvalidLatitude
);

bounded_f64_newtype!(
    Longitude,
    |value| value.is_finite() && (-180.0..=180.0).contains(&value),
    InvalidLongitude
);

bounded_f64_newtype!(
    PositiveFinite,
    |value| value.is_finite() && value > 0.0,
    InvalidPositiveFinite
);

bounded_f64_newtype!(Finite, |value| value.is_finite(), InvalidFinite);

bounded_f64_newtype!(
    NonNegativeFinite,
    |value| value.is_finite() && value >= 0.0,
    InvalidNonNegativeFinite
);

bounded_f64_newtype!(
    OpenUnitInterval,
    |value| value.is_finite() && value > 0.0 && value <= 1.0,
    InvalidOpenUnitInterval
);

bounded_f64_newtype!(
    Correlation,
    |value| value.is_finite() && (-1.0..=1.0).contains(&value),
    InvalidCorrelation
);

impl UnitInterval {
    pub const SPLIT_MIN_FILL_RATIO: Self = Self(0.78);
}

impl NonNegativeFinite {
    pub const SPLIT_FOREGROUND_THRESHOLD: Self = Self(8.0);
    pub const SPLIT_BORDER_CONTRAST: Self = Self(12.0);
    pub const PAIR_MAX_MATCH_COST: Self = Self(0.3);
    pub const PAIR_AMBIGUITY_MARGIN: Self = Self(0.03);
    pub const PAIR_BLANK_STD_THRESHOLD: Self = Self(4.0);
    pub const PAIR_BLANK_EDGE_THRESHOLD: Self = Self(3.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_interval_accepts_only_finite_values_inside_the_closed_unit_range() {
        for valid in [0.0, 0.5, 1.0] {
            assert_eq!(UnitInterval::new(valid).map(UnitInterval::get), Ok(valid));
        }
        for invalid in [-0.0001, 1.0001, f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
            assert_eq!(
                UnitInterval::new(invalid),
                Err(ContractError::InvalidUnitInterval),
                "{invalid}"
            );
        }
    }

    #[test]
    fn latitude_and_longitude_keep_their_geographic_domains() {
        assert_eq!(Latitude::new(-90.0).map(Latitude::get), Ok(-90.0));
        assert_eq!(Latitude::new(90.0).map(Latitude::get), Ok(90.0));
        assert_eq!(Latitude::new(90.0001), Err(ContractError::InvalidLatitude));
        assert_eq!(Longitude::new(-180.0).map(Longitude::get), Ok(-180.0));
        assert_eq!(Longitude::new(180.0).map(Longitude::get), Ok(180.0));
        assert_eq!(
            Longitude::new(180.0001),
            Err(ContractError::InvalidLongitude)
        );
        for invalid in [f64::INFINITY, f64::NAN] {
            assert_eq!(Latitude::new(invalid), Err(ContractError::InvalidLatitude));
            assert_eq!(
                Longitude::new(invalid),
                Err(ContractError::InvalidLongitude)
            );
        }
    }

    #[test]
    fn positive_finite_rejects_zero_negatives_and_non_finites() {
        assert_eq!(PositiveFinite::new(0.5).map(PositiveFinite::get), Ok(0.5));
        for invalid in [0.0, -0.5, f64::INFINITY, f64::NAN] {
            assert_eq!(
                PositiveFinite::new(invalid),
                Err(ContractError::InvalidPositiveFinite),
                "{invalid}"
            );
        }
    }

    #[test]
    fn finite_domains_reject_every_non_finite_or_out_of_range_value() {
        assert_eq!(Finite::new(-1e9).map(Finite::get), Ok(-1e9));
        assert_eq!(
            NonNegativeFinite::new(0.0).map(NonNegativeFinite::get),
            Ok(0.0)
        );
        assert_eq!(
            OpenUnitInterval::new(1e-4).map(OpenUnitInterval::get),
            Ok(1e-4)
        );
        assert_eq!(Correlation::new(-1.0).map(Correlation::get), Ok(-1.0));
        for invalid in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
            assert_eq!(Finite::new(invalid), Err(ContractError::InvalidFinite));
            assert_eq!(
                NonNegativeFinite::new(invalid),
                Err(ContractError::InvalidNonNegativeFinite)
            );
            assert_eq!(
                OpenUnitInterval::new(invalid),
                Err(ContractError::InvalidOpenUnitInterval)
            );
            assert_eq!(
                Correlation::new(invalid),
                Err(ContractError::InvalidCorrelation)
            );
        }
        assert_eq!(
            NonNegativeFinite::new(-0.1),
            Err(ContractError::InvalidNonNegativeFinite)
        );
        for invalid in [0.0, -1e-6, 1.0000001] {
            assert_eq!(
                OpenUnitInterval::new(invalid),
                Err(ContractError::InvalidOpenUnitInterval),
                "{invalid}"
            );
        }
        for invalid in [-1.0000001, 1.0000001] {
            assert_eq!(
                Correlation::new(invalid),
                Err(ContractError::InvalidCorrelation),
                "{invalid}"
            );
        }
    }

    #[test]
    fn range_newtypes_round_trip_plain_json_numbers() {
        let interval = UnitInterval::new(0.25).expect("interval");
        assert_eq!(
            serde_json::to_string(&interval).ok(),
            Some("0.25".to_owned())
        );
        assert_eq!(
            serde_json::from_str::<UnitInterval>("0.25").ok(),
            Some(interval)
        );
        assert!(serde_json::from_str::<UnitInterval>("1.5").is_err());
        assert!(serde_json::from_str::<Latitude>("91.0").is_err());
        assert!(serde_json::from_str::<Longitude>("-181.0").is_err());
        assert!(serde_json::from_str::<PositiveFinite>("0").is_err());
    }
}
