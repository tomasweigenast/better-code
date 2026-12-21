import { describe, expect, it } from "vitest";
import { fitSteps } from "../stepFit";
import type { Tone } from "../GraphCards";

const step = (label: string, tone: Tone, selected = false) => ({ label, tone, selected });

describe("fitSteps", () => {
  it("shows the usual steps in full", () => {
    const all = [step("review", "done"), step("tests ×2", "done"), { ...step("commit", "done"), plain: true }];
    expect(fitSteps(all, 202)).toEqual({ shown: all, hidden: [] });
  });
  it("never hides a failure, and keeps the order", () => {
    const r = fitSteps([step("implement", "done"), step("review", "done"), step("tests", "done"), step("lint-docs", "failed"), step("commit", "pending")], 202);
    expect(r.shown.map((x) => x.label)).toContain("lint-docs");
    expect(r.shown.map((x) => x.label)).toEqual(["implement", "lint-docs"]);
    expect(r.hidden).toHaveLength(3);
  });
  it("keeps the selected step visible", () => {
    const r = fitSteps([step("implement", "done"), step("review", "done"), step("documentation", "pending", true)], 150);
    expect(r.shown.map((x) => x.label)).toContain("documentation");
  });
  it("always shows at least one", () => {
    expect(fitSteps([step("a-very-long-custom-step-name", "done"), step("tests", "done")], 60).shown).toHaveLength(1);
  });
});
