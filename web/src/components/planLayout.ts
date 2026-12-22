// Layout for the plan graph, GitHub Actions style.
//
// Stages with the same dependencies AND the same dependents share one card
// (groupStages), so an edge between two cards means the same thing for every
// stage inside them. layoutGraph then places cards in columns by depth, orders
// the rows to cut crossings, and reserves a free lane in every column an edge
// has to cross, so long edges run between cards instead of over them.

export type Pt = { x: number; y: number };

export type StageIn = { id: string; deps: string[] };
export type Group = { id: string; members: string[]; deps: string[] };

export const groupId = (first: string) => `g:${first}`;

// groupStages folds stages into cards. Two stages share a card only when they
// have the same dependencies and the same dependents (plan order is kept).
// Group deps are group ids. Deps that name no stage are ignored.
export function groupStages(stages: StageIn[]): Group[] {
  const ids = new Set(stages.map((s) => s.id));
  const depsOf = new Map(stages.map((s) => [s.id, [...new Set(s.deps.filter((d) => ids.has(d) && d !== s.id))].sort()]));
  const dependents = new Map<string, string[]>(stages.map((s) => [s.id, []]));
  for (const s of stages) for (const d of depsOf.get(s.id)!) dependents.get(d)!.push(s.id);

  const byKey = new Map<string, Group>();
  const groupOf = new Map<string, string>();
  for (const s of stages) {
    const key = JSON.stringify([depsOf.get(s.id), dependents.get(s.id)!.sort()]);
    let g = byKey.get(key);
    if (!g) {
      g = { id: groupId(s.id), members: [], deps: [] };
      byKey.set(key, g);
    }
    g.members.push(s.id);
    groupOf.set(s.id, g.id);
  }
  const groups = [...byKey.values()];
  for (const g of groups) {
    const first = g.members[0];
    g.deps = [...new Set(depsOf.get(first)!.map((d) => groupOf.get(d)!))];
  }
  return groups;
}

export type LNode = { id: string; deps: string[]; h: number };
// routes holds, per long edge (routeKey), the points of the lanes it runs
// through: the edge crosses each column there, at that y.
export type Layout = { pos: Record<string, Pt>; routes: Record<string, Pt[]> };

export const routeKey = (from: string, to: string) => `${from}>${to}`;

const LANE_H = 20;
const LANE_GAP = 8;
const COL_GAP = 32; // base gap between columns
const EDGE_GAP = 3; // extra gap per edge crossing a column
const EDGE_MAX = 12;

type Item = { id: string; h: number; real: boolean; ord: number; i: number; y: number; up: Item[]; down: Item[] };

// layoutGraph places cards (x = column, y = top). Cards are w wide and keep
// rowGap between each other in a column; lanes are invisible.
export function layoutGraph(nodes: LNode[], w: number, rowGap: number): Layout {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const depsOf = (n: LNode) => n.deps.filter((d) => byId.has(d) && d !== n.id);

  // Column: one more than the deepest dependency (a cycle counts as 0).
  const depth: Record<string, number> = {};
  const visit = (id: string, seen: Set<string>): number => {
    if (depth[id] !== undefined) return depth[id];
    if (seen.has(id)) return 0;
    seen.add(id);
    const deps = depsOf(byId.get(id)!);
    depth[id] = deps.length ? Math.max(...deps.map((d) => visit(d, seen) + 1)) : 0;
    return depth[id];
  };
  nodes.forEach((n) => visit(n.id, new Set()));

  const cols: Item[][] = [];
  const items = new Map<string, Item>();
  const add = (id: string, h: number, real: boolean, c: number) => {
    const it: Item = { id, h, real, ord: items.size, i: 0, y: 0, up: [], down: [] };
    (cols[c] ??= []).push(it);
    items.set(id, it);
    return it;
  };
  const link = (a: Item, b: Item) => {
    if (a.down.includes(b)) return;
    a.down.push(b);
    b.up.push(a);
  };
  nodes.forEach((n) => add(n.id, n.h, true, depth[n.id]));
  // Long edges into the same card share one lane per column they cross.
  const lane = (to: string, c: number) => `>${to}#${c}`;
  const long: [string, string][] = [];
  for (const n of nodes) {
    for (const d of depsOf(n)) {
      const from = depth[d], to = depth[n.id];
      let prev = items.get(d)!;
      if (to - from > 1) long.push([d, n.id]);
      for (let c = from + 1; c < to; c++) {
        const it = items.get(lane(n.id, c)) ?? add(lane(n.id, c), LANE_H, false, c);
        link(prev, it);
        prev = it;
      }
      link(prev, items.get(n.id)!);
    }
  }
  for (let c = 0; c < cols.length; c++) cols[c] ??= [];
  const index = (col: Item[]) => col.forEach((it, i) => (it.i = i));
  cols.forEach(index);

  // Row order: sort each column by the mean row of its neighbours, sweeping
  // forth and back. Ties keep the plan's order so the layout is stable.
  const sortBy = (col: Item[], side: "up" | "down") => {
    const key = new Map(col.map((it) => {
      const ns = it[side];
      return [it, ns.length ? ns.reduce((s, n) => s + n.i, 0) / ns.length : it.i] as const;
    }));
    col.sort((a, b) => key.get(a)! - key.get(b)! || a.ord - b.ord);
    index(col);
  };
  for (let r = 0; r < 4; r++) {
    for (let c = 1; c < cols.length; c++) sortBy(cols[c], "up");
    for (let c = cols.length - 2; c >= 0; c--) sortBy(cols[c], "down");
  }

  // Rows: pull every item toward the mean of its neighbours, keeping the
  // order and the gaps (least squares, by pooling adjacent violators).
  const gap = (a: Item, b: Item) => (a.real || b.real ? rowGap : LANE_GAP);
  const center = (it: Item) => it.y + it.h / 2;
  const mean = (ns: Item[]) => (ns.length ? ns.reduce((s, n) => s + center(n), 0) / ns.length : null);
  const place = (col: Item[], want: (it: Item) => number | null) => {
    const off: number[] = [];
    let o = 0;
    col.forEach((it, i) => {
      off[i] = o;
      if (i + 1 < col.length) o += it.h + gap(it, col[i + 1]);
    });
    const blocks: { sum: number; n: number }[] = [];
    col.forEach((it, i) => {
      blocks.push({ sum: (want(it) ?? center(it)) - it.h / 2 - off[i], n: 1 });
      while (blocks.length > 1) {
        const a = blocks[blocks.length - 2], b = blocks[blocks.length - 1];
        if (a.sum / a.n <= b.sum / b.n) break;
        a.sum += b.sum;
        a.n += b.n;
        blocks.pop();
      }
    });
    let i = 0;
    for (const b of blocks) for (let k = 0; k < b.n; k++, i++) col[i].y = b.sum / b.n + off[i];
  };
  cols.forEach((col) => place(col, () => 0));
  for (let r = 0; r < 6; r++) {
    for (let c = 1; c < cols.length; c++) place(cols[c], (it) => mean(it.up));
    for (let c = cols.length - 2; c >= 0; c--) place(cols[c], (it) => mean(it.down));
  }
  for (let r = 0; r < 2; r++) cols.forEach((col) => place(col, (it) => mean([...it.up, ...it.down])));
  const top = items.size ? Math.min(...[...items.values()].map((it) => it.y)) : 0;

  // Columns: a gap carrying many edges gets wider.
  const colX: number[] = [];
  let x = 0;
  cols.forEach((col, c) => {
    colX[c] = x;
    const edges = col.reduce((s, it) => s + it.down.length, 0);
    x += w + COL_GAP + Math.min(edges, EDGE_MAX) * EDGE_GAP;
  });

  const pos: Record<string, Pt> = {};
  for (const n of nodes) pos[n.id] = { x: colX[depth[n.id]], y: Math.round(items.get(n.id)!.y - top) };
  const routes: Record<string, Pt[]> = {};
  for (const [d, to] of long) {
    const pts: Pt[] = [];
    for (let c = depth[d] + 1; c < depth[to]; c++) pts.push({ x: colX[c], y: Math.round(center(items.get(lane(to, c))!) - top) });
    routes[routeKey(d, to)] = pts;
  }
  return { pos, routes };
}
