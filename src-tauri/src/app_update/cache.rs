//! A short-lived confirmation for repeated checks in this process only. No disk or offline fallback.
use crate::models::AppUpdateCheckResult;
use std::time::{Duration, Instant};

pub(crate) const APP_UPDATE_CACHE_TTL_MS: u64 = 5 * 60 * 1000;

pub(super) struct CachedCurrent {
    verified: Instant,
    result: AppUpdateCheckResult,
}

pub(super) fn app_update_cache_get(
    cached: &CachedCurrent,
    region: &str,
) -> Option<AppUpdateCheckResult> {
    (cached.result.region == region
        && Instant::now()
            .checked_duration_since(cached.verified)
            .is_some_and(|age| age < Duration::from_millis(APP_UPDATE_CACHE_TTL_MS)))
    .then(|| cached.result.clone())
}

pub(super) fn app_update_cache_store(result: &AppUpdateCheckResult) -> CachedCurrent {
    debug_assert!(
        !result.all_failed && result.update.is_none() && result.installation_status.is_none()
    );
    CachedCurrent {
        verified: Instant::now(),
        result: result.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cache_hit_does_not_renew_the_online_confirmation() {
        let mut result = crate::app_update::distribution::store_check("cn");
        result.distribution = crate::models::AppDistribution::Standalone;
        let mut cached = app_update_cache_store(&result);
        let original = cached.verified;
        assert!(app_update_cache_get(&cached, "cn").is_some());
        assert_eq!(cached.verified, original);
        cached.verified = original + Duration::from_secs(60);
        assert!(app_update_cache_get(&cached, "cn").is_none());
        cached.verified = original - Duration::from_millis(APP_UPDATE_CACHE_TTL_MS);
        assert!(app_update_cache_get(&cached, "cn").is_none());
    }
}
