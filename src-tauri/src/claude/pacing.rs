use crate::models::ClaudeLimitWindow;

pub const FIVE_HOUR_SECS: i64 = 5 * 3600;
pub const SEVEN_DAY_SECS: i64 = 7 * 86_400;

/// Computes a [`ClaudeLimitWindow`] from `used_percent`, `resets_at`, `window_secs`,
/// and `generated_at` (all Unix epoch seconds).
///
/// When `include_daily_pace` is true (weekly 7d window), `safe_pace_per_day` and
/// `current_pace_per_day` are populated. For the 5h session window they are `None`,
/// while `forecast_secs` is still computed from the internal rate.
pub fn compute_window(
    used_percent: f64,
    resets_at: i64,
    window_secs: i64,
    generated_at: i64,
    include_daily_pace: bool,
) -> ClaudeLimitWindow {
    let window_secs = window_secs.max(1);
    let remaining_secs = (resets_at - generated_at).max(0);
    let window_start = resets_at - window_secs;
    let elapsed_secs = (generated_at - window_start).clamp(0, window_secs);
    let used = used_percent.clamp(0.0, 100.0);
    let remaining = (100.0 - used).max(0.0);

    if remaining_secs == 0 {
        return ClaudeLimitWindow {
            used_percent: used,
            resets_at,
            window_secs,
            remaining_secs: 0,
            safe_pace_per_day: None,
            current_pace_per_day: None,
            forecast_secs: None,
            state: "resetPending".to_string(),
        };
    }

    let elapsed_days = (elapsed_secs.max(1) as f64) / 86_400.0;
    let remaining_days = (remaining_secs.max(1) as f64) / 86_400.0;

    let current_rate_per_day = used / elapsed_days;
    let safe_rate_per_day = remaining / remaining_days;

    let (state, forecast_secs) = if used >= 100.0 {
        ("limitReached".to_string(), None)
    } else if current_rate_per_day > 0.0 {
        let forecast = ((remaining / current_rate_per_day) * 86_400.0).round() as i64;
        ("ok".to_string(), Some(forecast.max(0)))
    } else {
        ("ok".to_string(), None)
    };

    ClaudeLimitWindow {
        used_percent: used,
        resets_at,
        window_secs,
        remaining_secs,
        safe_pace_per_day: include_daily_pace.then_some(safe_rate_per_day),
        current_pace_per_day: include_daily_pace.then_some(current_rate_per_day),
        forecast_secs,
        state,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_at_or_before_generated_at_is_reset_pending() {
        let exact = compute_window(78.0, 1_700_000_000, FIVE_HOUR_SECS, 1_700_000_000, false);
        assert_eq!(exact.remaining_secs, 0);
        assert_eq!(exact.state, "resetPending");
        assert_eq!(exact.forecast_secs, None);

        let past = compute_window(100.0, 1_700_000_000, FIVE_HOUR_SECS, 1_700_000_120, true);
        assert_eq!(past.remaining_secs, 0);
        assert_eq!(past.state, "resetPending");
        assert_eq!(past.forecast_secs, None);
    }

    #[test]
    fn session_forecast_matches_mockup_example() {
        // 78% used, 1h 42m (6120s) remaining out of 5h (18000s) -> 11880s elapsed.
        // Forecast should be ~56m (3350s).
        let resets_at = 1_700_018_000;
        let generated_at = resets_at - 6120;
        let w = compute_window(78.0, resets_at, FIVE_HOUR_SECS, generated_at, false);
        assert_eq!(w.state, "ok");
        assert_eq!(w.remaining_secs, 6120);
        assert_eq!(w.safe_pace_per_day, None);
        assert_eq!(w.current_pace_per_day, None);
        let forecast = w.forecast_secs.expect("forecast");
        assert!((forecast - 3351).abs() <= 2, "got {forecast}");
    }

    #[test]
    fn zero_usage_has_no_forecast_and_full_usage_is_limit_reached() {
        let resets_at = 1_700_018_000;
        let generated_at = resets_at - 3600;
        let zero = compute_window(0.0, resets_at, FIVE_HOUR_SECS, generated_at, false);
        assert_eq!(zero.state, "ok");
        assert_eq!(zero.forecast_secs, None);

        let full = compute_window(100.0, resets_at, FIVE_HOUR_SECS, generated_at, false);
        assert_eq!(full.state, "limitReached");
        assert_eq!(full.forecast_secs, None);
    }

    #[test]
    fn weekly_paces_match_hand_computed_values() {
        // 7d = 604800s. Suppose 31% used, 3d 21h (334800s) remaining -> 270000s elapsed (3.125 days).
        // remaining = 69%, remaining_days = 3.875 days.
        // current_rate = 31 / 3.125 = 9.92%/day
        // safe_rate = 69 / 3.875 = 17.80645%/day
        let resets_at = 1_700_604_800;
        let generated_at = resets_at - 334_800;
        let w = compute_window(31.0, resets_at, SEVEN_DAY_SECS, generated_at, true);
        assert_eq!(w.state, "ok");
        let cur = w.current_pace_per_day.expect("current pace");
        let safe = w.safe_pace_per_day.expect("safe pace");
        assert!((cur - 9.92).abs() < 1e-3, "got {cur}");
        assert!((safe - 17.80645).abs() < 1e-3, "got {safe}");
    }
}
