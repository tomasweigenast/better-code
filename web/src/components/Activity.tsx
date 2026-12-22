import type { BusEvent, Project } from "../types";
import { clock, describe, projectOf } from "../format";
import { cx } from "../ui";

// Activity is the project's event feed: prompts, replies, approvals, plan
// changes. Entries that name an agent link to it.
export function Activity({ feed, project, projects, onSelect }: {
  feed: BusEvent[]; project: Project; projects: Project[]; onSelect: (id: string) => void;
}) {
  const items = feed
    .filter((e) => projectOf(e, projects) === project.root)
    .map((e) => ({ e, d: describe(e) }))
    .filter((x) => x.d)
    .slice(0, 80);
  if (items.length === 0) {
    return <p className="muted block-empty">Prompts, replies, approvals and plan changes appear here as they happen.</p>;
  }
  const known = new Set(project.agents.map((a) => a.id));
  return (
    <ol className="feed">
      {items.map(({ e, d }, i) => (
        <li key={`${e.time}-${i}`} className={cx("feed-item", `t-${d!.tone}`)}>
          <time dateTime={e.time}>{clock(e.time)}</time>
          <div className="feed-body">
            <div className="feed-title">
              <span>{d!.title}</span>
              {e.session_id && known.has(e.session_id) && (
                <button className="feed-agent mono" onClick={() => onSelect(e.session_id)} title="Open this agent">{e.session_id}</button>
              )}
            </div>
            {d!.body && <p className="feed-text">{d!.body}</p>}
          </div>
        </li>
      ))}
    </ol>
  );
}
