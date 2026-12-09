use crate::ContractError;

pub(crate) fn validate_transmittance(transmittance: f64) -> Result<(), ContractError> {
    if transmittance.is_finite() && (0.0..=1.0).contains(&transmittance) {
        Ok(())
    } else {
        Err(ContractError::InvalidTransmittance)
    }
}

pub(crate) fn validate_base_transmittance(base_transmittance: f64) -> Result<(), ContractError> {
    if base_transmittance.is_finite() && base_transmittance > 0.0 && base_transmittance <= 1.0 {
        Ok(())
    } else {
        Err(ContractError::InvalidBaseTransmittance)
    }
}

pub(crate) fn validate_epsilon(epsilon: f64) -> Result<(), ContractError> {
    if epsilon.is_finite() && epsilon > 0.0 && epsilon <= 1.0 {
        Ok(())
    } else {
        Err(ContractError::InvalidEpsilon)
    }
}

pub fn relative_optical_density(
    transmittance: f64,
    base_transmittance: f64,
    epsilon: f64,
) -> Result<f64, ContractError> {
    validate_transmittance(transmittance)?;
    validate_base_transmittance(base_transmittance)?;
    validate_epsilon(epsilon)?;
    let density = base_transmittance.log10() - transmittance.max(epsilon).log10();
    Ok(if density == 0.0 { 0.0 } else { density })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transmittance_outside_its_physical_domain_is_rejected() {
        for transmittance in [1.0000001, 2.0, f64::INFINITY, f64::NAN, -0.1] {
            assert_eq!(
                validate_transmittance(transmittance),
                Err(ContractError::InvalidTransmittance),
                "{transmittance}"
            );
        }
        for base in [0.0, 1.0000001, 2.0, f64::INFINITY, f64::NAN] {
            assert_eq!(
                validate_base_transmittance(base),
                Err(ContractError::InvalidBaseTransmittance),
                "{base}"
            );
        }
        assert_eq!(validate_transmittance(1.0), Ok(()));
        assert_eq!(validate_base_transmittance(1.0), Ok(()));
    }

    #[test]
    fn epsilon_outside_its_domain_is_rejected() {
        for epsilon in [0.0, -1e-6, 1.0000001, 2.0, f64::INFINITY, f64::NAN] {
            assert_eq!(
                validate_epsilon(epsilon),
                Err(ContractError::InvalidEpsilon),
                "{epsilon}"
            );
        }
        assert_eq!(validate_epsilon(1.0), Ok(()));
    }
}
