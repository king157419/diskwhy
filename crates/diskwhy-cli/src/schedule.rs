//! `diskwhy-cli auto --install / --uninstall`：在“任务计划程序”里给**当前用户**登记一个任务，每天定时 + 登录后
//! 运行 `"<本程序>" auto --quiet`（加上 --install 时给的 --drive / --threshold-gb 等开关）。
//!
//! 做法：生成任务 XML（UTF-16 LE + BOM，schtasks 认这个），`schtasks /Create /TN DiskWhy-Auto /XML <文件> /F`；
//! 卸载是 `schtasks /Delete /TN DiskWhy-Auto /F`。不用管理员：任务跑在当前用户的交互会话里（`InteractiveToken`、
//! `LeastPrivilege`），这样 Windows 通知（toast）才弹得出来。
//!
//! **不闪黑窗口**：直接让任务计划运行控制台程序会弹出一个控制台窗口（Windows 11 上默认终端是 Windows Terminal 时更明显）。
//! 任务的程序写成 `%SystemRoot%\System32\conhost.exe --headless "<本程序>" auto --quiet`：conhost 的 `--headless`
//! 给子进程一个没有窗口的控制台（ConPTY 用的模式；微软没写进文档，但 Windows 10 1809 起都有，很多人这样用）。
//! 不用 wscript + .vbs（VBScript 已在被微软逐步移除）。conhost.exe 不在时退回直接运行本程序（会闪一下窗口）。
//!
//! 触发器：每天 `--time`（默认 12:30），错过了（关机 / 睡眠）开机后尽快补跑（`StartWhenAvailable`）；登录后 5 分钟再跑一次。
//! 同一时间只跑一个（`IgnoreNew`），最多跑 1 小时，用电池时也跑，优先级低于普通程序（7）。

use std::path::Path;

/// 任务名（任务计划程序库的根文件夹下）。
pub const TASK_NAME: &str = "DiskWhy-Auto";
/// 登录后等多久再跑（ISO 8601 时长）。
pub const LOGON_DELAY: &str = "PT5M";
/// 默认每天几点。
pub const DEFAULT_TIME: (u8, u8) = (12, 30);

/// XML 文本转义。
pub fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c => o.push(c),
        }
    }
    o
}

/// 命令行参数加引号（Windows 规则：有空格 / 引号 / 为空时整体加引号，里面的 `"` 和它前面的 `\` 转义）。
pub fn quote_arg(a: &str) -> String {
    if !a.is_empty() && !a.chars().any(|c| c == ' ' || c == '\t' || c == '"') {
        return a.to_string();
    }
    let mut o = String::from("\"");
    let mut backslashes = 0usize;
    for c in a.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                o.push_str(&"\\".repeat(backslashes * 2 + 1));
                o.push('"');
                backslashes = 0;
            }
            c => {
                o.push_str(&"\\".repeat(backslashes));
                o.push(c);
                backslashes = 0;
            }
        }
    }
    o.push_str(&"\\".repeat(backslashes * 2));
    o.push('"');
    o
}

/// 任务要运行的程序和参数：有 conhost 就 `conhost.exe --headless "<exe>" auto …`，否则直接 `<exe> auto …`。
pub fn task_action(exe: &str, auto_args: &[String], conhost: Option<&str>) -> (String, String) {
    let mut args: Vec<String> = vec!["auto".into()];
    args.extend(auto_args.iter().cloned());
    let tail = args.iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" ");
    match conhost {
        Some(c) => (c.to_string(), format!("--headless {} {tail}", quote_arg(exe))),
        None => (exe.to_string(), tail),
    }
}

/// conhost.exe 的位置（`%SystemRoot%\System32\conhost.exe` 存在时）。
pub fn conhost_path() -> Option<String> {
    let root = std::env::var("SystemRoot").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "C:\\Windows".into());
    let p = format!("{}\\System32\\conhost.exe", root.trim_end_matches('\\'));
    Path::new(&p).is_file().then_some(p)
}

/// 当前用户 `DOMAIN\user`（任务的 Principal 和登录触发器都只针对这个用户，不用管理员）。
pub fn current_user() -> Option<String> {
    let user = std::env::var("USERNAME").ok().filter(|s| !s.trim().is_empty())?;
    match std::env::var("USERDOMAIN").ok().filter(|s| !s.trim().is_empty()) {
        Some(d) => Some(format!("{d}\\{user}")),
        None => Some(user),
    }
}

/// 生成任务 XML。`start_date` = `YYYY-MM-DD`（每天触发器从这天开始）。
pub fn task_xml(command: &str, arguments: &str, user: &str, time: (u8, u8), start_date: &str) -> String {
    let (h, m) = time;
    let user = xml_escape(user);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>DiskWhy</Author>
    <Description>DiskWhy 每天自动看一眼 C 盘：扫描、找出突然变大的文件夹、把可放心清理的缓存挪到另一个盘的暂存区（保留 7 天），有要紧的事才弹通知。卸载：diskwhy-cli auto --uninstall</Description>
    <URI>\{TASK_NAME}</URI>
  </RegistrationInfo>
  <Triggers>
    <CalendarTrigger>
      <StartBoundary>{start_date}T{h:02}:{m:02}:00</StartBoundary>
      <Enabled>true</Enabled>
      <ScheduleByDay>
        <DaysInterval>1</DaysInterval>
      </ScheduleByDay>
    </CalendarTrigger>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
      <Delay>{LOGON_DELAY}</Delay>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT1H</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        command = xml_escape(command),
        arguments = xml_escape(arguments),
    )
}

/// UTF-16 LE + BOM（schtasks /XML 要这个编码；XML 声明里写的也是 UTF-16）。
pub fn utf16le_bom(s: &str) -> Vec<u8> {
    let mut v = vec![0xFF, 0xFE];
    for u in s.encode_utf16() {
        v.extend_from_slice(&u.to_le_bytes());
    }
    v
}

/// 登记任务的 schtasks 参数。
pub fn create_args(task_name: &str, xml_path: &str) -> Vec<String> {
    vec!["/Create".into(), "/TN".into(), task_name.into(), "/XML".into(), xml_path.into(), "/F".into()]
}

/// 删除任务的 schtasks 参数。
pub fn delete_args(task_name: &str) -> Vec<String> {
    vec!["/Delete".into(), "/TN".into(), task_name.into(), "/F".into()]
}

/// 查询任务的 schtasks 参数（只读）。
pub fn query_args(task_name: &str) -> Vec<String> {
    vec!["/Query".into(), "/TN".into(), task_name.into()]
}

/// 运行 schtasks（不弹窗口），返回 (退出码, 输出)。输出是控制台代码页的文字，这里按 UTF-8 宽松解码（只当参考，以退出码为准）。
pub fn run_schtasks(args: &[String]) -> Result<(i32, String), String> {
    let mut c = std::process::Command::new("schtasks.exe");
    c.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = c.output().map_err(|e| format!("运行 schtasks 失败：{e}"))?;
    let mut text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !err.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&err);
    }
    Ok((out.status.code().unwrap_or(-1), text))
}

/// 任务装了没有（`schtasks /Query` 退出码 0）。查不了时 None。
pub fn task_installed() -> Option<bool> {
    run_schtasks(&query_args(TASK_NAME)).ok().map(|(code, _)| code == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(quote_arg("auto"), "auto");
        assert_eq!(quote_arg("C:\\Program Files\\DiskWhy\\diskwhy-cli.exe"), "\"C:\\Program Files\\DiskWhy\\diskwhy-cli.exe\"");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg("D:\\a b\\"), "\"D:\\a b\\\\\"");
        assert_eq!(quote_arg("say \"hi\""), "\"say \\\"hi\\\"\"");
    }

    #[test]
    fn action_uses_headless_conhost() {
        let exe = "D:\\My Tools\\diskwhy-cli.exe";
        let (cmd, args) = task_action(exe, &["--quiet".into(), "--drive".into(), "C:".into()], Some("C:\\Windows\\System32\\conhost.exe"));
        assert_eq!(cmd, "C:\\Windows\\System32\\conhost.exe");
        assert_eq!(args, "--headless \"D:\\My Tools\\diskwhy-cli.exe\" auto --quiet --drive C:");
        let (cmd, args) = task_action(exe, &["--quiet".into()], None);
        assert_eq!(cmd, exe);
        assert_eq!(args, "auto --quiet");
    }

    #[test]
    fn xml_has_daily_and_logon_triggers_for_current_user_only() {
        let (cmd, args) = task_action("C:\\x&y\\diskwhy-cli.exe", &["--quiet".into()], Some("C:\\Windows\\System32\\conhost.exe"));
        let x = task_xml(&cmd, &args, "PC\\king", (7, 5), "2026-12-04");
        assert!(x.starts_with("<?xml version=\"1.0\" encoding=\"UTF-16\"?>"));
        assert!(x.contains("<StartBoundary>2026-12-04T07:05:00</StartBoundary>"));
        assert!(x.contains("<DaysInterval>1</DaysInterval>"));
        assert!(x.contains("<LogonTrigger>") && x.contains(&format!("<Delay>{LOGON_DELAY}</Delay>")));
        assert_eq!(x.matches("<UserId>PC\\king</UserId>").count(), 2, "登录触发器和 Principal 都只针对当前用户");
        assert!(x.contains("<LogonType>InteractiveToken</LogonType>") && x.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(x.contains("<StartWhenAvailable>true</StartWhenAvailable>"));
        assert!(x.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));
        assert!(x.contains("<Command>C:\\Windows\\System32\\conhost.exe</Command>"));
        assert!(x.contains("<Arguments>--headless C:\\x&amp;y\\diskwhy-cli.exe auto --quiet</Arguments>"), "{x}");
        assert!(!x.contains("x&y"), "& 要转义");
        // 编码：BOM + UTF-16 LE，能原样解回来
        let b = utf16le_bom(&x);
        assert_eq!(&b[..2], &[0xFF, 0xFE]);
        let u: Vec<u16> = b[2..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16(&u).unwrap(), x);
    }

    /// 手动跑（`cargo test -p diskwhy-cli -- --ignored schtasks_accepts`）：用生成的 XML 真的登记一个**测试名字**的任务
    /// （动作是 `cmd.exe /c exit 0`，什么都不做），确认任务计划程序认这份 XML，然后马上删掉。不碰 `DiskWhy-Auto`。
    #[test]
    #[ignore]
    fn schtasks_accepts_generated_xml() {
        let name = format!("DiskWhy-SelfTest-{}", std::process::id());
        let cmd = format!("{}\\System32\\cmd.exe", std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into()));
        let xml = task_xml(&cmd, "/c exit 0", &current_user().unwrap(), (3, 17), "2026-01-01");
        let p = std::env::temp_dir().join(format!("{name}.xml"));
        std::fs::write(&p, utf16le_bom(&xml)).unwrap();
        let (code, out) = run_schtasks(&create_args(&name, &p.display().to_string())).unwrap();
        let _ = std::fs::remove_file(&p);
        let q = run_schtasks(&query_args(&name)).unwrap();
        let d = run_schtasks(&delete_args(&name)).unwrap();
        assert_eq!(code, 0, "schtasks /Create 失败：{out}");
        assert_eq!(q.0, 0, "登记后应该查得到：{}", q.1);
        assert_eq!(d.0, 0, "删除失败（请手动删除任务 {name}）：{}", d.1);
        assert_ne!(run_schtasks(&query_args(&name)).unwrap().0, 0, "删除后应该查不到");
    }

    #[test]
    fn schtasks_args() {
        assert_eq!(create_args(TASK_NAME, "D:\\t.xml"), vec!["/Create", "/TN", "DiskWhy-Auto", "/XML", "D:\\t.xml", "/F"]);
        assert_eq!(delete_args(TASK_NAME), vec!["/Delete", "/TN", "DiskWhy-Auto", "/F"]);
        assert_eq!(query_args(TASK_NAME), vec!["/Query", "/TN", "DiskWhy-Auto"]);
    }
}
