// 主题（阶段 F）：A 浅色·纸本 / B 深色·暖炭 / C 趣味·汽水 / D 山脊·夜色山脊线（首页是发光细线画的山）。
// - 真正的存档在 %LOCALAPPDATA%\DiskWhy\ui.json（后端 get_ui_prefs / set_ui_prefs）；
//   localStorage 只是镜像，让 index.html 在样式加载前就能设好主题，避免启动时闪一下别的颜色。
// - 第一次启动（还没存过）按系统深浅色给默认值：深色 → B，浅色 → A，然后存下来。
// - 升级到有 D 的版本后第一次启动：自动换成 D 并存下来（只做一次，用 INTRO_KEY 记住；之后用户自己换主题就不再改）。
// - 同时让 Windows 窗口主题跟着变（Tauri window.setTheme：A / C 浅色，B / D 深色）。
import { ref } from "vue";
import { invoke } from "@tauri-apps/api/core";

export type ThemeId = "A" | "B" | "C" | "D";
export const THEMES: { id: ThemeId; name: string }[] = [
  { id: "A", name: "浅色" },
  { id: "B", name: "深色" },
  { id: "C", name: "卡通" },
  { id: "D", name: "山脊" },
];
const KEY = "diskwhy.theme3";
/** 「已经介绍过山脊主题」：有这个标记就不再自动换成 D（index.html 里同名） */
export const INTRO_KEY = "diskwhy.ridgeIntro";

export function isThemeId(v: unknown): v is ThemeId {
  return v === "A" || v === "B" || v === "C" || v === "D";
}

/** 深色主题（B、D）：窗口标题栏 / 系统控件用深色 */
export function isDarkTheme(t: ThemeId): boolean {
  return t === "B" || t === "D";
}

/** 第一次启动的默认主题：系统深色 → B，否则 A */
export function defaultTheme(prefersDark: boolean): ThemeId {
  return prefersDark ? "B" : "A";
}

/**
 * 启动时要不要把主题一次性换成 D：introduced = 读 INTRO_KEY 的结果（true 已介绍过 / false 没有 / null 读不了存储）。
 * 读不了存储时不换：否则每次启动都会被改回 D。
 */
export function shouldIntroduceRidge(introduced: boolean | null): boolean {
  return introduced === false;
}

function systemDark(): boolean {
  try {
    return window.matchMedia("(prefers-color-scheme: dark)").matches;
  } catch {
    return false;
  }
}

function readMirror(): ThemeId | null {
  try {
    const v = localStorage.getItem(KEY);
    return isThemeId(v) ? v : null;
  } catch {
    return null;
  }
}

function writeMirror(t: ThemeId) {
  try {
    localStorage.setItem(KEY, t);
  } catch {
    /* 存储不可用：只是少了防闪烁 */
  }
}

function readIntroduced(): boolean | null {
  try {
    return localStorage.getItem(INTRO_KEY) === "1";
  } catch {
    return null;
  }
}

function markIntroduced() {
  try {
    localStorage.setItem(INTRO_KEY, "1");
  } catch {
    /* 存储不可用：shouldIntroduceRidge 也不会换 */
  }
}

export const theme = ref<ThemeId>(readMirror() ?? defaultTheme(systemDark()));

async function applyWindowTheme(t: ThemeId) {
  try {
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    await getCurrentWindow().setTheme(isDarkTheme(t) ? "dark" : "light");
  } catch {
    /* 不在 Tauri 里（vitest / 浏览器预览）或没有权限：只换页面颜色 */
  }
}

export function applyTheme(t: ThemeId = theme.value) {
  document.documentElement.setAttribute("data-theme", t);
  void applyWindowTheme(t);
}

/** 启动时：读后端存档；没有就按系统深浅色定一个并存下来。升级后第一次启动一次性换成 D */
export async function loadTheme() {
  let saved: ThemeId | null = null;
  let backend = true;
  try {
    const p = await invoke<{ theme: string | null }>("get_ui_prefs");
    saved = isThemeId(p.theme) ? p.theme : null;
  } catch {
    backend = false;
  }
  let t = saved ?? readMirror() ?? defaultTheme(systemDark());
  let persist = backend && !saved;
  if (shouldIntroduceRidge(readIntroduced())) {
    markIntroduced();
    if (t !== "D") persist = backend;
    t = "D";
  }
  theme.value = t;
  writeMirror(t);
  applyTheme(t);
  if (persist) {
    try {
      await invoke("set_ui_prefs", { prefs: { theme: t } });
    } catch {
      /* 写不进去也不影响使用 */
    }
  }
}

export async function setTheme(t: ThemeId) {
  theme.value = t;
  writeMirror(t);
  applyTheme(t);
  try {
    await invoke("set_ui_prefs", { prefs: { theme: t } });
  } catch {
    /* 不在 Tauri 里：只存 localStorage */
  }
}
