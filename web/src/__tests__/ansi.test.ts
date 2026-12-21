import { describe, expect, it } from "vitest";
import { stripAnsi } from "../ansi";

describe("stripAnsi", () => {
  it("removes ESC colour sequences", () => {
    expect(stripAnsi("\x1b[32m✓\x1b[0m checkpoint 120")).toBe("✓ checkpoint 120");
    expect(stripAnsi("\x1b[1;31mfail\x1b[0m")).toBe("fail");
  });

  it("removes a bare SGR code whose ESC byte was lost", () => {
    expect(stripAnsi("[32m✓[0m checkpoint 120")).toBe("✓ checkpoint 120");
  });

  it("removes OSC sequences", () => {
    expect(stripAnsi("\x1b]0;title\x07ok")).toBe("ok");
  });

  it("keeps ordinary bracketed text", () => {
    expect(stripAnsi("[INFO] started")).toBe("[INFO] started");
    expect(stripAnsi("a[0] = 1")).toBe("a[0] = 1");
    expect(stripAnsi("x[0m")).toBe("x[0m");
    expect(stripAnsi("arr[1;2]")).toBe("arr[1;2]");
  });
});
