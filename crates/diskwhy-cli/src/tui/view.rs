//! 把 [`App`] 画进 ratatui 的 Buffer（纯函数：同样的状态 + 同样的窗口大小 → 同样的画面；测试用 TestBackend）。
//!
//! 排版照效果图 term2.html 的 `charm()`：内容是居中的一栏（最宽 71 格，窄窗口就跟着窗口缩），上下也居中；
//! 矮窗口先收紧空行，再少列几项（最后一行写“还有 N 项”），再把大数字换成一行字。

use super::model::{skipped_line, App, Busy, Daily, Item, Offer, Screen};
use super::text::{big_gb, big_rows, count_cn, fit, gb, gb_num, size, width};
use super::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

/// 内容栏最宽多少格（效果图里那个圆角框的宽度）。
pub const COL_W: u16 = 71;
/// 一问一答里最多列几项（再多就是“还有 N 项”）。
pub const MAX_ITEMS: usize = 8;
const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const NOTE: &str = "都是删了会自己长回来、或者用不上的东西";
const KEYS: &str = "↑↓ 选择 · 回车 确定 · q 退出";

/// 在 Buffer 上写字，超出区域的部分剪掉（中文按两格算）。坐标用 i32，负数 / 越界都安全。
struct Pen<'a> {
    buf: &'a mut Buffer,
    area: Rect,
}

impl Pen<'_> {
    /// 从 (x, y) 写 `s`，返回写完后的 x（按显示宽度算，即使被剪掉了）。
    fn put(&mut self, x: i32, y: i32, s: &str, st: Style) -> i32 {
        let end = x + width(s) as i32;
        let (l, r, t, b) = (self.area.x as i32, self.area.right() as i32, self.area.y as i32, self.area.bottom() as i32);
        if y < t || y >= b || x >= r || s.is_empty() {
            return end;
        }
        let (mut x0, mut text) = (x, s.to_string());
        if x0 < l {
            // 左边被剪：丢掉前面的字符（不切半个中文字）
            let mut skip = 0;
            let mut cut = 0;
            for (i, c) in s.char_indices() {
                if x + skip >= l {
                    cut = i;
                    break;
                }
                skip += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0) as i32;
                cut = i + c.len_utf8();
            }
            x0 = x + skip;
            text = s[cut..].to_string();
        }
        let max = (r - x0).max(0) as usize;
        self.buf.set_stringn(x0 as u16, y as u16, &text, max, st);
        end
    }
    /// 右对齐：最后一格落在 `xr`。
    fn put_r(&mut self, xr: i32, y: i32, s: &str, st: Style) {
        self.put(xr - width(s) as i32 + 1, y, s, st);
    }
    /// 圆角框。
    fn rbox(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, st: Style) {
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let mid = "─".repeat((x1 - x0 - 1) as usize);
        self.put(x0, y0, &format!("╭{mid}╮"), st);
        self.put(x0, y1, &format!("╰{mid}╯"), st);
        for y in y0 + 1..y1 {
            self.put(x0, y, "│", st);
            self.put(x1, y, "│", st);
        }
    }
}

/// 一块（几行高）和它前面的空行（理想 / 最少）。
#[derive(Clone, Copy)]
struct Block {
    h: i32,
    gap: i32,
    min_gap: i32,
}

const fn blk(h: i32, gap: i32, min_gap: i32) -> Block {
    Block { h, gap, min_gap }
}

/// 竖着排：放得下理想空行就用理想的，不然用最少的；整体上下居中。返回每块的起始行；放不下时 None。
fn stack(blocks: &[Block], area: Rect) -> Option<Vec<i32>> {
    let total = |min: bool| blocks.iter().map(|b| b.h + if min { b.min_gap } else { b.gap }).sum::<i32>();
    let h = area.height as i32;
    let min = if total(false) <= h {
        false
    } else if total(true) <= h {
        true
    } else {
        return None;
    };
    let mut y = area.y as i32 + (h - total(min)) / 2;
    let mut out = Vec::with_capacity(blocks.len());
    for b in blocks {
        y += if min { b.min_gap } else { b.gap };
        out.push(y);
        y += b.h;
    }
    Some(out)
}

/// 从第 `top` 行开始、用理想空行往下排（换屏时头和大数字留在原位）；放不下返回 None。
fn anchored(blocks: &[Block], area: Rect, top: i32) -> Option<Vec<i32>> {
    let total: i32 = blocks.iter().map(|b| b.h + b.gap).sum();
    if top + total > area.bottom() as i32 - 1 {
        return None;
    }
    let mut y = top;
    Some(
        blocks
            .iter()
            .map(|b| {
                y += b.gap;
                let v = y;
                y += b.h;
                v
            })
            .collect(),
    )
}

/// 放不下也要排（极小的窗口）：从顶上开始、用最少的空行，下面的剪掉。
fn stack_or_top(blocks: &[Block], area: Rect) -> Vec<i32> {
    stack(blocks, area).unwrap_or_else(|| {
        let mut y = area.y as i32;
        blocks
            .iter()
            .map(|b| {
                y += b.min_gap;
                let v = y;
                y += b.h;
                v
            })
            .collect()
    })
}

/// 内容栏：(左边 x, 宽度)。
fn column(area: Rect) -> (i32, i32) {
    let w = (COL_W as i32).min(area.width as i32 - 4).max((area.width as i32).min(20));
    (area.x as i32 + (area.width as i32 - w) / 2, w)
}

pub fn draw(buf: &mut Buffer, area: Rect, app: &App, th: &Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let mut p = Pen { buf, area };
    match &app.screen {
        Screen::Busy(b) => busy(&mut p, app, *b, th),
        Screen::Failed(m) => failed(&mut p, app, m, th),
        Screen::Question { sel } => question(&mut p, app, *sel, th),
        Screen::Nothing { sel } => nothing(&mut p, app, *sel, th),
        Screen::List { cursor, checked } => list(&mut p, app, *cursor, checked, th),
        Screen::Cleaning { done, total, preparing, stopping } => cleaning(&mut p, app, *done, *total, *preparing, *stopping, th),
        Screen::Done { out, daily } => done(&mut p, app, out, daily, th),
    }
}

fn header(p: &mut Pen, x: i32, y: i32, drive: &str, th: &Theme) {
    p.put(x, y, " DiskWhy ", th.b(th.white).bg(th.purple));
    p.put(x + 11, y, &format!("{drive} 盘"), th.s(th.dim));
}

/// 大数字 + 右边两行小字（第一行加粗）。`big = false` 时画成一行。
fn number(p: &mut Pen, x: i32, y: i32, big: bool, num: &str, color: ratatui::style::Color, unit: &str, label: &str, th: &Theme) {
    if big {
        let (rows, w) = big_rows(num);
        for (i, r) in rows.iter().enumerate() {
            // 空格不写（终端底色透出来），只写有笔画的格
            for (j, c) in r.chars().enumerate() {
                if c != ' ' {
                    p.put(x + j as i32, y + i as i32, &c.to_string(), th.s(color));
                }
            }
        }
        let nx = x + w as i32;
        p.put(nx + 1, y + 1, unit, th.b(th.fg));
        p.put(nx + 1, y + 2, label, th.s(th.dim));
    } else {
        let e = p.put(x, y, num, th.b(color));
        let e = p.put(e + 1, y, unit, th.b(th.fg));
        p.put(e + 2, y, label, th.s(th.dim));
    }
}

/// 大数字放不放得下（宽度）。
fn big_fits(num: &str, w: i32, label: &str) -> bool {
    big_rows(num).1 as i32 + 1 + (width(label).max(2) as i32) <= w
}

fn choices(p: &mut Pen, x: i32, y: i32, items: &[String], sel: usize, w: i32, th: &Theme) {
    for (i, t) in items.iter().enumerate() {
        let t = fit(t, (w - 2).max(1) as usize);
        if i == sel {
            p.put(x, y + i as i32, "❯", th.b(th.pink));
            p.put(x + 2, y + i as i32, &t, th.b(th.pink));
        } else {
            p.put(x + 2, y + i as i32, &t, th.s(th.dim));
        }
    }
}

fn spinner(app: &App) -> &'static str {
    SPIN[(app.tick % SPIN.len() as u64) as usize]
}

/// 名字 / 大小 / 说明三列的位置（框里和完整清单共用）。`name_x` 是名字开始的列，`right` 是能用到的最右一列。
struct Cols {
    name_x: i32,
    name_w: i32,
    size_r: i32,
    what_x: Option<i32>,
    what_w: i32,
}

fn cols<'a>(name_x: i32, right: i32, names: impl Iterator<Item = &'a Item>) -> Cols {
    let longest = names.map(|i| width(&i.name) as i32).max().unwrap_or(0);
    // 效果图：名字栏 20 格（最长的名字 + 留白），大小 7 格右对齐，空 3 格再写说明
    let mut name_w = (longest + 2).clamp(20, 26);
    let what_at = |nw: i32| name_x + nw + 7 + 4;
    let mut what_w = right - what_at(name_w) + 1;
    if what_w < MIN_WHAT {
        // 窄窗口：先把名字栏收回到刚好放下最长的名字，还不够就不要说明那一栏
        name_w = (longest + 1).clamp(8, name_w);
        what_w = right - what_at(name_w) + 1;
    }
    if what_w < MIN_WHAT {
        name_w = name_w.min(right - name_x - 7).max(4);
        return Cols { name_x, name_w, size_r: name_x + name_w + 7, what_x: None, what_w: 0 };
    }
    Cols { name_x, name_w, size_r: name_x + name_w + 7, what_x: Some(what_at(name_w)), what_w }
}

/// 说明那一栏至少要这么宽才显示（太短的半句话没用）。
const MIN_WHAT: i32 = 14;

fn item_row(p: &mut Pen, y: i32, c: &Cols, it: &Item, desc: &str, name_st: Style, th: &Theme) {
    p.put(c.name_x, y, &fit(&it.name, (c.name_w - 1).max(1) as usize), name_st);
    p.put_r(c.size_r, y, &size(it.bytes), th.b(th.fg));
    if let Some(wx) = c.what_x {
        p.put(wx, y, &fit(desc, c.what_w.max(1) as usize), th.s(th.dim));
    }
}

/// 一问一答的竖排：返回 (各块起始行, 列几项, 大数字是不是三行)。
fn question_layout(area: Rect, n: usize, big_ok: bool) -> (Vec<i32>, usize, bool) {
    let mk = |show: usize, big: bool| {
        let more = usize::from(show < n) as i32;
        [
            blk(1, 0, 0),
            blk(if big { 3 } else { 1 }, 2, 1),
            blk(1, 2, 1),
            blk(1, 2, 1),
            blk(show as i32 + more + 3, 0, 0),
            blk(3, 1, 0),
            blk(1, 1, 0),
        ]
    };
    // 先求好看：上下各留一行、空行用效果图里的，项多就少列几项（至少 4 项）
    if big_ok && area.height > 2 {
        let inner = Rect { y: area.y + 1, height: area.height - 2, ..area };
        let ideal = |b: &[Block]| b.iter().map(|b| b.h + b.gap).sum::<i32>() <= inner.height as i32;
        let floor = n.min(4);
        let mut show = n.min(MAX_ITEMS);
        while show >= floor && show > 0 {
            let b = mk(show, true);
            if ideal(&b) {
                if let Some(ys) = stack(&b, inner) {
                    return (ys, show, true);
                }
            }
            show -= 1;
        }
    }
    // 放不下：收紧空行，再少列，再把大数字换成一行
    let mut show = n.min(MAX_ITEMS);
    let mut big = big_ok;
    loop {
        let blocks = mk(show, big);
        if let Some(ys) = stack(&blocks, area) {
            return (ys, show, big);
        }
        if show > 1 {
            show -= 1;
        } else if big {
            big = false;
        } else {
            return (stack_or_top(&blocks, area), show, big);
        }
    }
}

fn question(p: &mut Pen, app: &App, sel: usize, th: &Theme) {
    let Some(o) = &app.offer else { return };
    let area = p.area;
    let (x, w) = column(area);
    let num = big_gb(o.free);
    let (ys, show, big) = question_layout(area, o.safe.len(), big_fits(&num, w, "还剩这么多"));
    header(p, x, ys[0], &o.drive, th);
    number(p, x, ys[1], big, &num, th.pink, "GB", "还剩这么多", th);
    let e = p.put(x, ys[2], "清理后能到 ", th.s(th.dim));
    p.put(e, ys[2], &gb(o.after()), th.b(th.mint));
    p.put(x, ys[3], &fit("帮你把这些清掉吗？", w as usize), th.b(th.fg));

    let (bx0, bx1) = (x, x + w - 1);
    let by0 = ys[4];
    let more = o.safe.len() - show;
    let by1 = by0 + show as i32 + i32::from(more > 0) + 2;
    p.rbox(bx0, by0, bx1, by1, th.s(th.faint));
    let c = cols(x + 5, bx1 - 2, o.safe.iter().take(show));
    for (i, it) in o.safe.iter().take(show).enumerate() {
        let y = by0 + 1 + i as i32;
        p.put(x + 3, y, "•", th.s(th.pink));
        item_row(p, y, &c, it, &it.what, th.s(th.fg), th);
    }
    let mut y = by0 + 1 + show as i32;
    if more > 0 {
        let rest: u64 = o.safe.iter().skip(show).map(|i| i.bytes).sum();
        p.put(c.name_x, y, &format!("还有 {more} 项"), th.s(th.dim));
        p.put_r(c.size_r, y, &size(rest), th.s(th.dim));
        y += 1;
    }
    p.put(x + 3, y, &fit(NOTE, (w - 5).max(1) as usize), th.s(th.dim));

    let labels = [format!("好，清理 {}", gb(o.safe_bytes())), "我自己挑".to_string()];
    choices(p, x, ys[5], &labels, sel, w, th);
    p.put(x, ys[6], &fit(KEYS, w as usize), th.s(th.faint));
}

/// 扫描 / 清理这类“等一下”的屏：和一问一答同一个顶部位置（换屏时头和大数字不跳）。
fn busy_ys(area: Rect, w: i32) -> (Vec<i32>, bool) {
    let (ys, _, big) = question_layout(area, 6, big_fits("23.3", w, "还剩这么多"));
    (ys, big)
}

fn busy(p: &mut Pen, app: &App, b: Busy, th: &Theme) {
    let area = p.area;
    let (x, w) = column(area);
    let (ys, big) = busy_ys(area, w);
    header(p, x, ys[0], &app.drive, th);
    let y = if big { ys[1] + 1 } else { ys[1] };
    let e = p.put(x, y, spinner(app), th.s(th.pink));
    let (main, rest) = match b {
        Busy::Starting => (format!("正在看 {} 盘…", app.drive), String::new()),
        Busy::Scanning(n) => (format!("正在看 {} 盘…", app.drive), format!("已看 {}文件", count_cn(n))),
        Busy::Checking(0) => ("正在挑能清的…".to_string(), String::new()),
        Busy::Checking(n) => ("正在挑能清的…".to_string(), format!("已查 {}文件", count_cn(n))),
    };
    let room = (w - 2).max(1) as usize;
    let main = fit(&main, room);
    let e2 = p.put(e + 1, y, &main, th.s(th.fg));
    if !rest.is_empty() {
        let left = (x + w - e2).max(0) as usize;
        p.put(e2, y, &fit(&rest, left), th.s(th.dim));
    }
    p.put(x, *ys.last().unwrap(), "q 退出", th.s(th.faint));
}

fn failed(p: &mut Pen, app: &App, msg: &str, th: &Theme) {
    let area = p.area;
    let (x, w) = column(area);
    let (ys, _) = busy_ys(area, w);
    header(p, x, ys[0], &app.drive, th);
    p.put(x, ys[1], "出了点问题", th.b(th.fg));
    // 原因可能很长（英文路径之类）：最多两行
    let line: String = msg.replace(['\r', '\n'], " ");
    let first = fit(&line, w as usize);
    p.put(x, ys[1] + 1, &first, th.s(th.dim));
    if width(&line) > w as usize {
        let used = first.trim_end_matches('…').chars().count();
        let rest: String = line.chars().skip(used).collect();
        p.put(x, ys[1] + 2, &fit(&rest, w as usize), th.s(th.dim));
    }
    p.put(x, *ys.last().unwrap(), "回车 退出", th.s(th.faint));
}

fn nothing(p: &mut Pen, app: &App, sel: usize, th: &Theme) {
    let Some(o) = &app.offer else { return };
    let area = p.area;
    let (x, w) = column(area);
    let num = big_gb(o.free);
    let ch: Vec<String> = app.nothing_choices().into_iter().map(String::from).collect();
    let big_ok = big_fits(&num, w, "还剩这么多");
    let mk = |big: bool| [blk(1, 0, 0), blk(if big { 3 } else { 1 }, 2, 1), blk(1, 2, 1), blk(ch.len() as i32, 2, 1), blk(1, 1, 0)];
    let top = busy_ys(area, w).0[0];
    let (ys, big) = match anchored(&mk(big_ok), area, top).or_else(|| stack(&mk(big_ok), area)) {
        Some(ys) => (ys, big_ok),
        None => (stack_or_top(&mk(false), area), false),
    };
    header(p, x, ys[0], &o.drive, th);
    number(p, x, ys[1], big, &num, th.pink, "GB", "还剩这么多", th);
    p.put(x, ys[2], &fit("没有能放心清的东西", w as usize), th.b(th.fg));
    choices(p, x, ys[3], &ch, sel, w, th);
    p.put(x, ys[4], &fit(KEYS, w as usize), th.s(th.faint));
}

/// 要你判断的那些：删了会怎样（短语）→ 一行字。
pub fn lose_phrase(lose: &str) -> String {
    let l = lose.trim();
    if l.is_empty() {
        "删之前想一想".into()
    } else if l.starts_with("删了") || l.starts_with("删掉") {
        l.to_string()
    } else if l.starts_with("可能") {
        format!("里面{l}")
    } else {
        format!("删了{l}")
    }
}

enum Line<'a> {
    Label(&'static str),
    Blank,
    Row(usize, &'a Item),
}

fn list(p: &mut Pen, app: &App, cursor: usize, checked: &[bool], th: &Theme) {
    let Some(o) = &app.offer else { return };
    let area = p.area;
    let (x, w) = column(area);
    let mut lines: Vec<Line> = Vec::new();
    let mut idx = 0;
    if !o.safe.is_empty() {
        lines.push(Line::Label("可以放心清"));
        for it in &o.safe {
            lines.push(Line::Row(idx, it));
            idx += 1;
        }
    }
    if !o.review.is_empty() {
        if !lines.is_empty() {
            lines.push(Line::Blank);
        }
        lines.push(Line::Label("要你判断"));
        for it in &o.review {
            lines.push(Line::Row(idx, it));
            idx += 1;
        }
    }
    let n = lines.len() as i32;
    // 头 / 清单 / 已选 / 按键；清单放不下就滚动
    let fixed = [blk(1, 0, 0), blk(0, 2, 1), blk(1, 1, 1), blk(1, 1, 0)];
    let fixed_h: i32 = fixed.iter().map(|b| b.h + b.gap).sum();
    let fixed_min: i32 = fixed.iter().map(|b| b.h + b.min_gap).sum();
    let h = area.height as i32;
    // 放不下时滚动：尽量上下各留一行、空行照常；实在太矮再收紧
    let view_h = if fixed_h + n + 2 <= h {
        n
    } else if h - fixed_h - 2 >= 5 {
        h - fixed_h - 2
    } else {
        (h - fixed_min).max(1).min(n)
    };
    let mut blocks = fixed;
    blocks[1].h = view_h;
    let ys = match stack(&blocks, area) {
        Some(v) => v,
        None => stack_or_top(&blocks, area),
    };
    header(p, x, ys[0], &o.drive, th);

    let cur_line = lines.iter().position(|l| matches!(l, Line::Row(i, _) if *i == cursor)).unwrap_or(0) as i32;
    let mut top = 0;
    if n > view_h {
        top = (cur_line - view_h / 2).clamp(0, n - view_h);
        // 光标在一段的第一项时，把那一段的小标题也露出来
        if top > 0 && top == cur_line && matches!(lines[(top - 1) as usize], Line::Label(_)) {
            top -= 1;
        }
    }
    let c = cols(x + 4, x + w - 1, o.all());
    for (k, line) in lines.iter().enumerate().skip(top as usize).take(view_h as usize) {
        let y = ys[1] + k as i32 - top;
        let first = k as i32 == top && top > 0;
        let last = k as i32 == top + view_h - 1 && top + view_h < n;
        if first || last {
            p.put(x + 2, y, if first { "↑" } else { "↓" }, th.s(th.faint));
            continue;
        }
        match line {
            Line::Blank => {}
            Line::Label(t) => {
                p.put(x + 2, y, t, th.s(th.dim));
            }
            Line::Row(i, it) => {
                let on = checked.get(*i).copied().unwrap_or(false);
                let here = *i == cursor;
                if here {
                    p.put(x, y, "❯", th.b(th.pink));
                }
                p.put(x + 2, y, if on { "●" } else { "○" }, th.s(if on { th.pink } else { th.dim }));
                let desc = if it.review { lose_phrase(&it.lose) } else { it.what.clone() };
                item_row(p, y, &c, it, &desc, if here { th.b(th.pink) } else { th.s(th.fg) }, th);
            }
        }
    }
    let picked: u64 = o.all().zip(checked.iter()).filter(|(_, c)| **c).map(|(i, _)| i.bytes).sum();
    let e = p.put(x, ys[2], "已选 ", th.s(th.dim));
    p.put(e, ys[2], &gb(picked), th.b(th.mint));
    p.put(x, ys[3], &fit("↑↓ 移动 · 空格 勾选 · 回车 清理 · Esc 返回", w as usize), th.s(th.faint));
}

#[allow(clippy::too_many_arguments)]
fn cleaning(p: &mut Pen, app: &App, done: u64, total: u64, preparing: bool, stopping: bool, th: &Theme) {
    let area = p.area;
    let (x, w) = column(area);
    let free = app.offer.as_ref().map(|o| o.free).unwrap_or(0);
    let num = big_gb(free);
    let (ys, _, big) = question_layout(area, 6, big_fits(&num, w, "还剩这么多"));
    let drive = app.offer.as_ref().map(|o| o.drive.as_str()).unwrap_or(&app.drive);
    header(p, x, ys[0], drive, th);
    number(p, x, ys[1], big, &num, th.pink, "GB", "还剩这么多", th);
    let y = ys[2];
    let e = p.put(x, y, spinner(app), th.s(th.pink));
    if stopping {
        p.put(e + 1, y, "正在停下…", th.s(th.fg));
    } else if preparing {
        p.put(e + 1, y, "正在核对要清的…", th.s(th.fg));
    } else {
        let e = p.put(e + 1, y, "正在清理… ", th.s(th.fg));
        p.put(e, y, &format!("{} / {}", gb_num(done.min(total)), gb(total)), th.b(th.mint));
    }
    // 进度条
    let bw = w.min(48);
    let filled = if total == 0 || preparing { 0 } else { ((done.min(total) as f64 / total as f64) * bw as f64).round() as i32 };
    let yb = y + 2;
    if filled > 0 {
        p.put(x, yb, &"━".repeat(filled as usize), th.s(th.pink));
    }
    if bw > filled {
        p.put(x + filled, yb, &"━".repeat((bw - filled) as usize), th.s(th.faint));
    }
    if !stopping {
        p.put(x, *ys.last().unwrap(), "Ctrl+C 停下", th.s(th.faint));
    }
}

fn done(p: &mut Pen, app: &App, out: &super::model::Outcome, daily: &Daily, th: &Theme) {
    let area = p.area;
    let (x, w) = column(area);
    let o: Option<&Offer> = app.offer.as_ref();
    let drive = o.map(|o| o.drive.as_str()).unwrap_or(&app.drive);
    let num = big_gb(out.freed);
    let mut notes: Vec<String> = Vec::new();
    if out.cancelled {
        notes.push("中途停下了，剩下的没动".into());
    }
    if let Some(s) = skipped_line(out) {
        notes.push(s);
    }
    if out.recycled > 0 {
        notes.push(format!("要你判断的 {} 进了回收站，清空回收站才腾出来", size(out.recycled)));
    }
    if out.stashed > 0 {
        let d = out.stash_drive.as_deref().unwrap_or("另一个");
        notes.push(format!("要你判断的 {} 先放在 {d} 盘暂存区，能找回", size(out.stashed)));
    }
    let daily_h = match daily {
        Daily::Ask { .. } => 3,
        _ => 1,
    };
    let big_ok = big_fits(&num, w, "腾出来了");
    let mk = |big: bool| {
        [
            blk(1, 0, 0),
            blk(if big { 3 } else { 1 }, 2, 1),
            blk(1, 2, 1),
            blk(notes.len() as i32, 1, 0),
            blk(daily_h, 2, 1),
            blk(1, 2, 1),
        ]
    };
    let top = busy_ys(area, w).0[0];
    let (ys, big) = match anchored(&mk(big_ok), area, top).or_else(|| stack(&mk(big_ok), area)) {
        Some(ys) => (ys, big_ok),
        None => (stack_or_top(&mk(false), area), false),
    };
    header(p, x, ys[0], drive, th);
    number(p, x, ys[1], big, &num, th.mint, "GB", "腾出来了", th);
    let e = p.put(x, ys[2], &format!("{drive} 盘现在 "), th.s(th.dim));
    p.put(e, ys[2], &gb(out.free_now), th.b(th.mint));
    for (i, n) in notes.iter().enumerate() {
        p.put(x, ys[3] + i as i32, &fit(n, w as usize), th.s(th.dim));
    }
    let yd = ys[4];
    let footer = match daily {
        Daily::Checking => "",
        Daily::Ask { sel } => {
            p.put(x, yd, &fit("以后每天自动帮你维护吗？", w as usize), th.b(th.fg));
            choices(p, x, yd + 1, &["好".to_string(), "不用".to_string()], *sel, w, th);
            KEYS
        }
        Daily::Installing => {
            let e = p.put(x, yd, spinner(app), th.s(th.pink));
            p.put(e + 1, yd, "正在打开每天自动维护…", th.s(th.fg));
            ""
        }
        Daily::AlreadyOn | Daily::Installed(_) | Daily::Failed => {
            let e = p.put(x, yd, "每天自动维护：", th.s(th.dim));
            match daily {
                Daily::AlreadyOn => p.put(e, yd, "已开着", th.b(th.mint)),
                Daily::Installed(at) => p.put(e, yd, &fit(&format!("开好了，每天 {at} 帮你看一眼"), (x + w - e).max(1) as usize), th.b(th.mint)),
                _ => p.put(e, yd, "没开成", th.b(th.pink)),
            };
            "回车 退出"
        }
    };
    if !footer.is_empty() {
        p.put(x, ys[5], &fit(footer, w as usize), th.s(th.faint));
    }
}
