# diskwhy-cli：给 Agent 用的命令行

`diskwhy-cli.exe` 是 DiskWhy 的命令行前端：控制台程序，不需要 WebView / Tauri，规则库已内置在 exe 里。
扫描、清理走的是和桌面版**同一条 core 路径**（同样的保护路径、档位闸、规则一致性、预检、占用 / 正在运行检查、动作日志），
所以 Claude Code、Codex 这类 Agent 可以直接调用它来查看和清理 C 盘。

构建：`cargo build -p diskwhy-cli --release` → `target\release\diskwhy-cli.exe`。不需要管理员。

## 命令

| 命令 | 做什么 |
|---|---|
| `diskwhy-cli scan [--drive C: \| --path DIR] [--json] [--no-ai] [--ai-budget SECS]` | 扫描（只读），列出清理候选：稳定 id、档位（safe / review）、可清大小、路径、是什么、删了丢什么、怎么回来。结果缓存成快照 `<数据目录>\cli\scan-C.dwsnap`。配置了 AI（`setup`）时，规则不认识的大项（≥ 100 MB，最多 40 个）扫描后自动问 AI，放在 `ai_items`（见下）。 |
| `diskwhy-cli clean (--safe \| --ids a,b) [--to delete\|recycle\|stash] [--stash-dir DIR] [--yes] [--json]` | 不带 `--yes` = **预演**：生成计划 + 预检，列出会删什么、多少字节、哪些会跳过及原因，什么都不动。带 `--yes` 才真的执行，报告实际腾出的空间和跳过项。默认用 60 分钟内的快照（`--max-age` 改，`--rescan` 强制重扫），没有就自己扫。 |
| `diskwhy-cli explain PATH [--json]` | 规则怎么说这一个路径：档位、原因、CLI 能不能清、属于哪个候选 id；问过 AI 的未知项带 `ai`。 |
| `diskwhy-cli setup [--provider glm\|qwen\|deepseek\|custom --key KEY [--base-url U] [--model M] [--no-test]] [--off \| --show] [--json]` | 配置 AI 识别（和桌面版同一个 `settings.json`）。终端里不带参数运行 = 交互：选服务商、粘贴密钥（不回显）、发一句测试。测试通过才保存。 |
| `diskwhy-cli auto [--drive C: \| --path DIR] [--threshold-gb 10] [--growth-gb 1] [--stash-dir DIR] [--dry-run] [--no-clean] [--no-ai] [--quiet-notify] [--force-notify] [--json]` | 后台自动优化，见下面「auto」。 |
| `diskwhy-cli auto --install [--time 12:30] [--drive C:] [--threshold-gb N] [--stash-dir DIR] [--no-clean]` / `auto --uninstall` | 在任务计划程序里给当前用户登记 / 删除每天 + 登录后自动运行 `auto --quiet`。 |
| `diskwhy-cli status [--json]` | 上次 `auto` 的报告，几行大白话（`--json` 带完整报告）。 |

通用：`--json` 时 stdout 只有一个 UTF-8 JSON 文档（没有 BOM），进度和提示都在 stderr；`--quiet` 不输出进度。
旧的开发命令（扫描报告 / 覆盖率 / 预检计时）在 `diskwhy-cli dev scan|explain|preflight …`。

退出码：`0` 成功；`1` 用法错误；`2` 什么都没做 / 被拒绝；`3` 部分完成（有跳过、失败或被拒绝的 id）。
真实清理几乎总有被占用 / 刚改过的文件被跳过，所以 `--yes` 正常结束常常是 `3`，看 JSON 里的 `result` 即可。

## 不带参数：全屏「一问一答」

在终端里直接运行 `diskwhy-cli`（或 npm 装的 `diskwhy`），**不带任何参数**、stdin / stdout 都是终端时，打开全屏界面：

1. 扫描系统盘（60 分钟内的快照直接用，和 `clean` 一样），屏上只有转圈和「已看 N 万个文件」；配置了 AI 时在后台照常问一遍（只进缓存，不改变档位，界面不显示）。
2. 一问一答：剩多少 GB（大号像素数字）、清理后能到多少、可放心清理的那几项（= `clean --safe` 预检后会清的，大的在前），两个选项：「好，清理 X GB」/「我自己挑」；不想清就按 q 退出。
3. 「好」= 执行 `clean --safe --yes` 同一条路径：可放心清理的**直接删除**（释放 C 盘空间）、同样的护栏和动作日志。清完显示腾出了多少、C 盘现在多少、跳过了什么；然后问一次「以后每天自动帮你维护吗？」，选「好」才走 `auto --install` 登记定时任务（已经装了就只显示「已开着」）。
4. 「我自己挑」（展开完整清单）：放心清的默认勾上，要你判断的列在下面不勾（带「删了会怎样」）；空格勾选、回车清理、Esc 返回。勾了要你判断的：按 CLI 规矩不直接删，和桌面版默认一样先挪到别的固定盘的暂存区（`--to stash`），没有可用的盘才进回收站（结果页会提示要清空回收站才腾出空间）。

`q` / `Esc` 退出；清理中 `Ctrl+C` 是「停下」（已经清掉的就清掉了，剩下的不动）。退出、`Ctrl+C`、程序出错时都会恢复终端。
**有任何参数、或者不是终端（Agent 调用、重定向）时行为完全不变**——Agent 一律要带子命令。

## 例子

```bat
diskwhy-cli scan --json > scan.json
diskwhy-cli clean --safe                         :: 预演：所有 safe 档（桌面版默认勾选的那些）
diskwhy-cli clean --safe --yes                   :: 真的清：safe 档直接删除
diskwhy-cli clean --ids huggingface-hub          :: 预演 review 档：默认进回收站
diskwhy-cli clean --ids huggingface-hub --to stash --yes   :: 进另一个盘的 DiskWhy暂存区（保留 7 天，可在桌面版还原）
diskwhy-cli explain "C:\Users\me\.cargo\registry\cache"
```

PowerShell 5.1 的 `>` 重定向会给文件加 BOM、可能按控制台代码页转码；需要文件时用 `cmd /c "diskwhy-cli scan --json > scan.json"`，或直接读进程的 stdout。

## JSON 形状（摘要）

`scan --json`（`schema = "diskwhy.scan/1"`）：

```jsonc
{
  "ok": true, "exit_code": 0, "root": "C:\\",
  "drive": { "root": "C:\\", "total_bytes": 213710270464, "free_bytes": 2124472320, "used_bytes": 211585798144 },
  "duration_ms": 56607, "files": 1124151, "dirs": 208640, "elevated": false,
  "totals": { "safe":   { "groups": 24, "bytes": 7742038016,  "cleanable_bytes": 7632285696 },
              "review": { "groups": 41, "bytes": 52458676224, "cleanable_bytes": 12503388160 },
              "keep_bytes": 79805382656, "uncovered_bytes": 34294841344 },
  "candidates": [ {
      "id": "wechat-update", "label": "微信更新包", "tier": "safe", "owner": "微信", "category": "installer",
      "bytes": 1130106880, "cleanable_bytes": 1130106880, "cleanable": true,
      "default_selected": true, "allowed_to": ["delete", "recycle", "stash"],
      "what": "微信自动更新下载的安装包", "lose": "不丢数据；如果还没升级，下次会重新下载。",
      "lose_kind": "redownload", "lose_label": "要重新下载", "comes_back": "用到时会重新下载（可能很大、很慢）",
      "how": ["delete"], "how_detail": "退出微信后删除。", "rule_id": "wechat-update", "heuristic": null,
      "paths": [ { "path": "C:\\Users\\me\\AppData\\Roaming\\Tencent\\xwechat\\update", "bytes": 1130106880, "deletable": true } ]
  } ],
  "snapshot": "…\\DiskWhy\\cli\\scan-C.dwsnap", "rule_warnings": []
}
```

`clean --json`（`schema = "diskwhy.clean/1"`）：

```jsonc
{
  "ok": true, "exit_code": 0, "mode": "dry_run",          // 或 "executed"
  "scan": { "from": "snapshot", "age_secs": 104 },          // 或 "fresh_scan"
  "strategy": { "to": "default", "safe": "delete", "review": "recycle", "stash_dir": null },
  "selected": ["wps-office-old-versions", "…"], "refused": [ { "id": "chrome-profile", "reason": "…keep-tier…" } ],
  "items": [ { "id": "wechat-logs", "path": "C:\\…\\xwechat\\log", "tier": "safe", "dest": "delete", "blocked": null,
               "will_delete_count": 32, "will_delete_bytes": 707680256,
               "skipped_count": 7, "skipped_bytes": 1234, "skipped_by_reason": { "hot": 4, "locked": 3 },
               "skipped_sample": [ { "path": "…\\mm.mmap3", "code": "locked", "reason": "正在被占用：Weixin（PID 21168）…", "processes": ["Weixin (PID 21168)"] } ] } ],
  "warnings": [ { "code": "locked", "message": "…", "blocking": false } ],
  "totals": { "will_delete_count": 32179, "will_delete_bytes": 6918934528, "skipped_count": 2118, "skipped_bytes": 713797632,
              "skipped_by_reason": { "hot": { "count": 127, "bytes": 308658176 }, "locked": { "count": 1991, "bytes": 405139456 } },
              "by_dest": { "permanent": {…}, "recycle": {…}, "quarantine": {…} } },
  "can_execute": true, "est_secs": 3.8,
  "result": null,          // --yes 之后：{ "freed_bytes", "ok", "ok_bytes", "skipped", "failed", "by_dest", "skipped_by_reason", "log_path", "manifest_path", "items": [...] }
  "next_step": "dry run only, nothing was touched. Re-run the same command with --yes …"
}
```

出错时（含用法错误）：`{ "ok": false, "exit_code": 1, "error": "…" }`。

## AI 识别（`setup` + `scan`）

- 服务商预设（`crates/diskwhy-core/src/explain/llm.rs` 的 `PROVIDER_PRESETS`，和设置页同一份）：`glm` = 智谱 `glm-4.7-flash`（免费；不认时自动换备用 `glm-4-flash-250414`），
  `qwen` = 阿里百炼 `qwen-flash`，`deepseek` = `deepseek-flash`，`custom` = 任何 OpenAI 兼容地址（本机 / 局域网地址可以不填密钥）。关思考、JSON 输出的参数按域名自动加。
- `setup` 测试结果：通过 → 保存并打开（退出码 0）；密钥 / 模型 / 地址 / 余额 / 连不上 → **不保存**（2）；限流 / 服务忙 / 超时 → 保存（3）。
  `--show` 只显示密钥头尾。正开着的桌面版要重启才用新设置。
- `scan` 挑哪些问和桌面版自动识别一样（≥ 100 MB、解释是“未知”、不进个人文件夹 / 别的账号、主要是文档照片视频音乐的不问、套娃链只问最上面那个，最多 40 个），
  一次一个，总时间预算 90 秒（`--ai-budget`），答案存进 `<数据目录>\ai-cache.json`（桌面版也看得到），以后只问新出现的路径。没配置时只在 stderr 提示一行。
- 只发送名字、位置（用户名换成 `~`）、最大几个子项的名字和大小、扩展名分布、日期；**不发文件内容**。
- **AI 的说法永远不改变档位**：这些项还是 `unknown`，不进候选，`clean` / `auto` 都不会动它们。

`scan --json` 多出来的两个字段：

```jsonc
"ai": { "status": "done",            // disabled | not_configured | nothing_to_ask | done | partial（预算用完）| stopped（配置错误，见 error）
        "provider": "glm", "model": "glm-4.7-flash", "items": 12, "asked": 3, "answered": 3, "from_cache": 9, "failed": 0,
        "error": null, "budget_secs": 90, "elapsed_ms": 8123, "hint": null },
"ai_items": [ {
    "path": "C:\\Users\\me\\AppData\\Local\\FooTool", "bytes": 2147483648, "tier": "unknown",
    "ai": { "what": "FooTool 的下载缓存", "owner": "FooTool", "why": "…", "lose": "…", "confidence": 0.7,
            "safe_to_delete": "yes",   // yes | no | unsure | unknown（桌面版问的、没问这个）
            "model": "glm-4.7-flash", "asked_on": "2026-12-04", "cached": false, "note": "AI 推测，不是确认：…" },
    "ai_error": null            // 没答案时的原因（“没来得及问（超过时间预算）…”“密钥不对”）
} ]
```

## auto（后台自动优化）

一次运行：扫描 + AI → 增长监视 → 自动清理 → 清旧暂存批次 → 写报告 → 有要紧的事才弹通知。

- **增长监视**：≥ 200 MB 的文件夹（扫描根往下最多 10 层，最多 3000 个）的大小记进 `<数据目录>\auto\history.json`（留 8 天、最多 40 次），
  和 7 天内最早的那次比，涨了 ≥ `--growth-gb`（默认 1）的报出来；上下级一起涨的只报最深的。里面有一大堆同名只差编号的子项时点出来
  （真实案例：Claude 桌面版攒了 989 个 `claude-code-sessions.manualbak.*`，12.5 GB——现在也有了规则 `claude-sessions-manualbak`，review 档，留最新 3 份）。
- **自动清理**：只处理 safe 档候选（= `clean --safe` 的那些），只挪进**另一块固定盘**上的暂存区 `<盘>\DiskWhy暂存区\<批次>`（和桌面版同一个地方，7 天内可在桌面版还原），
  照样过预检（占用 / 正在运行 / 30 分钟内改过 / 云文件都跳过）。不直接删、不进回收站、review / keep / 未知一律不碰。
  暂存区默认选系统盘以外剩余空间最多的固定盘（放下之后还要剩 5 GB）；`--stash-dir` 可指定，但必须和要清理的盘不是同一块；没有别的固定盘就不清理，只报告。
- **清旧暂存批次**：只清 `auto` 自己放进去（记在 `<数据目录>\auto\stash-batches.json`）且超过 7 天的；桌面版 / `clean --to stash` 的批次不碰。
- **通知**：清理后剩余空间低于 `--threshold-gb`（默认 10）、有增长报警、这次腾出 ≥ 1 GB 时，弹一条 Windows 通知，例如
  「C 盘剩 6.2 GB · 自动挪走 3.1 GB · 有 1 个文件夹一周涨了 12.5 GB」。做法：起一个不带窗口的 Windows PowerShell，用 WinRT 的 ToastNotificationManager
  （借 Windows PowerShell 的 AppUserModelID，通知上的来源显示“Windows PowerShell”）。`--quiet-notify` 不弹，`--dry-run` 不弹，`--force-notify` 总是弹（试通知用）。
- `--dry-run`：扫描、AI、增长对比照做（历史、报告照写），清理和清暂存区只预演。`--no-clean`：不清理、不清暂存区。同一时间只跑一个 `auto`。
- 退出码：0 正常；3 跑完了但有问题（看 `errors`）；2 没跑（扫描失败 / 另一个 auto 在跑）；1 用法错误。

**定时任务**（`auto --install`）：`schtasks /Create /TN DiskWhy-Auto /XML <数据目录>\auto\task.xml /F`，当前用户、不要管理员、交互会话（通知才弹得出来）；
每天 `--time`（默认 12:30，错过了开机后补跑）+ 每次登录后 5 分钟；同一时间只跑一个，最多 1 小时，低优先级。
任务运行的是 `C:\Windows\System32\conhost.exe --headless "<diskwhy-cli.exe>" auto --quiet …`：`conhost --headless` 给它一个没有窗口的控制台，
所以不会闪黑窗口（这个开关微软没写进文档，但 Windows 10 1809 起都有；没有 conhost.exe 时退回直接运行，会闪一下）。`auto --uninstall` 删除任务。

`auto --json` / `last-report.json`（`schema = "diskwhy.auto/1"`）：

```jsonc
{
  "schema": "diskwhy.auto/1", "ok": true, "exit_code": 0, "mode": "executed",   // executed | dry_run | no_clean
  "started_at": 1764830000, "finished_at": 1764830095, "duration_ms": 95000,
  "root": "C:\\", "drive": "C:\\", "drive_total_bytes": 213710270464,
  "free_before_bytes": 3328599654, "free_after_bytes": 6657199308, "threshold_bytes": 10737418240, "low_space": true,
  "scan": { "files": 1124151, "dirs": 208640, "duration_ms": 56607, "inaccessible_dirs": 120, "snapshot": "…\\cli\\scan-C.dwsnap",
            "safe_cleanable_bytes": 3328599654, "review_cleanable_bytes": 12503388160 },
  "ai": { …同 scan… }, "ai_items": [ …同 scan… ],
  "growth": { "window_days": 7, "threshold_bytes": 1073741824, "tracked_folders": 812, "baseline_at": 1764311600, "note": null,
              "alerts": [ { "path": "C:\\Users\\me\\AppData\\Roaming\\Claude", "bytes_now": 13958643712, "bytes_before": 536870912,
                            "growth_bytes": 13421772800, "since": 1764311600, "tier": "review", "source": "rule", "rule_id": "claude-desktop-data",
                            "owner": "Claude 桌面版（Anthropic）", "what": "Claude 桌面版的本地数据：…", "ai": null,
                            "hint": "里面有 989 个 claude-code-sessions.manualbak.*（共 12.5 GB）" } ] },
  "clean": { "status": "executed",   // executed | dry_run | skipped（见 reason）| nothing_to_clean | blocked（见 warnings）
             "reason": null, "stash_dir": "D:\\", "keep_days": 7, "selected": ["pip-cache", "…"],
             "items": [ { "id": "pip-cache", "label": "pip 缓存", "path": "C:\\…\\pip\\cache", "bytes": 1234567, "files": 321,
                          "skipped_files": 2, "skipped_bytes": 4096, "blocked": null } ],
             "stashed_bytes": 3328599654, "stashed_files": 32179, "skipped_files": 2118, "skipped_bytes": 713797632, "failed_files": 0,
             "freed_bytes": 3328599654, "batch_id": "…", "manifest_path": "D:\\DiskWhy暂存区\\…\\manifest.json", "warnings": [] },
  "purge": { "status": "done",       // done | dry_run | skipped | nothing
             "batches": [ { "batch_id": "…", "manifest_path": "…", "created_at": 1764000000, "age_days": 8, "bytes": 123, "removed": true, "error": null } ],
             "freed_bytes": 123 },
  "notify": { "wanted": true, "reasons": ["low_space", "growth", "freed"], "text": "C 盘剩 6.2 GB · 自动挪走 3.1 GB · 有 1 个文件夹一周涨了 12.5 GB",
              "sent": true, "suppressed": null, "error": null },   // suppressed: "--quiet-notify" | "dry_run" | "DISKWHY_NO_TOAST"
  "errors": [], "report_path": "…\\DiskWhy\\auto\\last-report.json"
}
```

`status --json`（`schema = "diskwhy.status/1"`）：
`{ "ok": true, "exit_code": 0, "has_report": true, "report_path": "…", "age_secs": 7200, "task_installed": false, "lines": ["上次自动优化：2 小时前", "C 盘剩 6.2 GB（低于 10.0 GB 提醒线）", …], "report": { …last-report.json… } }`。

`setup --json`（`schema = "diskwhy.setup/1"`）：
`{ "ok", "exit_code", "action": "configure|off|show", "saved", "enabled", "usable", "provider": "glm|qwen|deepseek|custom|null", "provider_name", "base_url", "model", "key": "sk-a…9f2c", "key_set", "test": { "ok", "message", "detail", "reply", "elapsed_ms", "models_tried" } | null, "settings_path", "message" }`。

`auto --install / --uninstall --json`（`schema = "diskwhy.auto-install/1"`）：
`{ "ok", "exit_code", "action": "install|uninstall", "task_name": "DiskWhy-Auto", "command", "arguments", "daily_at": "12:30", "at_logon_delay_minutes": 5, "headless": true, "xml_path", "schtasks_exit_code", "schtasks_output", "message" }`。

## 安全规则

- **预演优先**：没有 `--yes` 什么都不动；`--yes` 时重新做一遍完整预检，再按和桌面版一样的执行路径处理。
- **keep 档、未知、AI 推测、受保护路径**（Windows、Program Files、WinSxS、用户文档 / 桌面、DiskWhy 自己的数据……）一律拒绝，带原因。
- **review 档只能用 `--ids` 点名**，`--safe` 永远不包含它；review 档**永远不直接删除**，只进回收站或暂存区（`--to delete` 时直接拒绝）。
  预检时某项从 safe 变成了 review，而你没点名它，这一项会被拦下。
- 默认去向：safe 档直接删除，review 档进回收站；`--to recycle` 全部进回收站；`--to stash` 时 review 档进另一个盘的
  `DiskWhy暂存区`（自动挑源盘和系统盘以外、空间够的固定盘，或用 `--stash-dir` 指定），safe 档仍直接删除（和桌面版一样）。
- **被占用的文件、有程序正从里面运行的文件夹、30 分钟内改过的文件、云文件一律跳过**，DiskWhy 从不关闭任何程序；需要管理员权限的报告为跳过。
- 只能用工具清理的（`how` 里没有 `delete`，如 pnpm store、WinSxS）不会删，返回该用的工具 / 命令。
- 每一条动作写进 `<数据目录>\actions.log`；执行状态写 `last-run.json`（中途被杀掉时桌面版会提示“上次清理中断”）。
- 数据目录：`%LOCALAPPDATA%\DiskWhy`；测试时设环境变量 `DISKWHY_DATA_DIR=<别的文件夹>`，快照缓存、日志全放进去。
- 没有 Ctrl+C 中途停止的处理：真的执行时不要强行结束进程（已删的不会回滚；暂存的可在桌面版还原）。
