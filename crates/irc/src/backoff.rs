pub const DEFAULT_JITTER_RATIO: f64 = 0.25;
pub const DEFAULT_MAX_EXPONENT: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReconnectBackoffParams {
    pub attempt: u32,
    pub min_ms: u64,
    pub max_ms: u64,
    pub jitter_ratio: f64,
    pub max_exponent: u32,
}

impl ReconnectBackoffParams {
    pub fn new(attempt: u32, min_ms: u64, max_ms: u64) -> Self {
        Self {
            attempt,
            min_ms,
            max_ms,
            jitter_ratio: DEFAULT_JITTER_RATIO,
            max_exponent: DEFAULT_MAX_EXPONENT,
        }
    }
}

pub fn compute_reconnect_delay_ms(params: ReconnectBackoffParams, random: f64) -> u64 {
    let exponent = params.attempt.min(params.max_exponent);
    let multiplier = 1u64.checked_shl(exponent).unwrap_or(u64::MAX);
    let base = params.min_ms.saturating_mul(multiplier).min(params.max_ms);
    let clamped_random = if random.is_nan() {
        0.0
    } else {
        random.clamp(0.0, 1.0)
    };
    let jitter_ratio = if params.jitter_ratio.is_nan() || params.jitter_ratio < 0.0 {
        0.0
    } else {
        params.jitter_ratio
    };
    let jitter = ((base as f64) * jitter_ratio * clamped_random).floor() as u64;
    base.saturating_add(jitter).min(params.max_ms)
}

#[cfg(test)]
mod tests {
    use super::{ReconnectBackoffParams, compute_reconnect_delay_ms};

    #[test]
    fn doubles_exponentially_with_deterministic_jitter_and_respects_max_ms() {
        assert_eq!(
            compute_reconnect_delay_ms(ReconnectBackoffParams::new(0, 1_000, 60_000), 0.0),
            1_000
        );
        assert_eq!(
            compute_reconnect_delay_ms(ReconnectBackoffParams::new(0, 1_000, 60_000), 1.0),
            1_250
        );
        assert_eq!(
            compute_reconnect_delay_ms(ReconnectBackoffParams::new(2, 1_000, 60_000), 0.5),
            4_500
        );
        assert_eq!(
            compute_reconnect_delay_ms(ReconnectBackoffParams::new(10, 1_000, 10_000), 1.0),
            10_000
        );
    }
}
