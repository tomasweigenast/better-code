import { countByType, excerpt, METHOD_LABEL, timeAgo, TYPE_LABEL, TYPES, whoOf } from "../../memory/model";
import type { ProjectMemory } from "../../memory/useMemory";
import type { Memory } from "../../types";
import { Button, EmptyState, Input, Select, cx, Search, Pin } from "../../ui";
import { inline } from "../../memory/Rich";

// MemoryRows is the search box, the type filter and the memories. Searching
// can take seconds (the model step), so the box shows progress and how the
// answer was found once it arrives. Clearing the box cancels a search in flight.
export function MemoryRows({ pm, selectedId, onOpen, error }: {
  pm: ProjectMemory;
  selectedId: number | null;
  onOpen: (m: Memory) => void;
  error: string | null;
}) {
  const { list, memories, searching, elapsed, query } = pm;
  const counts = countByType(list?.hits ?? []);
  const typeOptions = [
    { value: "all", label: `All types (${list?.hits?.length ?? 0})` },
    ...TYPES.map((t) => ({ value: t, label: `${TYPE_LABEL[t]} (${counts[t]})` })),
  ];
  const hasQuery = query.trim() !== "";
  const meta = (() => {
    if (searching && hasQuery) {
      return (
        <span className="mem-progress" role="status">
          Searching… {elapsed}s{elapsed >= 3 ? " · the memory model is reading the list (usually 5–10 s, up to about 30 s)" : ""}
        </span>
      );
    }
    if (!list) return null;
    const n = memories.length;
    return (
      <span className="mem-method" role="status">
        {METHOD_LABEL[list.method] ?? list.method} · {n === 0 && list.method === "llm" ? "nothing relevant" : `${n} ${n === 1 ? "result" : "results"}`}
        {list.note && <span className="mem-note"> · {list.note}</span>}
      </span>
    );
  })();

  return (
    <div className="mem-list-wrap">
      <div className="mem-toolbar">
        <label className="mem-search">
          <Search size={15} aria-hidden />
          <Input
            type="search"
            value={query}
            onChange={(e) => pm.setQuery(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Escape" && hasQuery) pm.setQuery(""); }}
            placeholder="Search memories, in any language"
            aria-label="Search memories"
          />
        </label>
        <Select value={pm.type} onChange={(v) => pm.setType(v as typeof pm.type)} options={typeOptions} aria-label="Filter by type" />
        {searching && hasQuery && (
          <Button size="sm" variant="ghost" onClick={() => pm.setQuery("")}>Cancel search</Button>
        )}
      </div>
      <div className="mem-meta">{meta}</div>

      {error ? (
        <EmptyState tone="error" compact title="Could not load memories" description={error}
          actions={<Button size="sm" onClick={pm.reloadList}>Try again</Button>} />
      ) : !list && searching ? (
        <ul className="mem-rows mem-skeleton" aria-label="Loading memories">
          {[0, 1, 2].map((i) => <li key={i} className="mem-row-skel" />)}
        </ul>
      ) : memories.length === 0 ? (
        list?.method === "llm" ? (
          <EmptyState compact title="Nothing relevant" description={`The memory model read the memories and found none that fit “${query.trim()}”. This is an answer, not an error.`} />
        ) : hasQuery ? (
          <EmptyState compact title="Nothing matched" description={`No memory matches “${query.trim()}”. Try other words, or the English term.`} />
        ) : (
          <EmptyState compact icon={<Pin size={18} aria-hidden />} title="No memories yet"
            description="Agents save decisions, conventions, gotchas and facts here when they finish. You can also add one." />
        )
      ) : (
        <ul className={cx("mem-rows", searching && "stale")} aria-busy={searching || undefined}>
          {memories.map((m) => (
            <li key={m.id}>
              <button className={cx("mem-row", selectedId === m.id && "on")} onClick={() => onOpen(m)} aria-pressed={selectedId === m.id}>
                <span className="mem-type">{TYPE_LABEL[m.type]}</span>
                <span className="mem-row-main">
                  <span className="mem-row-title">
                    {m.pinned && <Pin size={12} aria-label="Pinned" />}
                    {inline(m.title)}
                  </span>
                  <span className="mem-row-excerpt">{excerpt(m.content ?? "", 160) || "…"}</span>
                  <span className="mem-row-meta">
                    {whoOf(m) || m.source || "saved"} · {timeAgo(m.updated_at)}
                    {m.score !== undefined && m.score > 0 && list?.method !== "list" && <> · match {Math.round(m.score * 100)}%</>}
                  </span>
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
