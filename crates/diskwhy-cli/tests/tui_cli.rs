//! 全屏界面（不带参数运行）的端到端测试：真的跑编译出来的 exe，用隐藏的无头模式
//! （`DISKWHY_TUI_HEADLESS`，画进 TestBackend、按键来自 `DISKWHY_TUI_KEYS`，最后一屏的文字打到 stdout）。
//!
//! 和 `agent_cli.rs` / `auto_cli.rs` 一样：**所有删除 / 移动都只针对本测试自己建的假目录树**（放在 `target\tmp`，D 盘）；
//! 子进程的 `LOCALAPPDATA` / `APPDATA` / `USERPROFILE` 指到假树（内置规则按它们展开），`DISKWHY_DATA_DIR` 指到假树里的
//! `data`，`DISKWHY_NO_TOAST=1`；`DISKWHY_TUI_PATH` 让界面只看假树，`DISKWHY_TUI_STASH` 是 D 盘上的临时暂存区；
//! 定时任务一律是假的（`DISKWHY_TUI_TASK`），不碰任务计划程序。
#![cfg(windows)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

const BIN: &str = env!("CARGO_BIN_EXE_diskwhy-cli");

struct Fx {
    root: PathBuf,
}

impl Fx {
    fn new(tag: &str) -> Self {
        let uniq = format!("{}-{}", std::process::id(), SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos());
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("dwtui-{tag}-{uniq}"));
        for d in ["home", "local", "roaming", "data", "stash"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let fx = Fx { root };
        // safe：pip 缓存（150 KB）、npm 缓存（70 KB）；review：whisper 模型；keep：Chrome 用户资料
        fx.old("local\\pip\\cache\\http\\a\\1.bin", 40_000);
        fx.old("local\\pip\\cache\\http\\b\\2.bin", 50_000);
        fx.old("local\\pip\\cache\\wheels\\3.whl", 60_000);
        fx.old("local\\npm-cache\\_cacache\\content-v2\\x.tgz", 70_000);
        fx.old("home\\.cache\\whisper\\base.pt", 90_000);
        fx.old("local\\Google\\Chrome\\User Data\\Default\\Bookmarks", 5_000);
        fx
    }
    fn p(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }
    fn old(&self, rel: &str, n: usize) {
        let p = self.p(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, vec![b'x'; n]).unwrap();
        let f = fs::OpenOptions::new().write(true).open(&p).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(7200)).unwrap();
    }
    fn base(&self) -> Command {
        let mut c = Command::new(BIN);
        c.env("LOCALAPPDATA", self.p("local"))
            .env("APPDATA", self.p("roaming"))
            .env("USERPROFILE", self.p("home"))
            .env("DISKWHY_DATA_DIR", self.p("data"))
            .env("DISKWHY_NO_TOAST", "1")
            .env_remove("OneDrive")
            .env_remove("OneDriveConsumer")
            .env_remove("OneDriveCommercial")
            .stdin(Stdio::null());
        for k in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"] {
            c.env_remove(k);
        }
        c
    }
    /// 不带参数运行无头界面，返回 (退出码, 走过的画面, 最后一屏文字)。
    fn tui(&self, keys: &str, task: &str) -> (i32, String, String) {
        let out = self
            .base()
            .env("DISKWHY_TUI_HEADLESS", "100x30")
            .env("DISKWHY_TUI_PATH", self.p(""))
            .env("DISKWHY_TUI_STASH", self.p("stash"))
            .env("DISKWHY_TUI_TASK", task)
            .env("DISKWHY_TUI_KEYS", keys)
            .env("DISKWHY_TUI_TIMEOUT", "120")
            .output()
            .expect("运行 diskwhy-cli 失败");
        let s = String::from_utf8(out.stdout).expect("stdout 不是 UTF-8");
        let (first, rest) = s.split_once('\n').unwrap_or((&s, ""));
        let screens = first.trim().strip_prefix("screens: ").unwrap_or("").to_string();
        (out.status.code().unwrap_or(-1), screens, rest.to_string())
    }
    fn exists(&self, rel: &str) -> bool {
        self.p(rel).exists()
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn walk(d: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Ok(rd) = fs::read_dir(d) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                v.extend(walk(&p));
            } else {
                v.push(p);
            }
        }
    }
    v
}

#[test]
fn no_args_without_a_terminal_behaves_as_before() {
    let fx = Fx::new("notty");
    let out = fx.base().stdout(Stdio::piped()).output().unwrap();
    assert_eq!(out.status.code(), Some(1), "不带参数、不是终端：照旧打印帮助、退出码 1");
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.starts_with("diskwhy-cli - scan a Windows drive"), "{s}");
    assert!(s.contains("interactive"), "帮助里要说明不带参数会打开全屏界面：{s}");
    // 有参数时也照旧
    let out = fx.base().arg("--version").output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("diskwhy-cli "));
}

#[test]
fn question_lists_only_safe_items_and_quits_without_touching_anything() {
    let fx = Fx::new("ask");
    let (code, screens, t) = fx.tui("", "off");
    assert_eq!(code, 0, "{t}");
    assert!(screens.ends_with("question"), "{screens}");
    assert!(t.contains("帮你把这些清掉吗？"), "{t}");
    assert!(t.contains("pip 缓存") && t.contains("npm 缓存"), "{t}");
    assert!(!t.contains("Whisper"), "要你判断的不出现在一问一答里：\n{t}");
    assert!(t.contains("❯ 好，清理"), "{t}");
    // 只看了一眼，什么都没动
    assert!(fx.exists("local\\pip\\cache\\wheels\\3.whl") && fx.exists("local\\npm-cache\\_cacache\\content-v2\\x.tgz"));
    // q 也一样
    let (code, screens, _) = fx.tui("q", "off");
    assert_eq!(code, 0);
    assert!(screens.ends_with("question"), "{screens}");
    assert!(fx.exists("local\\pip\\cache\\wheels\\3.whl"));
}

#[test]
fn enter_cleans_like_clean_safe_yes_then_asks_about_daily() {
    let fx = Fx::new("clean");
    let (code, screens, t) = fx.tui("enter", "off");
    assert_eq!(code, 0, "{t}");
    assert!(screens.contains("question") && screens.contains("done"), "{screens}");
    assert!(t.contains("腾出来了"), "{t}");
    assert!(t.contains("盘现在"), "{t}");
    assert!(t.contains("以后每天自动帮你维护吗？") && t.contains("❯ 好") && t.contains("不用"), "{t}");
    // safe 档直接删掉（和 clean --safe --yes 一样），review / keep 原样不动，暂存区里什么都没有
    assert!(!fx.exists("local\\pip\\cache\\wheels\\3.whl") && !fx.exists("local\\pip\\cache\\http\\a\\1.bin"));
    assert!(!fx.exists("local\\npm-cache\\_cacache\\content-v2\\x.tgz"));
    assert!(fx.exists("home\\.cache\\whisper\\base.pt"), "要你判断的不动");
    assert!(fx.exists("local\\Google\\Chrome\\User Data\\Default\\Bookmarks"), "建议保留的不动");
    assert!(walk(&fx.p("stash")).is_empty(), "可放心清理的直接删，不进暂存区");
    // 和 clean 一样记动作日志（在测试自己的数据目录里）
    let log = fs::read_to_string(fx.p("data\\actions.log")).expect("要有 actions.log");
    assert!(log.contains("pip"), "{log}");
}

#[test]
fn saying_yes_installs_the_daily_task_and_already_on_is_not_asked() {
    let fx = Fx::new("daily");
    let (code, _, t) = fx.tui("enter,enter", "off");
    assert_eq!(code, 0, "{t}");
    assert!(t.contains("每天自动维护：开好了，每天 12:30"), "{t}");
    let fx2 = Fx::new("daily-on");
    let (code, _, t) = fx2.tui("enter", "on");
    assert_eq!(code, 0, "{t}");
    assert!(t.contains("每天自动维护：已开着") && !t.contains("以后每天"), "{t}");
}

#[test]
fn full_list_can_add_a_review_item_which_goes_to_the_stash_not_deleted() {
    let fx = Fx::new("list");
    // 先看完整清单：放心清的两项默认勾上，whisper（要你判断）在下面不勾
    let (code, screens, t) = fx.tui("down,enter", "off");
    assert_eq!(code, 0);
    assert!(screens.ends_with("list"), "{screens}");
    assert!(t.contains("可以放心清") && t.contains("要你判断"), "{t}");
    assert!(t.contains("● pip 缓存") || t.contains("●"), "{t}");
    assert!(t.contains("○"), "要你判断的默认不勾：\n{t}");
    // 去掉 npm 缓存、勾上 whisper，回车清理
    let (code, screens, t) = fx.tui("down,enter,down,space,down,space,enter", "off");
    assert_eq!(code, 0, "{t}");
    assert!(screens.contains("list") && screens.contains("done"), "{screens}\n{t}");
    assert!(!fx.exists("local\\pip\\cache\\wheels\\3.whl"), "勾着的 pip 缓存清掉了");
    assert!(fx.exists("local\\npm-cache\\_cacache\\content-v2\\x.tgz"), "去掉勾的 npm 缓存不动");
    assert!(!fx.exists("home\\.cache\\whisper\\base.pt"), "勾上的 whisper 挪走了");
    let stashed: Vec<_> = walk(&fx.p("stash")).into_iter().filter(|p| p.file_name().is_some_and(|n| n == "base.pt")).collect();
    assert_eq!(stashed.len(), 1, "要你判断的进暂存区（不直接删）：{:?}", walk(&fx.p("stash")));
    assert!(t.contains("暂存区"), "结果页要说清楚放在暂存区：\n{t}");
    // Esc 回到一问一答
    let (_, screens, t) = fx.tui("down,enter,esc", "off");
    assert!(screens.ends_with("question"), "{screens}");
    assert!(t.contains("❯ 我自己挑") && !t.contains("不用了"), "{t}");
}
