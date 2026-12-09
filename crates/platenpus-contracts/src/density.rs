use crate::{OpenUnitInterval, UnitInterval};

pub fn relative_optical_density(
    transmittance: UnitInterval,
    base_transmittance: OpenUnitInterval,
    epsilon: OpenUnitInterval,
) -> f64 {
    let density = base_transmittance.get().log10() - transmittance.get().max(epsilon.get()).log10();
    if density == 0.0 { 0.0 } else { density }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn interval(value: f64) -> UnitInterval {
        UnitInterval::new(value).expect("interval")
    }

    fn open(value: f64) -> OpenUnitInterval {
        OpenUnitInterval::new(value).expect("open interval")
    }

    #[test]
    fn density_is_the_log_ratio_of_the_base_to_the_clamped_transmittance() {
        assert!(
            (relative_optical_density(interval(0.087), open(0.87), open(1e-6)) - 1.0).abs() < 1e-9
        );
        assert_eq!(
            relative_optical_density(interval(0.5), open(0.5), open(1e-6)),
            0.0
        );
        let clipped = relative_optical_density(interval(0.0), open(0.5), open(1e-4));
        let expected = 0.5f64.log10() - 1e-4f64.log10();
        assert!((clipped - expected).abs() < 1e-9);
    }
}
