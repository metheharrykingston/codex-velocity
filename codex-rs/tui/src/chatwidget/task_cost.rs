//! Deterministic AI token-cost receipts for each completed TUI turn.
use codex_app_server_protocol::TokenUsageBreakdown;
use std::io::{self, Write};
use std::fs::OpenOptions;
use std::path::PathBuf;
use std::collections::HashSet;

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
        "gpt-5.6-luna"=>Some(Rate{input:200_000,cached:20_000,writes:250_000,output:1_200_000}),
        "gpt-6-luna"=>Some(Rate{input:100_000,cached:10_000,writes:125_000,output:500_000}),
        "gpt-6.1-sol"=>Some(Rate{input:2_000_000,cached:100_000,writes:2_500_000,output:10_000_000}),
        "gpt-6.1-terra"=>Some(Rate{input:1_000_000,cached:50_000,writes:1_250_000,output:5_000_000}),
        "gpt-6-astra"=>Some(Rate{input:10_000_000,cached:1_000_000,writes:12_500_000,output:50_000_000}),
        _=>None
    }
}

fn calculated_nano_usd(u:Usage,model:&str)->Option<i128>{
    let p=price_for(model)?;
    let uncached=u.input.checked_sub(u.cached)?.checked_sub(u.writes)?;
    if uncached<0 || u.cached<0 || u.writes<0 || u.output<0
       || [p.input,p.cached,p.writes,p.output].iter().any(|x|*x<0) { return None; }
    let n=i128::from(uncached)*i128::from(p.input)
       +i128::from(u.cached)*i128::from(p.cached)
       +i128::from(u.writes)*i128::from(p.writes)
       +i128::from(u.output)*i128::from(p.output);
    // One microUSD per million tokens equals one nanoUSD per 1000 tokens.
    Some((n+500)/1000)
}
struct Active { id:String, model:String, usage:Usage, seen:bool, invalid:bool }
#[derive(Default)]
pub(super) struct TaskCostState {
    last_total:Option<Usage>,
    active:Option<Active>,
    finished_ids:HashSet<String>,
}
impl TaskCostState {
    pub(super) fn reset(&mut self){*self=Self::default();}
    pub(super) fn start(&mut self,id:String,model:String){
        self.active=Some(Active{id,model,usage:Usage::default(),seen:false,invalid:false});
    }
    pub(super) fn invalidate(&mut self){
        if let Some(t)=self.active.as_mut(){t.invalid=true;}
    }
    pub(super) fn observe(&mut self,total:&TokenUsageBreakdown,model:&str){
        let now=Usage::from(total);
        let previous=self.last_total.replace(now).unwrap_or_default();
        let Some(t)=self.active.as_mut() else {return;};
        if model!=t.model {t.invalid=true;}
        match now.diff(previous){
            Some(delta)=>{
                t.seen |= delta.input > 0 || delta.output > 0;
                t.usage.add(delta);
            }
            None=>t.invalid=true,
        }
    }
    pub(super) fn finish(&mut self,id:&str,model:&str,elapsed_ms:Option<i64>,
      status:&'static str)->Option<Receipt>{
        if !self.finished_ids.insert(id.to_owned()) { return None; }
        // Still render an unavailable-cost receipt if a start notification was
        // missed (for example after a reconnect). Never silently omit the UI row.
        let missing = || Receipt {
            id:id.to_owned(), model:model.to_owned(), usage:Usage::default(),
            elapsed_ms, status, cost:None,
        };
        let Some(t)=self.active.take() else { return Some(missing()); };
        if t.id!=id {
            self.active=Some(t);
            return Some(missing());
        }
        let cost=if t.invalid || !t.seen || t.model!=model{None}
          else{calculated_nano_usd(t.usage,&t.model)};
        Some(Receipt{id:t.id,model:t.model,usage:t.usage,elapsed_ms,status,cost})
    }
}
pub(super) struct Receipt {
    id:String,model:String,usage:Usage,elapsed_ms:Option<i64>,
    status:&'static str,cost:Option<i128>,
}

impl Receipt {
    pub(super) fn label(&self)->String{
        let usd=self.cost.map_or_else(||"unavailable".to_string(),
          |n|format!("USD {}.{:09}",n/1_000_000_000,n%1_000_000_000));
        let elapsed=self.elapsed_ms.map_or_else(||"unknown".to_string(),
          |ms|format!("{}m {}s",ms.max(0)/60_000,ms.max(0)/1000%60));
        format!("Task AI token cost: {usd} | Time: {elapsed} | Tokens: {} | {}",
          self.usage.input.saturating_add(self.usage.output),self.status)
    }
    pub(super) fn save(&self,thread:&str)->io::Result<()>{
        let home=std::env::var_os("CODEX_HOME").map(PathBuf::from)
          .or_else(||std::env::var_os("HOME").map(|h|PathBuf::from(h).join(".codex")))
          .ok_or_else(||io::Error::new(io::ErrorKind::NotFound,"Codex home unavailable"))?;
        let dir=home.join("task-costs");std::fs::create_dir_all(&dir)?;
        let clean=|id:&str|id.chars().map(|c|
          if c.is_ascii_alphanumeric()||c=='-'||c=='_'{c}else{'_'}
        ).collect::<String>();
        let path=dir.join(format!("{}-{}.json",clean(thread),clean(&self.id)));
        let mut output=match OpenOptions::new().write(true).create_new(true).open(path){
            Ok(output)=>output,
            Err(err) if err.kind()==io::ErrorKind::AlreadyExists=>return Ok(()),
            Err(err)=>return Err(err),
        };
        let value=serde_json::json!({
            "task_id":self.id,"thread_id":thread,"model":self.model,
            "status":self.status,"duration_ms":self.elapsed_ms,
            "input_tokens":self.usage.input,"cached_input_tokens":self.usage.cached,
            "cache_write_input_tokens":self.usage.writes,
            "output_tokens":self.usage.output,
            "task_ai_cost_nano_usd":self.cost.map(|v|v.to_string()),
            "price_basis":"OpenAI API Standard short-context or CODEX_TASK_COST_PRICES",
            "billing_note":"Rate-calculated API token cost; not a ChatGPT subscription invoice"
        });
        output.write_all(&serde_json::to_vec_pretty(&value).map_err(io::Error::other)?)?;
        output.write_all(b"\n")?;
        output.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot(input:i64,cached:i64,writes:i64,output:i64)->TokenUsageBreakdown{
        TokenUsageBreakdown{
            input_tokens:input,cached_input_tokens:cached,
            cache_write_input_tokens:writes,output_tokens:output,
            total_tokens:input+output,reasoning_output_tokens:0
        }
    }
    #[test]
    fn computes_categorized_cost_with_integer_math(){
        let actual=calculated_nano_usd(
            Usage{input:2000,cached:500,writes:500,output:1000},"gpt-6-luna"
        );
        assert_eq!(actual,Some(667_500));
    }
    #[test]
    fn gpt_5_6_luna_uses_its_own_rates(){
        // 1,000 non-cached input and 1,000 output tokens:
        // $0.0002 + $0.0012 = $0.0014 = 1,400,000 nano-USD.
        let usage=Usage{input:1000,cached:0,writes:0,output:1000};
        assert_eq!(calculated_nano_usd(usage,"gpt-5.6-luna"),Some(1_400_000));
    }
    #[test]
    fn repeated_cumulative_snapshot_does_not_double_charge(){
        let mut tracker=TaskCostState::default();
        tracker.start("a".to_string(),"gpt-6-luna".to_string());
        let s=snapshot(2000,500,0,1000);
        tracker.observe(&s,"gpt-6-luna");
        tracker.observe(&s,"gpt-6-luna");
        let receipt=tracker.finish("a","gpt-6-luna",Some(1500),"completed").unwrap();
        assert_eq!(receipt.usage.input,2000);
        assert_eq!(receipt.usage.output,1000);
        assert!(receipt.cost.is_some());
        assert!(tracker.finish("a","gpt-6-luna",Some(1500),"completed").is_none());
    }
    #[test]
    fn completion_without_started_event_is_visible_but_not_priced(){
        let mut tracker=TaskCostState::default();
        let receipt=tracker.finish("lost-start","gpt-6-luna",Some(11_000),"completed").unwrap();
        assert!(receipt.cost.is_none());
        assert!(receipt.label().contains("Time: 0m 11s"));
        assert!(tracker.finish("lost-start","gpt-6-luna",Some(11_000),"completed").is_none());
    }
    #[test]
    fn missing_usage_and_model_change_are_not_a_zero_cost(){
        let mut tracker=TaskCostState::default();
        tracker.start("a".into(),"gpt-6-luna".into());
        assert!(tracker.finish("a","gpt-6-luna",None,"failed").unwrap().cost.is_none());
        tracker.start("b".into(),"gpt-6-luna".into());
        tracker.observe(&snapshot(20,0,0,2),"gpt-6-astra");
        assert!(tracker.finish("b","gpt-6-astra",None,"interrupted").unwrap().cost.is_none());
    }
}
