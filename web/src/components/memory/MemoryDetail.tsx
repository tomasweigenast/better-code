import { useEffect, useRef, useState, type ReactNode } from "react";
import { memory } from "../../api";
import { memoryEvent, sizeLabel, timeAgo, TYPE_LABEL, whoOf } from "../../memory/model";
import { Rich, inline } from "../../memory/Rich";
import type { BusEvent, Memory } from "../../types";
import { Button, IconButton, Trash2, Pin, PinOff, Pencil, X, errText, Check, EmptyState } from "../../ui";
import { Draft, MemoryFields, draftOf, validate } from "./MemoryForm";

interface Props {
  root: string;
  id: number;
  bus: BusEvent[];
  onClose: () => void;
  /** Called after a change that the list should show (save, pin, delete). */
  onChanged: () => void;
}

// MemoryDetail is the drawer view of one memory: the full text, who saved it
// and when, its earlier revisions, and edit, pin and delete. It reloads when
// the same memory changes somewhere else.
export function MemoryDetail({ root, id, bus, onClose, onChanged }: Props) {
  const rootEl = useRef<HTMLDivElement>(null);
  // The drawer takes focus when it opens, so the keyboard starts inside it.
  useEffect(() => { rootEl.current?.focus(); }, [id]);
  const [m, setM] = useState<Memory | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [mode, setMode] = useState<"view" | "edit">("view");
  const [draft, setDraft] = useState<Draft>(draftOf());
  const [busy, setBusy] = useState(false);
  const [armDelete, setArmDelete] = useState(false);
  const [gone, setGone] = useState(false);

  const load = () => {
    memory.get(root, id, true).then((r) => {
      setM(r);
      setError(null);
    }, (e) => {
      const msg = errText(e);
      if (/not found|no memory|no such/i.test(msg)) setGone(true);
      setError(msg);
    });
  };

  useEffect(() => {
    setM(null);
    setMode("view");
    setArmDelete(false);
    setGone(false);
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [root, id]);

  const last = bus[0];
  useEffect(() => {
    const e = last ? memoryEvent(last, root) : null;
    if (e && e.id === id && (e.kind === "updated" || e.kind === "pinned")) load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [last]);

  const run = async (f: () => Promise<unknown>, after?: () => void) => {
    setBusy(true);
    setError(null);
    try {
      await f();
      after?.();
      onChanged();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };

  const togglePin = () => m && run(() => memory.pin(root, m.id, !m.pinned), load);
  const save = () => {
    const p = validate(draft);
    if (p) return setError(p);
    return run(() => memory.update(root, id, { type: draft.type, title: draft.title.trim(), content: draft.content.trim(), topic_key: draft.topic.trim() }), () => {
      setMode("view");
      load();
    });
  };
  const del = () => run(() => memory.remove(root, id), onClose);

  if (gone) {
    return (
      <div className="mem-detail" ref={rootEl} tabIndex={-1} aria-label="Memory detail">
        <DetailHead title="Memory" onClose={onClose} />
        <EmptyState compact title="This memory is gone" description="It was deleted or belongs to another project." />
      </div>
    );
  }
  if (!m) {
    return (
      <div className="mem-detail" ref={rootEl} tabIndex={-1} aria-label="Memory detail">
        <DetailHead title="Memory" onClose={onClose} />
        {error ? <p className="mem-error" role="alert">{error}</p> : <p className="muted" role="status">Loading…</p>}
      </div>
    );
  }

  const who = whoOf(m) || "unknown";
  return (
    <div className="mem-detail" ref={rootEl} tabIndex={-1} aria-label="Memory detail">
      <DetailHead title={m.title} onClose={onClose} badge={<span className="mem-type">{TYPE_LABEL[m.type]}</span>} />

      <div className="mem-detail-bar">
        {mode === "view" ? (
          <>
            <Button size="sm" variant="ghost" icon={<Pencil size={13} aria-hidden />} disabled={busy} onClick={() => { setDraft(draftOf(m)); setMode("edit"); }}>Edit</Button>
            <Button size="sm" variant="ghost" icon={m.pinned ? <PinOff size={13} aria-hidden /> : <Pin size={13} aria-hidden />} disabled={busy} onClick={togglePin}>
              {m.pinned ? "Unpin" : "Pin"}
            </Button>
            {armDelete ? (
              <span className="mem-confirm" role="group" aria-label="Confirm delete">
                <span>Delete for good? Agents stop seeing it.</span>
                <Button size="sm" variant="danger" busy={busy} disabled={busy} icon={<Trash2 size={13} aria-hidden />} onClick={del}>Delete</Button>
                <Button size="sm" variant="ghost" onClick={() => setArmDelete(false)}>Keep</Button>
              </span>
            ) : (
              <Button size="sm" variant="danger-ghost" icon={<Trash2 size={13} aria-hidden />} disabled={busy} onClick={() => setArmDelete(true)}>Delete</Button>
            )}
          </>
        ) : (
          <>
            <Button size="sm" variant="primary" icon={<Check size={13} aria-hidden />} busy={busy} disabled={busy} onClick={save}>Save changes</Button>
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => { setMode("view"); setError(null); }}>Cancel</Button>
          </>
        )}
      </div>

      {error && <p className="mem-error" role="alert">{error}</p>}

      {mode === "edit" ? (
        <MemoryFields draft={draft} onChange={setDraft} disabled={busy} />
      ) : (
        <>
          <Rich text={m.content ?? ""} className="mem-detail-text" />
          <dl className="mem-facts">
            <dt>Saved by</dt><dd>{who}</dd>
            {m.plan && <><dt>Plan</dt><dd className="mono">{m.plan}</dd></>}
            {m.stage && <><dt>Stage</dt><dd className="mono">{m.stage}</dd></>}
            {m.source && <><dt>Via</dt><dd>{m.source}</dd></>}
            {m.topic_key && <><dt>Topic key</dt><dd className="mono">{m.topic_key}</dd></>}
            <dt>Created</dt><dd title={new Date(m.created_at).toLocaleString()}>{timeAgo(m.created_at)}</dd>
            <dt>Updated</dt><dd title={new Date(m.updated_at).toLocaleString()}>{timeAgo(m.updated_at)} · revision {m.revision}</dd>
            <dt>Size</dt><dd>{sizeLabel((m.content ?? "").length)}</dd>
          </dl>
          <details className="mem-history" open={false}>
            <summary>History <span className="mem-count">{m.history?.length ?? 0}</span></summary>
            {m.history && m.history.length > 0 ? (
              <ol>
                {m.history.map((h, i) => (
                  <li key={i}>
                    <p className="mem-history-title"><span className="mem-type">{TYPE_LABEL[h.type]}</span> {inline(h.title)}</p>
                    <p className="mem-prop-meta">{timeAgo(h.updated_at)}</p>
                    <Rich text={h.content} />
                  </li>
                ))}
              </ol>
            ) : (
              <p className="muted">No earlier versions.</p>
            )}
          </details>
        </>
      )}
    </div>
  );
}

function DetailHead({ title, badge, onClose }: { title: string; badge?: ReactNode; onClose: () => void }) {
  return (
    <header className="mem-detail-head">
      <div className="mem-detail-title">
        {badge}
        <h2>{typeof title === "string" ? inline(title) : title}</h2>
      </div>
      <IconButton label="Close memory" icon={<X size={16} aria-hidden />} onClick={onClose} />
    </header>
  );
}
