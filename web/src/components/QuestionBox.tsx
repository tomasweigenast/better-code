import { useState } from "react";
import type { Question, Reply } from "../types";
import { Button, Checkbox, Input, RadioGroup, Textarea, cx } from "../ui";

const OTHER = -1;
const OTHER_KEY = "other";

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
    if (!ready || busy) return;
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

  // The note under an option: a link until it is opened, then a field.
  const noteFor = (i: number, label: string) => {
    if (noting[i]) {
      return (
        <Input className="choice-note" autoFocus value={notes[i] ?? ""} placeholder="Note sent with your answer"
          onChange={(e) => setNotes({ ...notes, [i]: e.target.value })} aria-label={`Note on ${label}`} />
      );
    }
    return <button type="button" className="link choice-addnote" onClick={() => setNoting({ ...noting, [i]: true })}>Add note</button>;
  };

  const radioValue = picked.find((i) => i !== OTHER);
  const label = (o: string, i: number) => (
    <>{o}{i === rec && <span className="rec">Recommended</span>}</>
  );
  return (
    <div className="question">
      <p className="question-who"><strong>{who}</strong> asks</p>
      <p className="question-text">{q.text}</p>
      {kind === "single" && (
        <RadioGroup
          className="question-options"
          aria-label="Answer"
          value={otherOn ? OTHER_KEY : radioValue === undefined ? "" : String(radioValue)}
          onChange={(v) => setPicked([v === OTHER_KEY ? OTHER : Number(v)])}
          options={[
            ...options.map((o, i) => ({ value: String(i), label: label(o, i) })),
            { value: OTHER_KEY, label: "Other" },
          ]}
          note={(o) => {
            if (o.value === OTHER_KEY) {
              return otherOn ? (
                <Input className="choice-note" autoFocus value={other} placeholder="Your answer" onChange={(e) => setOther(e.target.value)} aria-label="Other answer" />
              ) : null;
            }
            const i = Number(o.value);
            return picked.includes(i) || noting[i] ? noteFor(i, options[i]) : null;
          }}
        />
      )}
      {kind === "multi" && (
        <div className="question-options">
          {options.map((o, i) => (
            <div key={i} className={cx("choice", picked.includes(i) && "on")}>
              <Checkbox checked={picked.includes(i)} onCheckedChange={() => toggle(i)} label={label(o, i)} />
              {noteFor(i, o)}
            </div>
          ))}
          <div className={cx("choice", otherOn && "on")}>
            <Checkbox checked={otherOn} onCheckedChange={() => toggle(OTHER)} label="Other" />
            {otherOn && (
              <Input className="choice-note" autoFocus value={other} placeholder="Your answer" onChange={(e) => setOther(e.target.value)} aria-label="Other answer" />
            )}
          </div>
        </div>
      )}
      <Textarea className="question-comment" value={text} rows={2}
        placeholder={kind === "input" ? "Your answer. Ctrl+Enter sends." : "Comment (optional)"}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => { if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) send(); }} aria-label={`Answer for ${who}`} />
      {err && <p className="error" role="alert">{err}</p>}
      <div className="question-actions">
        <Button variant="primary" disabled={!ready} busy={busy} onClick={send}>Send answer</Button>
      </div>
    </div>
  );
}
