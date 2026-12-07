import type { BusEvent, Project } from "../types";
import { clock, describe, projectOf } from "../format";

export function Activity({ feed, project, projects, onSelect }: {
  feed: BusEvent[]; project: Project; projects: Project[]; onSelect: (id: string) => void;
}) {
  const items = feed
    .filter((e) => projectOf(e, projects) === project.root)
    .map((e) => ({ e, d: describe(e) }))
    .filter((x) => x.d)
    .slice(0, 80);
  if (items.length === 0) {
    return <p className="muted">Prompts, replies, approvals and plan changes appear here as they happen.</p>;
  }
  const known = new Set(project.agents.map((a) => a.id));
  return (
    <ol className="feed">
      {items.map(({ e, d }, i) => (
        <li key={`${e.time}-${i}`} className={`feed-item t-${d!.tone}`}>
          <time>{clock(e.time)}</time>
          <div className="feed-body">
            <div className="feed-title">
              {d!.title}
              {e.session_id && known.has(e.session_id) && (
                <button className="chip mono" onClick={() => onSelect(e.session_id)}>{e.session_id}</button>
              )}
            </div>
            {d!.body && <p className="feed-text">{d!.body}</p>}
          </div>
        </li>
      ))}
    </ol>
  );
}
