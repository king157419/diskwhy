//! 界面背后真正干活的：扫描（或用 60 分钟内的快照）→ 分析 → 预检 `clean --safe` → 交给界面；
//! 清理走和 `clean --yes` 同一条路径（[`agent::prepare_clean`] / [`agent::execute_clean`]）；
//! 定时任务走 `auto --install` 同一条路径（[`crate::auto::install_task`]）。都在后台线程里，结果用 [`Msg`] 报回去。
//!
//! 去向（和 CLI / 桌面版一样）：
//! - 一问一答里的“好，清理”= `clean --safe --yes`：可放心清理的**直接删除**（释放 C 盘空间），不进回收站。
//! - 完整清单里勾了要你判断的：按 CLI 的规矩永远不直接删；和桌面版默认一样先找别的固定盘的暂存区
//!   （`--to stash`，自动挑盘、不用管理员），找不到才进回收站（`--to recycle`，结果页会说“清空回收站才腾出来”）。
//!
//! AI：配置了大模型时，扫描结果出来后在后台按原来的时间预算问一遍（答案进缓存，下次扫描、桌面版都能用）；
//! AI 的说法永远不会让任何东西变成“可放心清理”，界面上也不显示。

use super::model::{CleanReq, Item, Msg, Offer, Outcome};
use super::text::first_clause;
use crate::agent::{self, Analysis, CleanPrep, Opts, Prepared, ScanSource, Ticker, To};
use diskwhy_core::action::Progress;
use diskwhy_core::explain::Tier;
use diskwhy_core::scan::volume_root_of;
use diskwhy_core::ScanResult;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// 后台线程的栈：整棵 C 盘的树很深（递归遍历 / 释放），和 main 一样给 256 MB。
const STACK: usize = 256 << 20;

/// 定时任务怎么处理。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TaskMode {
    /// 真的查 / 真的装（只有用户在“以后每天自动帮你维护吗？”上选了“好”才装）。
    Real,
    /// 测试用：假装装没装（`Some(true)` = 已开着），装的时候不碰任务计划程序。
    Fake(bool),
}

#[derive(Debug, Clone)]
pub struct Cfg {
    /// 扫描根（默认系统盘；测试时指到一棵假目录树，等于 `--path`）。
    pub path: Option<String>,
    /// 暂存区（测试时指到 D 盘上的临时文件夹，等于 `--stash-dir`）。
    pub stash_dir: Option<String>,
    pub task: TaskMode,
    /// false = 不许真的清理（无头测试没指定假目录树时，绝不清 C 盘）。
    pub allow_clean: bool,
}

struct Ready {
    root: String,
    r: Arc<RwLock<ScanResult>>,
    a: Arc<Analysis>,
    /// 扫描后预检好的 `clean --safe` 计划（“好，清理”用它）。
    safe: Option<Box<CleanPrep>>,
}

pub struct Engine {
    cfg: Cfg,
    tx: Sender<Msg>,
    ready: Arc<Mutex<Option<Ready>>>,
    cancel: Arc<AtomicBool>,
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.into()).stack_size(STACK).spawn(f);
}

/// 后台线程里的 panic 变成一条“出错”消息（不让界面卡在转圈）。
fn guarded(tx: &Sender<Msg>, fail: impl Fn(String) -> Msg, f: impl FnOnce() -> Result<(), String>) {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            let _ = tx.send(fail(e));
        }
        Err(p) => {
            let m = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
            let _ = tx.send(fail(format!("程序内部出错：{m}")));
        }
    }
}

/// 盘符字母（`C:\x` → `C`）。
pub fn drive_letter(root: &str) -> String {
    root.chars().next().filter(|c| c.is_ascii_alphabetic()).map(|c| c.to_ascii_uppercase().to_string()).unwrap_or_else(|| "C".into())
}

/// 实时查剩余空间（快照里的可能是一小时前的）。
fn live_free(root: &str, fallback: u64) -> u64 {
    volume_root_of(root).and_then(|v| diskwhy_core::win::volume_space(&v).ok()).map(|s| s.free_bytes).unwrap_or(fallback)
}

/// 每隔一会儿把预检进度报给界面，直到 `done`。
fn poll_progress(tx: Sender<Msg>, prog: Arc<Progress>, done: Arc<AtomicBool>) {
    spawn("dw-tui-progress", move || {
        while !done.load(Ordering::Relaxed) {
            let v = prog.view();
            let _ = tx.send(Msg::Checking(v.checked.max(v.entries) as u64));
            std::thread::sleep(Duration::from_millis(150));
        }
    });
}

impl Engine {
    pub fn new(cfg: Cfg, tx: Sender<Msg>) -> Self {
        Engine { cfg, tx, ready: Arc::default(), cancel: Arc::default() }
    }

    pub fn base_opts(&self) -> Opts {
        Opts { quiet: true, yes: true, path: self.cfg.path.clone(), ..Default::default() }
    }

    /// 扫描 + 分析 + 预检，完了发 [`Msg::Ready`]。
    pub fn start(&self) {
        let (tx, ready, o) = (self.tx.clone(), self.ready.clone(), self.base_opts());
        spawn("dw-tui-scan", move || {
            let tx2 = tx.clone();
            guarded(&tx2, Msg::Failed, move || {
                let root = agent::resolve_root(&o).map_err(|e| format!("找不到要看的盘：{e}"))?;
                let t = Ticker::new(true);
                let max_age = agent::DEFAULT_MAX_AGE_MIN * 60;
                let (r, source) = match agent::load_cache(&root, max_age) {
                    Some((r, p, age)) => (r, ScanSource { from: "snapshot", snapshot: Some(p), age_secs: age }),
                    None => {
                        let last = Mutex::new(Instant::now() - Duration::from_secs(1));
                        let txs = tx.clone();
                        let r = agent::run_scan_with(&root, &t, move |p| {
                            let mut l = last.lock().unwrap();
                            if l.elapsed() >= Duration::from_millis(120) {
                                *l = Instant::now();
                                let _ = txs.send(Msg::Scanning(p.files));
                            }
                        })
                        .map_err(|e| format!("扫描没成功：{e}"))?;
                        let snap = agent::save_cache_quiet(&r).ok().flatten();
                        (r, ScanSource { from: "fresh_scan", snapshot: snap, age_secs: 0 })
                    }
                };
                let _ = tx.send(Msg::Checking(0));
                let a = agent::analyze(&r);
                let prog = Arc::new(Progress::default());
                let done = Arc::new(AtomicBool::new(false));
                poll_progress(tx.clone(), prog.clone(), done.clone());
                let mut so = o.clone();
                so.safe = true;
                let prep = agent::prepare_clean(&so, &root, source, &r, &a, &t, &prog);
                done.store(true, Ordering::Relaxed);
                let safe = match prep {
                    Ok(Prepared::Ready(p)) => Some(p),
                    Ok(Prepared::Nothing { .. }) => None,
                    Err((_, e)) => return Err(e),
                };
                let offer = build_offer(&root, &r, &a, safe.as_deref());
                let r = Arc::new(RwLock::new(r));
                let a = Arc::new(a);
                *ready.lock().unwrap() = Some(Ready { root: root.clone(), r: r.clone(), a: a.clone(), safe });
                let _ = tx.send(Msg::Ready(offer));
                // 后台问 AI（配置了才问；答案只进缓存，不改变任何档位）
                spawn("dw-tui-ai", move || {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let guard = r.read().unwrap();
                        let budget = Duration::from_secs(crate::ai::DEFAULT_AI_BUDGET_SECS);
                        let _ = crate::ai::identify(&guard.tree, &a.ctx, true, budget, &Ticker::new(true));
                    }));
                });
                Ok(())
            });
        });
    }

    pub fn clean(&self, req: CleanReq) {
        if !self.cfg.allow_clean {
            let _ = self.tx.send(Msg::CleanFailed("测试模式下不清理系统盘".into()));
            return;
        }
        let (tx, ready, cancel, cfg, base) = (self.tx.clone(), self.ready.clone(), self.cancel.clone(), self.cfg.clone(), self.base_opts());
        spawn("dw-tui-clean", move || {
            let tx2 = tx.clone();
            guarded(&tx2, Msg::CleanFailed, move || {
                let (root, r, a, prep) = {
                    let mut g = ready.lock().unwrap();
                    let st = g.as_mut().ok_or("还没扫描完")?;
                    let prep = match &req {
                        CleanReq::Safe => st.safe.take(),
                        CleanReq::Pick(_) => None,
                    };
                    (st.root.clone(), st.r.clone(), st.a.clone(), prep)
                };
                let t = Ticker::new(true);
                let mut prep = match (req, prep) {
                    (CleanReq::Safe, Some(p)) => p,
                    (CleanReq::Safe, None) => return Err("这次没有能放心清的东西".into()),
                    (CleanReq::Pick(ids), _) => {
                        let has_review = ids.iter().any(|id| a.cands.iter().any(|g| g.key.eq_ignore_ascii_case(id) && g.tier == Tier::Review));
                        let mut o = base.clone();
                        o.ids = ids;
                        let prog = Arc::new(Progress::default());
                        let done = Arc::new(AtomicBool::new(false));
                        poll_progress(tx.clone(), prog.clone(), done.clone());
                        let src = || ScanSource { from: "snapshot", snapshot: None, age_secs: 0 };
                        let guard = r.read().unwrap();
                        let res = if has_review {
                            // 要你判断的：先试别的盘的暂存区（和桌面版默认一样），不行再进回收站
                            o.to = Some(To::Stash);
                            o.stash_dir = cfg.stash_dir.clone();
                            match agent::prepare_clean(&o, &root, src(), &guard, &a, &t, &prog) {
                                Err(_) if cfg.stash_dir.is_none() => {
                                    o.to = None;
                                    agent::prepare_clean(&o, &root, src(), &guard, &a, &t, &prog)
                                }
                                other => other,
                            }
                        } else {
                            agent::prepare_clean(&o, &root, src(), &guard, &a, &t, &prog)
                        };
                        drop(guard);
                        done.store(true, Ordering::Relaxed);
                        match res {
                            Ok(Prepared::Ready(p)) => p,
                            Ok(Prepared::Nothing { .. }) => return Err("勾的这些现在都清不了".into()),
                            Err((_, e)) => return Err(e),
                        }
                    }
                };
                if !prep.can_execute {
                    return Err("这次没有能清的（文件都在用，或者刚改过）".into());
                }
                let _ = tx.send(Msg::CleanStarted(prep.will_delete().0));
                let txp = tx.clone();
                let last = Mutex::new(Instant::now() - Duration::from_secs(1));
                let rr = r.clone();
                let root2 = root.clone();
                agent::execute_clean(
                    &mut prep,
                    &a,
                    &t,
                    Some(&cancel),
                    move |p| {
                        let mut l = last.lock().unwrap();
                        if l.elapsed() >= Duration::from_millis(100) {
                            *l = Instant::now();
                            let _ = txp.send(Msg::CleanProgress { done: p.bytes_done, total: p.total_bytes });
                        }
                    },
                    move |dirs| refresh_snapshot(&rr, &root2, dirs),
                )
                .map_err(|(_, e)| e)?;
                let free_now = live_free(&root, 0);
                let _ = tx.send(Msg::Cleaned(outcome(&prep, free_now)));
                Ok(())
            });
        });
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn check_task(&self) {
        if let TaskMode::Fake(on) = self.cfg.task {
            let _ = self.tx.send(Msg::Task(Some(on)));
            return;
        }
        let tx = self.tx.clone();
        spawn("dw-tui-task", move || {
            let _ = tx.send(Msg::Task(crate::schedule::task_installed()));
        });
    }

    /// 只在用户选了“好”之后调用。
    pub fn install_task(&self) {
        if let TaskMode::Fake(_) = self.cfg.task {
            let (h, m) = crate::schedule::DEFAULT_TIME;
            let _ = self.tx.send(Msg::Installed(Ok(format!("{h:02}:{m:02}"))));
            return;
        }
        let tx = self.tx.clone();
        spawn("dw-tui-install", move || {
            let o = Opts { install: true, quiet: true, ..Default::default() };
            let r = match crate::auto::install_task(&o) {
                Ok(i) if i.ok => Ok(i.daily_at),
                Ok(i) => Err(i.message),
                Err(e) => Err(e),
            };
            let _ = tx.send(Msg::Installed(r));
        });
    }
}

/// 清完更新快照（和 `clean` 一样只重扫受影响的子树）。后台的 AI 还拿着扫描结果时等它一会儿；
/// 等不到就把这份快照作废（下次 `clean` / 打开界面会重扫），免得留下一份过时的。
fn refresh_snapshot(r: &RwLock<ScanResult>, root: &str, dirs: &[String]) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(mut w) = r.try_write() {
            let _ = diskwhy_core::action::refresh::refresh_dirs(&mut w, dirs);
            if agent::save_cache_quiet(&w).is_err() {
                if let Some(p) = agent::cache_path(root) {
                    let _ = std::fs::remove_file(p);
                }
            }
            return;
        }
        if Instant::now() >= deadline {
            if let Some(p) = agent::cache_path(root) {
                let _ = std::fs::remove_file(p);
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 扫描 + 预检 → 界面要的清单。
pub fn build_offer(root: &str, r: &ScanResult, a: &Analysis, safe: Option<&CleanPrep>) -> Offer {
    let mut out = Offer { drive: drive_letter(root), free: live_free(root, r.free_bytes), ..Default::default() };
    if let Some(p) = safe.filter(|p| p.can_execute) {
        let bytes = p.group_bytes();
        for g in a.cands.iter().filter(|g| g.tier == Tier::Safe) {
            let b = bytes.get(&g.key).copied().unwrap_or(0);
            if b > 0 {
                out.safe.push(Item { id: g.key.clone(), name: g.name.clone(), what: first_clause(&g.what), lose: lose_of(g), bytes: b, review: false });
            }
        }
    }
    for g in a.cands.iter().filter(|g| g.tier == Tier::Review && g.deletable_bytes > 0 && g.paths.iter().any(|p| p.deletable)) {
        out.review.push(Item { id: g.key.clone(), name: g.name.clone(), what: first_clause(&g.what), lose: lose_of(g), bytes: g.deletable_bytes, review: true });
    }
    out.safe.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    out.review.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    out.review.truncate(40);
    out
}

fn lose_of(g: &diskwhy_core::explain::candidates::CandidateGroup) -> String {
    g.lose_short.clone().filter(|s| !s.trim().is_empty()).or_else(|| agent::lose_label(g.lose_kind).map(String::from)).unwrap_or_default()
}

/// 执行报告 → 结果页。
pub fn outcome(prep: &CleanPrep, free_now: u64) -> Outcome {
    let Some(r) = &prep.report else { return Outcome { free_now, ..Default::default() } };
    Outcome {
        freed: r.freed_bytes,
        free_now,
        skipped: r.skipped_by_reason.iter().map(|(k, v)| (k.clone(), v.count)).collect(),
        failed: r.failed,
        recycled: r.by_dest.recycle.bytes,
        stashed: r.by_dest.quarantine.bytes,
        stash_drive: prep.stash_dir().map(drive_letter),
        cancelled: r.cancelled,
    }
}
