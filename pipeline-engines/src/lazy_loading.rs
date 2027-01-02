/* *********************************************************************
 * This Original Work is copyright of 51 Degrees Mobile Experts Limited.
 * Copyright 2027 51 Degrees Mobile Experts Limited, Davidson House,
 * Forbury Square, Reading, Berkshire, United Kingdom RG1 3EU.
 *
 * This Original Work is licensed under the European Union Public Licence
 * (EUPL) v.1.2 and is subject to its terms as set out below.
 *
 * If a copy of the EUPL was not distributed with this file, You can obtain
 * one at https://opensource.org/licenses/EUPL-1.2.
 *
 * The 'Compatible Licences' set out in the Appendix to the EUPL (as may be
 * amended by the European Commission) shall be deemed incompatible for
 * the purposes of the Work and the provisions of the compatibility
 * clause in Article 5 of the EUPL shall not apply.
 *
 * If using the Work as, or as part of, a network application, by
 * including the attribution notice(s) required under Article 5 of the EUPL
 * in the end user terms of the application under an appropriate heading,
 * such notice(s) shall fulfill the requirements of that article.
 * ********************************************************************* */

//! Lazy-loading configuration, which is deprecated and has no effect.
//!
//! Every engine processes on the thread that processes the flow data, whether
//! lazy loading is set or not. The option and its timeout are still taken, so
//! code that sets them builds and runs, as the
//! [lazy-loading specification](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/advanced-features/lazy-loading.md)
//! says.
//!
//! For long-running work, use a
//! [lazy property](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/thread-safety.md#lazy-properties),
//! whose task a flow element starts while it processes.

use std::time::Duration;

/// The default lazy-loading property timeout, one second. Deprecated, and has
/// no effect.
pub const LAZY_LOADING_DEFAULT_TIMEOUT_MS: u64 = 1000;

/// Configuration for lazy loading of an engine's results. Deprecated, and has
/// no effect. Use a
/// [lazy property](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/thread-safety.md#lazy-properties)
/// for long-running work.
///
/// It holds a per-property timeout, which no engine reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LazyLoadingConfiguration {
    /// The timeout given, which no engine reads.
    property_timeout: Duration,
}

impl LazyLoadingConfiguration {
    /// Create a configuration with the supplied per-property timeout.
    pub fn new(property_timeout: Duration) -> Self {
        LazyLoadingConfiguration { property_timeout }
    }

    /// Create a configuration with a timeout given in milliseconds.
    pub fn from_millis(timeout_ms: u64) -> Self {
        LazyLoadingConfiguration::new(Duration::from_millis(timeout_ms))
    }

    /// The per-property timeout.
    pub fn property_timeout(&self) -> Duration {
        self.property_timeout
    }
}

impl Default for LazyLoadingConfiguration {
    fn default() -> Self {
        LazyLoadingConfiguration::from_millis(LAZY_LOADING_DEFAULT_TIMEOUT_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_one_second() {
        assert_eq!(
            LazyLoadingConfiguration::default().property_timeout(),
            Duration::from_millis(1000)
        );
    }

    #[test]
    fn from_millis_round_trips() {
        let cfg = LazyLoadingConfiguration::from_millis(250);
        assert_eq!(cfg.property_timeout(), Duration::from_millis(250));
    }
}
