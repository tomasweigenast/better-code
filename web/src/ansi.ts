// stripAnsi removes terminal colour and cursor codes from text that is shown
// as plain text. It handles the ESC form (ESC [ ... m, ESC ] ... BEL) and the bare
// form a log shows when the ESC byte was lost ("[32m"). A bare code is removed
// only when no word character or "]" precedes it, so "[INFO]", "a[0]" and "x[0m"
// stay as they are.
const ESC_SEQ = /\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-Z\\-_]/g;
const BARE_SGR = /(?<![\w\]])\[\d{1,3}(?:;\d{1,3})*m/g;

export function stripAnsi(text: string): string {
  return text.replace(ESC_SEQ, "").replace(BARE_SGR, "");
}
