import { describe, expect, it } from "vitest";
import { ruleText } from "../src/model.ts";
import type { Rule } from "../src/model.ts";

const base: Rule = {
  id: "r",
  symbol: "2330",
  metric: "price",
  direction: "below",
  threshold: 1000,
  channel: "strip",
  repeat: "daily",
  enabled: true,
  firedDay: null,
};

describe("rule wording", () => {
  it("says crossing for the threshold rules", () => {
    expect(ruleText(base)).toBe("2330 · 成交價降至 1,000 元");
  });
  it("puts indices in points and US stocks in dollars", () => {
    expect(ruleText({ ...base, symbol: "t00" })).toBe(
      "t00 · 成交價降至 1,000 點",
    );
    expect(ruleText({ ...base, symbol: "^SOX" })).toBe(
      "^SOX · 成交價降至 1,000 點",
    );
    expect(ruleText({ ...base, symbol: "AAPL" })).toBe(
      "AAPL · 成交價降至 1,000 美元",
    );
  });
  it("says rise or drop within N minutes for rapid-move rules", () => {
    expect(
      ruleText({ ...base, metric: "move", threshold: 2, windowMinutes: 5 }),
    ).toBe("2330 · 5 分鐘內急跌 2%");
    expect(
      ruleText({
        ...base,
        metric: "move",
        direction: "above",
        threshold: 1.5,
        windowMinutes: 10,
      }),
    ).toBe("2330 · 10 分鐘內急漲 1.5%");
    expect(ruleText({ ...base, metric: "move", threshold: 3 })).toContain(
      "5 分鐘內",
    );
  });
});
