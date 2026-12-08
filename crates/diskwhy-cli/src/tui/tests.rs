//! 画面测试：用 ratatui 的 TestBackend 画出每一屏，检查关键文字、中文对齐、窄窗口 / 矮窗口。

use super::model::*;
use super::theme::Theme;
use super::{buffer_json, buffer_lines, view};
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use ratatui::Terminal;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

fn gb(x: f64) -> u64 {
    (x * GIB) as u64
}

fn it(id: &str, name: &str, bytes: u64, what: &str, review: bool, lose: &str) -> Item {
    Item { id: id.into(), name: name.into(), what: what.into(), lose: lose.into(), bytes, review }
}

/// 效果图里的那份清单。
fn mock_offer() -> Offer {
    Offer {
        drive: "C".into(),
        free: gb(23.3),
        safe: vec![
            it("netease", "网易云音乐缓存", gb(2.7), "听歌时自动缓存的歌", false, ""),
            it("wechat-log", "微信日志", gb(1.0), "微信排查问题用的记录", false, ""),
            it("gpu", "显卡缓存", 853 << 20, "打游戏时显卡存的临时数据", false, ""),
            it("pw", "测试用浏览器", 716 << 20, "自动化测试工具自带的浏览器", false, ""),
            it("wu", "软件更新包", 711 << 20, "已经装好的更新留下的安装包", false, ""),
            it("vscode", "VS Code 缓存", 654 << 20, "编辑器的扩展安装包和缓存", false, ""),
        ],
        review: vec![
            it("claude-bak", "Claude 会话备份", gb(2.1), "", true, "找不回来"),
            it("dl", "下载里的安装包", gb(1.4), "", true, "可能有你的东西"),
            it("old", "旧版软件", 920 << 20, "", true, "要重新下载"),
        ],
    }
}

fn app_with(screen: Screen) -> App {
    let mut a = App::new("C");
    a.offer = Some(mock_offer());
    a.screen = screen;
    a
}

fn render(app: &App, w: u16, h: u16) -> Buffer {
    render_th(app, w, h, &Theme::new(true))
}

fn render_th(app: &App, w: u16, h: u16, th: &Theme) -> Buffer {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| {
        let a = f.area();
        view::draw(f.buffer_mut(), a, app, th)
    })
    .unwrap();
    t.backend().buffer().clone()
}

fn text(buf: &Buffer) -> String {
    buffer_lines(buf).join("\n")
}

/// 找到某段文字在第几行、从第几格开始（按显示宽度算的列）。
fn find(buf: &Buffer, needle: &str) -> Option<(u16, u16)> {
    let a = buf.area;
    for y in 0..a.height {
        // 按格拼出这一行，同时记下每个字符所在的格
        let mut s = String::new();
        let mut cols = Vec::new();
        let mut skip = 0;
        for x in 0..a.width {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let sym = buf[(x, y)].symbol();
            for _ in sym.chars() {
                cols.push(x);
            }
            s.push_str(sym);
            skip = super::text::width(sym).saturating_sub(1);
        }
        if let Some(i) = s.find(needle) {
            let ci = s[..i].chars().count();
            return Some((cols[ci], y));
        }
    }
    None
}

#[test]
fn question_matches_mockup_layout() {
    let b = render(&app_with(Screen::Question { sel: 0 }), 108, 31);
    let t = text(&b);
    for s in [
        "DiskWhy",
        "C 盘",
        "GB",
        "还剩这么多",
        "清理后能到",
        "帮你把这些清掉吗？",
        "网易云音乐缓存",
        "听歌时自动缓存的歌",
        "VS Code 缓存",
        "都是删了会自己长回来、或者用不上的东西",
        "❯ 好，清理 6.6 GB",
        "我自己挑",
        "↑↓ 选择 · 回车 确定 · q 退出",
    ] {
        assert!(t.contains(s), "缺少「{s}」：\n{t}");
    }
    // 和效果图同一个位置：108×31 时内容栏从第 18 列开始，头在第 2 行，大数字 5–7 行，框 14–22 行
    assert_eq!(find(&b, "DiskWhy"), Some((19, 2)));
    assert_eq!(find(&b, "还剩这么多").map(|p| p.1), Some(7));
    assert_eq!(find(&b, "帮你把这些清掉吗？"), Some((18, 13)));
    assert_eq!(find(&b, "╭"), Some((18, 14)));
    assert_eq!(find(&b, "╰"), Some((18, 22)));
    assert_eq!(find(&b, "好，清理").map(|p| p.1), Some(24));
    assert_eq!(find(&b, "↑↓").map(|p| p.1), Some(28));
    // 中文占两格：所有名字从同一列开始，大小右对齐到同一列，说明从同一列开始
    let names = ["网易云音乐缓存", "微信日志", "显卡缓存", "测试用浏览器", "软件更新包", "VS Code 缓存"];
    let sizes = ["2.7 GB", "1.0 GB", "853 MB", "716 MB", "711 MB", "654 MB"];
    let whats = ["听歌时自动缓存的歌", "微信排查问题用的记录", "打游戏时显卡存的临时数据", "自动化测试工具自带的浏览器", "已经装好的更新留下的安装包", "编辑器的扩展安装包和缓存"];
    for i in 0..6 {
        let (nx, ny) = find(&b, names[i]).unwrap();
        assert_eq!((nx, ny), (23, 15 + i as u16), "{}", names[i]);
        let (sx, sy) = find(&b, sizes[i]).unwrap();
        assert_eq!((sx + 5, sy), (50, ny), "大小 {} 应右对齐到第 50 列", sizes[i]);
        assert_eq!(find(&b, whats[i]), Some((54, ny)));
    }
    // 颜色：头是紫底白字，大数字粉色，31.x GB 薄荷绿加粗，选中的选项粉色
    let th = Theme::new(true);
    assert_eq!(b[(19u16, 2u16)].bg, th.purple);
    let (ax, ay) = find(&b, "清理后能到").unwrap();
    let mint = &b[(ax + 11, ay)];
    assert_eq!(mint.fg, th.mint);
    assert!(mint.modifier.contains(Modifier::BOLD));
    assert!((18..40).any(|x| b[(x, 5u16)].fg == th.pink && b[(x, 5u16)].symbol() != " "), "大数字是粉色半格字");
    let (cx, cy) = find(&b, "好，清理").unwrap();
    assert_eq!(b[(cx, cy)].fg, th.pink);
    let (dx, dy) = find(&b, "我自己挑").unwrap();
    assert_eq!(b[(dx, dy)].fg, th.dim);
    // 背景不铺色（用终端自己的底色）
    assert_eq!(b[(0u16, 0u16)].bg, Color::Reset);
    assert_eq!(b[(60u16, 16u16)].bg, Color::Reset);
}

#[test]
fn question_selection_moves_the_arrow() {
    let b = render(&app_with(Screen::Question { sel: 1 }), 100, 30);
    let t = text(&b);
    assert!(t.contains("❯ 我自己挑"), "{t}");
    assert!(!t.contains("❯ 好"));
}

#[test]
fn narrow_window_drops_the_what_column() {
    let b = render(&app_with(Screen::Question { sel: 0 }), 48, 30);
    let t = text(&b);
    assert!(t.contains("网易云音乐缓存") && t.contains("2.7 GB") && t.contains("654 MB"), "{t}");
    assert!(!t.contains("听歌时"), "窄窗口不要说明那一栏：\n{t}");
    // 大小仍然右对齐、框没有被挤坏
    let (s1, _) = find(&b, "2.7 GB").unwrap();
    let (s2, _) = find(&b, "853 MB").unwrap();
    assert_eq!(s1, s2);
    let (l, _) = find(&b, "╭").unwrap();
    let (r, _) = find(&b, "╮").unwrap();
    assert!(r < 48 && l < r);
    for line in buffer_lines(&b) {
        assert!(super::text::width(&line) <= 48);
    }
}

#[test]
fn very_narrow_window_still_readable() {
    let b = render(&app_with(Screen::Question { sel: 0 }), 30, 30);
    let t = text(&b);
    assert!(t.contains("帮你把这些清掉吗？"), "{t}");
    assert!(t.contains("GB"));
}

#[test]
fn short_window_lists_fewer_items_with_more_line() {
    let b = render(&app_with(Screen::Question { sel: 0 }), 100, 20);
    let t = text(&b);
    assert!(t.contains("还有") && t.contains("项"), "矮窗口要有“还有 N 项”：\n{t}");
    assert!(t.contains("网易云音乐缓存"), "最大的那项一定在：\n{t}");
    assert!(t.contains("我自己挑") && t.contains("退出"), "选项和按键提示不能被挤掉：\n{t}");
    // 很矮：大数字换成一行
    let b2 = render(&app_with(Screen::Question { sel: 0 }), 100, 15);
    let t2 = text(&b2);
    assert!(t2.contains("23.3 GB  还剩这么多") || t2.contains("23.3 GB 还剩这么多"), "{t2}");
    assert!(t2.contains("好，清理"), "{t2}");
}

#[test]
fn many_items_capped_with_more_line() {
    let mut a = app_with(Screen::Question { sel: 0 });
    let o = a.offer.as_mut().unwrap();
    for i in 0..10 {
        o.safe.push(it(&format!("x{i}"), &format!("小缓存{i}"), 10 << 20, "小东西", false, ""));
    }
    let b = render(&a, 108, 40);
    let t = text(&b);
    assert!(t.contains(&format!("还有 {} 项", 16 - view::MAX_ITEMS)), "{t}");
}

#[test]
fn every_size_renders_without_panic() {
    let screens = vec![
        Screen::Busy(Busy::Scanning(123_456)),
        Screen::Question { sel: 2 },
        Screen::Nothing { sel: 0 },
        Screen::List { cursor: 8, checked: vec![true; 9] },
        Screen::Cleaning { done: gb(3.2), total: gb(8.2), preparing: false, stopping: false },
        Screen::Done { out: Outcome { freed: gb(8.1), free_now: gb(31.4), skipped: vec![("locked".into(), 12)], ..Default::default() }, daily: Daily::Ask { sel: 0 } },
        Screen::Failed("scan failed: 拒绝访问。 (os error 5) C:\\Windows\\very\\long\\path".into()),
    ];
    for s in screens {
        let a = app_with(s);
        for (w, h) in [(1, 1), (5, 3), (12, 6), (20, 10), (40, 12), (60, 24), (80, 25), (120, 40), (200, 60)] {
            let _ = render(&a, w, h);
        }
    }
}

#[test]
fn scanning_screen_shows_live_count() {
    let mut a = App::new("C");
    a.screen = Screen::Busy(Busy::Scanning(123_456));
    let b = render(&a, 100, 30);
    let t = text(&b);
    assert!(t.contains("正在看 C 盘…已看 12.3 万个文件"), "{t}");
    assert!(t.contains("DiskWhy") && t.contains("q 退出"));
    let th = Theme::new(true);
    let (x, y) = find(&b, "正在看").unwrap();
    assert_eq!(b[(x - 2, y)].fg, th.pink, "转圈是粉色");
    assert!(super::model::App::new("C").screen == Screen::Busy(Busy::Starting));
    a.screen = Screen::Busy(Busy::Checking(52_000));
    assert!(text(&render(&a, 100, 30)).contains("正在挑能清的…已查 5.2 万个文件"));
}

#[test]
fn cleaning_screen_progress() {
    let a = app_with(Screen::Cleaning { done: gb(3.2), total: gb(8.2), preparing: false, stopping: false });
    let b = render(&a, 100, 30);
    let t = text(&b);
    assert!(t.contains("正在清理… 3.2 / 8.2 GB"), "{t}");
    assert!(t.contains("━") && t.contains("Ctrl+C 停下"));
    let th = Theme::new(true);
    let (bx, by) = find(&b, "━").unwrap();
    assert_eq!(b[(bx, by)].fg, th.pink);
    assert_eq!(b[(bx + 47, by)].fg, th.faint, "没走完的部分是暗色");
    let a2 = app_with(Screen::Cleaning { done: 0, total: 1, preparing: true, stopping: false });
    assert!(text(&render(&a2, 100, 30)).contains("正在核对要清的…"));
    let a3 = app_with(Screen::Cleaning { done: 0, total: 1, preparing: false, stopping: true });
    let t3 = text(&render(&a3, 100, 30));
    assert!(t3.contains("正在停下…") && !t3.contains("Ctrl+C"));
}

fn done_app(daily: Daily) -> App {
    let mut a = app_with(Screen::Done {
        out: Outcome { freed: gb(8.1), free_now: gb(31.4), skipped: vec![("locked".into(), 12)], ..Default::default() },
        daily,
    });
    a.offer.as_mut().unwrap().free = gb(31.4);
    a
}

#[test]
fn done_screen_and_daily_question() {
    let b = render(&done_app(Daily::Ask { sel: 0 }), 100, 30);
    let t = text(&b);
    for s in ["腾出来了", "C 盘现在 31.4 GB", "有 12 个文件正被程序占用，跳过了", "以后每天自动帮你维护吗？", "❯ 好", "不用", "↑↓ 选择 · 回车 确定 · q 退出"] {
        assert!(t.contains(s), "缺少「{s}」：\n{t}");
    }
    let th = Theme::new(true);
    assert!((0..100).any(|x| (0..30).any(|y| b[(x as u16, y as u16)].symbol() == "█" && b[(x as u16, y as u16)].fg == th.mint)), "腾出来的大数字是薄荷绿");

    let t2 = text(&render(&done_app(Daily::AlreadyOn), 100, 30));
    assert!(t2.contains("每天自动维护：已开着") && !t2.contains("以后每天"), "{t2}");
    let t3 = text(&render(&done_app(Daily::Installed("12:30".into())), 100, 30));
    assert!(t3.contains("开好了，每天 12:30"), "{t3}");
    let t4 = text(&render(&done_app(Daily::Failed), 100, 30));
    assert!(t4.contains("没开成"), "{t4}");
    let t5 = text(&render(&done_app(Daily::Checking), 100, 30));
    assert!(!t5.contains("每天") && t5.contains("腾出来了"), "{t5}");
}

#[test]
fn done_screen_notes_for_recycle_and_stash() {
    let mut a = done_app(Daily::AlreadyOn);
    if let Screen::Done { out, .. } = &mut a.screen {
        out.recycled = gb(1.4);
        out.stashed = gb(2.1);
        out.stash_drive = Some("D".into());
        out.cancelled = true;
        out.skipped.clear();
    }
    let t = text(&render(&a, 100, 30));
    assert!(t.contains("中途停下了"), "{t}");
    assert!(t.contains("要你判断的 1.4 GB 进了回收站，清空回收站才腾出来"), "{t}");
    assert!(t.contains("要你判断的 2.1 GB 先放在 D 盘暂存区，能找回"), "{t}");
    assert!(!t.contains("跳过了"));
}

#[test]
fn full_list_checkboxes_and_review_section() {
    let mut checked = vec![true; 6];
    checked.extend([false; 3]);
    let a = app_with(Screen::List { cursor: 6, checked });
    let b = render(&a, 108, 31);
    let t = text(&b);
    for s in ["可以放心清", "要你判断", "Claude 会话备份", "删了找不回来", "里面可能有你的东西", "删了要重新下载", "已选 6.6 GB", "空格 勾选", "Esc 返回"] {
        assert!(t.contains(s), "缺少「{s}」：\n{t}");
    }
    let th = Theme::new(true);
    let (nx, ny) = find(&b, "Claude 会话备份").unwrap();
    assert_eq!(b[(nx, ny)].fg, th.pink, "光标那一行名字是粉色");
    assert_eq!(b[(nx - 4, ny)].symbol(), "❯");
    assert_eq!(b[(nx - 2, ny)].symbol(), "○", "要你判断的默认不勾");
    let (wx, wy) = find(&b, "网易云音乐缓存").unwrap();
    assert_eq!(b[(wx - 2, wy)].symbol(), "●");
    // 大小右对齐（中文名字长短不一）
    let (s1, _) = find(&b, "2.7 GB").unwrap();
    let (s2, _) = find(&b, "920 MB").unwrap();
    assert_eq!(s1, s2);
}

#[test]
fn full_list_scrolls_to_keep_cursor_visible() {
    let mut a = app_with(Screen::List { cursor: 8, checked: vec![false; 9] });
    let b = render(&a, 80, 12);
    let t = text(&b);
    assert!(t.contains("旧版软件"), "光标那一项要看得见：\n{t}");
    assert!(t.contains("↑"), "上面还有东西：\n{t}");
    a.screen = Screen::List { cursor: 0, checked: vec![false; 9] };
    let t2 = text(&render(&a, 80, 12));
    assert!(t2.contains("网易云音乐缓存") && t2.contains("↓"), "{t2}");
    assert!(t2.contains("已选 0.0 GB"), "{t2}");
}

#[test]
fn nothing_screen() {
    let mut a = app_with(Screen::Nothing { sel: 0 });
    a.offer.as_mut().unwrap().safe.clear();
    let t = text(&render(&a, 100, 30));
    assert!(t.contains("没有能放心清的东西") && t.contains("❯ 我自己挑") && !t.contains("不用了"), "{t}");
}

#[test]
fn failed_screen_wraps_long_messages() {
    let a = app_with(Screen::Failed("扫描没成功：".to_string() + &"很长的原因".repeat(30)));
    let t = text(&render(&a, 80, 24));
    assert!(t.contains("出了点问题") && t.contains("回车 退出"), "{t}");
}

#[test]
fn colors_degrade_to_256() {
    let th = Theme::new(false);
    let b = render_th(&app_with(Screen::Question { sel: 0 }), 100, 30, &th);
    let (x, y) = find(&b, "好，清理").unwrap();
    assert!(matches!(b[(x, y)].fg, Color::Indexed(212)));
}

#[test]
fn json_dump_marks_wide_cells() {
    let b = render(&app_with(Screen::Question { sel: 0 }), 108, 31);
    let v: serde_json::Value = serde_json::from_str(&buffer_json(&b)).unwrap();
    assert_eq!(v["w"], 108);
    let row = &v["rows"][13];
    assert_eq!(row[18][0], "帮");
    assert_eq!(row[18][4], 2);
    assert_eq!(row[19][4], 0, "中文后面那一格被盖住");
    assert_eq!(row[18][1], "#e7e2f2");
    assert_eq!(row[18][3], true);
}

#[test]
fn key_mapping_ignores_release_events() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    let ev = |code, mods, kind| KeyEvent { code, modifiers: mods, kind, state: KeyEventState::NONE };
    assert_eq!(super::map_key(ev(KeyCode::Down, KeyModifiers::NONE, KeyEventKind::Press)), Some(Key::Down));
    assert_eq!(super::map_key(ev(KeyCode::Down, KeyModifiers::NONE, KeyEventKind::Release)), None);
    assert_eq!(super::map_key(ev(KeyCode::Char('c'), KeyModifiers::CONTROL, KeyEventKind::Press)), Some(Key::CtrlC));
    assert_eq!(super::map_key(ev(KeyCode::Char('q'), KeyModifiers::NONE, KeyEventKind::Press)), Some(Key::Quit));
    assert_eq!(super::map_key(ev(KeyCode::Char(' '), KeyModifiers::NONE, KeyEventKind::Press)), Some(Key::Space));
    assert_eq!(super::parse_key("ctrlc"), Some(Key::CtrlC));
}

#[test]
fn headless_never_cleans_the_system_drive() {
    use super::allow_clean;
    assert!(allow_clean(false, None, "C:"), "真终端里用户按回车就清");
    assert!(!allow_clean(true, None, "C:"), "无头、没指定假树：不清");
    assert!(!allow_clean(true, Some(r"C:\Users\x\fake"), "C:"));
    assert!(!allow_clean(true, Some(r"c:\tmp"), "C:"));
    assert!(!allow_clean(true, Some(r"\\?\C:\tmp"), "C:"));
    assert!(allow_clean(true, Some(r"D:\desk\target\tmp\fake"), "C:"));
}

/// 出效果图用（手动跑）：拿一次真实扫描存下的 offer.json，画“清理中”和“清完了”两屏（进度和结果是模拟的数字），
/// 存成和无头模式一样的 JSON。`DISKWHY_TUI_PROOF_OFFER=<offer.json> DISKWHY_TUI_PROOF_OUT=<文件夹>
/// cargo test -p diskwhy-cli --bin diskwhy-cli proof_screens -- --ignored`
#[test]
#[ignore]
fn proof_screens() {
    let offer: Offer = serde_json::from_str(&std::fs::read_to_string(std::env::var("DISKWHY_TUI_PROOF_OFFER").unwrap()).unwrap()).unwrap();
    let out = std::path::PathBuf::from(std::env::var("DISKWHY_TUI_PROOF_OUT").unwrap());
    let (w, h) = (108, 31);
    let total = offer.safe_bytes();
    let mut a = App::new(&offer.drive);
    a.offer = Some(offer.clone());
    a.tick = 3;
    a.screen = Screen::Cleaning { done: total * 41 / 100, total, preparing: false, stopping: false };
    std::fs::write(out.join("cleaning.json"), buffer_json(&render(&a, w, h))).unwrap();
    let freed = total * 93 / 100;
    let o = Outcome { freed, free_now: offer.free + freed, skipped: vec![("locked".into(), 9), ("running".into(), 3)], ..Default::default() };
    a.offer.as_mut().unwrap().free = o.free_now;
    a.screen = Screen::Done { out: o, daily: Daily::Ask { sel: 0 } };
    std::fs::write(out.join("done.json"), buffer_json(&render(&a, w, h))).unwrap();
}
