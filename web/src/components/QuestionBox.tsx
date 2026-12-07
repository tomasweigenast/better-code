import { useState } from "react";

// QuestionBox is an agent question (bc ask) waiting for the user's answer.
export function QuestionBox({ who, question, onAnswer }: { who: string; question: string; onAnswer: (text: string) => Promise<unknown> }) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const send = async () => {
    if (!text.trim()) return;
    setBusy(true);
    setErr("");
    try {
      await onAnswer(text.trim());
      setText("");
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="decide question">
      <p><strong>{who}</strong> asks:</p>
      <p className="question-text">{question}</p>
      <div className="composer">
        <textarea value={text} placeholder="Your answer. Ctrl+Enter sends." onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) send(); }} aria-label={`Answer for ${who}`} />
      </div>
      {err && <p className="error">{err}</p>}
      <div className="set-actions">
        <button className="btn primary" disabled={!text.trim() || busy} onClick={send}>Send answer</button>
      </div>
    </div>
  );
}
