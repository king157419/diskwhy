//! `diskwhy-cli setup / scan（AI）/ auto / status` 端到端测试：真的跑编译出来的 exe（子进程）。
//!
//! 和 `agent_cli.rs` 一样：**所有删除 / 移动都只针对本测试自己建的假目录树**；子进程的 `LOCALAPPDATA` / `APPDATA` /
//! `USERPROFILE` 指到假树（内置规则按它们展开），`DISKWHY_DATA_DIR` 指到假树里的 `data`（设置、AI 缓存、历史、报告、
//! 动作日志都写在这里，不碰真的 `%LOCALAPPDATA%\DiskWhy`），`DISKWHY_NO_TOAST=1`（不弹通知）。
//! AI 用本机 127.0.0.1 上的假 OpenAI 兼容服务（不发到外网）；子进程去掉了 HTTP(S)_PROXY。
//!
//! `auto` 真的执行的那个测试：假树放在系统临时文件夹（C:），暂存区放在 `target\tmp`（D:）——自动清理只往**另一块盘**挪；
//! 两者在同一块盘上时测试改为检查“没有清理、说明了原因”。
#![cfg(windows)]

use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const BIN: &str = env!("CARGO_BIN_EXE_diskwhy-cli");

struct Fx {
    root: PathBuf,
}

impl Fx {
    /// `base` 下建假树。
    fn new_in(base: &Path, tag: &str) -> Self {
        let uniq = format!("{}-{}", std::process::id(), SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos());
        let root = base.join(format!("dwauto-{tag}-{uniq}"));
        for d in ["home", "local", "roaming", "data"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let fx = Fx { root };
        // safe：pip 缓存、npm 缓存；review：whisper 模型；keep：Chrome 用户资料
        fx.old("local\\pip\\cache\\http\\a\\1.bin", 40_000);
        fx.old("local\\pip\\cache\\http\\b\\2.bin", 50_000);
        fx.old("local\\pip\\cache\\wheels\\3.whl", 60_000);
        fx.old("local\\npm-cache\\_cacache\\content-v2\\x.tgz", 70_000);
        fx.old("home\\.cache\\whisper\\base.pt", 90_000);
        fx.old("local\\Google\\Chrome\\User Data\\Default\\Bookmarks", 5_000);
        fx
    }
    fn new(tag: &str) -> Self {
        Self::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")), tag)
    }
    fn p(&self, rel: &str) -> PathBuf {
        if rel.is_empty() {
            self.root.clone()
        } else {
            self.root.join(rel)
        }
    }
    fn s(&self, rel: &str) -> String {
        self.p(rel).display().to_string()
    }
    fn old(&self, rel: &str, n: usize) {
        let p = self.p(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, vec![b'x'; n]).unwrap();
        let f = fs::OpenOptions::new().write(true).open(&p).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(7200)).unwrap();
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .env("LOCALAPPDATA", self.p("local"))
            .env("APPDATA", self.p("roaming"))
            .env("USERPROFILE", self.p("home"))
            .env("DISKWHY_DATA_DIR", self.p("data"))
            .env("DISKWHY_NO_TOAST", "1")
            .env_remove("OneDrive")
            .env_remove("OneDriveConsumer")
            .env_remove("OneDriveCommercial");
        for k in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"] {
            c.env_remove(k);
        }
        c
    }
    fn run(&self, args: &[&str], extra_env: &[(&str, &str)]) -> (i32, Value, String) {
        let mut c = self.cmd(args);
        for (k, v) in extra_env {
            c.env(k, v);
        }
        let out = c.output().expect("运行 diskwhy-cli 失败");
        let stdout = String::from_utf8(out.stdout).expect("stdout 不是 UTF-8");
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        let v: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("stdout 不是单个 JSON（{e}）：\n{stdout}\n--- stderr ---\n{stderr}"));
        (out.status.code().unwrap_or(-1), v, stderr)
    }
    fn json(&self, args: &[&str]) -> (i32, Value, String) {
        self.run(args, &[])
    }
    fn exists(&self, rel: &str) -> bool {
        self.p(rel).exists()
    }
    /// 直接写 settings.json（AI 指向假服务）。
    fn ai_settings(&self, port: u16) {
        let s = serde_json::json!({ "enabled": true, "base_url": format!("http://127.0.0.1:{port}/v1"), "model": "mock-model", "api_key": "" });
        fs::write(self.p("data\\settings.json"), s.to_string()).unwrap();
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// ───────────────────────── 假的 OpenAI 兼容服务 ─────────────────────────

type Handler = dyn Fn(&str) -> (u16, String) + Send + Sync;

struct Mock {
    port: u16,
    reqs: Arc<Mutex<Vec<String>>>,
}

fn mock(h: impl Fn(&str) -> (u16, String) + Send + Sync + 'static) -> Mock {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let reqs: Arc<Mutex<Vec<String>>> = Arc::default();
    let h: Arc<Handler> = Arc::new(h);
    let r2 = reqs.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let (h, r) = (h.clone(), r2.clone());
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 8192];
                let (head_end, len) = loop {
                    let n = match s.read(&mut tmp) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i]).to_lowercase();
                        let len = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                        break (i + 4, len);
                    }
                };
                while buf.len() < head_end + len {
                    match s.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    }
                }
                let body = String::from_utf8_lossy(&buf[head_end..]).to_string();
                r.lock().unwrap().push(body.clone());
                let (st, b) = h(&body);
                let resp = format!("HTTP/1.1 {st} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len());
                let _ = s.write_all(resp.as_bytes());
                let _ = s.flush();
            });
        }
    });
    Mock { port, reqs }
}

fn chat_ok(content: &str) -> String {
    serde_json::json!({ "choices": [ { "message": { "role": "assistant", "content": content } } ] }).to_string()
}

const ANSWER: &str = r#"{"what":"某测试工具的数据文件夹","owner":"某测试工具","why":"它自己生成的","lose":"删了要重新生成","confidence":0.7,"delete":"yes"}"#;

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

// ───────────────────────── setup ─────────────────────────

#[test]
fn setup_tests_then_saves_masks_key_and_turns_off() {
    let fx = Fx::new("setup");
    let m = mock(|_| (200, chat_ok("你好")));
    let url = format!("http://127.0.0.1:{}/v1", m.port);
    let key = "test-key-0123456789abcdef";
    let (code, v, _) = fx.json(&["setup", "--provider", "custom", "--base-url", &url, "--model", "mock-model", "--key", key, "--json"]);
    assert_eq!(code, 0, "{v:#}");
    assert_eq!(v["schema"], "diskwhy.setup/1");
    assert_eq!(v["saved"], true);
    assert_eq!(v["usable"], true);
    assert_eq!(v["provider"], "custom");
    assert_eq!(v["test"]["ok"], true);
    assert!(!v.to_string().contains(key), "输出里不能有完整密钥：{v}");
    let s: Value = serde_json::from_str(&fs::read_to_string(fx.p("data\\settings.json")).unwrap()).unwrap();
    assert_eq!((s["enabled"].as_bool(), s["base_url"].as_str(), s["api_key"].as_str()), (Some(true), Some(url.as_str()), Some(key)));
    // 测试请求：很短的一句话，不带 response_format
    let req: Value = serde_json::from_str(&m.reqs.lock().unwrap()[0]).unwrap();
    assert!(req["messages"][0]["content"].as_str().unwrap().contains("你好"));
    assert!(req.get("response_format").is_none());

    let (code, v, _) = fx.json(&["setup", "--show", "--json"]);
    assert_eq!(code, 0);
    assert_eq!(v["key"], "test…cdef");
    assert!(!v.to_string().contains(key));
    let out = fx.cmd(&["setup", "--show"]).output().unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains(key));

    let (code, v, _) = fx.json(&["setup", "--off", "--json"]);
    assert_eq!(code, 0);
    assert_eq!((v["enabled"].as_bool(), v["usable"].as_bool()), (Some(false), Some(false)));
    let s: Value = serde_json::from_str(&fs::read_to_string(fx.p("data\\settings.json")).unwrap()).unwrap();
    assert_eq!(s["enabled"], false);
    assert_eq!(s["api_key"], key, "关掉时密钥留着");
}

#[test]
fn setup_bad_key_is_not_saved_and_glm_falls_back_to_backup_model() {
    let fx = Fx::new("setup-bad");
    let bad = mock(|_| (401, r#"{"error":{"message":"invalid api key","code":"invalid_api_key"}}"#.into()));
    let url = format!("http://127.0.0.1:{}/v1", bad.port);
    let (code, v, _) = fx.json(&["setup", "--provider", "custom", "--base-url", &url, "--model", "m", "--key", "wrong-key-123456", "--json"]);
    assert_eq!(code, 2, "{v:#}");
    assert_eq!(v["saved"], false);
    assert_eq!(v["test"]["message"], "密钥不对");
    assert!(v["message"].as_str().unwrap().contains("没有保存"));
    assert!(!fx.exists("data\\settings.json"), "测试失败不能保存");

    // glm 预设（地址换成假服务）：默认模型“不存在”→ 自动换备用模型
    let m = mock(|body| {
        if body.contains("\"glm-4.7-flash\"") {
            (400, r#"{"error":{"code":"1211","message":"模型不存在，请检查模型代码。"}}"#.into())
        } else {
            (200, chat_ok("你好"))
        }
    });
    let url = format!("http://127.0.0.1:{}/v1", m.port);
    let (code, v, _) = fx.json(&["setup", "--provider", "glm", "--base-url", &url, "--key", "k-0123456789abcdef", "--json"]);
    assert_eq!(code, 0, "{v:#}");
    assert_eq!(v["model"], "glm-4-flash-250414");
    assert_eq!(v["test"]["models_tried"], serde_json::json!(["glm-4.7-flash", "glm-4-flash-250414"]));
    let s: Value = serde_json::from_str(&fs::read_to_string(fx.p("data\\settings.json")).unwrap()).unwrap();
    assert_eq!(s["model"], "glm-4-flash-250414");

    // 用法错误
    for args in [vec!["setup", "--json"], vec!["setup", "--key", "x", "--json"], vec!["setup", "--provider", "nope", "--key", "x", "--json"], vec!["setup", "--provider", "custom", "--key", "x", "--json"]] {
        let (code, v, _) = fx.json(&args);
        assert_eq!(code, 1, "{args:?} → {v}");
    }
}

// ───────────────────────── scan + AI ─────────────────────────

#[test]
fn scan_without_ai_hints_setup() {
    let fx = Fx::new("noai");
    let (code, v, stderr) = fx.json(&["scan", "--path", &fx.s(""), "--json"]);
    assert_eq!(code, 0);
    assert_eq!(v["ai"]["status"], "not_configured");
    assert_eq!(v["ai_items"], serde_json::json!([]));
    assert!(stderr.contains("diskwhy-cli setup"), "{stderr}");
    let (_, v, _) = fx.json(&["scan", "--path", &fx.s(""), "--json", "--quiet", "--no-ai"]);
    assert_eq!(v["ai"]["status"], "disabled");
}

#[test]
fn scan_identifies_unknown_big_items_once_and_never_makes_them_cleanable() {
    let fx = Fx::new("ai");
    fx.old("mystery\\blob.dat", 200_000);
    let m = mock(|_| (200, chat_ok(ANSWER)));
    fx.ai_settings(m.port);
    let env = [("DISKWHY_TEST_AI_MIN_BYTES", "150000")];
    let (code, v, _) = fx.run(&["scan", "--path", &fx.s(""), "--json", "--quiet"], &env);
    assert_eq!(code, 0, "{v:#}");
    assert_eq!(v["ai"]["status"], "done", "{:#}", v["ai"]);
    let items = v["ai_items"].as_array().unwrap();
    let it = items.iter().find(|i| i["path"] == fx.s("mystery")).unwrap_or_else(|| panic!("mystery 应该在 ai_items 里：{items:#?}"));
    assert_eq!(it["tier"], "unknown");
    assert_eq!(it["ai"]["what"], "某测试工具的数据文件夹");
    assert_eq!(it["ai"]["safe_to_delete"], "yes");
    assert_eq!(it["ai"]["cached"], false);
    assert!(it["ai"]["confidence"].as_f64().unwrap() <= 0.9);
    // AI 说“可以删”也不进候选
    let cands = v["candidates"].as_array().unwrap();
    assert!(!cands.iter().any(|c| c["paths"].as_array().unwrap().iter().any(|p| p["path"].as_str().unwrap().contains("mystery"))));
    // 请求：要了 delete 意见；没有文件内容
    let asked = m.reqs.lock().unwrap().len();
    assert!(asked >= 1);
    let req = m.reqs.lock().unwrap()[0].clone();
    assert!(req.contains("\\\"delete\\\""), "系统提示词要带 delete 字段的要求：{req}");
    assert!(!req.contains("xxxxxxxxxx"), "不能发文件内容");
    assert!(fx.p("data\\ai-cache.json").is_file());

    // 第二次扫描：用缓存，不再发请求
    let (code, v, _) = fx.run(&["scan", "--path", &fx.s(""), "--json", "--quiet"], &env);
    assert_eq!(code, 0);
    assert_eq!(m.reqs.lock().unwrap().len(), asked, "问过的不再问");
    assert_eq!(v["ai"]["asked"], 0);
    let it = v["ai_items"].as_array().unwrap().iter().find(|i| i["path"] == fx.s("mystery")).unwrap().clone();
    assert_eq!(it["ai"]["cached"], true);

    // explain 带上 AI 推测，但 CLI 照样拒绝清理
    let (code, v, _) = fx.json(&["explain", &fx.s("mystery"), "--json", "--quiet"]);
    assert_eq!(code, 0);
    assert_eq!(v["tier"], "unknown");
    assert_eq!(v["cli_cleanable"], false);
    assert_eq!(v["ai"]["what"], "某测试工具的数据文件夹");
    // 人看的输出
    let out = fx.cmd(&["scan", "--path", &fx.s(""), "--quiet"]).env("DISKWHY_TEST_AI_MIN_BYTES", "150000").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("规则不认识的大文件夹") && text.contains("AI 觉得可以删"), "{text}");
}

#[test]
fn scan_ai_respects_time_budget() {
    let fx = Fx::new("budget");
    fx.old("mystery\\blob.dat", 200_000);
    let m = mock(|_| {
        std::thread::sleep(Duration::from_secs(20));
        (200, chat_ok(ANSWER))
    });
    fx.ai_settings(m.port);
    let t0 = Instant::now();
    let (code, v, _) = fx.run(&["scan", "--path", &fx.s(""), "--json", "--quiet", "--ai-budget", "5"], &[("DISKWHY_TEST_AI_MIN_BYTES", "150000")]);
    let took = t0.elapsed();
    assert_eq!(code, 0);
    assert!(took < Duration::from_secs(15), "预算 5 秒，实际 {took:?}");
    assert_eq!(v["ai"]["status"], "partial", "{:#}", v["ai"]);
    let it = v["ai_items"].as_array().unwrap().iter().find(|i| i["path"] == fx.s("mystery")).unwrap().clone();
    assert!(it["ai"].is_null());
    assert!(it["ai_error"].is_string(), "{it:#}");
}

// ───────────────────────── auto ─────────────────────────

/// 系统临时文件夹和 target\tmp 在不同的盘上（auto 只往另一块盘挪）。
fn cross_volume() -> Option<(PathBuf, PathBuf)> {
    let a = std::env::temp_dir();
    let b = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let va = a.to_string_lossy().chars().next()?.to_ascii_uppercase();
    let vb = b.to_string_lossy().chars().next()?.to_ascii_uppercase();
    (va != vb).then_some((a, b))
}

#[test]
fn auto_dry_run_touches_nothing_and_writes_report() {
    let Some((src_base, stash_base)) = cross_volume() else {
        eprintln!("跳过：临时文件夹和 target 在同一块盘上");
        return;
    };
    let fx = Fx::new_in(&src_base, "dry");
    let stash = stash_base.join(format!("dwauto-stash-dry-{}", std::process::id()));
    fs::create_dir_all(&stash).unwrap();
    let (code, v, _) = fx.json(&["auto", "--path", &fx.s(""), "--stash-dir", &stash.display().to_string(), "--dry-run", "--json", "--quiet"]);
    let _ = fs::remove_dir_all(&stash);
    assert!(code == 0 || code == 3, "{v:#}");
    assert_eq!(v["schema"], "diskwhy.auto/1");
    assert_eq!(v["mode"], "dry_run");
    let c = &v["clean"];
    assert_eq!(c["status"], "dry_run", "{c:#}");
    assert!(c["stashed_bytes"].as_u64().unwrap() >= 150_000, "{c:#}");
    assert!(c["selected"].as_array().unwrap().iter().any(|s| s == "pip-cache"));
    assert!(!c["selected"].as_array().unwrap().iter().any(|s| s == "whisper-models"), "review 不能进自动清理");
    for f in ["local\\pip\\cache\\http\\a\\1.bin", "local\\npm-cache\\_cacache\\content-v2\\x.tgz", "home\\.cache\\whisper\\base.pt"] {
        assert!(fx.exists(f), "预演不该动：{f}");
    }
    assert!(!fx.exists("data\\actions.log"), "预演不该写动作日志");
    assert!(v["growth"]["note"].as_str().unwrap().contains("第一次"));
    assert!(fx.p("data\\auto\\history.json").is_file());
    let rp = v["report_path"].as_str().unwrap();
    assert!(Path::new(rp).starts_with(fx.p("data\\auto")));
    let saved: Value = serde_json::from_str(&fs::read_to_string(rp).unwrap()).unwrap();
    assert_eq!(saved["schema"], "diskwhy.auto/1");
    assert_eq!(v["notify"]["sent"], false);

    // status 读报告
    let (code, s, _) = fx.json(&["status", "--json"]);
    assert_eq!(code, 0);
    assert_eq!(s["has_report"], true);
    assert!(s["lines"].as_array().unwrap()[0].as_str().unwrap().contains("预演"), "{s:#}");
}

#[test]
fn auto_moves_only_safe_items_to_another_drive_and_purges_its_own_old_batches() {
    let Some((src_base, stash_base)) = cross_volume() else {
        // 只有一块盘：不清理、说明原因
        let fx = Fx::new("onedrive");
        let (_, v, _) = fx.json(&["auto", "--path", &fx.s(""), "--stash-dir", &fx.s("stash"), "--json", "--quiet"]);
        assert_eq!(v["clean"]["status"], "skipped");
        return;
    };
    let fx = Fx::new_in(&src_base, "real");
    let stash = stash_base.join(format!("dwauto-stash-{}-{}", std::process::id(), SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&stash).unwrap();
    let stash_s = stash.display().to_string();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _c = Cleanup(stash.clone());

    // 同一块盘上的暂存区：拒绝清理
    let (_, v, _) = fx.json(&["auto", "--path", &fx.s(""), "--stash-dir", &fx.s("samedrive"), "--json", "--quiet", "--no-ai"]);
    assert_eq!(v["clean"]["status"], "skipped");
    assert!(v["clean"]["reason"].as_str().unwrap().contains("不腾空间"), "{:#}", v["clean"]);
    assert!(fx.exists("local\\pip\\cache\\http\\a\\1.bin"));

    // 一个“桌面版 / clean 放进去的”批次（review 档，--to stash）：auto 永远不清它
    let (code, v, _) = fx.json(&["clean", "--ids", "whisper-models", "--to", "stash", "--stash-dir", &stash_s, "--yes", "--path", &fx.s(""), "--json", "--quiet"]);
    assert!(code == 0 || code == 3, "{v:#}");
    let foreign_manifest = PathBuf::from(v["result"]["manifest_path"].as_str().unwrap());

    // 真的跑
    let (code, v, _) = fx.json(&["auto", "--path", &fx.s(""), "--stash-dir", &stash_s, "--json", "--quiet", "--quiet-notify"]);
    assert!(code == 0 || code == 3, "{v:#}");
    let c = &v["clean"];
    assert_eq!(c["status"], "executed", "{c:#}");
    assert!(c["stashed_files"].as_u64().unwrap() >= 4, "{c:#}");
    assert_eq!(c["failed_files"], 0);
    for f in ["local\\pip\\cache\\http\\a\\1.bin", "local\\pip\\cache\\http\\b\\2.bin", "local\\pip\\cache\\wheels\\3.whl", "local\\npm-cache\\_cacache\\content-v2\\x.tgz"] {
        assert!(!fx.exists(f), "safe 档应该挪走了：{f}");
    }
    assert!(fx.exists("local\\Google\\Chrome\\User Data\\Default\\Bookmarks"), "keep 不能动");
    let moved: Vec<String> = walk(&stash).iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string())).collect();
    for n in ["1.bin", "2.bin", "3.whl", "x.tgz"] {
        assert!(moved.iter().any(|m| m == n), "暂存区里找不到 {n}：{moved:?}");
    }
    let manifest = PathBuf::from(c["manifest_path"].as_str().unwrap());
    assert!(manifest.starts_with(&stash), "{}", manifest.display());
    let idx: Value = serde_json::from_str(&fs::read_to_string(fx.p("data\\auto\\stash-batches.json")).unwrap()).unwrap();
    assert_eq!(idx["batches"].as_array().unwrap().len(), 1);
    assert!(fx.exists("data\\actions.log"));
    let (_, s, _) = fx.json(&["status", "--json"]);
    assert!(s["lines"].as_array().unwrap().iter().any(|l| l.as_str().unwrap().contains("自动挪走")), "{s:#}");

    // 两个批次都改成 8 天前
    for mp in [&manifest, &foreign_manifest] {
        let mut m: Value = serde_json::from_slice(&fs::read(mp).unwrap()).unwrap();
        m["created_at"] = serde_json::json!(m["created_at"].as_i64().unwrap() - 8 * 86_400);
        fs::write(mp, serde_json::to_vec(&m).unwrap()).unwrap();
    }
    // 预演：只列出来
    let (_, v, _) = fx.json(&["auto", "--path", &fx.s(""), "--stash-dir", &stash_s, "--dry-run", "--json", "--quiet", "--no-ai"]);
    assert_eq!(v["purge"]["status"], "dry_run");
    assert_eq!(v["purge"]["batches"].as_array().unwrap().len(), 1, "{:#}", v["purge"]);
    assert_eq!(v["purge"]["batches"][0]["removed"], false);
    assert!(manifest.is_file());
    // 真的清：只清 auto 自己的批次
    let (_, v, _) = fx.json(&["auto", "--path", &fx.s(""), "--stash-dir", &stash_s, "--json", "--quiet", "--no-ai", "--quiet-notify"]);
    assert_eq!(v["purge"]["batches"][0]["removed"], true, "{:#}", v["purge"]);
    assert!(!manifest.exists(), "auto 自己的旧批次应该清掉了");
    assert!(foreign_manifest.is_file(), "别人放进暂存区的批次不能清");
    assert_eq!(v["clean"]["status"], "nothing_to_clean");
}

#[test]
fn auto_flags_growth_with_claude_backup_hint() {
    let fx = Fx::new("growth");
    for i in 0..30 {
        fx.old(&format!("roaming\\Claude\\claude-code-sessions.manualbak.{}\\sessions.json", 1_733_212_345_000u64 + i), 10_000);
    }
    fx.old("roaming\\Claude\\claude-code-sessions\\sessions.json", 10_000);
    let env = [("DISKWHY_TEST_GROWTH_MIN_BYTES", "1000")];
    let base_args = ["auto", "--path", &fx.s(""), "--no-clean", "--no-ai", "--json", "--quiet", "--growth-gb", "0.0001"];
    let (code, v, _) = fx.run(&base_args, &env);
    assert_eq!(code, 0, "{v:#}");
    assert!(v["growth"]["note"].as_str().unwrap().contains("第一次"));
    assert_eq!(v["clean"]["status"], "skipped");
    assert_eq!(v["mode"], "no_clean");
    // 把第一次的记录挪到 3 天前，并且当时 Claude 文件夹只有 1 KB
    let hp = fx.p("data\\auto\\history.json");
    let mut h: Value = serde_json::from_str(&fs::read_to_string(&hp).unwrap()).unwrap();
    let claude = fx.s("roaming\\Claude");
    {
        let runs = h["roots"].as_object_mut().unwrap().values_mut().next().unwrap().as_array_mut().unwrap();
        let r = &mut runs[0];
        r["at"] = serde_json::json!(r["at"].as_i64().unwrap() - 3 * 86_400);
        assert!(r["folders"].get(&claude).is_some(), "Claude 文件夹应该记下了：{r:#}");
        r["folders"][&claude] = serde_json::json!(1024);
    }
    fs::write(&hp, serde_json::to_vec(&h).unwrap()).unwrap();

    let (code, v, _) = fx.run(&base_args, &env);
    assert_eq!(code, 0, "{v:#}");
    let alerts = v["growth"]["alerts"].as_array().unwrap();
    assert_eq!(alerts.len(), 1, "只报 Claude，不报它的上级：{alerts:#?}");
    let a = &alerts[0];
    assert_eq!(a["path"], claude);
    assert_eq!(a["bytes_before"], 1024);
    assert_eq!(a["rule_id"], "claude-desktop-data");
    assert_eq!(a["tier"], "review");
    assert!(a["hint"].as_str().unwrap().contains("30 个 claude-code-sessions.manualbak.*"), "{a:#}");
    assert!(v["notify"]["reasons"].as_array().unwrap().iter().any(|r| r == "growth"));
    assert!(v["notify"]["text"].as_str().unwrap().contains("有 1 个文件夹3 天涨了"), "{:#}", v["notify"]);
    assert_eq!(v["notify"]["sent"], false, "测试里不弹通知");

    // 新规则：manualbak 备份是 review 档候选，留下最新的几份
    let (_, s, _) = fx.json(&["scan", "--path", &fx.s(""), "--json", "--quiet", "--no-ai"]);
    let g = s["candidates"].as_array().unwrap().iter().find(|c| c["id"] == "claude-sessions-manualbak").unwrap_or_else(|| panic!("应有 claude-sessions-manualbak 候选：{s:#}")).clone();
    assert_eq!(g["tier"], "review");
    assert_eq!(g["default_selected"], false);
    let n = g["paths"].as_array().unwrap().len();
    assert!((25..=27).contains(&n), "30 份留最新的 3 份（加上最近改过的那份）：{n}");
    let (_, e, _) = fx.json(&["explain", &fx.s("roaming\\Claude\\claude-code-sessions"), "--json", "--quiet"]);
    assert_ne!(e["candidate_id"], "claude-sessions-manualbak", "正在用的 claude-code-sessions 不归这条规则");

    // 人看的 status
    let out = fx.cmd(&["status"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("涨了") && text.contains("manualbak"), "{text}");
}

#[test]
fn auto_usage_errors() {
    let fx = Fx::new("usage");
    for args in [
        vec!["auto", "--install", "--dry-run", "--json"],
        vec!["auto", "--time", "12:30", "--json"],
        vec!["auto", "--install", "--time", "25:00", "--json"],
        vec!["auto", "--install", "--uninstall", "--json"],
        vec!["auto", "--uninstall", "--drive", "C:", "--json"],
        vec!["auto", "--threshold-gb", "abc", "--json"],
        vec!["status", "--drive", "C:", "--json"],
        vec!["scan", "--dry-run", "--json"],
    ] {
        let (code, v, _) = fx.json(&args);
        assert_eq!(code, 1, "{args:?} → {v}");
        assert_eq!(v["ok"], false);
    }
    let (code, v, _) = fx.json(&["status", "--json"]);
    assert_eq!(code, 0);
    assert_eq!(v["has_report"], false);
    assert!(v["report"].is_null());
}
