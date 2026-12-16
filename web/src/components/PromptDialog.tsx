import { useId, useRef, useState } from "react";

export function PromptDialog({ title = "Prompt", prompt, onApply }: {
  title?: string;
  prompt: string;
  onApply?: (prompt: string) => void;
}) {
  const titleId = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const [draft, setDraft] = useState("");

  return (
    <div className="prompt-trigger">
      <button className="btn" type="button" ref={trigger} aria-haspopup="dialog" onClick={() => {
        setDraft(prompt);
        dialog.current?.showModal();
      }}>{onApply ? "Edit prompt" : title}</button>
      <dialog
        className={onApply ? "prompt-dialog editing" : "prompt-dialog"}
        ref={dialog}
        aria-labelledby={titleId}
        onClose={() => trigger.current?.focus()}
        onKeyDown={(e) => {
          if (e.key === "Escape") e.stopPropagation();
        }}
      >
        <header className="row">
          <h2 id={titleId}>{title}</h2>
          <span className="spacer" />
          <button className="icon-btn" type="button" aria-label="Close prompt" onClick={() => dialog.current?.close()}>×</button>
        </header>
        {onApply ? (
          <>
            <textarea aria-labelledby={titleId} value={draft} onChange={(e) => setDraft(e.target.value)} />
            <div className="set-actions">
              <button className="btn" type="button" onClick={() => dialog.current?.close()}>Cancel</button>
              <button className="btn primary" type="button" onClick={() => {
                onApply(draft);
                dialog.current?.close();
              }}>Apply</button>
            </div>
          </>
        ) : (
          <pre tabIndex={0}>{prompt}</pre>
        )}
      </dialog>
    </div>
  );
}
