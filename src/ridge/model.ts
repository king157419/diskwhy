// 山脊主题（D）首页的「山」：真实扫描数据 → 山的列表 → 平面上的摆放 → 高度场（纯函数，便于单元测试，见 model.test.ts）。
// 视觉照用户认可的样稿 桂林山水-效果图/ridge2.html（ridge 模式）：
// - 可清的山 = 清理候选（safe 取最大的 10 组，review 取最大的 8 组）；别动的山 = summary.tiers.top_keep（前 8 条规则）；
//   湖 = 剩余空间。三者的字节互不重复：后端每个字节只记到最具体的那条规则上（keep 规则里的子目录命中 safe 规则时算 safe），
//   候选又只来自 safe / review 规则，所以 top_keep 不会和候选重复计同一批字节。
// - 大小以最大那座山为基准归一化：r = 29·√(b/max)、h = 46·√(b/max)（样稿里最大 24 GB 的山正好是这个数），r 下限 4.5。
// - 摆放：样稿的确定性螺旋（固定种子），大山在中间；safe 的山在前排（z > 14）、靠湖那一侧（x > -25）。
//   位置只取决于山的列表和湖的大小，跟勾选无关（样稿里有一处用勾选决定位置，这里去掉了），点勾选时山不会跳。
import type { CandidateGroup, RuleBytes, Tier } from "../api";

export type RidgeTier = Tier;

/** 一座山的输入（HomePage 从候选 / top_keep 里挑出来） */
export interface MountainInput {
  key: string;
  name: string;
  tier: RidgeTier;
  bytes: number;
  /** 点一下能不能勾（safe / review 且有能删的部分） */
  clickable: boolean;
}

/** 摆好的一座山（平面坐标 x/z，半径 r，高 h） */
export interface Peak extends MountainInput {
  x: number;
  z: number;
  r: number;
  h: number;
  lean: [number, number];
  twin: boolean;
}

export interface Lake {
  x: number;
  z: number;
  r: number;
  bytes: number;
}

export interface RidgeLayout {
  peaks: Peak[];
  /** 扫描中（还没有山）时没有湖 */
  lake: Lake | null;
  /** 地形中心（远处淡出的圆心；网格也以它为中心） */
  center: { x: number; z: number };
  /** 淡出：从 fade[0] 开始变淡，到 fade[1] 完全融进背景 */
  fade: [number, number];
  /** 最高的山（射线拾取用） */
  maxH: number;
}

export const R_MAX = 29;
export const H_MAX = 46;
export const R_MIN = 4.5;
/** 高度下限：太矮的山在线条里看不出来（onPeak 从 1.2 开始才亮） */
export const H_MIN = 5;
export const LAKE_MIN = 14;
export const LAKE_MAX = 34;
/** 所有山 + 湖的「面积」（Σr²）上限：样稿 23 座山 + 湖约 5400。山都差不多大时整体按比例缩小，免得螺旋摆到画面外 */
export const AREA_BUDGET = 5600;
export const SAFE_MAX = 10;
export const REVIEW_MAX = 8;
export const KEEP_MAX = 8;
/** 名字的显示宽度上限（中文 1 字 = 1，西文 ≈ 0.55）：超过时看 owner 是不是更短；文字一律不截断 */
const NAME_W = 16;

/** 粗算显示宽度：中文 / 全角算 1，其余算 0.55 */
export function textWidth(s: string): number {
  let w = 0;
  for (const ch of s) w += /[⺀-￿]/.test(ch) ? 1 : 0.55;
  return w;
}

/** 去掉括号里的补充说明：「WSL（适用于 Linux 的 Windows 子系统）」→「WSL」 */
export function stripParen(s: string): string {
  return s.replace(/\s*[（(][^）)]*[）)]\s*/g, " ").replace(/\s+/g, " ").trim();
}

/**
 * 候选组的山名：用 name；name 太长而 owner（去掉括号）更短时用 owner。
 * 但 name = owner + 一个短词（「…安装包」「…缓存」）时还是用 name：那个短词才是关键信息。
 */
export function peakName(g: Pick<CandidateGroup, "name" | "owner">): string {
  const name = g.name.trim();
  const owner = stripParen(g.owner ?? "");
  if (textWidth(name) > NAME_W && owner && textWidth(owner) < textWidth(name)) {
    const rest = name.startsWith(owner) ? name.slice(owner.length).trim() : null;
    if (rest !== null && textWidth(rest) <= 4) return name;
    return owner;
  }
  return name || owner;
}

/**
 * 「别动」那座山的名字（RuleBytes 只有 owner + what 两段说明）：
 * what 的开头（到第一个「：」「（」「，」）够短就用它（「驱动仓库」「商店应用」），否则用去掉括号的 owner（「Windows」「Docker Desktop」）；
 * keep_latest 规则里「正在用的版本」写成「owner 在用版本」。
 */
export function keepName(rb: Pick<RuleBytes, "owner" | "what">): string {
  const owner = stripParen(rb.owner ?? "");
  const what = (rb.what ?? "").trim();
  if (what.startsWith("正在用的版本")) return owner ? `${owner} 在用版本` : "在用版本";
  const head = what.split(/[：:（(，,。]/)[0].trim();
  if (head && textWidth(head) <= 10) return head;
  return owner || head || what;
}

/**
 * 从真实数据挑山：safe 取字节最大的 10 组、review 取 8 组、keep 取 top_keep 前 8 条；按字节从大到小。
 * 只有 safe / review 档的候选算可清的山（「看看都是什么」里自己加进来的 keep 组不画）。
 */
export function pickMountains(
  candidates: CandidateGroup[],
  topKeep: RuleBytes[],
  clickable: (g: CandidateGroup) => boolean = (g) => g.deletable_bytes > 0,
): MountainInput[] {
  const top = (tier: Tier, n: number) =>
    candidates
      .filter((g) => g.tier === tier && g.bytes > 0)
      .sort((a, b) => b.bytes - a.bytes || a.key.localeCompare(b.key))
      .slice(0, n)
      .map<MountainInput>((g) => ({ key: g.key, name: peakName(g), tier, bytes: g.bytes, clickable: clickable(g) }));
  const keep = topKeep
    .filter((k) => k.bytes > 0)
    .slice(0, KEEP_MAX)
    .map<MountainInput>((k, i) => ({
      key: `keep:${k.id}:${k.what.startsWith("正在用的版本") ? "cur" : i}`,
      name: keepName(k),
      tier: "keep",
      bytes: k.bytes,
      clickable: false,
    }));
  return [...top("safe", SAFE_MAX), ...top("review", REVIEW_MAX), ...keep].sort((a, b) => b.bytes - a.bytes || a.key.localeCompare(b.key));
}

/** 山的大小：以最大那座山为基准；k = 面积预算的缩放 */
export function peakSize(bytes: number, maxBytes: number, k = 1): { r: number; h: number } {
  const f = maxBytes > 0 ? Math.sqrt(Math.max(0, bytes) / maxBytes) : 0;
  return { r: Math.max(R_MIN, R_MAX * f * k), h: Math.max(H_MIN, H_MAX * f * (0.5 + 0.5 * k)) };
}

/** 湖的半径：和山同一比例，夹在 14–34 之间 */
export function lakeRadius(freeBytes: number, maxBytes: number): number {
  const r = maxBytes > 0 ? R_MAX * Math.sqrt(Math.max(0, freeBytes) / maxBytes) : LAKE_MAX;
  return Math.min(LAKE_MAX, Math.max(LAKE_MIN, r));
}

/** 用来判断「数据变了没有」：只看山的列表和剩余空间（勾选不算） */
export function layoutSig(mountains: MountainInput[], freeBytes: number): string {
  if (!mountains.length) return "";
  return mountains.map((m) => `${m.key}|${m.tier}|${m.bytes}`).join(";") + `#${freeBytes}`;
}

const DEFAULT_CENTER = { x: 10, z: 6 };

/** 摆山（确定性：同样的山列表 + 剩余空间永远摆成一样） */
export function layoutRidge(mountains: MountainInput[], freeBytes: number): RidgeLayout {
  if (!mountains.length) return { peaks: [], lake: null, center: { ...DEFAULT_CENTER }, fade: [95, 150], maxH: 0 };
  let seed = 11;
  const rnd = () => {
    seed = (seed * 16807) % 2147483647;
    return (seed - 1) / 2147483646;
  };
  const sorted = [...mountains].sort((a, b) => b.bytes - a.bytes || a.key.localeCompare(b.key));
  const maxBytes = sorted[0].bytes;
  const lr = lakeRadius(freeBytes, maxBytes);
  // 面积预算：Σr² 超了就把山的半径整体缩小（湖不缩）
  const area = sorted.reduce((a, m) => a + peakSize(m.bytes, maxBytes).r ** 2, 0) + lr * lr;
  const k = area > AREA_BUDGET ? Math.sqrt(Math.max(0.15, (AREA_BUDGET - lr * lr) / Math.max(1, area - lr * lr))) : 1;
  // 剩余空间 = 一片湖，放在右前方；湖越大越往外（r≈26 时正好是样稿的 (58, 42)）
  const lake: Lake = { x: 30 + lr, z: 14 + lr, r: lr, bytes: freeBytes };
  const placed: { x: number; z: number; r: number }[] = [{ x: lake.x, z: lake.z, r: lake.r }];
  const peaks: Peak[] = [];
  for (const m of sorted) {
    const { r, h } = peakSize(m.bytes, maxBytes, k);
    const a0 = rnd() * 6.28;
    const free = (x: number, z: number) => placed.every((p) => Math.hypot(p.x - x, p.z - z) > (p.r + r) * 1.02);
    let pos: { x: number; z: number } | null = null;
    let last = { x: 0, z: 0 };
    // 先按档位限制找（safe：前排、靠湖），找不到再放开限制，还找不到就放在螺旋最外面
    for (const strict of [true, false]) {
      let a = a0;
      let d = 0;
      for (let i = 0; i < 4000; i++) {
        const x = Math.cos(a) * d - 8;
        const z = Math.sin(a) * d * 0.86 - 6;
        last = { x, z };
        if (free(x, z) && (!strict || m.tier !== "safe" || (z > 14 && x > -25))) {
          pos = { x, z };
          break;
        }
        a += 0.37;
        d += 0.22;
      }
      if (pos) break;
    }
    const p = pos ?? last;
    const peak: Peak = { ...m, x: p.x, z: p.z, r, h, lean: [rnd() - 0.5, rnd() - 0.5], twin: m.bytes / maxBytes > 7 / 24 };
    placed.push(peak);
    peaks.push(peak);
  }
  // 中心 = 山和湖的外接框中心；淡出半径要盖住最远的山脚
  let x0 = Infinity,
    x1 = -Infinity,
    z0 = Infinity,
    z1 = -Infinity;
  for (const p of placed) {
    x0 = Math.min(x0, p.x - p.r);
    x1 = Math.max(x1, p.x + p.r);
    z0 = Math.min(z0, p.z - p.r);
    z1 = Math.max(z1, p.z + p.r);
  }
  const center = { x: (x0 + x1) / 2, z: (z0 + z1) / 2 };
  const reach = Math.max(...placed.map((p) => Math.hypot(p.x - center.x, p.z - center.z) + p.r));
  const f0 = Math.max(95, reach + 8);
  return { peaks, lake, center, fade: [f0, f0 + 55], maxH: Math.max(...peaks.map((p) => p.h)) };
}

// ───── 高度场：喀斯特峰 = 陡壁 + 圆顶，外加一点起伏（照样稿 SOFT 档） ─────
function hash(x: number, z: number): number {
  const s = Math.sin(x * 127.1 + z * 311.7) * 43758.5453;
  return s - Math.floor(s);
}
function vnoise(x: number, z: number): number {
  const xi = Math.floor(x),
    zi = Math.floor(z),
    xf = x - xi,
    zf = z - zi;
  const u = xf * xf * (3 - 2 * xf),
    v = zf * zf * (3 - 2 * zf);
  const a = hash(xi, zi),
    b = hash(xi + 1, zi),
    c = hash(xi, zi + 1),
    d = hash(xi + 1, zi + 1);
  return a + (b - a) * u + (c - a) * v + (a - b - c + d) * u * v;
}
function fbm(x: number, z: number): number {
  return vnoise(x, z) * 0.6 + vnoise(x * 2.1, z * 2.1) * 0.28 + vnoise(x * 4.3, z * 4.3) * 0.12;
}

/** 一座山在 (x, z) 的高度 */
export function peakH(it: Peak, x: number, z: number): number {
  const dx = x - it.x - it.lean[0] * it.r * 0.25,
    dz = z - it.z - it.lean[1] * it.r * 0.25;
  let r = Math.hypot(dx, dz) / it.r;
  // 边缘扰动，山脚不是正圆
  const ang = Math.atan2(dz, dx);
  r *= 1 + 0.1 * Math.sin(ang * 3 + it.r) + 0.06 * Math.sin(ang * 5 + it.h);
  let h = it.h / (1 + Math.pow(r * 1.05, 4.6));
  if (it.twin) {
    const ex = x - (it.x + it.r * 0.38),
      ez = z - (it.z - it.r * 0.22);
    const r2 = Math.hypot(ex, ez) / (it.r * 0.62);
    h = Math.max(h, (it.h * 0.82) / (1 + Math.pow(r2 * 1.05, 4.6)));
  }
  return h;
}

/** 超过 4 个半径的山对这一点的贡献 < 0.1%：直接跳过（建网格时快很多，画面看不出差别） */
const CULL = 4;

/** (x, z) 处的地形高度 H、最高的那座山（下标，没有为 -1）和它在这里的高度 best */
export function heightAt(L: RidgeLayout, x: number, z: number): { H: number; who: number; best: number } {
  let best = 0,
    who = -1,
    sum = 0;
  for (let i = 0; i < L.peaks.length; i++) {
    const it = L.peaks[i];
    const reach = it.r * (it.twin ? CULL + 1 : CULL);
    if (Math.abs(x - it.x) > reach || Math.abs(z - it.z) > reach) continue;
    const h = peakH(it, x, z);
    sum += h * 0.18;
    if (h > best) {
      best = h;
      who = i;
    }
  }
  let H = Math.max(best, sum * 0.22) + fbm(x * 0.05, z * 0.05) * 0.5;
  // 湖：往下凹
  if (L.lake) {
    const lr = Math.hypot(x - L.lake.x, z - L.lake.z) / L.lake.r;
    if (lr < 1.25) {
      const dip = (1 - Math.min(1, lr)) ** 1.6 * 7;
      H = Math.min(H, H * Math.min(1, lr)) - dip;
    }
  }
  return { H, who, best };
}

/** 湖面权重（0–1）：湖心 1，岸边淡到 0 */
export function waterAt(L: RidgeLayout, x: number, z: number): number {
  if (!L.lake) return 0;
  const lr = Math.hypot(x - L.lake.x, z - L.lake.z) / L.lake.r;
  return lr < 1 ? Math.min(1, (1 - lr) * 3) : 0;
}

/** 已选可清的比例：selBytes / bytes（夹在 0–1） */
export function clearFrac(sel: number, bytes: number): number {
  return bytes > 0 ? Math.min(1, Math.max(0, sel / bytes)) : 0;
}

/** 山顶要削掉的那一截亮绿：这座山在这里的高度 best 高于 h·(1 − frac) 就是亮绿（样稿的规则） */
export function isClear(peak: Pick<Peak, "h">, best: number, frac: number): boolean {
  return frac > 0 && best > 1.2 && best > peak.h * (1 - frac);
}

/**
 * 射线拾取：从 origin 沿 dir 走，找第一次碰到地形（高度按 scale 压过，= 着色器里的 (1 − 压平)·升起）的点。
 * 用高度场直接算，不用对十万个三角形做射线求交（每次鼠标移动都要算）。碰不到返回 null。
 */
export function marchRay(
  L: RidgeLayout,
  origin: { x: number; y: number; z: number },
  dir: { x: number; y: number; z: number },
  scale: number,
): { x: number; z: number } | null {
  if (dir.y >= -1e-6) return null;
  const top = Math.max(1, L.maxH * scale + 2);
  const bottom = -8 * Math.max(scale, 0.02) - 1;
  const tA = Math.max(0, (origin.y - top) / -dir.y);
  const tB = (origin.y - bottom) / -dir.y;
  if (tB <= tA) return null;
  const above = (t: number) => {
    const x = origin.x + dir.x * t,
      z = origin.z + dir.z * t;
    return origin.y + dir.y * t - heightAt(L, x, z).H * scale;
  };
  const N = 200;
  let prev = tA;
  for (let i = 1; i <= N; i++) {
    const t = tA + ((tB - tA) * i) / N;
    if (above(t) <= 0) {
      let lo = prev,
        hi = t;
      for (let k = 0; k < 10; k++) {
        const mid = (lo + hi) / 2;
        if (above(mid) <= 0) hi = mid;
        else lo = mid;
      }
      return { x: origin.x + dir.x * hi, z: origin.z + dir.z * hi };
    }
    prev = t;
  }
  return null;
}

// ───── 标签摆放（屏幕坐标，像素） ─────
export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}
/** 一个标签：锚点 (ax, ay) 是标签底边中点（竖线的下端，指着山顶），w/h 是量出来的标签大小 */
export interface LabelBox {
  id: string;
  ax: number;
  ay: number;
  w: number;
  h: number;
}
export const rectOf = (b: LabelBox): Rect => ({ x: b.ax - b.w / 2, y: b.ay - b.h, w: b.w, h: b.h });
const hit = (a: Rect, b: Rect, pad: number) => a.x < b.x + b.w + pad && a.x + a.w + pad > b.x && a.y < b.y + b.h + pad && a.y + a.h + pad > b.y;

/**
 * 按优先级（传进来的顺序 = 大到小）放标签：整块都在 bounds 里、不和已放的（含 taken）重叠才放，最多 max 个。
 * 放不下的就不显示（悬停时卡片里能看到），所以不会有文字被裁、压到别的标签上或顶到边。
 */
export function placeLabels(boxes: LabelBox[], bounds: Rect, max: number, taken: Rect[] = [], pad = 4): Set<string> {
  const used = [...taken];
  const shown = new Set<string>();
  for (const b of boxes) {
    if (shown.size >= max) break;
    const r = rectOf(b);
    if (r.x < bounds.x || r.y < bounds.y || r.x + r.w > bounds.x + bounds.w || r.y + r.h > bounds.y + bounds.h) continue;
    if (used.some((q) => hit(r, q, pad))) continue;
    used.push(r);
    shown.add(b.id);
  }
  return shown;
}

/** 宽窗口时左栏（叠在山脊线上）的宽度：样稿是 25%；HomePage 的 CSS 和标签避让共用这一个数 */
export function leftColWidth(vw: number): number {
  return Math.round(Math.min(440, Math.max(320, vw * 0.25)));
}

/** 拾取到的点是哪座山（太靠山脚的不算）：返回 peaks 下标，没有为 -1 */
export function peakAt(L: RidgeLayout, x: number, z: number): number {
  const r = heightAt(L, x, z);
  return r.who >= 0 && r.best > 1.5 ? r.who : -1;
}
