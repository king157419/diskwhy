//! `diskwhy-cli auto`：后台自动优化（一句话：DiskWhy 自己看着 C 盘，能自己做的自己做，要紧的事才打扰你）。
//!
//! 一次运行：
//! 1. 扫描（只读）+ 分析（和 `scan` 一样）；扫描结果照样存成快照，之后的 `clean` 能直接用。
//! 2. AI 识别规则不认识的大文件夹（配置了才做，和 `scan` 同一套，见 [`crate::ai`]）。
//! 3. 增长监视：把 ≥ 200 MB 的文件夹（扫描根往下最多 10 层、最多 3000 个）的大小记进 `<数据目录>\auto\history.json`，
//!    和 7 天内最早的那次比，涨了 ≥ 1 GB（`--growth-gb`）的报出来：路径、涨了多少、规则 / AI 说它是什么，
//!    里面有一大堆名字相同只差编号的子文件夹时也点出来（真实案例：Claude 桌面版悄悄攒了 989 个
//!    `claude-code-sessions.manualbak.*`，12.5 GB）。上下级一起涨的只报最深的那个（下级占了上级涨幅的 80% 以上时不再报上级）。
//! 4. 自动清理：**只**处理 safe 档（和 `clean --safe` 同一份候选），**只**挪进另一块固定盘上的暂存区
//!    （`<盘>\DiskWhy暂存区\<批次>`，和桌面版同一个地方，7 天内可在桌面版还原），走和 `clean` 一样的
//!    计划 → 预检（占用 / 正在运行 / 30 分钟内改过 / 云文件 …都跳过）→ 执行。不直接删、不进回收站（回收站不腾 C 盘）、
//!    review / keep / 未知一律不碰。暂存区默认放在系统盘以外、剩余空间最多的那块固定盘（放下之后还要剩 5 GB），
//!    `--stash-dir` 可指定（必须和要清理的盘不是同一块）；没有别的固定盘就不清理，只报告。
//! 5. 清掉 `auto` 自己挪进暂存区、已经超过 7 天的批次（只认 `<数据目录>\auto\stash-batches.json` 里记的；
//!    桌面版 / `clean --to stash` 放进去的批次不碰）。
//! 6. 报告写进 `<数据目录>\auto\last-report.json`（`diskwhy-cli status` 读它）。
//! 7. 有要紧的事才弹 Windows 通知：清理后剩余空间低于 `--threshold-gb`（默认 10）、有文件夹一周涨了很多、这次腾出 ≥ 1 GB。
//!    通知的做法：起一个不带窗口的 Windows PowerShell，用 WinRT 的 ToastNotificationManager 弹（借用 Windows PowerShell
//!    自己的 AppUserModelID，通知上显示“Windows PowerShell”；不加任何依赖）。`--quiet-notify` 不弹；预演（`--dry-run`）不弹。
//!
//! `--dry-run`：扫描、AI、增长对比照做（历史和报告照写，都是 DiskWhy 自己的文件），清理和清暂存区只预演、不动任何文件。
//! `--no-clean`：不清理也不清暂存区（连预演都不做）。
//! 同一时间只允许一个 `auto` 在跑（`auto.lock`，进程退出自动释放）。

use crate::agent::{
    self, absolute, analyze, emit_json, group_of, pick_stash_with_margin, refused, resolve_root, run_scan, save_cache, select, usage, Analysis, CmdResult,
    Opts, Ticker, EXIT_OK, EXIT_PARTIAL, EXIT_REFUSED,
};
use crate::ai::{self, AiItem, AiOut, AiSummary};
use crate::schedule;
use diskwhy_core::action::log::ActionLog;
use diskwhy_core::action::perf::PerfModel;
use diskwhy_core::action::quarantine::{self, Manifest};
use diskwhy_core::action::runstate::RunState;
use diskwhy_core::action::{self, Dest, ExecOptions, PlanRequest, PreflightOptions, Progress, Strategy};
use diskwhy_core::explain::{explain, llm, Source, Target, Tier};
use diskwhy_core::scan::{normalize_root, volume_root_of};
use diskwhy_core::view::{find_node, human_bytes};
use diskwhy_core::{Node, NodeKind, ScanResult};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const GIB: u64 = 1 << 30;
/// 剩余空间低于这么多（GB）就提醒。
pub const DEFAULT_THRESHOLD_GB: f64 = 10.0;
/// 一个文件夹 7 天内涨了这么多（GB）就报。
pub const DEFAULT_GROWTH_GB: f64 = 1.0;
/// 和多少天内最早的那次比。
pub const GROWTH_WINDOW_DAYS: i64 = 7;
/// 记大小的文件夹门槛。
pub const TRACK_MIN_BYTES: u64 = 200 << 20;
/// 从扫描根往下最多看几层。
pub const TRACK_MAX_DEPTH: usize = 10;
/// 每次最多记多少个文件夹（按大小取前面的）。
pub const TRACK_CAP: usize = 3000;
/// 历史里留多少天、最多几次。
pub const HISTORY_KEEP_DAYS: i64 = GROWTH_WINDOW_DAYS + 1;
pub const HISTORY_MAX_RUNS: usize = 40;
/// 最多报几个增长的文件夹。
pub const MAX_ALERTS: usize = 10;
/// 暂存区那块盘放下之后至少还要剩这么多。
pub const STASH_MARGIN: u64 = 5 * GIB;
/// 腾出这么多才算“值得通知”。
pub const NOTIFY_FREED_MIN: u64 = GIB;
/// 下级的涨幅加起来占上级的这么多（%）以上，上级就不单独报了。
const NESTED_EXPLAINED_PCT: u64 = 80;

/// Windows PowerShell 自己的 AppUserModelID（借它弹通知，不用注册自己的快捷方式）。
pub const TOAST_AUMID: &str = "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";
/// 设了这个环境变量（任意非空值）就不弹通知（测试用；报告里记成 suppressed）。
pub const NO_TOAST_ENV: &str = "DISKWHY_NO_TOAST";

/// 记大小的门槛。测试用（只在 debug 构建里）：`DISKWHY_TEST_GROWTH_MIN_BYTES=<字节>` 可以调低。
#[cfg(debug_assertions)]
fn track_min_bytes() -> u64 {
    std::env::var("DISKWHY_TEST_GROWTH_MIN_BYTES").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(TRACK_MIN_BYTES)
}

#[cfg(not(debug_assertions))]
fn track_min_bytes() -> u64 {
    TRACK_MIN_BYTES
}

fn gb_to_bytes(gb: f64) -> u64 {
    (gb * GIB as f64).round().max(0.0) as u64
}

/// `<数据目录>\auto`。
pub fn auto_dir() -> Option<PathBuf> {
    llm::app_data_dir().map(|d| d.join("auto"))
}

pub fn report_path() -> Option<PathBuf> {
    auto_dir().map(|d| d.join("last-report.json"))
}

fn now() -> i64 {
    diskwhy_core::explain::now_unix()
}

/// 写文件：先写临时文件再改名。
fn write_atomic(p: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("建不了 {}：{e}", d.display()))?;
    }
    let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("写 {} 失败：{e}", tmp.display()))?;
    std::fs::rename(&tmp, p).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("写 {} 失败：{e}", p.display())
    })
}

// ───────────────────────── 增长监视 ─────────────────────────

/// 一次运行记下的文件夹大小。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct HistRun {
    pub at: i64,
    #[serde(default)]
    pub free_bytes: u64,
    /// 路径（原大小写）→ 占用字节。
    #[serde(default)]
    pub folders: BTreeMap<String, u64>,
}

/// `history.json`：扫描根（小写）→ 每次运行。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct History {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub roots: BTreeMap<String, Vec<HistRun>>,
}

impl History {
    pub fn load(p: &Path) -> History {
        std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn runs(&self, root: &str) -> &[HistRun] {
        self.roots.get(&root.to_lowercase()).map(|v| v.as_slice()).unwrap_or(&[])
    }

    /// 记一次；只留最近 [`HISTORY_KEEP_DAYS`] 天、最多 [`HISTORY_MAX_RUNS`] 次。
    pub fn push(&mut self, root: &str, run: HistRun) {
        let at = run.at;
        let v = self.roots.entry(root.to_lowercase()).or_default();
        v.push(run);
        v.retain(|r| r.at >= at - HISTORY_KEEP_DAYS * 86_400 && r.at <= at);
        v.sort_by_key(|r| r.at);
        if v.len() > HISTORY_MAX_RUNS {
            let extra = v.len() - HISTORY_MAX_RUNS;
            v.drain(..extra);
        }
        self.version = 1;
    }

    pub fn save(&self, p: &Path) -> Result<(), String> {
        write_atomic(p, &serde_json::to_vec(self).map_err(|e| e.to_string())?)
    }
}

/// 扫描树里要记大小的文件夹：≥ `min` 字节，扫描根往下最多 `max_depth` 层，按大小取前 `cap` 个（扫描根本身不算；
/// 商店应用映射的另一侧、没跟随的链接不算——它们的空间记在别处）。
pub fn collect_folders(tree: &Node, min: u64, max_depth: usize, cap: usize) -> BTreeMap<String, u64> {
    fn walk(n: &Node, depth: usize, min: u64, max_depth: usize, out: &mut Vec<(String, u64)>) {
        for c in &n.children {
            if c.kind != NodeKind::Dir || c.mapped || c.reparse_skipped || c.allocated < min.max(1) {
                continue;
            }
            out.push((c.path.clone(), c.allocated));
            if depth + 1 < max_depth {
                walk(c, depth + 1, min, max_depth, out);
            }
        }
    }
    let mut v = Vec::new();
    walk(tree, 0, min, max_depth, &mut v);
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.truncate(cap);
    v.into_iter().collect()
}

/// 对比的基准：`now` 之前 `window_days` 天内最早的那次。
pub fn pick_baseline(runs: &[HistRun], now: i64, window_days: i64) -> Option<&HistRun> {
    runs.iter().filter(|r| r.at >= now - window_days * 86_400 && r.at < now).min_by_key(|r| r.at)
}

/// 涨了多少（还没解释）。
#[derive(Debug, Clone, PartialEq)]
pub struct RawGrowth {
    pub path: String,
    /// 基准里的大小；基准里没记（当时不到门槛或还没有）为 None，按 0 算涨幅。
    pub before: Option<u64>,
    pub now: u64,
    pub growth: u64,
}

/// 和基准比，涨了 ≥ `threshold` 的文件夹；上下级一起涨的只留最深的（见文件头）；按涨幅从大到小。
pub fn growth_alerts(base: &HistRun, cur: &BTreeMap<String, u64>, threshold: u64) -> Vec<RawGrowth> {
    let before: HashMap<String, u64> = base.folders.iter().map(|(k, v)| (k.to_lowercase(), *v)).collect();
    let mut raw: Vec<RawGrowth> = cur
        .iter()
        .filter_map(|(p, &n)| {
            let b = before.get(&p.to_lowercase()).copied();
            let g = n.saturating_sub(b.unwrap_or(0));
            (threshold > 0 && g >= threshold).then(|| RawGrowth { path: p.clone(), before: b, now: n, growth: g })
        })
        .collect();
    // 深的先看：下级已经解释了上级大部分涨幅时，上级不再单独报
    raw.sort_by(|a, b| depth(&b.path).cmp(&depth(&a.path)).then_with(|| b.growth.cmp(&a.growth)));
    let mut kept: Vec<RawGrowth> = Vec::new();
    for a in raw {
        let pre = format!("{}\\", a.path.trim_end_matches('\\').to_lowercase());
        let by_children: u64 = kept.iter().filter(|k| k.path.to_lowercase().starts_with(&pre)).map(|k| k.growth).sum();
        if (by_children as u128) * 100 < (a.growth as u128) * NESTED_EXPLAINED_PCT as u128 {
            kept.push(a);
        }
    }
    kept.sort_by(|a, b| b.growth.cmp(&a.growth).then_with(|| a.path.cmp(&b.path)));
    kept
}

fn depth(p: &str) -> usize {
    p.split('\\').filter(|s| !s.is_empty()).count()
}

/// 名字里的每一串数字换成 `*`（`manualbak.1733212345678` → `manualbak.*`）。
fn name_pattern(name: &str) -> String {
    let mut o = String::with_capacity(name.len());
    let mut in_digits = false;
    for c in name.chars() {
        if c.is_ascii_digit() {
            if !in_digits {
                o.push('*');
            }
            in_digits = true;
        } else {
            o.push(c);
            in_digits = false;
        }
    }
    o
}

/// 一个文件夹里有一大堆名字相同、只差编号的子项（≥ 10 个）：(模式, 个数, 合计字节)，取合计最大的那一种。
pub fn repeated_children(n: &Node) -> Option<(String, usize, u64)> {
    let mut m: HashMap<String, (usize, u64)> = HashMap::new();
    for c in &n.children {
        if c.kind == NodeKind::Rest || !c.name.chars().any(|ch| ch.is_ascii_digit()) {
            continue;
        }
        let e = m.entry(name_pattern(&c.name)).or_default();
        e.0 += 1;
        e.1 += c.allocated;
    }
    m.into_iter().filter(|(_, (k, _))| *k >= 10).max_by(|a, b| a.1 .1.cmp(&b.1 .1).then_with(|| b.0.cmp(&a.0))).map(|(p, (k, b))| (p, k, b))
}

/// 增长报警（JSON 输出）。
#[derive(Serialize, Clone, Debug)]
pub struct GrowthAlert {
    pub path: String,
    pub bytes_now: u64,
    /// 基准时的大小；基准里没记（当时不到 200 MB 或还不存在）为 null。
    pub bytes_before: Option<u64>,
    pub growth_bytes: u64,
    /// 基准的时间（Unix 秒）。
    pub since: i64,
    /// safe / review / keep / unknown（规则 / 启发式的判断；AI 不改变它）。
    pub tier: &'static str,
    /// rule / heuristic / unknown
    pub source: &'static str,
    pub rule_id: Option<String>,
    pub owner: Option<String>,
    pub what: String,
    /// 规则不认识、问过 AI 时的推测。
    pub ai: Option<AiOut>,
    /// 里面一大堆同名只差编号的子项（“里面有 989 个 claude-code-sessions.manualbak.*（共 12.5 GB）”）。
    pub hint: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct GrowthOut {
    pub window_days: i64,
    pub threshold_bytes: u64,
    /// 这次记下大小的文件夹个数。
    pub tracked_folders: usize,
    /// 对比的基准时间（没有可比的为 null）。
    pub baseline_at: Option<i64>,
    pub alerts: Vec<GrowthAlert>,
    pub note: Option<String>,
}

fn explain_alert(g: &RawGrowth, since: i64, r: &ScanResult, a: &Analysis) -> GrowthAlert {
    let mut out = GrowthAlert {
        path: g.path.clone(),
        bytes_now: g.now,
        bytes_before: g.before,
        growth_bytes: g.growth,
        since,
        tier: "unknown",
        source: "unknown",
        rule_id: None,
        owner: None,
        what: String::new(),
        ai: None,
        hint: None,
    };
    if let Some((chain, node)) = find_node(&r.tree, &g.path) {
        let t = Target { node, path: &node.path, parent: chain.last().copied(), ancestors: &chain };
        let e = explain(&t, &a.ctx);
        out.tier = if e.is_unknown() { "unknown" } else { agent::tier_str(e.tier) };
        match &e.source {
            Source::Rule { id, .. } => {
                out.source = "rule";
                out.rule_id = Some(id.clone());
            }
            Source::Heuristic { .. } => out.source = "heuristic",
            _ => {}
        }
        out.owner = e.owner.clone();
        out.what = e.what.clone();
        out.ai = e.ai.as_ref().or(a.ctx.ai.get(&g.path).as_ref()).map(|n| ai::ai_out(n, true));
        out.hint = repeated_children(node).map(|(p, k, b)| format!("里面有 {k} 个 {p}（共 {}）", gb1(b)));
    }
    out
}

// ───────────────────────── 自动清理 ─────────────────────────

/// `auto` 自己放进暂存区的批次（只清这些）。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct StashIndex {
    #[serde(default)]
    pub batches: Vec<StashRec>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct StashRec {
    pub batch_id: String,
    pub manifest_path: String,
    pub dest_root: String,
    pub created_at: i64,
}

impl StashIndex {
    pub fn load(p: &Path) -> StashIndex {
        std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self, p: &Path) -> Result<(), String> {
        write_atomic(p, &serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?)
    }
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct CleanItem {
    pub id: Option<String>,
    pub label: Option<String>,
    pub path: String,
    /// 预演：会挪走的字节；执行：实际挪走的字节。
    pub bytes: u64,
    pub files: usize,
    pub skipped_files: usize,
    pub skipped_bytes: u64,
    /// 整项没动的原因。
    pub blocked: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct AutoClean {
    /// executed / dry_run / skipped（--no-clean、没有别的盘放暂存区…，见 reason）/ nothing_to_clean / blocked（预检不让做，见 warnings）
    pub status: &'static str,
    pub reason: Option<String>,
    /// 暂存区的根（批次在 `<它>\DiskWhy暂存区\<批次>`）。
    pub stash_dir: Option<String>,
    pub keep_days: i64,
    /// 选中的 safe 档候选 id。
    pub selected: Vec<String>,
    pub items: Vec<CleanItem>,
    pub stashed_bytes: u64,
    pub stashed_files: usize,
    pub skipped_files: usize,
    pub skipped_bytes: u64,
    pub failed_files: usize,
    /// 源盘实际腾出的空间（执行时）。
    pub freed_bytes: u64,
    pub batch_id: Option<String>,
    pub manifest_path: Option<String>,
    pub warnings: Vec<String>,
}

fn clean_skipped(reason: impl Into<String>) -> AutoClean {
    AutoClean { status: "skipped", reason: Some(reason.into()), keep_days: quarantine::KEEP_DAYS, ..Default::default() }
}

fn auto_clean(r: &mut ScanResult, a: &Analysis, root: &str, o: &Opts, t: &Ticker, idx_path: &Path, errors: &mut Vec<String>) -> AutoClean {
    let sel = select(&a.cands, &a.ctx, true, &[], None);
    let mut out = AutoClean { keep_days: quarantine::KEEP_DAYS, ..Default::default() };
    out.selected = sel.groups.iter().map(|(i, _)| a.cands[*i].key.clone()).collect();
    if sel.groups.is_empty() {
        out.status = "nothing_to_clean";
        out.reason = Some("没有可放心清理（safe 档）的东西".into());
        return out;
    }
    let need: u64 = sel.groups.iter().map(|(i, _)| a.cands[*i].deletable_bytes).sum();
    let src_vol = volume_root_of(root).unwrap_or_default();
    // 暂存区：必须在另一块盘上（同一块盘挪过去不腾空间）
    let dest_root = match &o.stash_dir {
        Some(d) => {
            let d = normalize_root(&absolute(d));
            let dv = volume_root_of(&d).unwrap_or_default();
            if dv.is_empty() {
                return clean_skipped(format!("--stash-dir '{d}' 不是本机带盘符的路径"));
            }
            if dv.eq_ignore_ascii_case(&src_vol) {
                return clean_skipped(format!("暂存区 {d} 和要清理的东西都在 {src_vol}：挪过去不腾空间，所以没有清理"));
            }
            if !o.dry_run {
                if let Err(e) = std::fs::create_dir_all(&d) {
                    return clean_skipped(format!("建不了暂存区 {d}：{e}"));
                }
            }
            d
        }
        None => match pick_stash_with_margin(root, need, STASH_MARGIN, !o.dry_run) {
            Ok(d) => d,
            Err(_) => {
                return clean_skipped(format!(
                    "没有别的固定盘能放暂存区（要 {src_vol} 和系统盘以外、放下 {} 后还剩 5 GB 的盘），所以没有清理；可以用 --stash-dir 指定",
                    gb1(need)
                ))
            }
        },
    };
    out.stash_dir = Some(dest_root.clone());

    let mut reqs: Vec<PlanRequest> = Vec::new();
    let mut map: Vec<(String, String, bool)> = Vec::new();
    for (i, _) in &sel.groups {
        let g = &a.cands[*i];
        for p in g.paths.iter().filter(|p| p.deletable) {
            reqs.push(PlanRequest { path: p.path.clone(), expect_rule: g.rule_id.clone() });
            map.push((normalize_root(&p.path).to_lowercase(), g.key.clone(), false));
        }
    }
    let mut plan = action::build_plan_quick(r, &a.ctx, &a.protector, &reqs, Strategy::Quarantine { dest_root: dest_root.clone() });
    // safe 档也进暂存区（不直接删）
    plan.safe_direct = false;
    for item in plan.items.iter_mut() {
        if item.blocked.is_none() && (item.tier != Tier::Safe || item.forced) {
            item.blocked = Some("自动清理只处理可放心清理（safe 档）的东西".into());
        }
    }
    t.note("Auto-clean: planning and preflight (in use, running programs, recent changes) ...");
    let prog = Arc::new(Progress::default());
    let done = AtomicBool::new(false);
    let rep = std::thread::scope(|s| {
        let (pr, tk, dn) = (&prog, t, &done);
        s.spawn(move || {
            while !dn.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
                let v = pr.view();
                tk.tick(|| format!("[{}] {} dirs, {} entries, checked {}/{}", v.phase, v.dirs, v.entries, v.checked, v.to_check));
            }
        });
        action::enumerate_plan(&mut plan, &prog);
        let rep = action::preflight_with(&mut plan, &a.protector, &PreflightOptions::default(), &prog);
        done.store(true, Ordering::Relaxed);
        rep
    });
    t.done();
    let label_of = |id: &Option<String>| id.as_ref().and_then(|k| a.cands.iter().find(|g| &g.key == k)).map(|g| g.name.clone());
    out.warnings = rep.warnings.iter().map(|w| format!("{}{}", if w.blocking { "[不让做] " } else { "" }, w.message)).collect();
    let preview_items: Vec<CleanItem> = rep
        .items
        .iter()
        .map(|it| {
            let id = group_of(&it.path, &map).map(|x| x.0);
            CleanItem {
                label: label_of(&id),
                id,
                path: it.path.clone(),
                bytes: if it.blocked.is_some() { 0 } else { it.will_delete_bytes },
                files: if it.blocked.is_some() { 0 } else { it.will_delete_count },
                skipped_files: it.skipped_count,
                skipped_bytes: it.skipped_bytes,
                blocked: it.blocked.clone(),
            }
        })
        .collect();
    debug_assert!(plan.items.iter().filter(|i| i.blocked.is_none()).all(|i| plan.dest_for(i) == Dest::Quarantine));
    if !rep.can_execute || rep.total_entries == 0 {
        out.status = if rep.total_entries == 0 { "nothing_to_clean" } else { "blocked" };
        out.reason = Some(if rep.total_entries == 0 { "预检后没有能挪的文件（都被占用 / 刚改过 / 跳过了）".into() } else { "预检不让做（见 warnings）".into() });
        out.items = preview_items;
        out.skipped_files = rep.total_skipped;
        out.skipped_bytes = rep.skipped_bytes;
        return out;
    }
    if o.dry_run {
        out.status = "dry_run";
        out.stashed_bytes = rep.by_dest.quarantine.bytes;
        out.stashed_files = rep.by_dest.quarantine.count;
        out.skipped_files = rep.total_skipped;
        out.skipped_bytes = rep.skipped_bytes;
        out.items = preview_items;
        return out;
    }
    let Some(log_path) = ActionLog::default_path() else {
        errors.push("找不到 DiskWhy 的数据文件夹，没有清理".into());
        return clean_skipped("找不到 DiskWhy 的数据文件夹（actions.log）");
    };
    let log = ActionLog::open(&log_path);
    let mut opts = ExecOptions::new(&log);
    opts.skip_locked = true;
    opts.perf = PerfModel::load_default();
    opts.perf_path = PerfModel::default_path();
    opts.run_state_path = RunState::default_path();
    t.note(&format!("Auto-clean: moving {} to the stash at {dest_root} ...", gb1(rep.by_dest.quarantine.bytes)));
    let res = action::execute(&plan, &a.protector, &opts, |p| {
        t.tick(|| format!("{}/{} entries, {} / {}", p.done, p.total, human_bytes(p.bytes_done), human_bytes(p.total_bytes)))
    });
    t.done();
    let report = match res {
        Ok(x) => x,
        Err(e) => {
            errors.push(format!("自动清理没能执行：{e}"));
            out.status = "blocked";
            out.reason = Some(format!("没能执行：{e}"));
            out.items = preview_items;
            return out;
        }
    };
    if report.by_dest.quarantine.count > 0 {
        quarantine::remember_root(&dest_root);
        if let Some(m) = &report.manifest_path {
            let mut idx = StashIndex::load(idx_path);
            idx.batches.push(StashRec { batch_id: report.batch_id.clone(), manifest_path: m.clone(), dest_root: dest_root.clone(), created_at: now() });
            if let Err(e) = idx.save(idx_path) {
                errors.push(format!("记不下这次的暂存批次（7 天后不会自动清掉它）：{e}"));
            }
        }
    }
    if !report.affected_dirs.is_empty() {
        let _ = action::refresh::refresh_dirs(r, &report.affected_dirs);
        let _ = save_cache(r);
    }
    out.status = "executed";
    out.stashed_bytes = report.by_dest.quarantine.bytes;
    out.stashed_files = report.by_dest.quarantine.count;
    out.skipped_files = report.skipped;
    out.skipped_bytes = report.skipped_bytes;
    out.failed_files = report.failed;
    out.freed_bytes = report.freed_bytes;
    out.batch_id = Some(report.batch_id.clone());
    out.manifest_path = report.manifest_path.clone();
    out.items = report
        .items
        .iter()
        .map(|i| {
            let id = group_of(&i.path, &map).map(|x| x.0);
            CleanItem {
                label: label_of(&id),
                id,
                path: i.path.clone(),
                bytes: i.ok_bytes,
                files: i.ok,
                skipped_files: i.skipped,
                skipped_bytes: i.skipped_bytes,
                blocked: i.blocked.clone(),
            }
        })
        .collect();
    if report.failed > 0 {
        errors.push(format!("自动清理有 {} 个文件没挪成功（详见 {}）", report.failed, report.log_path));
    }
    out
}

// ───────────────────────── 清掉超过 7 天的暂存批次 ─────────────────────────

#[derive(Serialize, Clone, Debug, Default)]
pub struct PurgedBatch {
    pub batch_id: String,
    pub manifest_path: String,
    pub created_at: i64,
    pub age_days: i64,
    pub bytes: u64,
    /// 真的删掉了（预演时 false）。
    pub removed: bool,
    pub error: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct PurgeOut {
    /// done / dry_run / skipped（--no-clean）/ nothing
    pub status: &'static str,
    pub batches: Vec<PurgedBatch>,
    /// 暂存区所在的盘腾出的空间（不是源盘）。
    pub freed_bytes: u64,
}

/// 清掉 `idx` 里记着的、超过 [`quarantine::KEEP_DAYS`] 天的批次。批次已经不在（被还原 / 手动清掉）的从记录里去掉。
pub fn purge_old(idx_path: &Path, dry_run: bool, now: i64, errors: &mut Vec<String>) -> PurgeOut {
    let mut idx = StashIndex::load(idx_path);
    let mut out = PurgeOut { status: if dry_run { "dry_run" } else { "done" }, ..Default::default() };
    let mut keep = Vec::new();
    // 真要清的时候才打开动作日志（预演 / 没有要清的不建 actions.log）
    let mut log: Option<Option<ActionLog>> = None;
    for rec in idx.batches.drain(..) {
        let mp = PathBuf::from(&rec.manifest_path);
        let Ok(m) = Manifest::load(&mp) else { continue }; // 不在了（还原了 / 清掉了）
        let age = (now - m.created_at).max(0) / 86_400;
        if age < quarantine::KEEP_DAYS {
            keep.push(rec);
            continue;
        }
        let bytes: u64 = m.entries.iter().filter(|e| e.status == "stored" || e.status == "restore_failed").map(|e| e.bytes).sum();
        let mut b = PurgedBatch { batch_id: m.batch_id.clone(), manifest_path: rec.manifest_path.clone(), created_at: m.created_at, age_days: age, bytes, ..Default::default() };
        if dry_run {
            keep.push(rec);
        } else {
            let lg = log.get_or_insert_with(|| ActionLog::default_path().map(|p| ActionLog::open(&p)));
            match lg.as_ref().map(|l| quarantine::purge(&mp, l)) {
                Some(Ok(p)) => {
                    b.removed = p.removed;
                    b.error = p.error.clone();
                    if p.removed {
                        out.freed_bytes += p.freed_bytes;
                    } else {
                        keep.push(rec);
                    }
                }
                Some(Err(e)) => {
                    b.error = Some(e.clone());
                    keep.push(rec);
                }
                None => {
                    b.error = Some("找不到 DiskWhy 的数据文件夹（actions.log）".into());
                    keep.push(rec);
                }
            }
            if let Some(e) = &b.error {
                errors.push(format!("清暂存批次 {} 没清干净：{e}", b.batch_id));
            }
        }
        out.batches.push(b);
    }
    idx.batches = keep;
    if out.batches.is_empty() {
        out.status = if dry_run { "dry_run" } else { "nothing" };
    }
    if !dry_run {
        if let Err(e) = idx.save(idx_path) {
            errors.push(format!("写不了暂存批次记录：{e}"));
        }
    }
    out
}

// ───────────────────────── 通知 ─────────────────────────

/// 一位小数的 GB（≥ 1 GB），否则整数 MB。
pub fn gb1(b: u64) -> String {
    if b >= GIB {
        format!("{:.1} GB", b as f64 / GIB as f64)
    } else if b >= 1 << 20 {
        format!("{} MB", b >> 20)
    } else {
        format!("{} KB", b >> 10)
    }
}

/// “一周”“3 天”“一天内”。
fn period_words(secs: i64) -> String {
    let d = secs as f64 / 86_400.0;
    if d >= 6.0 {
        "一周".into()
    } else if d >= 1.0 {
        format!("{} 天", d.round() as i64)
    } else {
        "一天内".into()
    }
}

/// 通知正文，例如 “C 盘剩 6.2 GB · 自动挪走 3.1 GB · 有 1 个文件夹一周涨了 12.5 GB”。
pub fn toast_text(drive_letter: &str, free_after: u64, stashed: u64, alerts: &[GrowthAlert], period_secs: i64) -> String {
    let mut parts = vec![format!("{drive_letter} 盘剩 {}", gb1(free_after))];
    if stashed >= 100 << 20 {
        parts.push(format!("自动挪走 {}", gb1(stashed)));
    }
    match alerts.len() {
        0 => {}
        1 => parts.push(format!("有 1 个文件夹{}涨了 {}", period_words(period_secs), gb1(alerts[0].growth_bytes))),
        n => parts.push(format!("有 {n} 个文件夹{}共涨了 {}", period_words(period_secs), gb1(alerts.iter().map(|a| a.growth_bytes).sum()))),
    }
    parts.join(" · ")
}

fn xml_escape(s: &str) -> String {
    schedule::xml_escape(s)
}

/// 弹通知的 PowerShell 脚本（WinRT ToastNotificationManager，借 Windows PowerShell 的 AUMID）。
pub fn toast_script(title: &str, body: &str) -> String {
    let xml = format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        xml_escape(title),
        xml_escape(body)
    );
    // PowerShell 单引号字符串里只有 ' 要写成 ''
    let q = |s: &str| s.replace('\'', "''");
    format!(
        "$ErrorActionPreference = 'Stop'\n\
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null\n\
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null\n\
$x = New-Object Windows.Data.Xml.Dom.XmlDocument\n\
$x.LoadXml('{}')\n\
$t = New-Object Windows.UI.Notifications.ToastNotification $x\n\
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{}').Show($t)\n",
        q(&xml),
        q(TOAST_AUMID)
    )
}

/// base64（标准字母表，带 =）。
pub fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::with_capacity(data.len().div_ceil(3) * 4);
    for ch in data.chunks(3) {
        let b = [ch[0], *ch.get(1).unwrap_or(&0), *ch.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        o.push(A[(n >> 18) as usize & 63] as char);
        o.push(A[(n >> 12) as usize & 63] as char);
        o.push(if ch.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        o.push(if ch.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    o
}

/// `powershell -EncodedCommand` 要的：脚本按 UTF-16 LE 编码再 base64。
pub fn encoded_command(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    base64(&bytes)
}

/// 弹一条通知：起一个不带窗口的 Windows PowerShell，最多等 30 秒。
pub fn send_toast(title: &str, body: &str) -> Result<(), String> {
    let root = std::env::var("SystemRoot").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "C:\\Windows".into());
    let ps = format!("{}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe", root.trim_end_matches('\\'));
    let mut c = std::process::Command::new(&ps);
    c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-EncodedCommand"])
        .arg(encoded_command(&toast_script(title, body)))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = c.spawn().map_err(|e| format!("起不来 PowerShell（{ps}）：{e}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => return Ok(()),
            Ok(Some(st)) => {
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    use std::io::Read;
                    let _ = e.read_to_string(&mut err);
                }
                let err: String = err.trim().chars().take(300).collect();
                return Err(format!("PowerShell 退出码 {}：{err}", st.code().unwrap_or(-1)));
            }
            Ok(None) if start.elapsed() > Duration::from_secs(30) => {
                let _ = child.kill();
                return Err("PowerShell 30 秒没弹出通知，放弃".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("等 PowerShell 失败：{e}")),
        }
    }
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct NotifyOut {
    /// 有要紧的事（见 reasons）。
    pub wanted: bool,
    /// low_space（清理后低于提醒线）/ growth（有文件夹涨了很多）/ freed（这次腾出 ≥ 1 GB）/ forced（--force-notify）
    pub reasons: Vec<&'static str>,
    pub text: String,
    pub sent: bool,
    /// 想弹但没弹的原因：--quiet-notify / dry_run / DISKWHY_NO_TOAST。
    pub suppressed: Option<&'static str>,
    pub error: Option<String>,
}

// ───────────────────────── 报告 ─────────────────────────

#[derive(Serialize, Clone, Debug, Default)]
pub struct ScanInfo {
    pub files: u64,
    pub dirs: u64,
    pub duration_ms: u64,
    pub inaccessible_dirs: u64,
    pub snapshot: Option<String>,
    /// 规则判为 safe / review 的可清字节（review 不会被自动清理，要 `clean --ids` 点名）。
    pub safe_cleanable_bytes: u64,
    pub review_cleanable_bytes: u64,
}

/// `auto --json` 的输出，也是 `last-report.json` 的内容（`schema = "diskwhy.auto/1"`）。
#[derive(Serialize, Clone, Debug, Default)]
pub struct AutoReport {
    pub schema: &'static str,
    pub ok: bool,
    pub exit_code: i32,
    /// executed（真的清理了能清的）/ dry_run（只预演）/ no_clean（没清理）
    pub mode: &'static str,
    pub started_at: i64,
    pub finished_at: i64,
    pub duration_ms: u64,
    pub root: String,
    pub drive: String,
    pub drive_total_bytes: u64,
    pub free_before_bytes: u64,
    pub free_after_bytes: u64,
    /// 提醒线（--threshold-gb）。
    pub threshold_bytes: u64,
    /// 清理后剩余空间低于提醒线。
    pub low_space: bool,
    pub scan: ScanInfo,
    pub ai: AiSummary,
    /// 规则不认识的大项 + AI 推测（同 `scan --json` 的 ai_items）。
    pub ai_items: Vec<AiItem>,
    pub growth: GrowthOut,
    pub clean: AutoClean,
    pub purge: PurgeOut,
    pub notify: NotifyOut,
    /// 出了问题的地方（中文）；不为空时退出码 3。
    pub errors: Vec<String>,
    pub report_path: Option<String>,
}

/// 加锁：同一时间只跑一个 auto（独占打开 auto.lock，进程退出时自动释放）。
fn lock(dir: &Path) -> Result<std::fs::File, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("建不了 {}：{e}", dir.display()))?;
    let mut oo = std::fs::OpenOptions::new();
    oo.create(true).truncate(false).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        oo.share_mode(0);
    }
    oo.open(dir.join("auto.lock")).map_err(|_| "另一个 `diskwhy-cli auto` 正在运行，这次不跑了".to_string())
}

pub fn cmd_auto(o: &Opts) -> CmdResult {
    if o.install {
        return install(o);
    }
    if o.uninstall {
        return uninstall(o);
    }
    let root = resolve_root(o).map_err(usage)?;
    let dir = auto_dir().ok_or_else(|| refused("找不到 DiskWhy 的数据文件夹（%LOCALAPPDATA%）"))?;
    let _lock = lock(&dir).map_err(refused)?;
    let t = Ticker::new(o.quiet);
    let started = now();
    let clock = Instant::now();
    let drive = volume_root_of(&root).unwrap_or_else(|| root.clone());
    let space0 = diskwhy_core::win::volume_space(&drive).ok();
    let mut rep = AutoReport {
        schema: "diskwhy.auto/1",
        ok: true,
        mode: if o.no_clean {
            "no_clean"
        } else if o.dry_run {
            "dry_run"
        } else {
            "executed"
        },
        started_at: started,
        root: root.clone(),
        drive: drive.clone(),
        drive_total_bytes: space0.as_ref().map(|s| s.total_bytes).unwrap_or(0),
        free_before_bytes: space0.as_ref().map(|s| s.free_bytes).unwrap_or(0),
        threshold_bytes: gb_to_bytes(o.threshold_gb.unwrap_or(DEFAULT_THRESHOLD_GB)),
        ..Default::default()
    };
    let mut errors: Vec<String> = Vec::new();

    // 1. 扫描 + 分析
    let mut r = run_scan(&root, &t).map_err(refused)?;
    t.note("Analyzing (rules, candidates) ...");
    let a = analyze(&r);
    let snap = save_cache(&r);
    let (mut safe_b, mut review_b) = (0u64, 0u64);
    for g in &a.cands {
        match g.tier {
            Tier::Safe => safe_b += g.deletable_bytes,
            Tier::Review => review_b += g.deletable_bytes,
            Tier::Keep => {}
        }
    }
    rep.scan = ScanInfo {
        files: r.files,
        dirs: r.dirs,
        duration_ms: r.duration_ms,
        inaccessible_dirs: r.inaccessible_total,
        snapshot: snap,
        safe_cleanable_bytes: safe_b,
        review_cleanable_bytes: review_b,
    };

    // 2. AI
    let budget = Duration::from_secs(o.ai_budget_secs.unwrap_or(ai::DEFAULT_AI_BUDGET_SECS));
    let air = ai::identify(&r.tree, &a.ctx, !o.no_ai, budget, &t);
    if air.summary.status == "stopped" {
        errors.push(format!("AI 识别停下了：{}", air.summary.error.as_deref().unwrap_or("?")));
    }
    if let Some(h) = &air.summary.hint {
        if !o.quiet {
            eprintln!("{h}");
        }
    }
    rep.ai = air.summary;
    rep.ai_items = air.items;

    // 3. 增长监视
    let hist_path = dir.join("history.json");
    let mut hist = History::load(&hist_path);
    let folders = collect_folders(&r.tree, track_min_bytes(), TRACK_MAX_DEPTH, TRACK_CAP);
    let threshold = gb_to_bytes(o.growth_gb.unwrap_or(DEFAULT_GROWTH_GB));
    let mut growth = GrowthOut { window_days: GROWTH_WINDOW_DAYS, threshold_bytes: threshold, tracked_folders: folders.len(), ..Default::default() };
    let at = now();
    match pick_baseline(hist.runs(&root), at, GROWTH_WINDOW_DAYS) {
        Some(base) => {
            growth.baseline_at = Some(base.at);
            let mut raw = growth_alerts(base, &folders, threshold);
            raw.truncate(MAX_ALERTS);
            growth.alerts = raw.iter().map(|g| explain_alert(g, base.at, &r, &a)).collect();
        }
        None => {
            growth.note = Some(if hist.runs(&root).is_empty() {
                format!("第一次运行：记下了 {} 个文件夹的大小，下次开始对比", folders.len())
            } else {
                format!("没有 {GROWTH_WINDOW_DAYS} 天内的记录可比，这次重新开始记")
            });
        }
    }
    hist.push(&root, HistRun { at, free_bytes: rep.free_before_bytes, folders });
    if let Err(e) = hist.save(&hist_path) {
        errors.push(format!("写不了增长记录：{e}"));
    }
    rep.growth = growth;

    // 4. 自动清理 + 5. 清旧的暂存批次
    let idx_path = dir.join("stash-batches.json");
    if o.no_clean {
        rep.clean = clean_skipped("--no-clean");
        rep.purge = PurgeOut { status: "skipped", ..Default::default() };
    } else {
        rep.clean = auto_clean(&mut r, &a, &root, o, &t, &idx_path, &mut errors);
        rep.purge = purge_old(&idx_path, o.dry_run, now(), &mut errors);
    }

    // 6. 清理后的剩余空间
    rep.free_after_bytes = diskwhy_core::win::volume_space(&drive).map(|s| s.free_bytes).unwrap_or(rep.free_before_bytes);
    rep.low_space = rep.free_after_bytes < rep.threshold_bytes;

    // 7. 通知
    let mut n = NotifyOut::default();
    if rep.low_space {
        n.reasons.push("low_space");
    }
    if !rep.growth.alerts.is_empty() {
        n.reasons.push("growth");
    }
    if rep.clean.freed_bytes >= NOTIFY_FREED_MIN {
        n.reasons.push("freed");
    }
    if o.force_notify {
        n.reasons.push("forced");
    }
    n.wanted = !n.reasons.is_empty();
    if n.wanted {
        let letter = drive.trim_end_matches(['\\', ':']).to_string();
        let period = rep.growth.baseline_at.map(|b| at - b).unwrap_or(0);
        let moved = if rep.clean.status == "executed" { rep.clean.stashed_bytes } else { 0 };
        n.text = toast_text(&letter, rep.free_after_bytes, moved, &rep.growth.alerts, period);
        n.suppressed = if o.force_notify {
            None
        } else if o.quiet_notify {
            Some("--quiet-notify")
        } else if o.dry_run {
            Some("dry_run")
        } else {
            None
        };
        if n.suppressed.is_none() && std::env::var_os(NO_TOAST_ENV).is_some_and(|v| !v.is_empty()) {
            n.suppressed = Some("DISKWHY_NO_TOAST");
        }
        if n.suppressed.is_none() {
            match send_toast("DiskWhy", &n.text) {
                Ok(()) => n.sent = true,
                Err(e) => {
                    errors.push(format!("通知没弹出来：{e}"));
                    n.error = Some(e);
                }
            }
        }
    }
    rep.notify = n;

    // 8. 报告
    rep.finished_at = now();
    rep.duration_ms = clock.elapsed().as_millis() as u64;
    let rp = dir.join("last-report.json");
    rep.report_path = Some(rp.display().to_string());
    rep.errors = errors;
    rep.exit_code = if rep.errors.is_empty() { EXIT_OK } else { EXIT_PARTIAL };
    rep.ok = true;
    if let Err(e) = write_atomic(&rp, &serde_json::to_vec_pretty(&rep).unwrap_or_default()) {
        rep.errors.push(format!("写不了报告：{e}"));
        rep.exit_code = EXIT_PARTIAL;
        rep.report_path = None;
    }
    if o.json {
        emit_json(&rep);
    } else {
        print_auto(&rep);
    }
    Ok(rep.exit_code)
}

fn print_auto(r: &AutoReport) {
    // 给人看的输出用中文大白话（--json 才给程序看）。
    println!(
        "DiskWhy 自动优化：{}{}",
        r.root,
        match r.mode {
            "dry_run" => "（预演，没有动任何文件）",
            "no_clean" => "（--no-clean：没有挪走或删除任何东西）",
            _ => "",
        }
    );
    println!(
        "{} 剩余：{} → {}（提醒线 {}{}）",
        r.drive,
        gb1(r.free_before_bytes),
        gb1(r.free_after_bytes),
        gb1(r.threshold_bytes),
        if r.low_space { "，已经低于提醒线" } else { "" }
    );
    let g = &r.growth;
    println!();
    match (g.baseline_at, g.alerts.is_empty()) {
        (None, _) => println!("涨速监控：{}", g.note.as_deref().unwrap_or("还没有可对比的记录")),
        (Some(b), true) => println!("涨速监控：{}以来没有文件夹涨超过 {}（盯着 {} 个文件夹）", ago(r.finished_at.max(r.started_at) - b), gb1(g.threshold_bytes), g.tracked_folders),
        (Some(b), false) => {
            println!("涨速监控：{}以来有 {} 个文件夹涨了 {} 以上", ago(r.started_at - b), g.alerts.len(), gb1(g.threshold_bytes));
            for a in &g.alerts {
                println!("  +{:>9}  {}（现在 {}）", gb1(a.growth_bytes), a.path, gb1(a.bytes_now));
                let what = if a.what.is_empty() { a.ai.as_ref().map(ai::ai_line).unwrap_or_else(|| "规则不认识".into()) } else { a.what.clone() };
                println!("              {what}  [{}{}]", a.tier, a.rule_id.as_ref().map(|x| format!("，规则 {x}")).unwrap_or_default());
                if let Some(h) = &a.hint {
                    println!("              {h}");
                }
            }
        }
    }
    let c = &r.clean;
    println!();
    match c.status {
        "executed" => println!(
            "自动清理：把 {}（{} 个文件）挪到了暂存区 {}，{} 天内可以在 DiskWhy 里找回；{} 腾出 {}",
            gb1(c.stashed_bytes),
            c.stashed_files,
            stash_folder(c.stash_dir.as_deref()),
            c.keep_days,
            r.drive,
            gb1(c.freed_bytes)
        ),
        "dry_run" => println!("自动清理（预演）：能把 {}（{} 个文件）挪到暂存区 {}", gb1(c.stashed_bytes), c.stashed_files, stash_folder(c.stash_dir.as_deref())),
        "nothing_to_clean" => println!("自动清理：没有可以放心挪走的东西"),
        _ => println!("自动清理：没有做（{}）", c.reason.as_deref().unwrap_or(c.status)),
    }
    for it in c.items.iter().filter(|i| i.bytes > 0 || i.blocked.is_some()).take(15) {
        match &it.blocked {
            Some(b) => println!("  [拦下] {}  {}", it.id.as_deref().unwrap_or("-"), b),
            None => println!("  {:>10}  {:<28} {}", gb1(it.bytes), it.id.as_deref().unwrap_or("-"), it.path),
        }
    }
    if c.skipped_files > 0 {
        println!("  跳过 {} 个文件 / {}（正被程序占用、正在运行、或 30 分钟内改过）", c.skipped_files, gb1(c.skipped_bytes));
    }
    for w in &c.warnings {
        println!("  提示：{w}");
    }
    if !r.purge.batches.is_empty() {
        println!(
            "清空旧暂存{}：{} 批超过 {} 天的，共 {}",
            if r.purge.status == "dry_run" { "（预演）" } else { "" },
            r.purge.batches.len(),
            quarantine::KEEP_DAYS,
            gb1(r.purge.batches.iter().map(|b| b.bytes).sum())
        );
    }
    ai::print_ai(&r.ai, &r.ai_items);
    println!();
    let n = &r.notify;
    if n.wanted {
        println!(
            "弹窗：「{}」{}",
            n.text,
            if n.sent {
                "（已弹出）".to_string()
            } else if let Some(s) = n.suppressed {
                format!("（没弹：{s}）")
            } else {
                format!("（弹窗失败：{}）", n.error.as_deref().unwrap_or("?"))
            }
        );
    } else {
        println!("弹窗：没有值得提醒的事");
    }
    for e in &r.errors {
        println!("问题：{e}");
    }
    if let Some(p) = &r.report_path {
        println!("报告：{p}（`diskwhy-cli status` 可以看）");
    }
}

fn stash_folder(root: Option<&str>) -> String {
    root.map(|d| diskwhy_core::fs::join(d, quarantine::DIR_NAME)).unwrap_or_else(|| "-".into())
}

/// “3 分钟前”“2 小时前”“6 天前”。
pub fn ago(secs: i64) -> String {
    let s = secs.max(0);
    if s < 60 {
        "刚刚".into()
    } else if s < 3600 {
        format!("{} 分钟前", s / 60)
    } else if s < 86_400 {
        format!("{} 小时前", s / 3600)
    } else {
        format!("{} 天前", s / 86_400)
    }
}

// ───────────────────────── 定时任务 ─────────────────────────

#[derive(Serialize)]
struct InstallOut {
    schema: &'static str,
    ok: bool,
    exit_code: i32,
    /// install / uninstall
    action: &'static str,
    task_name: &'static str,
    command: Option<String>,
    arguments: Option<String>,
    /// 每天几点（HH:MM，本机时间）。
    daily_at: Option<String>,
    /// 登录后几分钟也跑一次。
    at_logon_delay_minutes: Option<u32>,
    /// true = 用 conhost --headless 运行（不闪黑窗口）。
    headless: Option<bool>,
    xml_path: Option<String>,
    schtasks_exit_code: i32,
    schtasks_output: String,
    message: String,
}

/// --install 时一起写进任务命令行的开关（其余的不带）。
pub fn task_auto_args(o: &Opts) -> Vec<String> {
    let mut v: Vec<String> = vec!["--quiet".into()];
    if let Some(d) = &o.drive {
        v.extend(["--drive".into(), d.clone()]);
    }
    if let Some(x) = o.threshold_gb {
        v.extend(["--threshold-gb".into(), format!("{x}")]);
    }
    if let Some(x) = o.growth_gb {
        v.extend(["--growth-gb".into(), format!("{x}")]);
    }
    if let Some(d) = &o.stash_dir {
        v.extend(["--stash-dir".into(), normalize_root(&absolute(d))]);
    }
    if let Some(b) = o.ai_budget_secs {
        v.extend(["--ai-budget".into(), b.to_string()]);
    }
    for (on, flag) in [(o.no_clean, "--no-clean"), (o.no_ai, "--no-ai"), (o.quiet_notify, "--quiet-notify")] {
        if on {
            v.push(flag.into());
        }
    }
    v
}

fn install(o: &Opts) -> CmdResult {
    let out = install_out(o)?;
    finish_install(o, &out)
}

/// `auto --install` 登记完的结果（全屏界面用：只要一句话，不往 stdout 打字）。
pub struct Installed {
    pub ok: bool,
    /// 每天几点（HH:MM）。
    pub daily_at: String,
    pub message: String,
}

/// 和 `auto --install` 同一条路径登记定时任务，但不打印（全屏界面里“好”那一下才调用）。
pub fn install_task(o: &Opts) -> Result<Installed, String> {
    let out = install_out(o).map_err(|(_, m)| m)?;
    Ok(Installed { ok: out.ok, daily_at: out.daily_at.clone().unwrap_or_default(), message: out.message.clone() })
}

fn install_out(o: &Opts) -> Result<InstallOut, (i32, String)> {
    let exe = std::env::current_exe().map_err(|e| refused(format!("找不到本程序的位置：{e}")))?.display().to_string();
    let time = o.time.as_deref().and_then(agent::parse_hhmm).unwrap_or(schedule::DEFAULT_TIME);
    let user = schedule::current_user().ok_or_else(|| refused("找不到当前用户名（USERNAME）"))?;
    let conhost = schedule::conhost_path();
    let (command, arguments) = schedule::task_action(&exe, &task_auto_args(o), conhost.as_deref());
    // 开始日期用昨天（UTC）：保证不在将来，第一次就在今天 / 明天的这个时间
    let start = diskwhy_core::explain::heuristics::ymd(now() - 86_400);
    let xml = schedule::task_xml(&command, &arguments, &user, time, &start);
    let dir = auto_dir().ok_or_else(|| refused("找不到 DiskWhy 的数据文件夹（%LOCALAPPDATA%）"))?;
    std::fs::create_dir_all(&dir).map_err(|e| refused(format!("建不了 {}：{e}", dir.display())))?;
    let xml_path = dir.join("task.xml");
    std::fs::write(&xml_path, schedule::utf16le_bom(&xml)).map_err(|e| refused(format!("写不了 {}：{e}", xml_path.display())))?;
    let (code, output) = schedule::run_schtasks(&schedule::create_args(schedule::TASK_NAME, &xml_path.display().to_string())).map_err(refused)?;
    let ok = code == 0;
    let out = InstallOut {
        schema: "diskwhy.auto-install/1",
        ok,
        exit_code: if ok { EXIT_OK } else { EXIT_REFUSED },
        action: "install",
        task_name: schedule::TASK_NAME,
        command: Some(command),
        arguments: Some(arguments),
        daily_at: Some(format!("{:02}:{:02}", time.0, time.1)),
        at_logon_delay_minutes: Some(5),
        headless: Some(conhost.is_some()),
        xml_path: Some(xml_path.display().to_string()),
        schtasks_exit_code: code,
        schtasks_output: output,
        message: if ok {
            format!(
                "装好了：每天 {:02}:{:02} 和每次登录后 5 分钟，DiskWhy 会自动看一眼 {}（任务计划程序里的“{}”）。卸载：diskwhy-cli auto --uninstall",
                time.0,
                time.1,
                o.drive.as_deref().unwrap_or("C 盘"),
                schedule::TASK_NAME
            )
        } else {
            "没装上：schtasks 报错（见 schtasks_output）".into()
        },
    };
    Ok(out)
}

fn uninstall(o: &Opts) -> CmdResult {
    let (code, output) = schedule::run_schtasks(&schedule::delete_args(schedule::TASK_NAME)).map_err(refused)?;
    let ok = code == 0;
    let out = InstallOut {
        schema: "diskwhy.auto-install/1",
        ok,
        exit_code: if ok { EXIT_OK } else { EXIT_REFUSED },
        action: "uninstall",
        task_name: schedule::TASK_NAME,
        command: None,
        arguments: None,
        daily_at: None,
        at_logon_delay_minutes: None,
        headless: None,
        xml_path: None,
        schtasks_exit_code: code,
        schtasks_output: output,
        message: if ok { "卸掉了：不会再自动运行。".into() } else { "没卸掉：可能本来就没装（见 schtasks_output）".into() },
    };
    finish_install(o, &out)
}

fn finish_install(o: &Opts, out: &InstallOut) -> CmdResult {
    if o.json {
        emit_json(out);
    } else {
        println!("{}", out.message);
        if let (Some(c), Some(a)) = (&out.command, &out.arguments) {
            println!("  runs: {c} {a}");
        }
        if !out.ok && !out.schtasks_output.is_empty() {
            println!("  schtasks: {}", out.schtasks_output);
        }
    }
    Ok(out.exit_code)
}

// ───────────────────────── status ─────────────────────────

/// 上次 auto 报告 → 几行大白话（`status` 用；纯函数，测试直接喂 JSON）。
pub fn status_lines(rep: &serde_json::Value, now: i64, task_installed: Option<bool>) -> Vec<String> {
    let u = |p: &str| rep.pointer(p).and_then(|v| v.as_u64()).unwrap_or(0);
    let s = |p: &str| rep.pointer(p).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut v = Vec::new();
    let mode = match s("/mode").as_str() {
        "dry_run" => "（预演，没动文件）",
        "no_clean" => "（只看不清理）",
        _ => "",
    };
    let fin = rep.pointer("/finished_at").and_then(|x| x.as_i64()).unwrap_or(0);
    v.push(format!("上次自动优化：{}{mode}", ago(now - fin)));
    let letter = s("/drive").trim_end_matches(['\\', ':']).to_string();
    let free = u("/free_after_bytes");
    let low = rep.pointer("/low_space").and_then(|x| x.as_bool()).unwrap_or(false);
    v.push(format!("{letter} 盘剩 {}{}", gb1(free), if low { format!("（低于 {} 提醒线）", gb1(u("/threshold_bytes"))) } else { String::new() }));
    match s("/clean/status").as_str() {
        "executed" => v.push(format!(
            "自动挪走 {} 到 {}（{} 天内可以在 DiskWhy 里还原）",
            gb1(u("/clean/stashed_bytes")),
            stash_folder(rep.pointer("/clean/stash_dir").and_then(|x| x.as_str())),
            u("/clean/keep_days")
        )),
        "dry_run" => v.push(format!("预演：能挪走 {}", gb1(u("/clean/stashed_bytes")))),
        "skipped" | "blocked" if !s("/clean/reason").is_empty() && s("/clean/reason") != "--no-clean" => v.push(format!("没有自动清理：{}", s("/clean/reason"))),
        _ => {}
    }
    if let Some(alerts) = rep.pointer("/growth/alerts").and_then(|x| x.as_array()) {
        let base = rep.pointer("/growth/baseline_at").and_then(|x| x.as_i64()).unwrap_or(fin);
        for a in alerts.iter().take(3) {
            let what = a["what"].as_str().filter(|w| !w.is_empty()).map(String::from).or_else(|| a["ai"]["what"].as_str().map(|w| format!("AI 推测：{w}"))).unwrap_or_else(|| "规则不认识".into());
            v.push(format!(
                "{}涨了 {}：{}（{what}）{}",
                period_words(fin - base),
                gb1(a["growth_bytes"].as_u64().unwrap_or(0)),
                a["path"].as_str().unwrap_or(""),
                a["hint"].as_str().map(|h| format!("，{h}")).unwrap_or_default()
            ));
        }
        if alerts.len() > 3 {
            v.push(format!("还有 {} 个文件夹涨得多，见报告", alerts.len() - 3));
        }
    }
    let answered = rep.pointer("/ai_items").and_then(|x| x.as_array()).map(|a| a.iter().filter(|i| !i["ai"].is_null()).count()).unwrap_or(0);
    match s("/ai/status").as_str() {
        "not_configured" => v.push("AI 识别没打开（diskwhy-cli setup）".into()),
        "stopped" => v.push(format!("AI 识别出错：{}", s("/ai/error"))),
        _ if answered > 0 => v.push(format!("AI 认出 {answered} 个规则不认识的大文件夹（仅供参考，见 status --json）")),
        _ => {}
    }
    if let Some(es) = rep.pointer("/errors").and_then(|x| x.as_array()) {
        for e in es.iter().take(3) {
            v.push(format!("问题：{}", e.as_str().unwrap_or("")));
        }
    }
    v.push(match task_installed {
        Some(true) => "定时任务：已安装（每天 + 登录后）".into(),
        Some(false) => "定时任务：没装（diskwhy-cli auto --install）".into(),
        None => "定时任务：查不到".into(),
    });
    v
}

#[derive(Serialize)]
struct StatusOut {
    schema: &'static str,
    ok: bool,
    exit_code: i32,
    has_report: bool,
    report_path: Option<String>,
    /// 报告是多少秒前写的。
    age_secs: Option<i64>,
    task_installed: Option<bool>,
    /// 给人看的几行（和不带 --json 时打印的一样）。
    lines: Vec<String>,
    /// last-report.json 的完整内容（diskwhy.auto/1），没有时 null。
    report: Option<serde_json::Value>,
}

pub fn cmd_status(o: &Opts) -> CmdResult {
    let rp = report_path();
    let report: Option<serde_json::Value> = rp.as_ref().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok());
    let task = schedule::task_installed();
    let n = now();
    let lines = match &report {
        Some(r) => status_lines(r, n, task),
        None => vec![
            "还没运行过自动优化（diskwhy-cli auto）。".to_string(),
            match task {
                Some(true) => "定时任务：已安装（每天 + 登录后）".into(),
                Some(false) => "定时任务：没装（diskwhy-cli auto --install）".into(),
                None => "定时任务：查不到".into(),
            },
        ],
    };
    let out = StatusOut {
        schema: "diskwhy.status/1",
        ok: true,
        exit_code: EXIT_OK,
        has_report: report.is_some(),
        report_path: rp.filter(|p| p.is_file()).map(|p| p.display().to_string()),
        age_secs: report.as_ref().and_then(|r| r.pointer("/finished_at")).and_then(|x| x.as_i64()).map(|f| (n - f).max(0)),
        task_installed: task,
        lines,
        report,
    };
    if o.json {
        emit_json(&out);
    } else {
        for l in &out.lines {
            println!("{l}");
        }
    }
    Ok(EXIT_OK)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(path: &str, allocated: u64, children: Vec<Node>) -> Node {
        Node {
            name: path.rsplit('\\').next().unwrap_or(path).to_string(),
            path: path.to_string(),
            kind: NodeKind::Dir,
            logical: allocated,
            allocated,
            mtime: 0,
            attrs: 0x10,
            reparse_tag: 0,
            inaccessible: false,
            error_code: 0,
            reparse_skipped: false,
            cloud_placeholder: false,
            system_reserved: false,
            hardlink_dup: false,
            mapped: false,
            files: 0,
            dirs: children.len() as u64,
            children,
        }
    }

    const MB: u64 = 1 << 20;

    #[test]
    fn collects_big_folders_with_depth_and_cap() {
        let t = dir(
            "C:\\",
            50 * GIB,
            vec![
                dir("C:\\A", 10 * GIB, vec![dir("C:\\A\\B", 5 * GIB, vec![dir("C:\\A\\B\\C", 4 * GIB, vec![])]), dir("C:\\A\\small", 100 * MB, vec![])]),
                dir("C:\\Z", 300 * MB, vec![]),
            ],
        );
        let f = collect_folders(&t, 200 * MB, 10, 100);
        assert_eq!(f.keys().cloned().collect::<Vec<_>>(), vec!["C:\\A", "C:\\A\\B", "C:\\A\\B\\C", "C:\\Z"]);
        let f = collect_folders(&t, 200 * MB, 2, 100);
        assert!(!f.contains_key("C:\\A\\B\\C"), "深度限制");
        let f = collect_folders(&t, 200 * MB, 10, 2);
        assert_eq!(f.len(), 2);
        assert!(f.contains_key("C:\\A") && f.contains_key("C:\\A\\B"), "按大小取前面的");
    }

    fn run(at: i64, f: &[(&str, u64)]) -> HistRun {
        HistRun { at, free_bytes: 0, folders: f.iter().map(|(p, b)| (p.to_string(), *b)).collect() }
    }

    /// 真实案例：Claude 桌面版的文件夹一周涨了 12.5 GB（989 个 manualbak 备份），上级文件夹跟着涨，只报 Claude。
    #[test]
    fn growth_reports_deepest_folder_only() {
        let now = 1_800_000_000;
        let roam = "C:\\Users\\u\\AppData\\Roaming";
        let claude = "C:\\Users\\u\\AppData\\Roaming\\Claude";
        let base = run(now - 6 * 86_400, &[("C:\\Users", 80 * GIB), ("C:\\Users\\u", 70 * GIB), (roam, 20 * GIB), (claude, GIB / 2), ("C:\\Windows", 30 * GIB)]);
        let cur: BTreeMap<String, u64> = [
            ("C:\\Users", 93 * GIB),
            ("C:\\Users\\u", 83 * GIB),
            (roam, 33 * GIB),
            (claude, GIB / 2 + 12 * GIB + GIB / 2),
            ("C:\\Windows", 30 * GIB + 900 * MB),
        ]
        .iter()
        .map(|(p, b)| (p.to_string(), *b))
        .collect();
        let a = growth_alerts(&base, &cur, GIB);
        assert_eq!(a.len(), 1, "{a:?}");
        assert_eq!(a[0].path, claude);
        assert_eq!(a[0].growth, 12 * GIB + GIB / 2);
        assert_eq!(a[0].before, Some(GIB / 2));
        // 新出现的文件夹：基准里没有，按 0 算
        let mut cur2 = cur.clone();
        cur2.insert("C:\\new".into(), 3 * GIB);
        let a = growth_alerts(&base, &cur2, GIB);
        let n = a.iter().find(|x| x.path == "C:\\new").unwrap();
        assert_eq!((n.before, n.growth), (None, 3 * GIB));
        // 上级还有一大块涨幅没被下级解释：上级也报
        let mut cur3 = cur.clone();
        cur3.insert(roam.into(), 40 * GIB);
        assert!(growth_alerts(&base, &cur3, GIB).iter().any(|x| x.path == roam));
        // 大小写不敏感
        let mut cur4 = BTreeMap::new();
        cur4.insert(claude.to_uppercase(), GIB / 2 + 100 * MB);
        assert!(growth_alerts(&base, &cur4, GIB).is_empty());
    }

    #[test]
    fn baseline_is_oldest_within_window_and_history_is_pruned() {
        let now = 1_800_000_000;
        let runs = vec![run(now - 9 * 86_400, &[]), run(now - 6 * 86_400, &[]), run(now - 86_400, &[])];
        assert_eq!(pick_baseline(&runs, now, 7).unwrap().at, now - 6 * 86_400);
        assert!(pick_baseline(&runs[..1], now, 7).is_none());
        assert!(pick_baseline(&[], now, 7).is_none());
        let mut h = History::default();
        for r in runs {
            h.push("C:\\", r);
        }
        h.push("C:\\", run(now, &[]));
        assert_eq!(h.runs("c:\\").len(), 3, "超过 8 天的丢掉");
        for k in 0..(HISTORY_MAX_RUNS + 5) {
            h.push("C:\\", run(now + k as i64, &[]));
        }
        assert_eq!(h.runs("C:\\").len(), HISTORY_MAX_RUNS);
    }

    #[test]
    fn repeated_children_hint() {
        let mut kids: Vec<Node> = (0..989).map(|i| dir(&format!("C:\\C\\claude-code-sessions.manualbak.{}", 1733212345678u64 + i), 13 * MB, vec![])).collect();
        kids.push(dir("C:\\C\\Cache", 300 * MB, vec![]));
        kids.push(dir("C:\\C\\claude-code-sessions", 13 * MB, vec![]));
        let n = dir("C:\\C", 13 * GIB, kids);
        let (p, k, b) = repeated_children(&n).unwrap();
        assert_eq!(p, "claude-code-sessions.manualbak.*");
        assert_eq!(k, 989);
        assert_eq!(b, 989 * 13 * MB);
        assert!(repeated_children(&dir("C:\\x", 1, vec![dir("C:\\x\\a1", 1, vec![])])).is_none());
    }

    #[test]
    fn toast_text_and_script() {
        let a = GrowthAlert {
            path: "C:\\x".into(),
            bytes_now: 13 * GIB,
            bytes_before: None,
            growth_bytes: 12 * GIB,
            since: 0,
            tier: "review",
            source: "rule",
            rule_id: None,
            owner: None,
            what: String::new(),
            ai: None,
            hint: None,
        };
        let s = toast_text("C", 6 * GIB + GIB / 5, 3 * GIB + GIB / 10, std::slice::from_ref(&a), 7 * 86_400);
        assert_eq!(s, "C 盘剩 6.2 GB · 自动挪走 3.1 GB · 有 1 个文件夹一周涨了 12.0 GB");
        assert_eq!(toast_text("D", 500 * MB, 0, &[], 0), "D 盘剩 500 MB");
        assert_eq!(toast_text("C", GIB, 0, &[a.clone(), a], 2 * 86_400), "C 盘剩 1.0 GB · 有 2 个文件夹2 天共涨了 24.0 GB");
        let sc = toast_script("DiskWhy", "it's <ok> & fine");
        // ' 已经被 XML 转义成 &apos;，PowerShell 的单引号字符串里不会再出现裸的 '
        assert!(sc.contains("<text>it&apos;s &lt;ok&gt; &amp; fine</text>"), "{sc}");
        assert_eq!(sc.matches("LoadXml('").count(), 1);
        assert!(sc.contains("CreateToastNotifier('{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe')"));
        assert!(sc.contains("ContentType = WindowsRuntime"));
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        // PowerShell 的 -EncodedCommand：UTF-16 LE
        assert_eq!(encoded_command("ab"), "YQBiAA==");
    }

    #[test]
    fn status_lines_from_report() {
        let rep = serde_json::json!({
            "schema": "diskwhy.auto/1", "mode": "executed", "finished_at": 1000, "drive": "C:\\",
            "free_after_bytes": 6 * GIB, "threshold_bytes": 10 * GIB, "low_space": true,
            "clean": { "status": "executed", "stashed_bytes": 3 * GIB, "stash_dir": "D:\\", "keep_days": 7 },
            "growth": { "baseline_at": 1000 - 7 * 86_400, "alerts": [ { "path": "C:\\Users\\u\\AppData\\Roaming\\Claude", "growth_bytes": 12 * GIB, "what": "Claude 桌面版的本地数据", "hint": "里面有 989 个 claude-code-sessions.manualbak.*（共 12.5 GB）" } ] },
            "ai": { "status": "done" }, "ai_items": [ { "ai": { "what": "x" } }, { "ai": null } ], "errors": []
        });
        let l = status_lines(&rep, 1000 + 7200, Some(false));
        let all = l.join("\n");
        assert!(l[0].contains("2 小时前"), "{all}");
        assert!(all.contains("C 盘剩 6.0 GB（低于 10.0 GB 提醒线）"), "{all}");
        assert!(all.contains("自动挪走 3.0 GB 到 D:\\DiskWhy暂存区"), "{all}");
        assert!(all.contains("一周涨了 12.0 GB：C:\\Users\\u\\AppData\\Roaming\\Claude（Claude 桌面版的本地数据），里面有 989 个"), "{all}");
        assert!(all.contains("AI 认出 1 个"), "{all}");
        assert!(all.contains("没装"), "{all}");
    }

    #[test]
    fn task_args_pass_through_relevant_flags() {
        let o = Opts { drive: Some("C:".into()), threshold_gb: Some(15.0), no_ai: true, install: true, ..Default::default() };
        assert_eq!(task_auto_args(&o), vec!["--quiet", "--drive", "C:", "--threshold-gb", "15", "--no-ai"]);
        assert_eq!(task_auto_args(&Opts::default()), vec!["--quiet"]);
    }
}
