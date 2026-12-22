import { useEffect, useState } from "react";
import { memory } from "../../api";
import { batchOutcome, excerpt, pruneSelection, timeAgo, toggleId, TYPE_LABEL, TYPES, whoOf } from "../../memory/model";
import { inline } from "../../memory/Rich";
import { Rich } from "../../memory/Rich";
import type { ApproveResult, MemoryType, Proposal } from "../../types";
import { Button, Checkbox, Field, Input, Select, Textarea, errText, Check, Pencil, X } from "../../ui";

interface Notice {
  tone: "ok" | "error";
  lines: string[];
}

interface EditDraft {
  id: string;
  type: MemoryType;
  title: string;
  content: string;
  topic: string;
  approve: boolean;
}

// Proposals is the review queue of one project: approve, edit then approve,
// or reject, one at a time or several at once. Partial failures stay visible
// and their rows stay selected, so a retry is one click.
const SHOW_FIRST = 3;

export function Proposals({ root, proposals, onDone }: { root: string; proposals: Proposal[]; onDone: () => void }) {
  const [sel, setSel] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [edit, setEdit] = useState<EditDraft | null>(null);
  const [reject, setReject] = useState<{ ids: string[]; reason: string } | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [showAll, setShowAll] = useState(false);
  // Newest first, so a proposal that just arrived is in the first rows.
  const sorted = [...proposals].sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
  const shown = showAll ? sorted : sorted.slice(0, SHOW_FIRST);

  useEffect(() => {
    setSel((s) => pruneSelection(s, proposals));
    setEdit((e) => (e && !proposals.some((p) => p.id === e.id) ? null : e));
  }, [proposals]);

  const titleOf = (id: string) => proposals.find((p) => p.id === id)?.title || id;

  // report turns a batch result into one notice: what worked, what failed and why.
  const report = (results: ApproveResult[], verb: string): string[] => {
    const { ok, failed } = batchOutcome(results.map((r) => ({ id: r.id, error: r.error })));
    setSel((s) => new Set([...s].filter((id) => !ok.includes(id))));
    const lines = [ok.length ? `${verb} ${ok.length} ${ok.length === 1 ? "memory" : "memories"}.` : ""].filter(Boolean);
    for (const f of failed) lines.push(`${titleOf(f.id)}: ${f.error}`);
    setNotice({ tone: failed.length ? "error" : "ok", lines });
    return lines;
  };

  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    setNotice(null);
    try {
      await f();
    } catch (e) {
      setNotice({ tone: "error", lines: [errText(e)] });
    } finally {
      setBusy(false);
      onDone();
    }
  };

  const approve = (ids: string[]) => run(async () => {
    const res = ids.length === 1 ? await memory.approve(root, ids[0]) : await memory.approveMany(root, ids);
    report(res, "Approved");
  });

  const rejectNow = () => {
    if (!reject) return;
    const { ids, reason } = reject;
    return run(async () => {
      const res = ids.length === 1 ? await memory.reject(root, ids[0], reason) : await memory.rejectMany(root, ids, reason);
      report(res, "Rejected");
      setReject(null);
    });
  };

  const saveEdit = (approveToo: boolean) => {
    if (!edit) return;
    const d = edit;
    return run(async () => {
      await memory.editProposal(root, d.id, { type: d.type, title: d.title, content: d.content, topic_key: d.topic });
      setEdit(null);
      if (approveToo) report(await memory.approve(root, d.id), "Approved");
      else setNotice({ tone: "ok", lines: ["Saved the proposal."] });
    });
  };

  const startEdit = (p: Proposal, approveToo: boolean) => {
    setReject(null);
    setEdit({ id: p.id, type: p.type, title: p.title, content: p.content, topic: p.topic_key ?? "", approve: approveToo });
  };

  const selected = proposals.filter((p) => sel.has(p.id)).map((p) => p.id);
  const allChecked = proposals.length > 0 && selected.length === proposals.length;

  return (
    <div className="mem-proposals" aria-busy={busy || undefined}>
      <div className="mem-proposals-head">
        <Checkbox
          checked={selected.length === 0 ? false : allChecked ? true : "indeterminate"}
          onCheckedChange={(v) => setSel(v ? new Set(proposals.map((p) => p.id)) : new Set())}
          aria-label="Select all proposals"
          label={<span className="mem-proposals-title">Proposals <span className="mem-count">{proposals.length}</span></span>}
        />
        <span className="mem-hint">Written by finished runs. Nothing is saved until you approve it.</span>
      </div>

      {selected.length > 0 && (
        <div className="mem-batch" role="toolbar" aria-label="Batch actions">
          <span>{selected.length} selected</span>
          <Button size="sm" variant="primary" icon={<Check size={14} aria-hidden />} disabled={busy} onClick={() => approve(selected)}>Approve selected</Button>
          <Button size="sm" variant="danger-ghost" icon={<X size={14} aria-hidden />} disabled={busy}
            onClick={() => setReject({ ids: selected, reason: "" })}>Reject selected</Button>
          <Button size="sm" variant="ghost" onClick={() => setSel(new Set())}>Clear</Button>
        </div>
      )}

      {reject && (
        <form className="mem-inline" onSubmit={(e) => { e.preventDefault(); rejectNow(); }}>
          <Field label={`Reason for rejecting ${reject.ids.length === 1 ? "this proposal" : `${reject.ids.length} proposals`} (optional)`}>
            <Input value={reject.reason} onChange={(e) => setReject({ ...reject, reason: e.target.value })} placeholder="e.g. already covered, too specific" />
          </Field>
          <div className="mem-inline-actions">
            <Button type="submit" variant="danger" busy={busy} disabled={busy}>Reject</Button>
            <Button variant="ghost" onClick={() => setReject(null)}>Cancel</Button>
          </div>
        </form>
      )}

      {notice && (
        <div className={`mem-notice ${notice.tone}`} role={notice.tone === "error" ? "alert" : "status"}>
          {notice.lines.map((l, i) => <p key={i}>{l}</p>)}
        </div>
      )}

      <ul className="mem-prop-list">
        {shown.map((p) => {
          const checked = sel.has(p.id);
          const isOpen = open === p.id;
          const editing = edit?.id === p.id;
          return (
            <li key={p.id} className={`mem-prop ${checked ? "on" : ""}`}>
              <div className="mem-prop-check">
                <Checkbox checked={checked} onCheckedChange={() => setSel((s) => toggleId(s, p.id))} aria-label={`Select ${p.title}`} />
              </div>
              <div className="mem-prop-body">
                <div className="mem-prop-head">
                  <span className="mem-type">{TYPE_LABEL[p.type]}</span>
                  <strong className="mem-prop-title">{inline(p.title)}</strong>
                  {!editing && (
                    <div className="mem-prop-actions">
                      <Button size="sm" variant="primary" icon={<Check size={13} aria-hidden />} disabled={busy} onClick={() => approve([p.id])}>Approve</Button>
                      <Button size="sm" variant="ghost" icon={<Pencil size={13} aria-hidden />} disabled={busy} onClick={() => startEdit(p, false)}>Edit</Button>
                      <Button size="sm" variant="danger-ghost" icon={<X size={13} aria-hidden />} disabled={busy}
                        onClick={() => setReject({ ids: [p.id], reason: "" })}>Reject</Button>
                    </div>
                  )}
                </div>
                {editing ? (
                  <EditForm draft={edit} setDraft={setEdit} busy={busy} onSave={saveEdit} onCancel={() => setEdit(null)} />
                ) : (
                  <>
                    {isOpen ? <Rich text={p.content} className="mem-prop-full" /> : <p className="mem-prop-excerpt">{excerpt(p.content)}</p>}
                    <p className="mem-prop-meta">
                      {whoOf(p.source) || "unknown author"} · {timeAgo(p.created_at)}
                      {p.topic_key && <> · <span className="mono">{p.topic_key}</span></>}
                      {" · "}
                      <button className="mem-link" onClick={() => setOpen(isOpen ? null : p.id)} aria-expanded={isOpen}>
                        {isOpen ? "Show less" : "Show full text"}
                      </button>
                    </p>
                  </>
                )}
              </div>
            </li>
          );
        })}
      </ul>
      {proposals.length > SHOW_FIRST && (
        <button className="mem-link mem-show-all" onClick={() => setShowAll((v) => !v)} aria-expanded={showAll}>
          {showAll ? "Show fewer" : `Show all ${proposals.length}`}
        </button>
      )}
    </div>
  );
}

function EditForm({ draft, setDraft, busy, onSave, onCancel }: {
  draft: EditDraft | null;
  setDraft: (d: EditDraft) => void;
  busy: boolean;
  onSave: (approveToo: boolean) => void;
  onCancel: () => void;
}) {
  if (!draft) return null;
  const set = (p: Partial<EditDraft>) => setDraft({ ...draft, ...p });
  return (
    <form className="mem-edit" onSubmit={(e) => { e.preventDefault(); onSave(draft.approve); }}>
      <div className="mem-edit-row">
        <Field label="Type">
          <Select value={draft.type} onChange={(v) => set({ type: v as MemoryType })} aria-label="Type"
            options={TYPES.map((t) => ({ value: t, label: TYPE_LABEL[t] }))} />
        </Field>
        <Field label="Topic key (optional)">
          <Input mono value={draft.topic} onChange={(e) => set({ topic: e.target.value })} maxLength={120} />
        </Field>
      </div>
      <Field label="Title" hint={`${draft.title.length}/200`}>
        <Input value={draft.title} onChange={(e) => set({ title: e.target.value })} maxLength={200} />
      </Field>
      <Field label="Content" hint={`${draft.content.length}/8000`}>
        <Textarea rows={6} value={draft.content} onChange={(e) => set({ content: e.target.value })} maxLength={8000} />
      </Field>
      <div className="mem-inline-actions">
        <Button type="submit" variant="ghost" busy={busy} disabled={busy || !draft.title.trim() || !draft.content.trim()} onClick={() => onSave(false)}>Save</Button>
        <Button variant="primary" busy={busy} disabled={busy || !draft.title.trim() || !draft.content.trim()} onClick={() => onSave(true)}>Save and approve</Button>
        <Button variant="ghost" onClick={onCancel} disabled={busy}>Cancel</Button>
      </div>
    </form>
  );
}
