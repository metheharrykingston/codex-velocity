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
            Some(delta)=>{t.usage.add(delta);t.seen=true;}
            None=>t.invalid=true,
        }
    }
    pub(super) fn finish(&mut self,id:&str,model:&str,elapsed_ms:Option<i64>,
      status:&'static str)->Option<Receipt>{
        if self.active.as_ref()?.id!=id {return None;}
        let t=self.active.take()?;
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
