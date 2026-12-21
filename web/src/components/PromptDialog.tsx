import { useState } from "react";
import { Button, Dialog, Textarea } from "../ui";

// PromptDialog shows a prompt read-only, or edits it when onApply is given.
// The trigger is a button; Escape and the × close the dialog.
export function PromptDialog({ title = "Prompt", prompt, onApply }: {
  title?: string;
  prompt: string;
  onApply?: (prompt: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState("");
  const edit = !!onApply;

  return (
    <>
      <Button variant="default" size="sm" aria-haspopup="dialog" onClick={() => { setDraft(prompt); setOpen(true); }}>
        {edit ? "Edit prompt" : title}
      </Button>
      <Dialog
        open={open}
        onOpenChange={setOpen}
        title={title}
        size="lg"
        className="prompt-dialog"
        footer={edit ? (
          <>
            <Button variant="ghost" onClick={() => setOpen(false)}>Cancel</Button>
            <Button variant="primary" onClick={() => { onApply!(draft); setOpen(false); }}>Apply</Button>
          </>
        ) : undefined}
      >
        {edit ? (
          <Textarea className="prompt-text" mono aria-label={title} value={draft} onChange={(e) => setDraft(e.target.value)} spellCheck={false} />
        ) : (
          <pre className="prompt-text" tabIndex={0}>{prompt}</pre>
        )}
      </Dialog>
    </>
  );
}
