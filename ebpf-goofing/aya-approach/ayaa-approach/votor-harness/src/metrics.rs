//! Per-phase latency collector backed by hdrhistogram.
//! Each phase gets its own Histogram; after N rounds we read p50/p95/p99.

use hdrhistogram::Histogram;
use std::collections::HashMap;

/// One histogram per named pipeline phase.
pub struct PhaseHistograms {
    inner: HashMap<&'static str, Histogram<u64>>,
}

impl PhaseHistograms {
    pub fn new(phase_names: &[&'static str]) -> Self {
        let mut inner = HashMap::new();
        for &name in phase_names {
            // Track latencies up to 2 seconds with 3 significant figures.
            inner.insert(name, Histogram::<u64>::new_with_max(2_000_000, 3).unwrap());
        }
        Self { inner }
    }

    /// Record a sample (in microseconds) for the named phase.
    pub fn record(&mut self, phase: &'static str, us: u64) {
        if let Some(h) = self.inner.get_mut(phase) {
            // saturating_record prevents panics on outliers
            h.saturating_record(us);
        }
    }

    pub fn p50(&self, phase: &'static str) -> u64 {
        self.inner
            .get(phase)
            .map(|h| h.value_at_quantile(0.50))
            .unwrap_or(0)
    }

    pub fn p95(&self, phase: &'static str) -> u64 {
        self.inner
            .get(phase)
            .map(|h| h.value_at_quantile(0.95))
            .unwrap_or(0)
    }

    pub fn p99(&self, phase: &'static str) -> u64 {
        self.inner
            .get(phase)
            .map(|h| h.value_at_quantile(0.99))
            .unwrap_or(0)
    }

    pub fn max(&self, phase: &'static str) -> u64 {
        self.inner
            .get(phase)
            .map(|h| h.max())
            .unwrap_or(0)
    }

    #[allow(dead_code)]
    pub fn count(&self, phase: &'static str) -> u64 {
        self.inner
            .get(phase)
            .map(|h| h.len())
            .unwrap_or(0)
    }
}

/// Round-trip timing: total time from first byte received to commit complete.
pub struct RoundTripHistogram {
    pub hist: Histogram<u64>,
}

impl RoundTripHistogram {
    pub fn new() -> Self {
        Self {
            hist: Histogram::<u64>::new_with_max(2_000_000, 3).unwrap(),
        }
    }

    pub fn record(&mut self, us: u64) {
        self.hist.saturating_record(us);
    }

    pub fn p50(&self) -> u64 { self.hist.value_at_quantile(0.50) }
    pub fn p95(&self) -> u64 { self.hist.value_at_quantile(0.95) }
    pub fn p99(&self) -> u64 { self.hist.value_at_quantile(0.99) }
    pub fn max(&self) -> u64 { self.hist.max() }
}

/// Jitter detector: records how much *extra* time beyond the budget was spent.
/// positive = overrun, negative = headroom.
pub struct JitterLog {
    pub samples: Vec<i64>, // signed µs
}

impl JitterLog {
    pub fn new() -> Self {
        Self { samples: Vec::with_capacity(1024) }
    }

    pub fn record(&mut self, measured_us: u64, budget_us: u64) {
        self.samples.push(measured_us as i64 - budget_us as i64);
    }

    pub fn overruns(&self) -> Vec<i64> {
        self.samples.iter().copied().filter(|&v| v > 0).collect()
    }

    pub fn overrun_rate(&self) -> f64 {
        if self.samples.is_empty() { return 0.0; }
        self.overruns().len() as f64 / self.samples.len() as f64
    }

    #[allow(dead_code)]
    pub fn mean_overrun_us(&self) -> f64 {
        let ov = self.overruns();
        if ov.is_empty() { return 0.0; }
        ov.iter().sum::<i64>() as f64 / ov.len() as f64
    }
}
