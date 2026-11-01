//! Deterministic AI token-cost receipts for each completed TUI turn.
use codex_app_server_protocol::TokenUsageBreakdown;
use std::io::{self, Write};
use std::fs::OpenOptions;
use std::path::PathBuf;

#[derive(Clone, Copy, Default, Debug)]
struct Usage { input:i64, cached:i64, writes:i64, output:i64 }
impl From<&TokenUsageBreakdown> for Usage {
    fn from(t:&TokenUsageBreakdown)->Self {
        Self { input:t.input_tokens, cached:t.cached_input_tokens,
            writes:t.cache_write_input_tokens, output:t.output_tokens }
    }
}
impl Usage {
    fn diff(self, previous:Self)->Option<Self> {
        let v=Self { input:self.input.checked_sub(previous.input)?,
          cached:self.cached.checked_sub(previous.cached)?,
          writes:self.writes.checked_sub(previous.writes)?,
          output:self.output.checked_sub(previous.output)? };
        (v.input>=0 && v.cached>=0 && v.writes>=0 && v.output>=0).then_some(v)
    }
    fn add(&mut self,v:Self) {
        self.input=self.input.saturating_add(v.input);
        self.cached=self.cached.saturating_add(v.cached);
        self.writes=self.writes.saturating_add(v.writes);
        self.output=self.output.saturating_add(v.output);
    }
}
#[derive(Clone, Copy, serde::Deserialize)]
struct Rate { input:i64,cached:i64,writes:i64,output:i64 }
fn price_for(model:&str)->Option<Rate> {
    if let Ok(raw)=std::env::var("CODEX_TASK_COST_PRICES") {
        let rates:std::collections::BTreeMap<String,Rate>=serde_json::from_str(&raw).ok()?;
        return rates.get(model).copied();
    }
    // Standard, short-context API rates: USD microdollars per 1M tokens (2026-11-01).
    match model {
        "gpt-6-luna"=>Some(Rate{input:100_000,cached:10_000,writes:125_000,output:500_000}),
        "gpt-6.1-sol"=>Some(Rate{input:2_000_000,cached:100_000,writes:2_500_000,output:10_000_000}),
        "gpt-6.1-terra"=>Some(Rate{input:1_000_000,cached:50_000,writes:1_250_000,output:5_000_000}),
        "gpt-6-astra"=>Some(Rate{input:10_000_000,cached:1_000_000,writes:12_500_000,output:50_000_000}),
        _=>None
    }
}
