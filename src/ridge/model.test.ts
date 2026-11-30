import { describe, expect, it } from "vitest";
import type { CandidateGroup, RuleBytes } from "../api";
import {
  AREA_BUDGET,
  H_MAX,
  LAKE_MAX,
  LAKE_MIN,
  R_MAX,
  R_MIN,
  clearFrac,
  heightAt,
  isClear,
  keepName,
  lakeRadius,
  layoutRidge,
  layoutSig,
  leftColWidth,
  marchRay,
  placeLabels,
  peakAt,
  peakName,
  peakSize,
  pickMountains,
  type MountainInput,
} from "./model";

const GB = 1024 ** 3;

function cand(key: string, tier: "safe" | "review" | "keep", gb: number, over: Partial<CandidateGroup> = {}): CandidateGroup {
  return {
    key,
    rule_id: key,
    group: "cache",
    heuristic: null,
    name: key,
    owner: "",
    category: "cache",
    tier,
    lose_kind: null,
    how: [],
    what: "",
    lose: "",
    how_detail: "",
    bytes: gb * GB,
    deletable_bytes: gb * GB,
    paths: [],
    ...over,
  } as CandidateGroup;
}
const rb = (id: string, gb: number, owner = id, what = id): RuleBytes => ({ id, owner, what, tier: "keep", bytes: gb * GB });

/** 样稿里的那份 C 盘（2026-11-17 粗测） */
function sample(): MountainInput[] {
  const m = (key: string, tier: "safe" | "review" | "keep", gb: number): MountainInput => ({ key, name: key, tier, bytes: gb * GB, clickable: tier !== "keep" });
  return [
    m("win", "keep", 24),
    m("pf", "keep", 22.3),
    m("pd", "keep", 9.8),
    m("docker", "review", 10.9),
    m("claude-vm", "review", 9.3),
    m("pagefile", "keep", 8),
    m("claude-code", "review", 7.1),
    m("wsl", "keep", 6.2),
    m("codex", "review", 4.7),
    m("npm", "review", 3.7),
    m("wps", "safe", 3.2),
    m("vscode", "safe", 2.8),
    m("wechat", "review", 2.6),
    m("update", "safe", 2.3),
    m("hf", "review", 2.0),
    m("codex-rt", "safe", 1.5),
    m("tmp", "safe", 1.1),
    m("browser", "safe", 0.9),
    m("pip", "safe", 0.6),
    m("shader", "safe", 0.4),
  ];
}

describe("挑山 pickMountains", () => {
  it("safe 取最大 10 组、review 取 8 组、keep 取 top_keep 前 8 条，按字节从大到小", () => {
    const cs = [
      ...Array.from({ length: 14 }, (_, i) => cand(`s${i}`, "safe", 1 + i)),
      ...Array.from({ length: 11 }, (_, i) => cand(`r${i}`, "review", 0.5 + i)),
      cand("x:mine", "keep", 50),
    ];
    const keep = Array.from({ length: 10 }, (_, i) => rb(`k${i}`, 20 - i));
    const ms = pickMountains(cs, keep);
    expect(ms.filter((m) => m.tier === "safe").map((m) => m.key)).toEqual(["s13", "s12", "s11", "s10", "s9", "s8", "s7", "s6", "s5", "s4"]);
    expect(ms.filter((m) => m.tier === "review")).toHaveLength(8);
    expect(ms.filter((m) => m.tier === "keep")).toHaveLength(8);
    // 自己加进来的 keep 候选不画成山
    expect(ms.some((m) => m.key === "x:mine")).toBe(false);
    for (let i = 1; i < ms.length; i++) expect(ms[i - 1].bytes).toBeGreaterThanOrEqual(ms[i].bytes);
  });

  it("能不能点：keep 永远不能；候选按传进来的判断", () => {
    const ms = pickMountains([cand("a", "safe", 2), cand("b", "review", 3, { deletable_bytes: 0 })], [rb("k", 9)], (g) => g.key === "a");
    expect(ms.find((m) => m.key === "a")?.clickable).toBe(true);
    expect(ms.find((m) => m.key === "b")?.clickable).toBe(false);
    expect(ms.find((m) => m.tier === "keep")?.clickable).toBe(false);
  });

  it("字节为 0 的不画", () => {
    expect(pickMountains([cand("z", "safe", 0)], [rb("k", 0)])).toEqual([]);
  });
});

describe("山名（不截断，太长时换更短的说法）", () => {
  it("候选：name 太长且 owner 更短时用 owner（去掉括号）", () => {
    expect(peakName({ name: "npm 缓存", owner: "npm" })).toBe("npm 缓存");
    expect(peakName({ name: "Codex 桌面版 / ChatGPT 桌面版程序", owner: "Codex 桌面版（OpenAI）" })).toBe("Codex 桌面版");
    expect(peakName({ name: "Chromium / Electron 程序缓存", owner: "Chromium / Electron 程序" })).toBe("Chromium / Electron 程序缓存");
  });
  it("候选：name = owner + 短词时保留 name（短词是关键信息）", () => {
    expect(peakName({ name: "用 electron-builder 打包的软件安装包", owner: "用 electron-builder 打包的软件" })).toBe("用 electron-builder 打包的软件安装包");
  });
  it("别动：what 开头够短用开头，否则用去掉括号的 owner", () => {
    expect(keepName({ owner: "Windows", what: "驱动仓库：装过的所有驱动安装包" })).toBe("驱动仓库");
    expect(keepName({ owner: "Microsoft Store", what: "商店应用（Microsoft Store 应用）的程序本体" })).toBe("商店应用");
    expect(keepName({ owner: "Docker Desktop", what: "Docker Desktop 的数据盘：所有镜像、容器、数据卷都在这一个虚拟磁盘文件里" })).toBe("Docker Desktop");
    expect(keepName({ owner: "WSL（适用于 Linux 的 Windows 子系统）", what: "WSL 里某个 Linux 发行版的整块硬盘（ext4.vhdx）" })).toBe("WSL");
    expect(keepName({ owner: "Windows", what: "Windows 组件仓库：系统组件和更新的所有版本" })).toBe("Windows 组件仓库");
    expect(keepName({ owner: "Python", what: "正在用的版本" })).toBe("Python 在用版本");
  });
  it("名字里没有省略号", () => {
    const ms = pickMountains([cand("long", "safe", 3, { name: "用 electron-builder 打包的软件安装包", owner: "用 electron-builder 打包的软件" })], []);
    expect(ms[0].name).not.toMatch(/…|\.\.\./);
  });
});

describe("大小归一化", () => {
  it("最大的山 r = 29、h = 46；按 √ 比例缩小；半径下限 4.5", () => {
    expect(peakSize(24 * GB, 24 * GB)).toEqual({ r: R_MAX, h: H_MAX });
    const q = peakSize(6 * GB, 24 * GB);
    expect(q.r).toBeCloseTo(R_MAX / 2);
    expect(q.h).toBeCloseTo(H_MAX / 2);
    expect(peakSize(0.01 * GB, 24 * GB).r).toBe(R_MIN);
  });
  it("湖：同一比例，夹在 14–34", () => {
    expect(lakeRadius(27.7 * GB, 24 * GB)).toBeCloseTo(Math.min(LAKE_MAX, R_MAX * Math.sqrt(27.7 / 24)));
    expect(lakeRadius(0, 24 * GB)).toBe(LAKE_MIN);
    expect(lakeRadius(500 * GB, 24 * GB)).toBe(LAKE_MAX);
    expect(lakeRadius(10 * GB, 24 * GB)).toBeCloseTo(R_MAX * Math.sqrt(10 / 24));
  });
  it("盘大小不同、比例一样时，摆出来一样（只看相对大小）", () => {
    const a = layoutRidge(sample(), 27.7 * GB);
    const b = layoutRidge(
      sample().map((m) => ({ ...m, bytes: m.bytes * 4 })),
      27.7 * 4 * GB,
    );
    expect(b.peaks.map((p) => [p.key, p.x.toFixed(3), p.z.toFixed(3), p.r.toFixed(3)])).toEqual(a.peaks.map((p) => [p.key, p.x.toFixed(3), p.z.toFixed(3), p.r.toFixed(3)]));
  });
});

describe("摆山 layoutRidge", () => {
  const L = layoutRidge(sample(), 27.7 * GB);

  it("确定性：同样的输入摆成一样", () => {
    expect(layoutRidge(sample(), 27.7 * GB)).toEqual(L);
  });

  it("山和湖互不重叠", () => {
    const all = [...L.peaks, L.lake!];
    for (let i = 0; i < all.length; i++)
      for (let j = i + 1; j < all.length; j++) expect(Math.hypot(all[i].x - all[j].x, all[i].z - all[j].z)).toBeGreaterThan(all[i].r + all[j].r);
  });

  it("safe 的山在前排（z > 14）、靠湖那一侧（x > -25）", () => {
    for (const p of L.peaks.filter((p) => p.tier === "safe")) {
      expect(p.z).toBeGreaterThan(14);
      expect(p.x).toBeGreaterThan(-25);
    }
  });

  it("最大的山离中间最近", () => {
    const d = (p: { x: number; z: number }) => Math.hypot(p.x + 8, p.z + 6);
    const big = L.peaks[0];
    expect(L.peaks.slice(5).every((p) => d(p) >= d(big))).toBe(true);
  });

  it("位置只取决于山的列表，跟勾选无关（输入里没有勾选，可点与否也不影响位置）", () => {
    const flipped = layoutRidge(
      sample().map((m) => ({ ...m, clickable: !m.clickable })),
      27.7 * GB,
    );
    expect(flipped.peaks.map((p) => [p.x, p.z])).toEqual(L.peaks.map((p) => [p.x, p.z]));
  });

  it("湖在右前方，跟着湖的大小走；淡出范围盖住所有山", () => {
    expect(L.lake!.x).toBeGreaterThan(30);
    expect(L.lake!.z).toBeGreaterThan(14);
    const small = layoutRidge(sample(), 2 * GB);
    expect(small.lake!.r).toBe(LAKE_MIN);
    expect(small.lake!.x).toBeLessThan(L.lake!.x);
    for (const p of L.peaks) expect(Math.hypot(p.x - L.center.x, p.z - L.center.z) + p.r).toBeLessThan(L.fade[0]);
  });

  it("山都差不多大时整体缩小，不会摆到很远", () => {
    const same = Array.from({ length: 26 }, (_, i) => ({ key: `m${i}`, name: `m${i}`, tier: (i < 10 ? "safe" : i < 18 ? "review" : "keep") as "safe", bytes: 10 * GB, clickable: true }));
    const S = layoutRidge(same, 10 * GB);
    const area = S.peaks.reduce((a, p) => a + p.r * p.r, 0) + S.lake!.r ** 2;
    expect(area).toBeLessThan(AREA_BUDGET * 1.05);
    for (const p of S.peaks) expect(Math.hypot(p.x - S.center.x, p.z - S.center.z)).toBeLessThan(140);
  });

  it("只有一座山 / 没有山（扫描中）也不出错", () => {
    const one = layoutRidge([{ key: "a", name: "a", tier: "safe", bytes: GB, clickable: true }], 5 * GB);
    expect(one.peaks).toHaveLength(1);
    expect(one.peaks[0].r).toBe(R_MAX);
    const none = layoutRidge([], 5 * GB);
    expect(none.peaks).toEqual([]);
    expect(none.lake).toBeNull();
    expect(Math.abs(heightAt(none, 3, 4).H)).toBeLessThan(0.6);
  });
});

describe("标签摆放 placeLabels", () => {
  const B = { x: 0, y: 0, w: 800, h: 600 };
  const box = (id: string, ax: number, ay: number, w = 100, h = 40) => ({ id, ax, ay, w, h });
  it("大的先占位，压到别人的不显示", () => {
    const s = placeLabels([box("big", 300, 200), box("clash", 320, 210), box("far", 600, 400)], B, 10);
    expect([...s]).toEqual(["big", "far"]);
  });
  it("出了边界（会被裁、顶边）的不显示", () => {
    const s = placeLabels([box("left", 30, 200), box("top", 400, 20), box("ok", 400, 300)], B, 10);
    expect([...s]).toEqual(["ok"]);
  });
  it("最多 max 个；避开已占的区域（湖心的字）", () => {
    expect(placeLabels([box("a", 100, 100), box("b", 300, 100), box("c", 500, 100)], B, 2).size).toBe(2);
    expect(placeLabels([box("a", 100, 100)], B, 5, [{ x: 60, y: 70, w: 50, h: 20 }]).size).toBe(0);
  });
  it("左栏宽度：25%，夹在 320–440", () => {
    expect(leftColWidth(1600)).toBe(400);
    expect(leftColWidth(1000)).toBe(320);
    expect(leftColWidth(2400)).toBe(440);
  });
});

describe("数据签名 layoutSig", () => {
  it("勾选不在签名里；山或剩余空间变了签名就变", () => {
    const s = layoutSig(sample(), 27.7 * GB);
    expect(layoutSig(sample(), 27.7 * GB)).toBe(s);
    expect(layoutSig(sample(), 20 * GB)).not.toBe(s);
    expect(layoutSig(sample().slice(1), 27.7 * GB)).not.toBe(s);
    expect(layoutSig([], 27.7 * GB)).toBe("");
  });
});

describe("高度场 / 亮绿 / 拾取", () => {
  const L = layoutRidge(sample(), 27.7 * GB);

  it("山顶接近 h，湖心往下凹", () => {
    const p = L.peaks[0];
    const top = heightAt(L, p.x + p.lean[0] * p.r * 0.25, p.z + p.lean[1] * p.r * 0.25);
    expect(top.who).toBe(0);
    expect(top.H).toBeGreaterThan(p.h * 0.9);
    expect(heightAt(L, L.lake!.x, L.lake!.z).H).toBeLessThan(-5);
  });

  it("亮绿占高度的比例 = selBytes / bytes：全选整座山（山脚以上）都亮，选一半只亮上半截", () => {
    const p = { h: 40 };
    expect(clearFrac(5, 10)).toBe(0.5);
    expect(clearFrac(20, 10)).toBe(1);
    expect(clearFrac(1, 0)).toBe(0);
    expect(isClear(p, 30, 0.5)).toBe(true);
    expect(isClear(p, 10, 0.5)).toBe(false);
    expect(isClear(p, 10, 1)).toBe(true);
    expect(isClear(p, 1, 1)).toBe(false); // 平地不算
    expect(isClear(p, 39, 0)).toBe(false);
  });

  it("射线从正上方打下来，落在那座山上", () => {
    const p = L.peaks[2];
    const hit = marchRay(L, { x: p.x, y: 400, z: p.z }, { x: 0, y: -1, z: 0 }, 1)!;
    expect(hit.x).toBeCloseTo(p.x, 3);
    expect(peakAt(L, hit.x, hit.z)).toBe(2);
  });

  it("斜着看：先碰到前面的山；压平以后（scale≈0）落点就是射线和地面的交点", () => {
    const p = L.peaks[0];
    const o = { x: p.x, y: 200, z: p.z + 200 };
    const len = Math.hypot(0, -200, -200);
    const d = { x: 0, y: -200 / len, z: -200 / len };
    const hit = marchRay(L, o, d, 1)!;
    expect(hit.z).toBeGreaterThan(p.z); // 山坡挡在山心前面
    const flat = marchRay(L, o, d, 0.015)!;
    // 压到 1.5% 高的山顶不到 1 个单位，45° 的射线落点离山心不到 1.5
    expect(Math.abs(flat.z - p.z)).toBeLessThan(1.5);
    expect(marchRay(L, o, { x: 0, y: 1, z: 0 }, 1)).toBeNull();
  });
});
