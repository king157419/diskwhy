//! 命令行的 AI 识别（`scan` / `auto` 共用）：规则不认识的大文件夹 / 大文件，扫描完问 AI 是什么。
//!
//! 和桌面版的自动识别（`src-tauri/src/lib.rs` 的 `ai_start`）走同一套 core：
//! - 挑哪些问：`ai_candidates`（≥ `AI_MIN_BYTES` = 100 MB、解释是“未知”、不进个人文件夹 / 别的账号 / 主要是文档照片视频音乐的
//!   （`personal_content`），一条“套娃”链只问最上面那个），最多 `AI_MAX_ITEMS` = 40 项；
//! - 怎么问：`ai_batch::run_batch`（一次一个、可重试的错误等 3 / 8 秒再试、配置错误整批停下、连续 3 项失败停下），
//!   答案写进同一个 `<数据目录>\ai-cache.json`（`AiStore`）——问过的路径以后不再问，桌面版也看得到这些答案；
//! - 设置：同一个 `settings.json`（`diskwhy-cli setup` 写的就是它）。
//!
//! 命令行多要一个字段：AI 觉得能不能删（`llm::OPINION_PROMPT_EXTRA`，存在 `AiNote.delete`）。**只是意见**：
//! 这些项的档位还是“未知”，不进清理候选，`clean` / `auto` 永远不动它们。
//!
//! 总时间预算（默认 90 秒，`--ai-budget`）：到点就停（正在等的请求按剩下的时间超时），没问到的下次扫描接着问。
//! 列出来的项 = 不看缓存时会挑的那 40 项（问过的直接用缓存里的答案），所以重复扫描只问新出现的路径。

use crate::agent::Ticker;
use diskwhy_core::explain::ai_batch::{run_batch, BatchConfig, BatchEnd};
use diskwhy_core::explain::ai_store::{AiStore, AI_MAX_ITEMS, AI_MIN_BYTES};
use diskwhy_core::explain::llm::{self, AskError, MSG_NOT_FOUND};
use diskwhy_core::explain::{ai_candidates, AiNote, ExplainCtx, Target};
use diskwhy_core::view::{find_node, human_bytes};
use diskwhy_core::Node;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// AI 识别的默认总时间预算（秒）。
pub const DEFAULT_AI_BUDGET_SECS: u64 = 90;

/// 剩下的时间不到这么多就不再发新请求（发出去也等不到回答）。
const MIN_REQUEST_SECS: u64 = 3;

/// 没配置 AI 时 stderr 上的一行提示。
pub const SETUP_HINT: &str = "提示：AI 识别没打开，规则不认识的大文件夹只能标“未知”。运行 `diskwhy-cli setup` 配置（智谱 GLM 免费）。";

/// 一条 AI 推测（JSON 输出）。
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct AiOut {
    /// 这是什么（一句话）。
    pub what: String,
    /// 可能属于哪个软件（不知道为空）。
    pub owner: String,
    pub why: String,
    /// 删了会怎样。
    pub lose: String,
    /// 0 ~ 0.9（AI 推测永远不算确认）。
    pub confidence: f32,
    /// AI 觉得能不能删：yes / no / unsure；unknown = 这条是桌面版问的、没问这个。
    pub safe_to_delete: &'static str,
    pub model: String,
    /// 问的日期 YYYY-MM-DD（UTC）。
    pub asked_on: String,
    /// true = 以前问过、这次直接用缓存里的答案（没发请求）。
    pub cached: bool,
    /// 固定的一句话：这只是推测，档位不变，DiskWhy 不会自动清理它。
    pub note: &'static str,
}

/// 固定说明（`AiOut.note`）。
pub const AI_NOTE: &str = "AI 推测，不是确认：只发送了名字、位置（用户名已隐去）、大小和日期，没有文件内容；档位仍是“未知”，DiskWhy 不会自动清理它，删之前请自己核实。";

/// 规则不认识的一个大项（JSON 输出）。
#[derive(Serialize, Clone, Debug)]
pub struct AiItem {
    pub path: String,
    pub bytes: u64,
    /// 固定 "unknown"：AI 的说法不改变档位。
    pub tier: &'static str,
    /// AI 的推测；没问到（超时间预算 / 失败 / AI 没开）时为 null。
    pub ai: Option<AiOut>,
    /// 这一项为什么没有答案（失败原因 / 没来得及问）。
    pub ai_error: Option<String>,
}

/// AI 识别的整体情况（JSON 输出）。
#[derive(Serialize, Clone, Debug, Default)]
pub struct AiSummary {
    /// disabled（--no-ai）/ not_configured（没配置或关着）/ nothing_to_ask（没有规则不认识的大项）/
    /// done（都有答案了，个别可能失败）/ partial（时间预算用完，剩下的下次再问）/ stopped（配置错误或连续失败，整批停下，见 error）
    pub status: &'static str,
    pub provider: Option<String>,
    pub model: Option<String>,
    /// 列出的大项个数（= ai_items 的长度）。
    pub items: usize,
    /// 这次发了请求去问的项数（含失败的）。
    pub asked: usize,
    /// 这次新问到的。
    pub answered: usize,
    /// 以前问过、直接用缓存的。
    pub from_cache: usize,
    pub failed: usize,
    /// 整批停下的原因（短中文，如“密钥不对”）。
    pub error: Option<String>,
    pub budget_secs: u64,
    pub elapsed_ms: u64,
    /// 给人看的提示（没配置时提示运行 setup）。
    pub hint: Option<String>,
}

pub struct AiRun {
    pub summary: AiSummary,
    pub items: Vec<AiItem>,
}

/// 自动识别的门槛（100 MB）。测试用（只在 debug 构建里）：`DISKWHY_TEST_AI_MIN_BYTES=<字节>` 可以调低（和界面壳同一个变量）。
#[cfg(debug_assertions)]
pub fn ai_min_bytes() -> u64 {
    std::env::var("DISKWHY_TEST_AI_MIN_BYTES").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(AI_MIN_BYTES)
}

#[cfg(not(debug_assertions))]
pub fn ai_min_bytes() -> u64 {
    AI_MIN_BYTES
}

/// AiNote → JSON 输出。
pub fn ai_out(n: &AiNote, cached: bool) -> AiOut {
    AiOut {
        what: n.what.clone(),
        owner: n.owner.clone(),
        why: n.why.clone(),
        lose: n.lose.clone(),
        confidence: n.confidence,
        safe_to_delete: match n.delete.as_str() {
            "yes" => "yes",
            "no" => "no",
            "unsure" => "unsure",
            _ => "unknown",
        },
        model: n.model.clone(),
        asked_on: n.at.clone(),
        cached,
        note: AI_NOTE,
    }
}

/// 给人看的一行：“是什么（软件）· AI 觉得：… · 把握 60%”。
pub fn ai_line(a: &AiOut) -> String {
    let opinion = match a.safe_to_delete {
        "yes" => "AI 觉得可以删",
        "no" => "AI 觉得别删",
        "unsure" => "AI 拿不准能不能删",
        _ => "没问能不能删",
    };
    let owner = if a.owner.trim().is_empty() { String::new() } else { format!("（{}）", a.owner.trim()) };
    format!("{}{owner} · {opinion} · 把握 {:.0}%", a.what.trim(), a.confidence * 100.0)
}

/// 现在的设置对应哪家服务商（预设 id，没有就 custom）。
pub fn provider_label(s: &llm::LlmSettings) -> String {
    llm::preset_for_url(&s.base_url).map(|p| p.id.to_string()).unwrap_or_else(|| "custom".into())
}

/// 规则不认识的大项（不看缓存时会挑的那些）：(路径, 占用)，从大到小。
pub fn big_unknowns(tree: &Node, ctx: &ExplainCtx) -> Vec<(String, u64)> {
    let mut probe = ctx.clone();
    probe.ai = Arc::new(AiStore::memory());
    ai_candidates(tree, &probe, ai_min_bytes(), AI_MAX_ITEMS)
}

/// 扫描完的 AI 识别。`enabled = false`（--no-ai）时什么都不问；没配置时只给提示。
/// 问到的答案写进 `ctx.ai`（落盘到 ai-cache.json）。
pub fn identify(tree: &Node, ctx: &ExplainCtx, enabled: bool, budget: Duration, t: &Ticker) -> AiRun {
    identify_with(tree, ctx, enabled, budget, &BatchConfig::default(), t)
}

/// 同 [`identify`]，批量的节奏可换（测试用很短的等待）。
pub fn identify_with(tree: &Node, ctx: &ExplainCtx, enabled: bool, budget: Duration, cfg: &BatchConfig, t: &Ticker) -> AiRun {
    let start = Instant::now();
    let s = &ctx.settings;
    let mut sum = AiSummary { budget_secs: budget.as_secs(), ..Default::default() };
    if !enabled {
        sum.status = "disabled";
        return AiRun { summary: sum, items: Vec::new() };
    }
    if !s.usable() {
        sum.status = "not_configured";
        sum.hint = Some(if s.enabled && s.missing_key() {
            "提示：AI 识别打开了但没填密钥。运行 `diskwhy-cli setup` 重新配置。".to_string()
        } else {
            SETUP_HINT.to_string()
        });
        return AiRun { summary: sum, items: Vec::new() };
    }
    sum.provider = Some(provider_label(s));
    sum.model = Some(s.model.trim().to_string());

    let list = big_unknowns(tree, ctx);
    sum.items = list.len();
    if list.is_empty() {
        sum.status = "nothing_to_ask";
        sum.elapsed_ms = start.elapsed().as_millis() as u64;
        return AiRun { summary: sum, items: Vec::new() };
    }
    let cached: Vec<bool> = list.iter().map(|(p, _)| ctx.ai.contains(p)).collect();
    sum.from_cache = cached.iter().filter(|c| **c).count();
    let to_ask: Vec<(String, u64)> = list.iter().zip(&cached).filter(|(_, c)| !**c).map(|(x, _)| x.clone()).collect();

    let errors: Mutex<HashMap<String, String>> = Mutex::new(HashMap::new());
    let asked: Mutex<std::collections::HashSet<String>> = Mutex::new(Default::default());
    let mut end = BatchEnd::Finished;
    let mut out_of_time = false;
    if !to_ask.is_empty() {
        t.note(&format!(
            "AI: identifying {} big folder(s) the rules don't know ({} already known from cache; budget {} s) ...",
            to_ask.len(),
            sum.from_cache,
            budget.as_secs()
        ));
        let deadline = start + budget;
        let cancel = AtomicBool::new(false);
        let done = AtomicBool::new(false);
        let (st, e) = std::thread::scope(|sc| {
            // 看门狗：到点置取消标记（run_batch 的等待 / 两项之间都看它）
            sc.spawn(|| {
                while !done.load(Ordering::SeqCst) {
                    if Instant::now() >= deadline {
                        cancel.store(true, Ordering::SeqCst);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            });
            let r = run_batch(
                &to_ask,
                cfg,
                &cancel,
                &ctx.ai,
                |path| {
                    let now = Instant::now();
                    if now + Duration::from_secs(MIN_REQUEST_SECS) >= deadline {
                        return Err(AskError::cancelled());
                    }
                    let left = deadline - now;
                    let Some((chain, node)) = find_node(tree, path) else {
                        return Err(AskError::skip(MSG_NOT_FOUND, "扫描结果里没有这一项"));
                    };
                    let target = Target { node, path, parent: chain.last().copied(), ancestors: &chain };
                    let input = llm::build_input(&target);
                    asked.lock().unwrap().insert(path.to_lowercase());
                    let r = llm::ask_input_opts(&input, node.allocated, &ctx.settings, left.min(llm::ASK_TIMEOUT), true);
                    if let Err(e) = &r {
                        errors.lock().unwrap().insert(path.to_lowercase(), e.message.clone());
                    }
                    r
                },
                |st| t.tick(|| format!("AI {}/{} answered, {} failed", st.done - st.failed, st.total, st.failed)),
                |_, _| {},
            );
            done.store(true, Ordering::SeqCst);
            r
        });
        t.done();
        sum.failed = st.failed;
        out_of_time = cancel.load(Ordering::SeqCst) || matches!(e, BatchEnd::Cancelled);
        end = e;
    }
    let errors = errors.into_inner().unwrap();
    sum.asked = asked.into_inner().unwrap().len();
    let mut items = Vec::with_capacity(list.len());
    for ((path, bytes), was_cached) in list.iter().zip(&cached) {
        let note = ctx.ai.get(path);
        if note.is_some() && !was_cached {
            sum.answered += 1;
        }
        let ai_error = if note.is_some() {
            None
        } else {
            Some(errors.get(&path.to_lowercase()).cloned().unwrap_or_else(|| match &end {
                BatchEnd::Stopped(m) => format!("没有问：AI 识别停下了（{m}）"),
                _ if out_of_time => "没来得及问（超过时间预算），下次扫描会接着问".to_string(),
                _ => "没有答案".to_string(),
            }))
        };
        items.push(AiItem { path: path.clone(), bytes: *bytes, tier: "unknown", ai: note.as_ref().map(|n| ai_out(n, *was_cached)), ai_error });
    }
    sum.status = match &end {
        BatchEnd::Stopped(m) => {
            sum.error = Some(m.clone());
            "stopped"
        }
        _ if items.iter().any(|i| i.ai.is_none()) && out_of_time => "partial",
        _ => "done",
    };
    sum.elapsed_ms = start.elapsed().as_millis() as u64;
    AiRun { summary: sum, items }
}

/// 人看的输出：规则不认识的大项 + AI 的推测。
pub fn print_ai(s: &AiSummary, items: &[AiItem]) {
    match s.status {
        "disabled" | "not_configured" => return,
        "nothing_to_ask" => {
            println!();
            println!("AI 识别：没有规则不认识的大文件夹，不用问。");
            return;
        }
        _ => {}
    }
    println!();
    println!("规则不认识的大文件夹（AI 的推测仅供参考，DiskWhy 不会自动清它们）");
    for it in items {
        println!("  {:>10}  {}", human_bytes(it.bytes), it.path);
        match (&it.ai, &it.ai_error) {
            (Some(a), _) => println!("              AI: {}", ai_line(a)),
            (None, Some(e)) => println!("              AI: {e}"),
            (None, None) => {}
        }
    }
    let mut tail = format!(
        "AI（{} / {}）：新认出 {} 个，用缓存 {} 个，失败 {} 个，用时 {:.1} 秒",
        s.provider.as_deref().unwrap_or("-"),
        s.model.as_deref().unwrap_or("-"),
        s.answered,
        s.from_cache,
        s.failed,
        s.elapsed_ms as f64 / 1000.0
    );
    match s.status {
        "partial" => tail.push_str("；时间到了，剩下的下次扫描接着问"),
        "stopped" => tail.push_str(&format!("；停下了：{}", s.error.as_deref().unwrap_or("?"))),
        _ => {}
    }
    println!("{tail}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(delete: &str) -> AiNote {
        AiNote { what: "某软件的缓存".into(), owner: "某软件".into(), confidence: 0.6, model: "m".into(), at: "2026-12-04".into(), delete: delete.into(), ..Default::default() }
    }

    #[test]
    fn opinion_mapping() {
        assert_eq!(ai_out(&note("yes"), false).safe_to_delete, "yes");
        assert_eq!(ai_out(&note("no"), false).safe_to_delete, "no");
        assert_eq!(ai_out(&note("unsure"), true).safe_to_delete, "unsure");
        assert_eq!(ai_out(&note(""), true).safe_to_delete, "unknown");
        let l = ai_line(&ai_out(&note("yes"), false));
        assert!(l.contains("某软件的缓存（某软件）") && l.contains("可以删") && l.contains("60%"), "{l}");
    }
}
