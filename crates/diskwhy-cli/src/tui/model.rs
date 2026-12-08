//! 界面的状态机：只有数据和状态转换，不碰终端、不碰磁盘（单元测试直接喂按键和消息）。
//!
//! - [`Key`]：用户按了什么；[`Msg`]：后台（扫描 / 预检 / 清理 / 定时任务）报回来的事；
//! - [`App::key`] / [`App::msg`] 改状态，返回要后台去做的 [`Effect`]（扫描、清理、查 / 装定时任务、退出）。

use serde::{Deserialize, Serialize};

/// 清单里的一项（一个候选组）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// 候选组 id（`clean --ids` 用的那个）。
    pub id: String,
    pub name: String,
    /// 一句话“这是什么”（已取第一小句）。
    pub what: String,
    /// 删了会怎样（短语，要你判断的那些才显示）。
    pub lose: String,
    /// 这次会清的字节（放心清的：预检之后的实数；要你判断的：扫描时能清的大小）。
    pub bytes: u64,
    /// 要你判断（review 档）。
    pub review: bool,
}

/// 扫描 + 预检之后交给界面的东西。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    /// 盘符字母（`C`）。
    pub drive: String,
    /// 现在剩多少（实时查的）。
    pub free: u64,
    /// 可放心清理、`clean --safe` 会清的，大的在前。
    pub safe: Vec<Item>,
    /// 要你判断的，大的在前（只在完整清单里出现，默认不勾）。
    pub review: Vec<Item>,
}

impl Offer {
    pub fn safe_bytes(&self) -> u64 {
        self.safe.iter().map(|i| i.bytes).sum()
    }
    /// 清理后能到多少。
    pub fn after(&self) -> u64 {
        self.free.saturating_add(self.safe_bytes())
    }
    /// 完整清单的顺序：放心清的在前，要你判断的在后。
    pub fn all(&self) -> impl Iterator<Item = &Item> {
        self.safe.iter().chain(self.review.iter())
    }
}

/// 清完的结果。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    /// C 盘实际多出来的（剩余空间实测差值，按这次该腾出的量封顶）。
    pub freed: u64,
    /// 清完后 C 盘剩多少。
    pub free_now: u64,
    /// 跳过的文件按原因分（原因代码 locked / running / hot / … → 个数）。
    pub skipped: Vec<(String, usize)>,
    pub failed: usize,
    /// 放进回收站的（要你判断的那些在没有别的盘时进回收站：不腾出 C 盘空间）。
    pub recycled: u64,
    /// 挪进别的盘暂存区的。
    pub stashed: u64,
    /// 暂存区所在盘的字母（`D`）。
    pub stash_drive: Option<String>,
    /// 中途按了停下。
    pub cancelled: bool,
}

/// 后台忙什么（扫描屏上显示）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Busy {
    /// 刚开始 / 读上次的扫描结果。
    Starting,
    /// 正在扫，已看多少个文件。
    Scanning(u64),
    /// 正在核对能清的（列文件 + 预检），已查多少个。
    Checking(u64),
}

/// 每天自动维护那一问的状态。
#[derive(Debug, Clone, PartialEq)]
pub enum Daily {
    /// 正在查装没装（什么都不显示）。
    Checking,
    /// 没装：问一句。`sel` 0 = 好，1 = 不用。
    Ask { sel: usize },
    Installing,
    /// 本来就开着。
    AlreadyOn,
    /// 刚装好，每天几点。
    Installed(String),
    /// 没装上。
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Screen {
    /// 扫描 / 核对中。
    Busy(Busy),
    /// 出错（扫描失败之类）。
    Failed(String),
    /// 一问一答：`sel` 0 = 好，清理；1 = 我自己挑（展开完整清单）。不想清就按 q 退出。
    Question { sel: usize },
    /// 没有可放心清的：`sel` 在 [`App::nothing_choices`] 里。
    Nothing { sel: usize },
    /// 完整清单：光标、勾选（和 `Offer::all()` 一一对应）。
    List { cursor: usize, checked: Vec<bool> },
    /// 清理中。`preparing` = 还在核对（完整清单换了选择时要重新预检）；`stopping` = 按了停下。
    Cleaning { done: u64, total: u64, preparing: bool, stopping: bool },
    /// 清完了。
    Done { out: Outcome, daily: Daily },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Space,
    Esc,
    /// q
    Quit,
    CtrlC,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    Scanning(u64),
    Checking(u64),
    Ready(Offer),
    Failed(String),
    /// 预检完了、开始真的清（要清的总字节）。
    CleanStarted(u64),
    CleanProgress { done: u64, total: u64 },
    Cleaned(Outcome),
    CleanFailed(String),
    /// 定时任务装了没有（查不了是 None）。
    Task(Option<bool>),
    /// 装定时任务的结果：Ok(每天几点) / Err(原因)。
    Installed(Result<String, String>),
}

/// 清哪些。
#[derive(Debug, Clone, PartialEq)]
pub enum CleanReq {
    /// 和 `clean --safe --yes` 完全一样（用扫描后已经预检好的那份计划）。
    Safe,
    /// 完整清单里勾的这些 id（`clean --ids … --yes`，要你判断的那些按 CLI 的规矩：不直接删）。
    Pick(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Clean(CleanReq),
    /// 清理中按了停下。
    Cancel,
    CheckTask,
    /// 只在“以后每天自动帮你维护吗？”选了“好”时发出。
    InstallTask,
    Quit,
}

pub const QUESTION_CHOICES: usize = 2;

#[derive(Debug, Clone)]
pub struct App {
    pub screen: Screen,
    pub offer: Option<Offer>,
    /// 盘符字母（扫描结果出来之前也要显示“C 盘”）。
    pub drive: String,
    /// 每 ~100 ms 加一（转圈用）。
    pub tick: u64,
    pub quit: bool,
}

impl App {
    pub fn new(drive: &str) -> Self {
        App { screen: Screen::Busy(Busy::Starting), offer: None, drive: drive.to_string(), tick: 0, quit: false }
    }

    /// 在等用户按键（不是扫描 / 清理中）。脚本化测试只在这种时候送下一个键。
    pub fn waiting_for_user(&self) -> bool {
        match &self.screen {
            Screen::Busy(_) | Screen::Cleaning { .. } => false,
            Screen::Done { daily, .. } => !matches!(daily, Daily::Checking | Daily::Installing),
            _ => true,
        }
    }

    /// 没有可放心清的时候的选项。
    pub fn nothing_choices(&self) -> Vec<&'static str> {
        match &self.offer {
            Some(o) if !o.review.is_empty() => vec!["我自己挑"],
            _ => vec!["好"],
        }
    }

    pub fn on_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
    }

    fn quit(&mut self) -> Vec<Effect> {
        self.quit = true;
        vec![Effect::Quit]
    }

    fn to_list(&mut self) {
        let Some(o) = &self.offer else { return };
        let checked = o.all().map(|i| !i.review).collect();
        self.screen = Screen::List { cursor: 0, checked };
    }

    /// 回到一问一答（或“没有可清的”），光标停在“完整清单”那一项。
    fn back_from_list(&mut self) {
        let has_safe = self.offer.as_ref().is_some_and(|o| !o.safe.is_empty());
        self.screen = if has_safe { Screen::Question { sel: 1 } } else { Screen::Nothing { sel: 0 } };
    }

    pub fn key(&mut self, k: Key) -> Vec<Effect> {
        match &mut self.screen {
            Screen::Busy(_) | Screen::Failed(_) => match k {
                Key::Quit | Key::Esc | Key::CtrlC => self.quit(),
                Key::Enter if matches!(self.screen, Screen::Failed(_)) => self.quit(),
                _ => vec![],
            },
            Screen::Question { sel } => match k {
                Key::Up => {
                    *sel = sel.saturating_sub(1);
                    vec![]
                }
                Key::Down => {
                    *sel = (*sel + 1).min(QUESTION_CHOICES - 1);
                    vec![]
                }
                Key::Enter => match *sel {
                    0 => {
                        let total = self.offer.as_ref().map(|o| o.safe_bytes()).unwrap_or(0);
                        self.screen = Screen::Cleaning { done: 0, total, preparing: false, stopping: false };
                        vec![Effect::Clean(CleanReq::Safe)]
                    }
                    _ => {
                        self.to_list();
                        vec![]
                    }
                },
                Key::Quit | Key::Esc | Key::CtrlC => self.quit(),
                _ => vec![],
            },
            Screen::Nothing { .. } => {
                let has_review = matches!(&self.offer, Some(o) if !o.review.is_empty());
                match k {
                    Key::Enter if has_review => {
                        self.to_list();
                        vec![]
                    }
                    Key::Enter | Key::Quit | Key::Esc | Key::CtrlC => self.quit(),
                    _ => vec![],
                }
            }
            Screen::List { cursor, checked } => match k {
                Key::Up => {
                    *cursor = cursor.saturating_sub(1);
                    vec![]
                }
                Key::Down => {
                    *cursor = (*cursor + 1).min(checked.len().saturating_sub(1));
                    vec![]
                }
                Key::Space => {
                    if let Some(c) = checked.get_mut(*cursor) {
                        *c = !*c;
                    }
                    vec![]
                }
                Key::Enter => {
                    let Some(o) = &self.offer else { return vec![] };
                    let picked: Vec<&Item> = o.all().zip(checked.iter()).filter(|(_, c)| **c).map(|(i, _)| i).collect();
                    if picked.is_empty() {
                        return vec![];
                    }
                    let total = picked.iter().map(|i| i.bytes).sum();
                    let ids = picked.iter().map(|i| i.id.clone()).collect();
                    self.screen = Screen::Cleaning { done: 0, total, preparing: true, stopping: false };
                    vec![Effect::Clean(CleanReq::Pick(ids))]
                }
                Key::Esc => {
                    self.back_from_list();
                    vec![]
                }
                Key::Quit | Key::CtrlC => self.quit(),
                Key::Other => vec![],
            },
            Screen::Cleaning { stopping, .. } => match k {
                // 清理中不直接退出：先停下（已经清掉的就清掉了，剩下的原样不动），等结果出来
                Key::CtrlC | Key::Quit | Key::Esc if !*stopping => {
                    *stopping = true;
                    vec![Effect::Cancel]
                }
                _ => vec![],
            },
            Screen::Done { daily, .. } => match daily {
                Daily::Ask { sel } => match k {
                    Key::Up => {
                        *sel = 0;
                        vec![]
                    }
                    Key::Down => {
                        *sel = 1;
                        vec![]
                    }
                    Key::Enter if *sel == 0 => {
                        *daily = Daily::Installing;
                        vec![Effect::InstallTask]
                    }
                    Key::Enter | Key::Quit | Key::Esc | Key::CtrlC => self.quit(),
                    _ => vec![],
                },
                Daily::Installing => match k {
                    Key::CtrlC => self.quit(),
                    _ => vec![],
                },
                _ => match k {
                    Key::Enter | Key::Quit | Key::Esc | Key::CtrlC => self.quit(),
                    _ => vec![],
                },
            },
        }
    }

    pub fn msg(&mut self, m: Msg) -> Vec<Effect> {
        match m {
            Msg::Scanning(n) => {
                if matches!(self.screen, Screen::Busy(_)) {
                    self.screen = Screen::Busy(Busy::Scanning(n));
                }
                vec![]
            }
            Msg::Checking(n) => {
                match &mut self.screen {
                    Screen::Busy(_) => self.screen = Screen::Busy(Busy::Checking(n)),
                    Screen::Cleaning { preparing: true, .. } => {}
                    _ => {}
                }
                vec![]
            }
            Msg::Ready(o) => {
                if !matches!(self.screen, Screen::Busy(_)) {
                    return vec![];
                }
                self.drive = o.drive.clone();
                self.screen = if o.safe.is_empty() { Screen::Nothing { sel: 0 } } else { Screen::Question { sel: 0 } };
                self.offer = Some(o);
                vec![]
            }
            Msg::Failed(e) => {
                if matches!(self.screen, Screen::Busy(_)) {
                    self.screen = Screen::Failed(e);
                }
                vec![]
            }
            Msg::CleanStarted(t) => {
                if let Screen::Cleaning { total, preparing, .. } = &mut self.screen {
                    *total = t;
                    *preparing = false;
                }
                vec![]
            }
            Msg::CleanProgress { done: d, total: t } => {
                if let Screen::Cleaning { done, total, preparing, .. } = &mut self.screen {
                    *done = d;
                    if t > 0 {
                        *total = t;
                    }
                    *preparing = false;
                }
                vec![]
            }
            Msg::Cleaned(out) => {
                if !matches!(self.screen, Screen::Cleaning { .. }) {
                    return vec![];
                }
                if let Some(o) = &mut self.offer {
                    o.free = out.free_now;
                }
                self.screen = Screen::Done { out, daily: Daily::Checking };
                vec![Effect::CheckTask]
            }
            Msg::CleanFailed(e) => {
                if matches!(self.screen, Screen::Cleaning { .. }) {
                    self.screen = Screen::Failed(e);
                }
                vec![]
            }
            Msg::Task(state) => {
                if let Screen::Done { daily, .. } = &mut self.screen {
                    if *daily == Daily::Checking {
                        *daily = if state == Some(true) { Daily::AlreadyOn } else { Daily::Ask { sel: 0 } };
                    }
                }
                vec![]
            }
            Msg::Installed(r) => {
                if let Screen::Done { daily, .. } = &mut self.screen {
                    if *daily == Daily::Installing {
                        *daily = match r {
                            Ok(at) => Daily::Installed(at),
                            Err(_) => Daily::Failed,
                        };
                    }
                }
                vec![]
            }
        }
    }
}

/// 跳过原因 → 大白话（结果页那一行用）。
pub fn reason_cn(code: &str) -> &'static str {
    match code {
        "locked" | "running" => "正被程序占用",
        "hot" | "recent" => "刚改过",
        "no_permission" => "要管理员权限",
        "cloud" => "在云盘里",
        "missing" | "changed" => "已经变了",
        _ => "暂时动不了",
    }
}

/// 结果页“跳过了什么”的那一行；没跳过、没失败时为 None。
pub fn skipped_line(out: &Outcome) -> Option<String> {
    let mut groups: Vec<(&'static str, usize)> = Vec::new();
    for (code, n) in &out.skipped {
        if *n == 0 {
            continue;
        }
        let r = reason_cn(code);
        match groups.iter_mut().find(|(g, _)| *g == r) {
            Some(g) => g.1 += n,
            None => groups.push((r, *n)),
        }
    }
    if out.failed > 0 {
        match groups.iter_mut().find(|(g, _)| *g == "暂时动不了") {
            Some(g) => g.1 += out.failed,
            None => groups.push(("暂时动不了", out.failed)),
        }
    }
    groups.sort_by(|a, b| b.1.cmp(&a.1));
    let total: usize = groups.iter().map(|g| g.1).sum();
    match groups.len() {
        0 => None,
        1 => Some(format!("有 {total} 个文件{}，跳过了", groups[0].0)),
        _ => Some(format!("有 {total} 个文件这次没动（{}）", groups.iter().take(3).map(|g| g.0).collect::<Vec<_>>().join("、"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, gb10: u64, review: bool) -> Item {
        Item { id: id.into(), name: id.into(), what: String::new(), lose: String::new(), bytes: gb10 * 107_374_182, review }
    }

    fn offer() -> Offer {
        Offer { drive: "C".into(), free: 25 << 30, safe: vec![item("a", 27, false), item("b", 10, false)], review: vec![item("r", 21, true)] }
    }

    fn ready() -> App {
        let mut a = App::new("C");
        assert_eq!(a.msg(Msg::Scanning(120_000)), vec![]);
        assert_eq!(a.screen, Screen::Busy(Busy::Scanning(120_000)));
        a.msg(Msg::Checking(10));
        assert_eq!(a.screen, Screen::Busy(Busy::Checking(10)));
        a.msg(Msg::Ready(offer()));
        a
    }

    #[test]
    fn scan_then_question() {
        let a = ready();
        assert_eq!(a.screen, Screen::Question { sel: 0 });
        assert!(a.waiting_for_user());
        assert_eq!(a.offer.as_ref().unwrap().safe_bytes(), 37 * 107_374_182);
    }

    #[test]
    fn quit_keys_on_question() {
        for k in [Key::Quit, Key::Esc, Key::CtrlC] {
            let mut a = ready();
            assert_eq!(a.key(k), vec![Effect::Quit]);
            assert!(a.quit);
        }
        let mut a = ready();
        a.key(Key::Down);
        a.key(Key::Down);
        a.key(Key::Down); // 停在最后一项，不绕回去
        assert_eq!(a.screen, Screen::Question { sel: 1 });
        assert_eq!(a.key(Key::Enter), vec![], "最后一项是「我自己挑」，不是退出");
        assert!(matches!(a.screen, Screen::List { .. }));
    }

    #[test]
    fn clean_safe_then_daily_question_then_install() {
        let mut a = ready();
        assert_eq!(a.key(Key::Enter), vec![Effect::Clean(CleanReq::Safe)]);
        assert!(matches!(a.screen, Screen::Cleaning { preparing: false, stopping: false, .. }));
        assert!(!a.waiting_for_user());
        a.msg(Msg::CleanProgress { done: 5, total: 10 });
        assert!(matches!(a.screen, Screen::Cleaning { done: 5, total: 10, .. }));
        let out = Outcome { freed: 3 << 30, free_now: 28 << 30, ..Default::default() };
        assert_eq!(a.msg(Msg::Cleaned(out.clone())), vec![Effect::CheckTask]);
        assert_eq!(a.offer.as_ref().unwrap().free, 28 << 30);
        assert!(!a.waiting_for_user());
        a.msg(Msg::Task(Some(false)));
        assert_eq!(a.screen, Screen::Done { out: out.clone(), daily: Daily::Ask { sel: 0 } });
        // 只有在“好”上按回车才装
        assert_eq!(a.key(Key::Enter), vec![Effect::InstallTask]);
        assert_eq!(a.key(Key::Enter), vec![], "装的时候按回车不重复装");
        a.msg(Msg::Installed(Ok("12:30".into())));
        assert_eq!(a.screen, Screen::Done { out, daily: Daily::Installed("12:30".into()) });
        assert_eq!(a.key(Key::Enter), vec![Effect::Quit]);
    }

    #[test]
    fn daily_already_on_is_not_asked() {
        let mut a = ready();
        a.key(Key::Enter);
        a.msg(Msg::Cleaned(Outcome::default()));
        a.msg(Msg::Task(Some(true)));
        assert!(matches!(a.screen, Screen::Done { daily: Daily::AlreadyOn, .. }));
        assert_eq!(a.key(Key::Down), vec![]);
        assert_eq!(a.key(Key::Enter), vec![Effect::Quit]);
    }

    #[test]
    fn daily_declined_never_installs() {
        let mut a = ready();
        a.key(Key::Enter);
        a.msg(Msg::Cleaned(Outcome::default()));
        a.msg(Msg::Task(None)); // 查不了也问
        a.key(Key::Down);
        assert_eq!(a.key(Key::Enter), vec![Effect::Quit]);
        let mut b = ready();
        b.key(Key::Enter);
        b.msg(Msg::Cleaned(Outcome::default()));
        b.msg(Msg::Task(Some(false)));
        assert_eq!(b.key(Key::Esc), vec![Effect::Quit]);
    }

    #[test]
    fn ctrl_c_while_cleaning_stops_instead_of_quitting() {
        let mut a = ready();
        a.key(Key::Enter);
        assert_eq!(a.key(Key::CtrlC), vec![Effect::Cancel]);
        assert!(matches!(a.screen, Screen::Cleaning { stopping: true, .. }));
        assert_eq!(a.key(Key::CtrlC), vec![], "第二下不重复发");
        assert!(!a.quit);
        a.msg(Msg::Cleaned(Outcome { cancelled: true, ..Default::default() }));
        assert!(matches!(a.screen, Screen::Done { .. }));
    }

    #[test]
    fn full_list_toggle_and_clean_picked() {
        let mut a = ready();
        a.key(Key::Down);
        assert_eq!(a.key(Key::Enter), vec![]);
        // 放心清的默认勾上，要你判断的不勾
        assert_eq!(a.screen, Screen::List { cursor: 0, checked: vec![true, true, false] });
        a.key(Key::Space); // 去掉 a
        a.key(Key::Down);
        a.key(Key::Down);
        a.key(Key::Down); // 停在最后
        a.key(Key::Space); // 勾上 r
        assert_eq!(a.screen, Screen::List { cursor: 2, checked: vec![false, true, true] });
        assert_eq!(a.key(Key::Enter), vec![Effect::Clean(CleanReq::Pick(vec!["b".into(), "r".into()]))]);
        assert!(matches!(a.screen, Screen::Cleaning { preparing: true, total, .. } if total == 31 * 107_374_182));
        a.msg(Msg::CleanStarted(99));
        assert!(matches!(a.screen, Screen::Cleaning { preparing: false, total: 99, .. }));
    }

    #[test]
    fn full_list_nothing_checked_does_nothing_and_esc_goes_back() {
        let mut a = ready();
        a.key(Key::Down);
        a.key(Key::Enter);
        a.key(Key::Space);
        a.key(Key::Down);
        a.key(Key::Space);
        assert_eq!(a.key(Key::Enter), vec![], "一个都没勾时回车不清");
        assert_eq!(a.key(Key::Esc), vec![]);
        assert_eq!(a.screen, Screen::Question { sel: 1 });
    }

    #[test]
    fn nothing_safe_offers_list_of_review_items() {
        let mut a = App::new("C");
        let mut o = offer();
        o.safe.clear();
        a.msg(Msg::Ready(o));
        assert_eq!(a.screen, Screen::Nothing { sel: 0 });
        assert_eq!(a.nothing_choices(), vec!["我自己挑"]);
        a.key(Key::Enter);
        assert_eq!(a.screen, Screen::List { cursor: 0, checked: vec![false] });
        a.key(Key::Esc);
        assert_eq!(a.screen, Screen::Nothing { sel: 0 });
        let mut b = App::new("C");
        b.msg(Msg::Ready(Offer { drive: "C".into(), free: 1, ..Default::default() }));
        assert_eq!(b.nothing_choices(), vec!["好"]);
        assert_eq!(b.key(Key::Enter), vec![Effect::Quit]);
    }

    #[test]
    fn failures() {
        let mut a = App::new("C");
        a.msg(Msg::Failed("扫描失败".into()));
        assert_eq!(a.screen, Screen::Failed("扫描失败".into()));
        assert_eq!(a.key(Key::Enter), vec![Effect::Quit]);
        let mut b = ready();
        b.key(Key::Enter);
        b.msg(Msg::CleanFailed("x".into()));
        assert_eq!(b.screen, Screen::Failed("x".into()));
        // 扫描中可以直接退出（只读）
        let mut c = App::new("C");
        assert_eq!(c.key(Key::CtrlC), vec![Effect::Quit]);
    }

    #[test]
    fn stale_messages_are_ignored() {
        let mut a = ready();
        a.msg(Msg::Scanning(5));
        a.msg(Msg::Cleaned(Outcome::default()));
        a.msg(Msg::Task(Some(true)));
        assert_eq!(a.screen, Screen::Question { sel: 0 });
    }

    #[test]
    fn skipped_lines() {
        let mut o = Outcome::default();
        assert_eq!(skipped_line(&o), None);
        o.skipped = vec![("locked".into(), 9), ("running".into(), 3)];
        assert_eq!(skipped_line(&o).unwrap(), "有 12 个文件正被程序占用，跳过了");
        o.skipped.push(("hot".into(), 2));
        o.failed = 1;
        assert_eq!(skipped_line(&o).unwrap(), "有 15 个文件这次没动（正被程序占用、刚改过、暂时动不了）");
    }
}
