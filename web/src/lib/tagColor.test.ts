import { describe, expect, it } from "vitest";
import { contrastRatio, parseHex, readableText, relativeLuminance, tagChipStyle } from "./tagColor";

describe("tagColor", () => {
  it("parses #rrggbb only", () => {
    expect(parseHex("#ff8000")).toEqual([255, 128, 0]);
    expect(parseHex("#FFF")).toBeNull();
    expect(parseHex("red")).toBeNull();
  });

  it("computes WCAG luminance and contrast", () => {
    expect(relativeLuminance([0, 0, 0])).toBe(0);
    expect(relativeLuminance([255, 255, 255])).toBeCloseTo(1);
    expect(contrastRatio(1, 0)).toBeCloseTo(21);
    expect(contrastRatio(0, 1)).toBeCloseTo(21);
  });

  it("picks the text colour with the higher contrast", () => {
    expect(readableText("#ffffff")).toBe("#000000");
    expect(readableText("#000000")).toBe("#ffffff");
    expect(readableText("#ffff00")).toBe("#000000"); // yellow is light
    expect(readableText("#0000ff")).toBe("#ffffff"); // blue is dark
    expect(readableText("#22d3ee")).toBe("#000000");
    expect(readableText("#7f1d1d")).toBe("#ffffff");
    // Mid grey: luminance ≈ 0.216 — black contrasts 5.3:1, white 3.9:1.
    expect(readableText("#808080")).toBe("#000000");
  });

  it("never picks a pair below the better of the two contrasts", () => {
    for (let v = 0; v <= 255; v += 15) {
      const hex = `#${v.toString(16).padStart(2, "0").repeat(3)}`;
      const l = relativeLuminance([v, v, v]);
      const best = Math.max(contrastRatio(l, 0), contrastRatio(l, 1));
      const chosen = readableText(hex) === "#000000" ? contrastRatio(l, 0) : contrastRatio(l, 1);
      expect(chosen).toBe(best);
      expect(chosen).toBeGreaterThanOrEqual(4.5);
    }
  });

  it("styles a chip, null for the default colour", () => {
    expect(tagChipStyle("#000000")).toEqual({ backgroundColor: "#000000", color: "#ffffff" });
    expect(tagChipStyle(null)).toBeNull();
    expect(tagChipStyle("nope")).toBeNull();
  });
});
