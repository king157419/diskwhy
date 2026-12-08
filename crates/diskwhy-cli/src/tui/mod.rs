//! 不带参数、在终端里运行 `diskwhy-cli`（或 npm 的 `diskwhy`）时打开的全屏「一问一答」界面。
//!
//! 有任何参数、或 stdin / stdout 不是终端（Agent 调用、重定向）时完全不进来，行为和以前一样。
//!
//! - [`model`]：状态机（按键 / 后台消息 → 新状态 + 要做的事），纯数据，单元测试覆盖；
//! - [`view`]：把状态画进 ratatui 的 Buffer（纯函数，测试用 TestBackend）；
//! - [`engine`]：后台干活（扫描、预检、清理、定时任务），走和 `scan` / `clean` / `auto --install` 同一条路径；
//! - 这里：终端的进入 / 恢复（退出、Ctrl+C、panic 都恢复）和事件循环。
//!
//! 测试 / 出效果图用的隐藏开关（只认环境变量，且只在不带参数时生效；普通用户和 Agent 碰不到）：
//! - `DISKWHY_TUI_HEADLESS=100x30`：不碰真终端，画进 TestBackend；按键来自 `DISKWHY_TUI_KEYS`
//!   （`down,enter,space,esc,q,up,ctrlc`，只在界面等用户时送下一个），送完、界面又在等用户时退出，
//!   最后一屏的文字打到 stdout。`DISKWHY_TUI_DUMP=<文件夹>` 时每种画面的最后一帧存成 `<画面>.json`（字、颜色、粗体）。
//! - `DISKWHY_TUI_PATH=<文件夹>`：只看这个文件夹（等于 `--path`），`DISKWHY_TUI_STASH=<文件夹>`：暂存区（等于 `--stash-dir`）；
//!   `DISKWHY_TUI_TASK=on|off`：假装定时任务开着 / 没开，装的时候不碰任务计划程序（指定了 PATH 或无头时默认 off）。
//! - 无头模式下没有指定 `DISKWHY_TUI_PATH`、或它在系统盘上时，绝不真的清理。

pub mod engine;
pub mod model;
pub mod text;
pub mod theme;
pub mod view;

use engine::{Cfg, Engine, TaskMode};
use model::{App, Effect, Key, Screen};
use ratatui::backend::{Backend, CrosstermBackend, TestBackend};
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use ratatui::Terminal;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use theme::Theme;

/// 同 [`maybe_run`]，在 256 MB 栈的线程里跑（和 main 一样）；界面线程 panic 时终端已经恢复，退出码 101。
pub fn maybe_run_big_stack() -> Option<i32> {
    match std::thread::Builder::new().name("diskwhy-tui".into()).stack_size(256 << 20).spawn(maybe_run) {
        Ok(h) => h.join().unwrap_or(Some(101)),
        Err(_) => maybe_run(),
    }
}

/// 不带参数时调用：该开界面就开，返回退出码；不该开（不是终端）返回 None，照旧走命令行。
pub fn maybe_run() -> Option<i32> {
    if let Ok(size) = std::env::var("DISKWHY_TUI_HEADLESS") {
        return Some(run_headless(&size));
    }
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return None;
    }
    Some(match run_interactive() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("diskwhy-cli: 打不开全屏界面（{e}）。可以用 `diskwhy-cli scan` / `diskwhy-cli clean --safe`。");
            1
        }
    })
}

fn env_opt(k: &str) -> Option<String> {
    std::env::var(k).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn cfg_from_env(headless: bool) -> Cfg {
    let path = env_opt("DISKWHY_TUI_PATH").map(|p| crate::agent::absolute(&p));
    let task = match env_opt("DISKWHY_TUI_TASK").as_deref() {
        Some("on") => TaskMode::Fake(true),
        Some(_) => TaskMode::Fake(false),
        None if headless || path.is_some() => TaskMode::Fake(false),
        None => TaskMode::Real,
    };
    let allow_clean = allow_clean(headless, path.as_deref(), &crate::agent::system_drive());
    Cfg { path, stash_dir: env_opt("DISKWHY_TUI_STASH").map(|p| crate::agent::absolute(&p)), task, allow_clean }
}

/// 能不能真的清理：真终端里可以（用户自己按的回车）；无头模式只在指定了假目录树、且它不在系统盘上时可以。
pub fn allow_clean(headless: bool, path: Option<&str>, system_drive: &str) -> bool {
    if !headless {
        return true;
    }
    let sys = system_drive.trim().trim_end_matches(['\\', '/']).to_ascii_uppercase();
    match path {
        Some(p) => {
            let p = p.trim().to_ascii_uppercase();
            let p = p.strip_prefix(r"\\?\").unwrap_or(&p);
            !p.is_empty() && !p.starts_with(&sys)
        }
        None => false,
    }
}

fn first_drive(cfg: &Cfg) -> String {
    engine::drive_letter(&cfg.path.clone().unwrap_or_else(crate::agent::system_drive))
}

fn apply(effects: Vec<Effect>, eng: &Engine) {
    for e in effects {
        match e {
            Effect::Clean(r) => eng.clean(r),
            Effect::Cancel => eng.cancel(),
            Effect::CheckTask => eng.check_task(),
            Effect::InstallTask => eng.install_task(),
            Effect::Quit => {}
        }
    }
}

/// 两种前端（真终端 / 无头）共用的事件循环。
trait Front {
    fn draw(&mut self, app: &App, th: &Theme) -> io::Result<()>;
    /// 等最多 `wait` 拿一个键。
    fn key(&mut self, app: &App, wait: Duration) -> io::Result<Option<Key>>;
    /// 无头：脚本送完了。
    fn finished(&self, _app: &App) -> bool {
        false
    }
    fn on_msg(&mut self, _app: &App) {}
}

fn event_loop(front: &mut impl Front, app: &mut App, eng: &Engine, rx: &Receiver<model::Msg>, th: &Theme) -> io::Result<()> {
    eng.start();
    let mut last_tick = Instant::now();
    loop {
        front.draw(app, th)?;
        if app.quit || front.finished(app) {
            return Ok(());
        }
        if let Some(k) = front.key(app, Duration::from_millis(50))? {
            let eff = app.key(k);
            apply(eff, eng);
        }
        while let Ok(m) = rx.try_recv() {
            let eff = app.msg(m);
            front.on_msg(app);
            apply(eff, eng);
        }
        if last_tick.elapsed() >= Duration::from_millis(100) {
            app.on_tick();
            last_tick = Instant::now();
        }
    }
}

// ───────────────────────── 真终端 ─────────────────────────

static TUI_ACTIVE: AtomicBool = AtomicBool::new(false);
static UI_THREAD: OnceLock<std::thread::ThreadId> = OnceLock::new();

/// 恢复终端（离开备用屏、关 raw mode、显示光标）。可以重复调用。
fn restore_terminal() {
    if TUI_ACTIVE.swap(false, Ordering::SeqCst) {
        let _ = crossterm::terminal::disable_raw_mode();
        let _ = crossterm::execute!(io::stdout(), crossterm::terminal::LeaveAlternateScreen, crossterm::cursor::Show);
        let _ = io::stdout().flush();
    }
}

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// panic 时先恢复终端再打印（界面线程）；后台线程的 panic 由 engine 变成“出错”画面，这里不往屏幕上打字。
fn install_panic_hook() {
    let _ = UI_THREAD.set(std::thread::current().id());
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !TUI_ACTIVE.load(Ordering::SeqCst) {
            prev(info);
        } else if UI_THREAD.get() == Some(&std::thread::current().id()) {
            restore_terminal();
            prev(info);
        }
    }));
}

struct Real {
    term: Terminal<CrosstermBackend<io::Stdout>>,
    last_kind: &'static str,
}

pub fn map_key(k: crossterm::event::KeyEvent) -> Option<Key> {
    use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
    // Windows 上按下 / 松开各来一次事件：只认按下（和按住时的重复）
    if k.kind == KeyEventKind::Release {
        return None;
    }
    Some(match k.code {
        KeyCode::Char('c') | KeyCode::Char('C') if k.modifiers.contains(KeyModifiers::CONTROL) => Key::CtrlC,
        KeyCode::Up | KeyCode::Char('k') => Key::Up,
        KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => Key::Down,
        KeyCode::BackTab => Key::Up,
        KeyCode::Enter => Key::Enter,
        KeyCode::Char(' ') => Key::Space,
        KeyCode::Esc => Key::Esc,
        KeyCode::Char('q') | KeyCode::Char('Q') => Key::Quit,
        _ => Key::Other,
    })
}

impl Front for Real {
    fn draw(&mut self, app: &App, th: &Theme) -> io::Result<()> {
        // 换屏时整屏重画（中文宽字换位置时，有的终端会留下半个字的残影）
        let kind = screen_kind(app);
        if kind != self.last_kind {
            self.term.clear()?;
            self.last_kind = kind;
        }
        self.term.draw(|f| {
            let area = f.area();
            view::draw(f.buffer_mut(), area, app, th)
        })?;
        Ok(())
    }
    fn key(&mut self, _app: &App, wait: Duration) -> io::Result<Option<Key>> {
        use crossterm::event::{self, Event};
        if !event::poll(wait)? {
            return Ok(None);
        }
        Ok(match event::read()? {
            Event::Key(k) => map_key(k),
            // 窗口大小变了：下一次 draw 自动按新大小重排
            _ => None,
        })
    }
}

fn run_interactive() -> io::Result<()> {
    let th = Theme::new(theme::detect_truecolor());
    let cfg = cfg_from_env(false);
    let mut app = App::new(&first_drive(&cfg));
    let (tx, rx) = mpsc::channel();
    let eng = Engine::new(cfg, tx);
    install_panic_hook();
    crossterm::terminal::enable_raw_mode()?;
    TUI_ACTIVE.store(true, Ordering::SeqCst);
    let _restore = Restore;
    crossterm::execute!(io::stdout(), crossterm::terminal::EnterAlternateScreen, crossterm::cursor::Hide)?;
    let mut term = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    term.clear()?;
    let mut front = Real { term, last_kind: "" };
    event_loop(&mut front, &mut app, &eng, &rx, &th)
}

// ───────────────────────── 无头（测试 / 出效果图） ─────────────────────────

pub fn parse_key(s: &str) -> Option<Key> {
    Some(match s.trim().to_ascii_lowercase().as_str() {
        "up" => Key::Up,
        "down" => Key::Down,
        "enter" => Key::Enter,
        "space" => Key::Space,
        "esc" => Key::Esc,
        "q" => Key::Quit,
        "ctrlc" | "ctrl+c" => Key::CtrlC,
        "" => return None,
        _ => Key::Other,
    })
}

/// 画面种类（存图的文件名）。
pub fn screen_kind(app: &App) -> &'static str {
    match &app.screen {
        Screen::Busy(model::Busy::Checking(_)) => "check",
        Screen::Busy(_) => "scan",
        Screen::Failed(_) => "failed",
        Screen::Question { .. } => "question",
        Screen::Nothing { .. } => "nothing",
        Screen::List { .. } => "list",
        Screen::Cleaning { .. } => "cleaning",
        Screen::Done { .. } => "done",
    }
}

struct Headless {
    term: Terminal<TestBackend>,
    keys: std::collections::VecDeque<Key>,
    dump: Option<PathBuf>,
    last_dump: Option<(&'static str, Instant)>,
    visited: Vec<&'static str>,
    deadline: Instant,
}

impl Front for Headless {
    fn draw(&mut self, app: &App, th: &Theme) -> io::Result<()> {
        // TestBackend 只按差异更新，被宽字盖住的格会留着旧字（真终端里看不见）：每帧整屏重画，存下来的画面才干净
        self.term.clear().map_err(|e| io::Error::other(e.to_string()))?;
        self.term
            .draw(|f| {
                let area = f.area();
                view::draw(f.buffer_mut(), area, app, th)
            })
            .map_err(|e| io::Error::other(e.to_string()))?;
        let kind = screen_kind(app);
        if self.visited.last() != Some(&kind) {
            self.visited.push(kind);
        }
        if let Some(dir) = &self.dump {
            let due = match self.last_dump {
                Some((k, t)) => k != kind || t.elapsed() >= Duration::from_millis(400),
                None => true,
            };
            if due {
                let _ = std::fs::write(dir.join(format!("{kind}.json")), buffer_json(self.term.backend().buffer()));
                self.last_dump = Some((kind, Instant::now()));
            }
        }
        Ok(())
    }
    fn key(&mut self, app: &App, wait: Duration) -> io::Result<Option<Key>> {
        if app.waiting_for_user() {
            if let Some(k) = self.keys.pop_front() {
                return Ok(Some(k));
            }
        }
        std::thread::sleep(wait);
        Ok(None)
    }
    fn finished(&self, app: &App) -> bool {
        (app.waiting_for_user() && self.keys.is_empty()) || Instant::now() >= self.deadline
    }
    fn on_msg(&mut self, app: &App) {
        if let (Some(dir), Some(o)) = (&self.dump, &app.offer) {
            let p = dir.join("offer.json");
            if !p.exists() {
                let _ = std::fs::write(p, serde_json::to_string_pretty(o).unwrap_or_default());
            }
        }
    }
}

fn run_headless(size: &str) -> i32 {
    let (w, h) = size.split_once(['x', 'X']).and_then(|(a, b)| Some((a.trim().parse().ok()?, b.trim().parse().ok()?))).unwrap_or((100u16, 30u16));
    let th = Theme::new(env_opt("DISKWHY_TUI_COLORS").as_deref() != Some("256"));
    let cfg = cfg_from_env(true);
    let mut app = App::new(&first_drive(&cfg));
    let (tx, rx) = mpsc::channel();
    let eng = Engine::new(cfg, tx);
    let keys = env_opt("DISKWHY_TUI_KEYS").unwrap_or_default().split(',').filter_map(parse_key).collect();
    let dump = env_opt("DISKWHY_TUI_DUMP").map(PathBuf::from);
    if let Some(d) = &dump {
        let _ = std::fs::create_dir_all(d);
    }
    let secs = env_opt("DISKWHY_TUI_TIMEOUT").and_then(|s| s.parse().ok()).unwrap_or(900u64);
    let term = match Terminal::new(TestBackend::new(w, h)) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("diskwhy-cli: {e}");
            return 1;
        }
    };
    let mut front = Headless { term, keys, dump, last_dump: None, visited: Vec::new(), deadline: Instant::now() + Duration::from_secs(secs) };
    if let Err(e) = event_loop(&mut front, &mut app, &eng, &rx, &th) {
        eprintln!("diskwhy-cli: {e}");
        return 1;
    }
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "screens: {}", front.visited.join(","));
    for line in buffer_lines(front.term.backend().buffer()) {
        let _ = writeln!(out, "{}", line.trim_end());
    }
    let _ = out.flush();
    let _ = front.term.backend_mut().flush();
    0
}

/// Buffer → 每行的文字（中文后面那个被盖住的格不重复算）。
pub fn buffer_lines(buf: &Buffer) -> Vec<String> {
    let a = buf.area;
    let mut lines = Vec::with_capacity(a.height as usize);
    for y in a.y..a.bottom() {
        let mut s = String::new();
        let mut skip = 0usize;
        for x in a.x..a.right() {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let sym = buf[(x, y)].symbol();
            s.push_str(sym);
            skip = text::width(sym).saturating_sub(1);
        }
        lines.push(s);
    }
    lines
}

fn color_hex(c: Color) -> Option<String> {
    let rgb = match c {
        Color::Reset => return None,
        Color::Rgb(r, g, b) => (r, g, b),
        Color::Indexed(i) => xterm_rgb(i),
        Color::White => (255, 255, 255),
        Color::Black => (0, 0, 0),
        Color::Gray => (192, 192, 192),
        Color::DarkGray => (128, 128, 128),
        _ => (204, 204, 204),
    };
    Some(format!("#{:02x}{:02x}{:02x}", rgb.0, rgb.1, rgb.2))
}

fn xterm_rgb(i: u8) -> (u8, u8, u8) {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match i {
        16..=231 => {
            let k = i - 16;
            (STEPS[(k / 36) as usize], STEPS[((k / 6) % 6) as usize], STEPS[(k % 6) as usize])
        }
        232..=255 => {
            let v = 8 + 10 * (i - 232);
            (v, v, v)
        }
        _ => (204, 204, 204),
    }
}

/// Buffer → JSON（出效果图用）：`{"w","h","rows":[[[字, 前景, 背景, 粗体, 宽度], ...], ...]}`，被中文盖住的格宽度为 0。
pub fn buffer_json(buf: &Buffer) -> String {
    let a = buf.area;
    let mut rows = Vec::with_capacity(a.height as usize);
    for y in a.y..a.bottom() {
        let mut row = Vec::with_capacity(a.width as usize);
        let mut skip = 0usize;
        for x in a.x..a.right() {
            let c = &buf[(x, y)];
            if skip > 0 {
                skip -= 1;
                row.push(serde_json::json!(["", null, color_hex(c.bg), false, 0]));
                continue;
            }
            let w = text::width(c.symbol()).max(1);
            skip = w - 1;
            row.push(serde_json::json!([c.symbol(), color_hex(c.fg), color_hex(c.bg), c.modifier.contains(Modifier::BOLD), w]));
        }
        rows.push(row);
    }
    serde_json::json!({ "w": a.width, "h": a.height, "rows": rows }).to_string()
}

#[cfg(test)]
mod tests;
