import { useState } from "react";
import type { Question, Reply } from "../types";

const OTHER = -1;

// QuestionBox is an agent question (bc ask) waiting for the user's answer:
// free text, one option (radio) or several (checkboxes), always with an
// "Other" answer and optional notes per option.
export function QuestionBox({ who, q, onReply }: { who: string; q: Question; onReply: (r: Reply) => Promise<unknown> }) {
  const kind = q.kind ?? "input";
  const options = q.options ?? [];
  const rec = q.recommended ?? -1;
  const [picked, setPicked] = useState<number[]>(kind === "input" || rec < 0 ? [] : [rec]);
  const [other, setOther] = useState("");
  const [notes, setNotes] = useState<Record<number, string>>({});
  const [noting, setNoting] = useState<Record<number, boolean>>({});
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");

  const toggle = (i: number) => {
    if (kind === "single") setPicked([i]);
    else setPicked((p) => (p.includes(i) ? p.filter((x) => x !== i) : [...p, i]));
  };
  const otherOn = picked.includes(OTHER);
  const ready = kind === "input" ? !!text.trim() : picked.some((i) => i !== OTHER) || (otherOn && !!other.trim());

  const send = async () => {
    if (!ready) return;
    const reply: Reply =
      kind === "input"
        ? { text: text.trim() }
        : {
            selected: picked.filter((i) => i !== OTHER),
            other: otherOn ? other.trim() : "",
            notes: Object.fromEntries(Object.entries(notes).filter(([, v]) => v.trim())),
            text: text.trim(),
          };
    setBusy(true);
    setErr("");
    try {
      await onReply(reply);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const inputType = kind === "single" ? "radio" : "checkbox";
  return (
    <div className="decide question">
      <p><strong>{who}</strong> asks:</p>
      <p className="question-text">{q.text}</p>
      {kind !== "input" && (
        <fieldset className="choices">
          <legend className="sr-only">{kind === "single" ? "Pick one" : "Pick one or more"}</legend>
          {options.map((o, i) => (
            <div key={i} className={`choice ${picked.includes(i) ? "on" : ""}`}>
              <label>
                <input type={inputType} name={`q-${q.id}`} checked={picked.includes(i)} onChange={() => toggle(i)} />
                <span>{o}</span>
                {i === rec && <span className="rec">Recommended</span>}
              </label>
              {noting[i] ? (
                <input className="choice-note" autoFocus value={notes[i] ?? ""} placeholder="Note sent with your answer"
                  onChange={(e) => setNotes({ ...notes, [i]: e.target.value })} aria-label={`Note on ${o}`} />
              ) : (
                <button className="link" onClick={() => setNoting({ ...noting, [i]: true })}>Add note</button>
              )}
            </div>
          ))}
          <div className={`choice ${otherOn ? "on" : ""}`}>
            <label>
              <input type={inputType} name={`q-${q.id}`} checked={otherOn} onChange={() => toggle(OTHER)} />
              <span>Other</span>
            </label>
            {otherOn && (
              <input className="choice-note" autoFocus value={other} placeholder="Your answer" onChange={(e) => setOther(e.target.value)} aria-label="Other answer" />
            )}
          </div>
        </fieldset>
      )}
      <div className="composer">
        <textarea value={text} placeholder={kind === "input" ? "Your answer. Ctrl+Enter sends." : "Comment (optional)"}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) send(); }} aria-label={`Answer for ${who}`} />
      </div>
      {err && <p className="error">{err}</p>}
      <div className="set-actions">
        <button className="btn primary" disabled={!ready || busy} onClick={send}>Send answer</button>
      </div>
    </div>
  );
}
