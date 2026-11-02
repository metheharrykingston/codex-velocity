//! Per-response cost accounting for a Codex turn. No thread-total snapshots.
//! Response IDs prevent duplicate charges and preserve an auditable breakdown.
use codex_app_server_protocol::TokenUsageBreakdown;
use std::collections::{BTreeMap, HashSet};
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Usage { input: i64, cached: i64, writes: i64, output: i64 }
impl From<&TokenUsageBreakdown> for Usage {
    fn from(v: &TokenUsageBreakdown) -> Self {
        Self { input: v.input_tokens, cached: v.cached_input_tokens,
            writes: v.cache_write_input_tokens, output: v.output_tokens }
    }
}
impl Usage {
    fn valid(self) -> bool {
        self.input >= 0 && self.cached >= 0 && self.writes >= 0 && self.output >= 0
            && self.cached.checked_add(self.writes).is_some_and(|v| v <= self.input)
    }
    fn add(&mut self, value: Self) -> bool {
        let Some(input) = self.input.checked_add(value.input) else { return false; };
        let Some(cached) = self.cached.checked_add(value.cached) else { return false; };
        let Some(writes) = self.writes.checked_add(value.writes) else { return false; };
        let Some(output) = self.output.checked_add(value.output) else { return false; };
        *self = Self { input, cached, writes, output };
        true
    }
}
#[derive(Clone, Copy, serde::Deserialize)]
struct Rate { input: i64, cached: i64, writes: i64, output: i64 }
fn price_for(model: &str) -> Option<Rate> {
    if let Ok(raw) = std::env::var("CODEX_TASK_COST_PRICES") {
        let prices: BTreeMap<String, Rate> = serde_json::from_str(&raw).ok()?;
        return prices.get(model).copied();
    }
    // OpenAI Standard short-context API rates, in microUSD / million tokens.
    // Override for other rate tiers or custom models.
    match model {
        "gpt-5.6-luna" => Some(Rate { input: 200_000, cached: 20_000,
            writes: 250_000, output: 1_200_000 }),
        "gpt-6-luna" => Some(Rate { input: 100_000, cached: 10_000,
            writes: 125_000, output: 500_000 }),
        "gpt-6.1-sol" => Some(Rate { input: 2_000_000, cached: 100_000,
            writes: 2_500_000, output: 10_000_000 }),
        "gpt-6.1-terra" => Some(Rate { input: 1_000_000, cached: 50_000,
            writes: 1_250_000, output: 5_000_000 }),
        "gpt-6-astra" => Some(Rate { input: 10_000_000, cached: 1_000_000,
            writes: 12_500_000, output: 50_000_000 }),
        _ => None,
    }
}
fn effective_price_for(model: &str, input_tokens: i64) -> Option<Rate> {
    let mut rate = price_for(model)?;
    // Standard long-context multiplier applies to the full response request.
    // Explicit overrides are treated as already tier-correct.
    if input_tokens > 272_000 && std::env::var_os("CODEX_TASK_COST_PRICES").is_none() {
        rate.input = rate.input.checked_mul(2)?;
        rate.cached = rate.cached.checked_mul(2)?;
        rate.writes = rate.writes.checked_mul(2)?;
        rate.output = rate.output.checked_mul(3)?.checked_div(2)?;
    }
    Some(rate)
}
fn calculated_nano_usd(usage: Usage, model: &str) -> Option<i128> {
    let rate = effective_price_for(model, usage.input)?;
    if !usage.valid() || [rate.input, rate.cached, rate.writes, rate.output]
        .iter().any(|value| *value < 0) { return None; }
    let plain = usage.input.checked_sub(usage.cached)?.checked_sub(usage.writes)?;
    let mut numerator = 0_i128;
    for (count, price) in [
        (plain, rate.input),
        (usage.cached, rate.cached),
        (usage.writes, rate.writes),
        (usage.output, rate.output),
    ] {
        numerator = numerator.checked_add(
            i128::from(count).checked_mul(i128::from(price))?
        )?;
    }
    // 1 micro-USD per 1M tokens = 1 nano-USD per 1000 tokens.
    Some(numerator.checked_add(500)? / 1000)
}

#[derive(Clone, Debug)]
struct ResponseEntry { model: String, usage: Option<Usage> }
struct Active {
    turn_id: String,
    responses: BTreeMap<String, ResponseEntry>,
}
#[derive(Default)]
pub(super) struct TaskCostState {
    active: Option<Active>,
    finished_ids: HashSet<String>,
}
impl TaskCostState {
    pub(super) fn reset(&mut self) { *self = Self::default(); }
    pub(super) fn start(&mut self, id: String, _model: String) {
        if self.active.as_ref().is_some_and(|active| active.turn_id == id) { return; }
        self.active = Some(Active { turn_id: id, responses: BTreeMap::new() });
    }
    pub(super) fn invalidate(&mut self) {
        // A resumed turn may have earlier model requests not received by this
        // client. Leave its cost unavailable by marking a missing response.
        if let Some(active) = self.active.as_mut() {
            active.responses.insert("__unobserved_before_resume__".to_owned(),
                ResponseEntry { model: String::new(), usage: None });
        }
    }
    pub(super) fn observe_response(
        &mut self, turn_id: &str, response_id: &str, model: &str,
        usage: Option<&TokenUsageBreakdown>,
    ) {
        if response_id.is_empty() { return; }
        let Some(active) = self.active.as_mut() else { return; };
        if active.turn_id != turn_id { return; }
        // First event for a response wins. Replays cannot count its tokens twice.
        active.responses.entry(response_id.to_owned()).or_insert_with(|| ResponseEntry {
            model: model.to_owned(),
            usage: usage.map(Usage::from),
        });
    }
    pub(super) fn finish(
        &mut self, turn_id: &str, _model: &str, elapsed_ms: Option<i64>,
        status: &'static str,
    ) -> Option<Receipt> {
        if !self.finished_ids.insert(turn_id.to_owned()) { return None; }
        let responses = match self.active.take() {
            Some(active) if active.turn_id == turn_id => active.responses,
            Some(active) => { self.active = Some(active); BTreeMap::new() }
            None => BTreeMap::new(),
        };
        let mut total = Usage::default();
        let mut priced = !responses.is_empty();
        let mut cost = 0_i128;
        for item in responses.values() {
            match item.usage {
                Some(usage) => {
                    if !total.add(usage) { priced = false; }
                    match calculated_nano_usd(usage, &item.model) {
                        Some(amount) => match cost.checked_add(amount) {
                            Some(sum) => cost = sum,
                            None => priced = false,
                        },
                        None => priced = false,
                    }
                }
                None => priced = false,
            }
        }
        Some(Receipt {
            turn_id: turn_id.to_owned(), status, elapsed_ms, total, responses,
            nano_usd: priced.then_some(cost),
        })
    }
}
pub(super) struct Receipt {
    turn_id: String,
    status: &'static str,
    elapsed_ms: Option<i64>,
    total: Usage,
    responses: BTreeMap<String, ResponseEntry>,
    nano_usd: Option<i128>,
}
impl Receipt {
    pub(super) fn label(&self) -> String {
        let amount = self.nano_usd.map_or_else(
            || "unavailable".to_owned(),
            |v| format!("USD {}.{:09}", v / 1_000_000_000, v % 1_000_000_000));
        let elapsed = self.elapsed_ms.map_or_else(
            || "unknown".to_owned(),
            |v| format!("{}m {}s", v.max(0) / 60_000, v.max(0) / 1_000 % 60));
        format!(
            "Task AI token cost: {amount} | Time: {elapsed} | Tokens: {} | {} | Responses: {}",
            self.total.input.saturating_add(self.total.output),
            self.status,
            self.responses.len()
        )
    }
    pub(super) fn save(&self, thread: &str) -> io::Result<()> {
        let home = std::env::var_os("CODEX_HOME").map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex")))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Codex home unavailable"))?;
        let dir = home.join("task-costs");
        std::fs::create_dir_all(&dir)?;
        let safe = |s: &str| s.chars().map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }
        }).collect::<String>();
        let path = dir.join(format!("{}-{}.json", safe(thread), safe(&self.turn_id)));
        let mut out = match OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(()),
            Err(e) => return Err(e),
        };
        let response_breakdown = self.responses.iter().map(|(id, entry)| {
            let usage = entry.usage;
            serde_json::json!({
                "response_id": id, "model": entry.model,
                "rates_micro_usd_per_million": usage.and_then(|u| effective_price_for(&entry.model, u.input)).map(|r| {
                    serde_json::json!({
                        "uncached_input": r.input,
                        "cached_input": r.cached,
                        "cache_write_input": r.writes,
                        "output": r.output
                    })
                }),
                "input_tokens": usage.map(|u| u.input),
                "cached_input_tokens": usage.map(|u| u.cached),
                "cache_write_input_tokens": usage.map(|u| u.writes),
                "output_tokens": usage.map(|u| u.output),
                "cost_nano_usd": usage.and_then(|u| calculated_nano_usd(u, &entry.model))
                    .map(|v| v.to_string())
            })
        }).collect::<Vec<_>>();
        let data = serde_json::json!({
            "task_id": self.turn_id, "thread_id": thread, "status": self.status,
            "duration_ms": self.elapsed_ms,
            "input_tokens": self.total.input, "cached_input_tokens": self.total.cached,
            "cache_write_input_tokens": self.total.writes,
            "output_tokens": self.total.output, "response_count": self.responses.len(),
            "responses": response_breakdown,
            "task_ai_cost_nano_usd": self.nano_usd.map(|v| v.to_string()),
            "price_basis": "OpenAI standard API token rate, not subscription invoice",
            "accounting_source": "RawResponseCompleted per-response provider usage"
        });
        out.write_all(&serde_json::to_vec_pretty(&data).map_err(io::Error::other)?)?;
        out.write_all(b"\n")?;
        out.sync_all()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot(i: i64, c: i64, w: i64, o: i64) -> TokenUsageBreakdown {
        TokenUsageBreakdown {
            input_tokens: i, cached_input_tokens: c, cache_write_input_tokens: w,
            output_tokens: o, total_tokens: i + o, reasoning_output_tokens: 0,
        }
    }
    #[test]
    fn calculates_multiple_responses_without_counting_prior_thread_usage() {
        let mut state = TaskCostState::default();
        state.start("turn-2".into(), "gpt-5.6-luna".into());
        state.observe_response("turn-1", "old", "gpt-5.6-luna",
            Some(&snapshot(900_000, 0, 0, 10_000)));
        state.observe_response("turn-2", "response-a", "gpt-5.6-luna",
            Some(&snapshot(1000, 0, 0, 100)));
        state.observe_response("turn-2", "response-b", "gpt-5.6-luna",
            Some(&snapshot(1000, 500, 0, 200)));
        let receipt = state.finish("turn-2", "gpt-5.6-luna", Some(2000), "completed").unwrap();
        assert_eq!(receipt.responses.len(), 2);
        assert_eq!(receipt.total.input, 2000);
        assert_eq!(receipt.total.output, 300);
        assert_eq!(receipt.nano_usd, Some(670_000));
    }
    #[test]
    fn duplicate_responses_are_idempotent() {
        let mut state = TaskCostState::default();
        state.start("x".into(), "gpt-5.6-luna".into());
        let usage = snapshot(1000, 0, 0, 100);
        state.observe_response("x", "same-id", "gpt-5.6-luna", Some(&usage));
        state.observe_response("x", "same-id", "gpt-5.6-luna", Some(&usage));
        let receipt = state.finish("x", "", None, "completed").unwrap();
        assert_eq!(receipt.responses.len(), 1);
        assert_eq!(receipt.total.input, 1000);
        assert!(state.finish("x", "", None, "completed").is_none());
    }
    #[test]
    fn different_models_use_their_own_rates() {
        let mut state = TaskCostState::default();
        state.start("x".into(), "gpt-5.6-luna".into());
        state.observe_response("x", "a", "gpt-5.6-luna", Some(&snapshot(1000,0,0,0)));
        state.observe_response("x", "b", "gpt-6-luna", Some(&snapshot(1000,0,0,0)));
        let receipt = state.finish("x", "", None, "completed").unwrap();
        assert_eq!(receipt.nano_usd, Some(300_000));
    }
    #[test]
    fn unavailable_usage_and_reconnect_are_not_priced_as_zero() {
        let mut state = TaskCostState::default();
        state.start("x".into(), "gpt-5.6-luna".into());
        state.observe_response("x", "a", "gpt-5.6-luna", None);
        assert!(state.finish("x", "", None, "failed").unwrap().nano_usd.is_none());
        state.start("y".into(), "gpt-5.6-luna".into());
        state.invalidate();
        state.observe_response("y", "b", "gpt-5.6-luna", Some(&snapshot(5, 0, 0, 0)));
        assert!(state.finish("y", "", None, "completed").unwrap().nano_usd.is_none());
    }
    #[test]
    fn long_context_uses_higher_standard_rates() {
        let usage = Usage { input: 273_000, cached: 0, writes: 0, output: 0 };
        assert_eq!(calculated_nano_usd(usage, "gpt-5.6-luna"), Some(109_200_000));
    }
    #[test]
    fn cached_input_and_output_are_priced_separately() {
        assert_eq!(
            calculated_nano_usd(Usage { input: 2000, cached: 500, writes: 500, output: 1000 },
                "gpt-5.6-luna"),
            Some(1_535_000)
        );
    }
}
