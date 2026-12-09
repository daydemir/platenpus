use crate::ContractError;

pub fn relative_optical_density(
    transmittance: f64,
    base_transmittance: f64,
    epsilon: f64,
) -> Result<f64, ContractError> {
    if !transmittance.is_finite() || transmittance < 0.0 {
        return Err(ContractError::InvalidTransmittance);
    }
    if !base_transmittance.is_finite() || base_transmittance <= 0.0 {
        return Err(ContractError::InvalidBaseTransmittance);
    }
    if !epsilon.is_finite() || epsilon <= 0.0 {
        return Err(ContractError::InvalidEpsilon);
    }
    let density = base_transmittance.log10() - transmittance.max(epsilon).log10();
    Ok(if density == 0.0 { 0.0 } else { density })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_tenth_of_base_is_positive_one() {
        let base = 0.87;
        let density = relative_optical_density(0.1 * base, base, 1e-6);
        assert_eq!(density.map(|d| (d - 1.0).abs() < 1e-9), Ok(true));
    }

    #[test]
    fn base_transmittance_is_zero_density() {
        let density = relative_optical_density(0.5, 0.5, 1e-6);
        assert_eq!(density.map(|d| d.abs() < 1e-12), Ok(true));
    }

    #[test]
    fn epsilon_clamps_dead_pixels() {
        let clamped = relative_optical_density(0.0, 1.0, 1e-4);
        let explicit = relative_optical_density(1e-4, 1.0, 1e-6);
        assert_eq!(clamped, explicit);
    }

    #[test]
    fn extreme_finite_inputs_never_overflow_the_ratio() {
        let density = relative_optical_density(1e-308, 1e308, 1e-308).expect("finite density");
        assert!(density.is_finite(), "{density}");
        let opposite = relative_optical_density(1e308, 1e-308, 1e-308).expect("finite density");
        assert!(opposite.is_finite(), "{opposite}");
    }

    #[test]
    fn rejects_invalid_inputs() {
        assert_eq!(
            relative_optical_density(0.5, 0.0, 1e-6),
            Err(ContractError::InvalidBaseTransmittance)
        );
        assert_eq!(
            relative_optical_density(-0.1, 0.5, 1e-6),
            Err(ContractError::InvalidTransmittance)
        );
        assert_eq!(
            relative_optical_density(f64::NAN, 0.5, 1e-6),
            Err(ContractError::InvalidTransmittance)
        );
        assert_eq!(
            relative_optical_density(0.5, 0.5, 0.0),
            Err(ContractError::InvalidEpsilon)
        );
        assert_eq!(
            relative_optical_density(0.5, f64::NAN, 1e-6),
            Err(ContractError::InvalidBaseTransmittance)
        );
    }
}
