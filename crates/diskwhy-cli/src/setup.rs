//! `diskwhy-cli setup`：配置 AI 识别（规则不认识的大文件夹交给 AI 认）。
//!
//! 写的是**桌面版同一个** `settings.json`（`llm::LlmSettings`，`%LOCALAPPDATA%\DiskWhy\settings.json`，设了
//! `DISKWHY_DATA_DIR` 时在那里）。正开着的桌面版要重启才读到新设置（它启动时读一次）。
//!
//! - 终端里直接运行：选服务商（预设见 `llm::PROVIDER_PRESETS`，和设置页同一份）→ 粘贴密钥（不回显）→ 发一句很短的测试 → 中文报告结果；
//! - 非交互：`setup --provider glm|qwen|deepseek|custom --key KEY [--base-url U --model M] [--no-test] [--json]`；
//! - `setup --off`：关掉（密钥等留着，下次 `--provider` 同一家时不用再填）；`setup --show`：看现在的设置（密钥只显示头尾）。
//!
//! 测试结果怎么处理：通过 → 保存并打开；配置错误（密钥 / 模型名 / 地址 / 余额 / 连不上）→ **不保存**，退出码 2；
//! 只是暂时不行（限流 / 服务忙 / 超时）→ 保存并打开，退出码 3，提示稍后扫描时会再试。
//! 智谱的默认模型 `glm-4.7-flash` 报“模型名不对”时自动换备用的 `glm-4-flash-250414` 再试（用户没自己指定 `--model` 时）。

use crate::agent::{emit_json, refused, usage, CmdResult, Opts, EXIT_OK, EXIT_PARTIAL, EXIT_REFUSED};
use diskwhy_core::explain::llm::{self, AskError, LlmSettings, ProviderPreset, PROVIDER_PRESETS};
use serde::Serialize;
use std::io::{BufRead, IsTerminal, Write};
use std::time::{Duration, Instant};

/// 测试请求的超时。
const TEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Serialize)]
struct TestOut {
    ok: bool,
    /// 短中文结果（“连接成功” / “密钥不对” …）。
    message: String,
    /// 技术细节（HTTP 状态码、服务器原话片段）。
    detail: String,
    /// 模型的回复开头（成功时）。
    reply: Option<String>,
    elapsed_ms: u64,
    /// 依次试过的模型（默认模型不认时会试备用模型）。
    models_tried: Vec<String>,
}

#[derive(Serialize)]
struct SetupOut {
    schema: &'static str,
    ok: bool,
    exit_code: i32,
    /// configure / off / show
    action: &'static str,
    /// 这次有没有写 settings.json。
    saved: bool,
    enabled: bool,
    /// 开着、地址模型齐全、云服务填了密钥（scan 会自动问 AI）。
    usable: bool,
    /// glm / qwen / deepseek / custom（没配置过为 null）。
    provider: Option<String>,
    provider_name: Option<String>,
    base_url: String,
    model: String,
    /// 密钥只显示头尾（“sk-a…9f2c”）；没填为空。
    key: String,
    key_set: bool,
    test: Option<TestOut>,
    settings_path: Option<String>,
    message: String,
}

/// 密钥只留头尾 4 个字符；太短的全遮住。
pub fn mask_key(k: &str) -> String {
    let k = k.trim();
    let n = k.chars().count();
    if n == 0 {
        String::new()
    } else if n < 12 {
        format!("****（{n} 个字符）")
    } else {
        let head: String = k.chars().take(4).collect();
        let tail: String = k.chars().skip(n - 4).collect();
        format!("{head}…{tail}")
    }
}

fn provider_of(s: &LlmSettings) -> (Option<String>, Option<String>) {
    if s.base_url.trim().is_empty() {
        return (None, None);
    }
    match llm::preset_for_url(&s.base_url) {
        Some(p) => (Some(p.id.into()), Some(p.name.into())),
        None => (Some("custom".into()), Some(format!("自定义（{}）", llm::host_of(&s.base_url)))),
    }
}

fn out_for(action: &'static str, s: &LlmSettings) -> SetupOut {
    let (provider, provider_name) = provider_of(s);
    SetupOut {
        schema: "diskwhy.setup/1",
        ok: true,
        exit_code: EXIT_OK,
        action,
        saved: false,
        enabled: s.enabled,
        usable: s.usable(),
        provider,
        provider_name,
        base_url: s.base_url.clone(),
        model: s.model.clone(),
        key: mask_key(&s.api_key),
        key_set: !s.api_key.trim().is_empty(),
        test: None,
        settings_path: LlmSettings::settings_path().map(|p| p.display().to_string()),
        message: String::new(),
    }
}

fn finish(o: &Opts, out: &SetupOut) -> CmdResult {
    if o.json {
        emit_json(out);
    } else {
        println!("{}", out.message);
        if out.action != "off" && !out.base_url.is_empty() {
            println!(
                "  服务：{}  模型：{}  密钥：{}",
                out.provider_name.as_deref().unwrap_or("-"),
                if out.model.is_empty() { "-" } else { &out.model },
                if out.key.is_empty() { "（没填）" } else { &out.key }
            );
        }
        if let Some(p) = &out.settings_path {
            println!("  设置文件：{p}（桌面版共用；正开着的桌面版要重启才用新设置）");
        }
    }
    Ok(out.exit_code)
}

pub fn cmd_setup(o: &Opts) -> CmdResult {
    let cur = LlmSettings::load();
    if o.show {
        let mut out = out_for("show", &cur);
        out.message = if cur.usable() {
            "AI 识别：开着（scan / auto 会自动认规则不认识的大文件夹）".into()
        } else if cur.enabled && cur.missing_key() {
            "AI 识别：开着但没填密钥，不会用。运行 `diskwhy-cli setup` 重新配置。".into()
        } else if cur.base_url.trim().is_empty() {
            "AI 识别：没配置。运行 `diskwhy-cli setup` 配置（智谱 GLM 免费）。".into()
        } else {
            "AI 识别：关着。运行 `diskwhy-cli setup --provider …` 重新打开。".into()
        };
        return finish(o, &out);
    }
    if o.off {
        let mut next = cur.clone();
        next.enabled = false;
        next.save().map_err(refused)?;
        let mut out = out_for("off", &next);
        out.saved = true;
        out.message = "AI 识别已关闭（密钥等设置留着，以后 `setup --provider` 同一家时不用再填）。".into();
        return finish(o, &out);
    }
    if let Some(p) = &o.provider {
        let key = o.key.clone();
        return configure(o, p, key, o.base_url.clone(), o.model.clone(), !o.no_test, &cur);
    }
    if std::io::stdin().is_terminal() && !o.json {
        return interactive(o, &cur);
    }
    Err(usage(
        "setup needs --provider glm|qwen|deepseek|custom --key KEY (or run `diskwhy-cli setup` in a terminal to pick interactively); --show / --off also work",
    ))
}

/// 配置一家服务商：拼设置 → 测试 → 按结果保存。
fn configure(o: &Opts, provider: &str, key: Option<String>, base_url: Option<String>, model: Option<String>, test: bool, cur: &LlmSettings) -> CmdResult {
    let custom = provider.trim().eq_ignore_ascii_case("custom");
    let preset: Option<&ProviderPreset> = if custom {
        None
    } else {
        Some(llm::preset_by_id(provider).ok_or_else(|| {
            usage(format!(
                "unknown provider '{provider}' (expected {} or custom)",
                PROVIDER_PRESETS.iter().map(|p| p.id).collect::<Vec<_>>().join(", ")
            ))
        })?)
    };
    let base = match (&base_url, preset) {
        (Some(u), _) if !u.trim().is_empty() => u.trim().to_string(),
        (_, Some(p)) => p.base_url.to_string(),
        _ => return Err(usage("--provider custom needs --base-url URL (an OpenAI-compatible endpoint, e.g. http://127.0.0.1:11434/v1)")),
    };
    if !(base.starts_with("http://") || base.starts_with("https://")) {
        return Err(usage(format!("--base-url must start with http:// or https:// (got '{base}')")));
    }
    let user_model = model.as_ref().map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
    let first_model = match (&user_model, preset) {
        (Some(m), _) => m.clone(),
        (None, Some(p)) => p.model.to_string(),
        (None, None) => return Err(usage("--provider custom needs --model NAME")),
    };
    // 没给 --key：同一个主机以前填过就沿用（换模型时不用再贴一次）
    let api_key = match key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
        Some(k) => k,
        None if llm::host_of(&cur.base_url) == llm::host_of(&base) => cur.api_key.trim().to_string(),
        None => String::new(),
    };
    if api_key.is_empty() && !llm::key_optional(&base) {
        let hint = preset.map(|p| format!("（在这里拿：{}）", p.key_url)).unwrap_or_default();
        return Err(usage(format!("--key KEY is required for {}{hint}", llm::host_of(&base))));
    }
    let mut models: Vec<String> = vec![first_model];
    if user_model.is_none() {
        if let Some(p) = preset {
            models.extend(p.fallback_models.iter().map(|m| m.to_string()));
        }
    }
    let mut settings = LlmSettings { enabled: true, base_url: base, model: models[0].clone(), api_key };

    let mut out;
    if !test {
        settings.save().map_err(refused)?;
        out = out_for("configure", &settings);
        out.saved = true;
        out.message = "AI 识别已打开（没有测试连接；--no-test）。".into();
        return finish(o, &out);
    }
    if !o.json {
        eprintln!("测试连接中（发一句很短的话：{} / {}）…", llm::host_of(&settings.base_url), settings.model);
    }
    let (result, tried, elapsed) = run_test(&mut settings, &models);
    match result {
        Ok(reply) => {
            settings.save().map_err(refused)?;
            out = out_for("configure", &settings);
            out.saved = true;
            out.message = format!("测试通过（{:.1} 秒），AI 识别已打开：以后 scan / auto 会自动认规则不认识的大文件夹。", elapsed as f64 / 1000.0);
            out.test = Some(TestOut { ok: true, message: "连接成功".into(), detail: String::new(), reply: Some(reply), elapsed_ms: elapsed, models_tried: tried });
        }
        Err(e) if e.fatal => {
            out = out_for("configure", &settings);
            out.ok = false;
            out.exit_code = EXIT_REFUSED;
            out.enabled = cur.enabled;
            out.usable = false;
            out.message = format!("测试失败：{}。没有保存，原来的设置没动。{}", e.detailed(), fix_hint(&e, preset));
            out.test = Some(TestOut { ok: false, message: e.message.clone(), detail: e.detail.clone(), reply: None, elapsed_ms: elapsed, models_tried: tried });
        }
        Err(e) => {
            // 限流 / 服务忙 / 超时 / 回答看不懂：设置多半没错，先存上
            settings.save().map_err(refused)?;
            out = out_for("configure", &settings);
            out.saved = true;
            out.exit_code = EXIT_PARTIAL;
            out.message = format!("测试没通过（{}），但设置已保存并打开；扫描时会再试，一直不行就重新运行 setup。", e.detailed());
            out.test = Some(TestOut { ok: false, message: e.message.clone(), detail: e.detail.clone(), reply: None, elapsed_ms: elapsed, models_tried: tried });
        }
    }
    finish(o, &out)
}

/// 依次用 `models` 测试（只有“模型名不对”才换下一个）；成功时 `settings.model` 是通过的那个。返回 (结果, 试过的模型, 毫秒)。
fn run_test(settings: &mut LlmSettings, models: &[String]) -> (Result<String, AskError>, Vec<String>, u64) {
    let start = Instant::now();
    let mut tried = Vec::new();
    let mut last = Err(AskError::fatal(llm::MSG_MODEL, "没有可试的模型"));
    for m in models {
        settings.model = m.clone();
        tried.push(m.clone());
        let body = llm::test_request_body(&settings.base_url, m);
        last = llm::chat(settings, &body, TEST_TIMEOUT).map(|reply| reply.trim().chars().take(40).collect::<String>());
        match &last {
            Err(e) if e.message == llm::MSG_MODEL => continue,
            _ => break,
        }
    }
    if last.is_err() {
        settings.model = models[0].clone();
    }
    (last, tried, start.elapsed().as_millis() as u64)
}

fn fix_hint(e: &AskError, preset: Option<&ProviderPreset>) -> String {
    match e.message.as_str() {
        llm::MSG_KEY | llm::MSG_NO_PERM => preset.map(|p| format!("请检查密钥（在这里拿：{}）。", p.key_url)).unwrap_or_else(|| "请检查密钥。".into()),
        llm::MSG_MODEL => "请检查模型名（--model）。".into(),
        llm::MSG_URL => "请检查地址（--base-url），要是 OpenAI 兼容接口。".into(),
        llm::MSG_BALANCE | llm::MSG_QUOTA => "账号没钱 / 额度用完了，换一家（智谱 GLM 免费）或去充值。".into(),
        llm::MSG_CONNECT => "连不上：检查网络 / 代理，或者地址写错了。".into(),
        _ => String::new(),
    }
}

// ───────────────────────── 交互 ─────────────────────────

fn prompt(q: &str) -> String {
    eprint!("{q}");
    let _ = std::io::stderr().flush();
    let mut s = String::new();
    let _ = std::io::stdin().lock().read_line(&mut s);
    s.trim().to_string()
}

/// 读一行，不回显（控制台关掉 ENABLE_ECHO_INPUT；不是控制台时照常读）。
fn prompt_hidden(q: &str) -> String {
    eprint!("{q}");
    let _ = std::io::stderr().flush();
    let restore = echo_off();
    let mut s = String::new();
    let _ = std::io::stdin().lock().read_line(&mut s);
    if let Some(r) = restore {
        echo_restore(r);
        eprintln!();
    }
    s.trim().to_string()
}

#[cfg(windows)]
fn echo_off() -> Option<u32> {
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_ECHO_INPUT, STD_INPUT_HANDLE};
    unsafe {
        let h = GetStdHandle(STD_INPUT_HANDLE);
        let mut mode = 0u32;
        if GetConsoleMode(h, &mut mode) == 0 {
            return None;
        }
        if SetConsoleMode(h, mode & !ENABLE_ECHO_INPUT) == 0 {
            return None;
        }
        Some(mode)
    }
}

#[cfg(windows)]
fn echo_restore(mode: u32) {
    use windows_sys::Win32::System::Console::{GetStdHandle, SetConsoleMode, STD_INPUT_HANDLE};
    unsafe {
        SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), mode);
    }
}

#[cfg(not(windows))]
fn echo_off() -> Option<u32> {
    None
}

#[cfg(not(windows))]
fn echo_restore(_: u32) {}

fn interactive(o: &Opts, cur: &LlmSettings) -> CmdResult {
    eprintln!("配置 AI 识别：规则不认识的大文件夹，DiskWhy 会问 AI 是什么。");
    eprintln!("只发送文件夹名、位置（用户名隐去）、里面最大几项的名字、大小和日期，不发任何文件内容。AI 的说法只作参考，不会让任何东西变成可自动清理。");
    let (cur_provider, _) = provider_of(cur);
    if cur.usable() {
        eprintln!("现在：开着（{}，模型 {}）", cur_provider.as_deref().unwrap_or("-"), cur.model);
    }
    eprintln!();
    for (i, p) in PROVIDER_PRESETS.iter().enumerate() {
        eprintln!("  {}) {}  {}", i + 1, p.name, p.note);
    }
    let custom_no = PROVIDER_PRESETS.len() + 1;
    eprintln!("  {custom_no}) 自定义（任何 OpenAI 兼容地址，比如本机 Ollama）");
    eprintln!("  0) 关闭 AI 识别");
    let pick = prompt("选一个 [1]: ");
    let n: usize = if pick.is_empty() { 1 } else { pick.parse().map_err(|_| usage(format!("不认识的选择：{pick}")))? };
    if n == 0 {
        let oo = Opts { off: true, ..o.clone() };
        return cmd_setup(&oo);
    }
    if n == custom_no {
        let base = prompt("地址（OpenAI 兼容，例如 http://127.0.0.1:11434/v1）: ");
        let model = prompt("模型名: ");
        let key = if llm::key_optional(&base) { prompt_hidden("密钥（本机 / 局域网可以直接回车）: ") } else { prompt_hidden("密钥（输入时不显示）: ") };
        return configure(o, "custom", Some(key), Some(base), Some(model), true, cur);
    }
    let Some(p) = PROVIDER_PRESETS.get(n.wrapping_sub(1)) else {
        return Err(usage(format!("不认识的选择：{n}")));
    };
    eprintln!("密钥在这里拿：{}", p.key_url);
    let same_host = llm::host_of(&cur.base_url) == llm::host_of(p.base_url) && !cur.api_key.trim().is_empty();
    let q = if same_host { format!("粘贴密钥（输入时不显示；直接回车沿用原来的 {}）: ", mask_key(&cur.api_key)) } else { "粘贴密钥（输入时不显示）: ".to_string() };
    let key = prompt_hidden(&q);
    configure(o, p.id, if key.is_empty() { None } else { Some(key) }, None, None, true, cur)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_keys() {
        assert_eq!(mask_key(""), "");
        assert_eq!(mask_key("abc"), "****（3 个字符）");
        let m = mask_key("sk-1234567890abcdef");
        assert_eq!(m, "sk-1…cdef");
        assert!(!m.contains("567890"));
    }

    #[test]
    fn presets_are_consistent() {
        let glm = llm::preset_by_id("glm").unwrap();
        assert_eq!(glm.model, "glm-4.7-flash");
        assert_eq!(glm.fallback_models, &["glm-4-flash-250414"]);
        // 智谱默认开“深度思考”：请求体一定带 thinking: disabled
        assert_eq!(llm::provider_extras(glm.base_url)["thinking"], serde_json::json!({"type": "disabled"}));
        assert_eq!(llm::test_request_body(glm.base_url, glm.model)["thinking"]["type"], "disabled");
        assert_eq!(llm::provider_extras(llm::preset_by_id("qwen").unwrap().base_url)["enable_thinking"], serde_json::json!(false));
        assert_eq!(llm::preset_by_id("ZhiPu").unwrap().id, "glm");
        assert_eq!(llm::preset_for_url("https://open.bigmodel.cn/api/paas/v4/").unwrap().id, "glm");
        assert_eq!(llm::preset_for_url("https://open.bigmodel.cn/api/paas/v4/chat/completions").unwrap().id, "glm");
        assert!(llm::preset_by_id("openai").is_none());
        for p in PROVIDER_PRESETS {
            assert!(p.base_url.starts_with("https://") && !p.model.is_empty() && p.key_url.starts_with("https://"), "{p:?}");
            assert!(!llm::key_optional(p.base_url), "云服务都要密钥：{}", p.id);
        }
    }
}
