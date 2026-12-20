//! Process-local operational measurements. Labels never contain user content.
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

#[derive(Default)]
pub(super) struct DurationMetric {
    count: AtomicU64,
    total_ms: AtomicU64,
    max_ms: AtomicU64,
}

impl DurationMetric {
    pub(super) fn observe(&self, elapsed: std::time::Duration) {
        let ms = elapsed.as_millis().min(u64::MAX as u128) as u64;
        self.count.fetch_add(1, Ordering::Relaxed);
        self.total_ms.fetch_add(ms, Ordering::Relaxed);
        self.max_ms.fetch_max(ms, Ordering::Relaxed);
    }

    fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({"count":self.count.load(Ordering::Relaxed),
            "total_ms":self.total_ms.load(Ordering::Relaxed),
            "max_ms":self.max_ms.load(Ordering::Relaxed)})
    }
}

#[derive(Default)]
pub(super) struct ServerMetrics {
    pub(super) authentication_failures: AtomicU64,
    pub(super) provider_attempts: AtomicU64,
    pub(super) provider_failures: AtomicU64,
    pub(super) provider_elapsed_ms: AtomicU64,
    pub(super) admission_rejections: AtomicU64,
    pub(super) recoveries: AtomicU64,
    pub(super) provider_first_output: DurationMetric,
    pub(super) admission: DurationMetric,
    pub(super) tool: DurationMetric,
    pub(super) approval: DurationMetric,
    pub(super) input_tokens: AtomicU64,
    pub(super) output_tokens: AtomicU64,
    pub(super) reported_cost_samples: AtomicU64,
    cost_bits: AtomicU64,
    pending: Mutex<HashMap<(String, String), Instant>>,
}

impl ServerMetrics {
    pub(super) fn start(&self, run: &str, operation: &str) {
        const MAX_PENDING: usize = 8192;
        let now = Instant::now();
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.retain(|_, started| {
            now.duration_since(*started) < std::time::Duration::from_secs(3600)
        });
        if run.len() <= 256 && operation.len() <= 512 && pending.len() < MAX_PENDING {
            pending.entry((run.into(), operation.into())).or_insert(now);
        }
    }

    pub(super) fn finish(&self, run: &str, operation: &str, metric: &DurationMetric) {
        let started = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(run.into(), operation.into()));
        if let Some(started) = started {
            metric.observe(started.elapsed());
        }
    }

    pub(super) fn clear(&self, run: &str) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(id, _), _| id != run);
    }

    pub(super) fn usage(&self, usage: &vectora_engine::chat::Usage) {
        self.input_tokens
            .fetch_add(usage.input_tokens, Ordering::Relaxed);
        self.output_tokens
            .fetch_add(usage.output_tokens, Ordering::Relaxed);
        if let Some(cost) = usage.cost.filter(|v| v.is_finite() && *v >= 0.0) {
            let mut bits = self.cost_bits.load(Ordering::Relaxed);
            loop {
                let sum = f64::from_bits(bits) + cost;
                if !sum.is_finite() {
                    return;
                }
                match self.cost_bits.compare_exchange_weak(
                    bits,
                    sum.to_bits(),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(actual) => bits = actual,
                }
            }
            self.reported_cost_samples.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(super) fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({
            "authentication_failures":self.authentication_failures.load(Ordering::Relaxed),
            "provider_attempts":self.provider_attempts.load(Ordering::Relaxed),
            "provider_failures":self.provider_failures.load(Ordering::Relaxed),
            "provider_elapsed_ms":self.provider_elapsed_ms.load(Ordering::Relaxed),
            "admission_rejections":self.admission_rejections.load(Ordering::Relaxed),
            "recoveries":self.recoveries.load(Ordering::Relaxed),
            "admission":self.admission.snapshot(), "provider_first_output":self.provider_first_output.snapshot(),
            "tool":self.tool.snapshot(), "approval":self.approval.snapshot(),
            "input_tokens":self.input_tokens.load(Ordering::Relaxed),
            "output_tokens":self.output_tokens.load(Ordering::Relaxed),
            "reported_cost_unit":"provider_defined",
            "reported_cost_samples":self.reported_cost_samples.load(Ordering::Relaxed),
            "reported_cost":f64::from_bits(self.cost_bits.load(Ordering::Relaxed))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_is_idempotent_and_scoped_to_run() {
        let metrics = ServerMetrics::default();
        metrics.start("a", "tool:1");
        metrics.start("b", "tool:1");
        metrics.finish("a", "tool:1", &metrics.tool);
        metrics.finish("a", "tool:1", &metrics.tool);
        metrics.clear("b");
        metrics.finish("b", "tool:1", &metrics.tool);
        assert_eq!(metrics.snapshot()["tool"]["count"], 1);
    }

    #[test]
    fn costs_only_count_finite_reported_values() {
        let metrics = ServerMetrics::default();
        for cost in [Some(0.5), None, Some(f64::NAN), Some(-1.0)] {
            metrics.usage(&vectora_engine::chat::Usage {
                input_tokens: 2,
                output_tokens: 3,
                total_tokens: 5,
                cost,
            });
        }
        let snapshot = metrics.snapshot();
        assert_eq!(snapshot["reported_cost_samples"], 1);
        assert_eq!(snapshot["reported_cost"], 0.5);
        assert_eq!(snapshot["input_tokens"], 8);
    }
}
