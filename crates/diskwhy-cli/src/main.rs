//! diskwhy-cli：DiskWhy 的命令行前端（控制台程序，不依赖 Tauri / WebView）。
//!
//! 给 Agent（Claude Code / Codex 等）和人用的命令在 [`agent`]（参数解析、scan / clean / explain）：
//!   diskwhy-cli scan    [--drive C: | --path DIR] [--json] [--no-ai] [--ai-budget SECS]
//!   diskwhy-cli clean   (--safe | --ids a,b) [--to delete|recycle|stash] [--yes] [--json]
//!   diskwhy-cli explain <path> [--json]
//!   diskwhy-cli setup   [--provider glm|qwen|deepseek|custom --key KEY [--base-url U --model M] | --off | --show] [--json]   （[`setup`]）
//!   diskwhy-cli auto    [--drive C:] [--threshold-gb 10] [--growth-gb 1] [--stash-dir DIR] [--dry-run] [--no-clean] [--json]   （[`auto`]）
//!   diskwhy-cli auto    --install [--time 12:30] | --uninstall                                                                 （[`schedule`]）
//!   diskwhy-cli status  [--json]
//! - `scan` 之后规则不认识的大文件夹自动问 AI（配置了才问，[`ai`]）；AI 的说法只是参考，永远不改变档位、不会被自动清理。
//! - `auto` = 扫描 + AI + 增长监视 + 只把 safe 档挪进另一块盘的暂存区 + 清掉自己 7 天前的暂存批次 + 有要紧的事才弹通知；
//!   `auto --install` 在任务计划程序里登记每天 + 登录后自动运行。
//!
//! 开发 / 排查用的旧命令挪到了 `diskwhy-cli dev …`（[`legacy`]）。
//!
//! **不带任何参数**、且 stdin / stdout 都是终端时，打开全屏「一问一答」界面（[`tui`]）：扫描 → 列出可放心清理的 →
//! 按一下回车就清。有参数或不是终端（Agent 调用、重定向）时照旧（打印帮助，退出码 1）。

mod agent;
mod ai;
mod auto;
mod explain_cmd;
mod legacy;
mod preflight_cmd;
mod schedule;
mod setup;
mod tui;

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() {
        if let Some(code) = tui::maybe_run_big_stack() {
            std::process::exit(code);
        }
    }
    if argv.first().map(String::as_str) == Some("dev") {
        legacy::main(argv[1..].to_vec());
        return;
    }
    // 整棵 C 盘的树很深（递归遍历 / 释放），主线程 1 MB 的栈不够：放进 256 MB 栈的线程里跑（和快照读写同一个办法）。
    let code = diskwhy_core::snapshot::with_big_stack(move || agent::run(argv));
    std::process::exit(code);
}
