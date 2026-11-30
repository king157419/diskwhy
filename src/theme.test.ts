import { describe, expect, it } from "vitest";
import { THEMES, isDarkTheme, isThemeId, shouldIntroduceRidge } from "./theme";

describe("主题 D（山脊）", () => {
  it("D 是合法主题，排在最后，算深色", () => {
    expect(isThemeId("D")).toBe(true);
    expect(isThemeId("E")).toBe(false);
    expect(THEMES.map((t) => t.id)).toEqual(["A", "B", "C", "D"]);
    expect(isDarkTheme("D")).toBe(true);
    expect(isDarkTheme("B")).toBe(true);
    expect(isDarkTheme("A")).toBe(false);
    expect(isDarkTheme("C")).toBe(false);
  });
  it("一次性换成 D：只在确实读到「还没介绍过」时换；读不了存储时不换", () => {
    expect(shouldIntroduceRidge(false)).toBe(true);
    expect(shouldIntroduceRidge(true)).toBe(false);
    expect(shouldIntroduceRidge(null)).toBe(false);
  });
});
