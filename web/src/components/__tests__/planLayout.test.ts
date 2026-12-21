import { describe, expect, it } from "vitest";
import { groupStages, layoutGraph, routeKey, type LNode, type StageIn } from "../planLayout";
import { canvasHeight, fitScale, autoView, CANVAS_MIN_FIT } from "../Canvas";

const W = 272;
const GAP = 28;

// rects returns the box of every card, for overlap checks.
const rects = (nodes: LNode[], pos: Record<string, { x: number; y: number }>) =>
  nodes.map((n) => ({ id: n.id, x: pos[n.id].x, y: pos[n.id].y, w: W, h: n.h }));

function overlaps(a: { x: number; y: number; w: number; h: number }, b: { x: number; y: number; w: number; h: number }) {
  return a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
}

describe("groupStages", () => {
  it("puts stages with the same dependencies and dependents on one card", () => {
    // a and b both feed c; d and e both come from a; nothing else.
    const stages: StageIn[] = [
      { id: "a", deps: [] },
      { id: "b", deps: [] },
      { id: "c", deps: ["a", "b"] },
    ];
    const groups = groupStages(stages);
    const ab = groups.find((g) => g.members.includes("a"))!;
    expect(ab.members).toEqual(["a", "b"]);
    const c = groups.find((g) => g.members.includes("c"))!;
    expect(c.members).toEqual(["c"]);
    expect(c.deps).toEqual([ab.id]);
  });

  it("keeps stages apart when their dependents differ", () => {
    const stages: StageIn[] = [
      { id: "root", deps: [] },
      { id: "x", deps: ["root"] },
      { id: "y", deps: ["root"] },
      { id: "z", deps: ["x"] }, // only x feeds z, so x and y must not share a card
    ];
    const groups = groupStages(stages);
    const xy = groups.filter((g) => g.members.includes("x") || g.members.includes("y"));
    expect(xy).toHaveLength(2);
    expect(groups.find((g) => g.members.includes("x"))!.members).toEqual(["x"]);
  });

  it("ignores dependencies on unknown stages and self loops", () => {
    const groups = groupStages([{ id: "a", deps: ["ghost", "a"] }, { id: "b", deps: ["a"] }]);
    expect(groups.map((g) => g.members)).toEqual([["a"], ["b"]]);
    expect(groups[1].deps).toEqual([groups[0].id]);
  });

  it("handles an empty plan and a single stage", () => {
    expect(groupStages([])).toEqual([]);
    const one = groupStages([{ id: "only", deps: [] }]);
    expect(one).toEqual([{ id: "g:only", members: ["only"], deps: [] }]);
  });
});

describe("layoutGraph", () => {
  it("handles an empty graph and a single card", () => {
    expect(layoutGraph([], W, GAP)).toEqual({ pos: {}, routes: {} });
    const l = layoutGraph([{ id: "a", deps: [], h: 100 }], W, GAP);
    expect(l.pos.a).toEqual({ x: 0, y: 0 });
  });

  it("puts each dependency one column to the right", () => {
    const nodes: LNode[] = [
      { id: "a", deps: [], h: 100 },
      { id: "b", deps: ["a"], h: 100 },
      { id: "c", deps: ["b"], h: 100 },
    ];
    const { pos } = layoutGraph(nodes, W, GAP);
    expect(pos.a.x).toBeLessThan(pos.b.x);
    expect(pos.b.x).toBeLessThan(pos.c.x);
  });

  it("never overlaps cards, in a wide graph with merges and fan-outs", () => {
    const nodes: LNode[] = [
      { id: "root", deps: [], h: 120 },
      { id: "a", deps: ["root"], h: 80 },
      { id: "b", deps: ["root"], h: 140 },
      { id: "c", deps: ["root"], h: 60 },
      { id: "m", deps: ["a", "b", "c"], h: 90 }, // merge of three branches
      { id: "d", deps: ["m"], h: 100 },
      { id: "e", deps: ["m"], h: 100 },
      { id: "fin", deps: ["d", "e"], h: 70 },
    ];
    const { pos } = layoutGraph(nodes, W, GAP);
    const r = rects(nodes, pos);
    for (let i = 0; i < r.length; i++) {
      for (let j = i + 1; j < r.length; j++) {
        expect(overlaps(r[i], r[j]), `${r[i].id} vs ${r[j].id}`).toBe(false);
      }
    }
    // a card is placed right of all its dependencies
    for (const n of nodes) for (const d of n.deps) expect(pos[n.id].x).toBeGreaterThan(pos[d].x);
  });

  it("routes a long edge through a lane in every column it crosses", () => {
    // root -> mid -> end, and root -> end skips the middle column.
    const nodes: LNode[] = [
      { id: "root", deps: [], h: 100 },
      { id: "mid", deps: ["root"], h: 100 },
      { id: "end", deps: ["mid", "root"], h: 100 },
    ];
    const { pos, routes } = layoutGraph(nodes, W, GAP);
    const route = routes[routeKey("root", "end")];
    expect(route).toHaveLength(1);
    // the lane sits in the middle column, between the cards' columns
    expect(route[0].x).toBe(pos.mid.x);
    expect(route[0].y).toBeGreaterThanOrEqual(0);
    // and it does not overlap the card in that column
    const lane = { x: route[0].x, y: route[0].y - 10, w: W, h: 20 };
    expect(overlaps(lane, { x: pos.mid.x, y: pos.mid.y, w: W, h: 100 })).toBe(false);
  });

  it("widens a column that carries many edges", () => {
    const few = layoutGraph([{ id: "a", deps: [], h: 50 }, { id: "b", deps: ["a"], h: 50 }], W, GAP);
    const many: LNode[] = [{ id: "a", deps: [], h: 50 }];
    for (let i = 0; i < 10; i++) many.push({ id: `b${i}`, deps: ["a"], h: 50 });
    const wide = layoutGraph(many, W, GAP);
    expect(wide.pos.b0.x - wide.pos.a.x).toBeGreaterThan(few.pos.b.x - few.pos.a.x);
  });
});

describe("canvas fit", () => {
  it("never enlarges past 100% and never goes below the 60% floor", () => {
    expect(fitScale(2000, 1000, 300, 100)).toBe(1);
    expect(fitScale(200, 1000, 2000, 100)).toBe(CANVAS_MIN_FIT);
  });

  it("sizes the canvas to the content, capped by maxH", () => {
    expect(canvasHeight(1200, 400, 120, 540)).toBe(120 + 48);
    expect(canvasHeight(1200, 400, 2000, 540)).toBe(540);
  });

  it("centres the content when it fits, and starts at the top left when it does not", () => {
    const fit = autoView(1000, 600, 400, 200);
    expect(fit.k).toBe(1);
    expect(fit.x + 24).toBeCloseTo((1000 - 400) / 2);
    const tight = autoView(300, 200, 2000, 1000);
    expect(tight.k).toBe(CANVAS_MIN_FIT);
    expect(tight.x + 24 * tight.k).toBeCloseTo(12);
  });
});
