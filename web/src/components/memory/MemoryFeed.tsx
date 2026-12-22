import { useEffect, useRef, useState } from "react";
import { eventText, timeAgo, whoOf, type FeedItem } from "../../memory/model";
import { cx } from "../../ui";
import { Radio } from "../../ui";

// useNow re-renders the relative times now and then (not every second).
function useNow(ms = 20_000) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), ms);
    return () => window.clearInterval(id);
  }, [ms]);
  return now;
}

const KIND_TONE: Record<string, string> = {
  saved: "save", updated: "save", pinned: "save", deleted: "del", proposed: "prop",
  approved: "save", rejected: "del", recalled: "read", extracting: "read", engram: "sys",
};

// MemoryFeed is the live log of one project's memory: who saved, recalled or
// proposed what, newest first. Items that arrive after the feed is shown get a
// short highlight, and the box keeps its height, so a new line never moves what
// you are reading. When you have scrolled down, a button says how many are new.
export function MemoryFeed({ items, live }: { items: FeedItem[]; live: boolean }) {
  const now = useNow();
  const initial = useRef<Set<string> | null>(null);
  if (initial.current === null && items.length > 0) initial.current = new Set(items.map((i) => i.key));
  const boxRef = useRef<HTMLDivElement>(null);
  const [seenTop, setSeenTop] = useState<string | null>(null);
  const [scrolled, setScrolled] = useState(false);

  const newCount = seenTop === null ? 0 : Math.max(0, items.findIndex((i) => i.key === seenTop));
  const onScroll = () => {
    const el = boxRef.current;
    if (!el) return;
    const top = el.scrollTop < 8;
    setScrolled(!top);
    if (top && items[0]) setSeenTop(items[0].key);
  };
  // Remember the newest item once the user is at the top, so the count is of what they missed.
  useEffect(() => {
    if (!scrolled && items[0]) setSeenTop(items[0].key);
  }, [items, scrolled]);
  const jumpTop = () => {
    boxRef.current?.scrollTo({ top: 0, behavior: "smooth" });
    setScrolled(false);
  };

  return (
    <section className="mem-feed" aria-label="Memory activity">
      <header className="mem-feed-head">
        <h3>Live</h3>
        <span className={cx("mem-live", live && "on")} title={live ? "Updates as they happen" : "Reconnecting"}>
          <Radio size={11} aria-hidden /> {live ? "live" : "offline"}
        </span>
      </header>
      {newCount > 0 && scrolled && (
        <button className="mem-feed-new" onClick={jumpTop}>{newCount} new ↑</button>
      )}
      {items.length === 0 ? (
        <p className="mem-feed-empty">Nothing yet. Saves, recalls and proposals appear here as they happen.</p>
      ) : (
        <div className="mem-feed-box" ref={boxRef} onScroll={onScroll} tabIndex={0} aria-label="Memory events, newest first">
          <ol className="mem-feed-list">
            {items.map((e) => {
              const who = whoOf(e);
              const fresh = initial.current !== null && !initial.current.has(e.key);
              return (
                <li key={e.key} className={cx("mem-feed-item", KIND_TONE[e.kind], fresh && "fresh")}>
                  <span className="mem-feed-dot" aria-hidden />
                  <div className="mem-feed-main">
                    <p>
                      {who && <strong>{who} </strong>}
                      <span title={e.query ? `Recall for: ${e.query}` : undefined}>{eventText(e)}</span>
                    </p>
                    <time dateTime={e.time} title={new Date(e.time).toLocaleString()}>{timeAgo(e.time, now)}</time>
                  </div>
                </li>
              );
            })}
          </ol>
        </div>
      )}
    </section>
  );
}
