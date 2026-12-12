use crate::config::AppSettings;

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum OnlineLookupStatus {
    DisabledByPrivacyPolicy,
    MissingApiKey,
}

/// Enforces ARIS Guard's strict zero-telemetry rule: online hash lookups remain completely
/// disabled unless explicitly enabled by the user in settings.
#[allow(dead_code)]
pub fn check_online_lookup_eligibility(settings: &AppSettings) -> OnlineLookupStatus {
    if !settings.online_lookups {
        return OnlineLookupStatus::DisabledByPrivacyPolicy;
    }
    OnlineLookupStatus::MissingApiKey
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_online_lookups_disabled_by_default() {
        let settings = AppSettings::default();
        assert_eq!(
            check_online_lookup_eligibility(&settings),
            OnlineLookupStatus::DisabledByPrivacyPolicy
        );
    }
}
