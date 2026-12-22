// closeAgent closes the console drawer by removing the agent from the hash
// (the project stays). App listens to hashchange.
export function closeAgent(): void {
  const q = new URLSearchParams(window.location.hash.slice(1));
  if (!q.has("agent")) return;
  q.delete("agent");
  window.location.hash = q.toString();
}
