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

        impl TryFrom<f64> for $name {
            type Error = ContractError;

            fn try_from(value: f64) -> Result<Self, Self::Error> {
                Self::new(value)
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
