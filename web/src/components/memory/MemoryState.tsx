import type { MemoryStatus } from "../../types";
import { BookOpen, Badge, Button, EmptyState, TriangleAlert } from "../../ui";
import type { BadgeTone } from "../../ui";
import { useEnableMemory } from "../../memory/useMemory";

export type EngineState = "off" | "starting" | "running" | "restarting" | "down";

// engineState is what the storage engine is doing, in one word.
export function engineState(s: MemoryStatus | null): EngineState {
  if (!s || !s.enabled) return "off";
  if (s.engram.running) return "running";
  if (s.engram.restarts > 0) return "restarting";
  if (s.engram.error) return "down";
  return "starting";
}

const ENGINE: Record<EngineState, { label: string; tone: BadgeTone }> = {
  off: { label: "Off", tone: "neutral" },
  starting: { label: "Starting", tone: "waiting" },
  running: { label: "Running", tone: "done" },
  restarting: { label: "Restarting", tone: "waiting" },
  down: { label: "Down", tone: "failed" },
};

export function EngineBadge({ s }: { s: MemoryStatus | null }) {
  const st = engineState(s);
  return <Badge tone={ENGINE[st].tone} title="Storage engine (engram)">{ENGINE[st].label}</Badge>;
}

export const ENABLE_COPY = {
  title: "Project memory is off",
  body: "Turning it on downloads the storage engine engram (about 8 MB) from GitHub and runs it on this computer. Memories stay on this machine. Proposals from finished runs are written by a small model (haiku by default) that uses your Claude account.",
};

// EnablePanel explains what enabling does and offers the button, with
// progress while the download runs and the error if it fails.
export function EnablePanel({ onChanged, compact }: { onChanged: () => void; compact?: boolean }) {
  const en = useEnableMemory(onChanged);
  return (
    <EmptyState
      compact={compact}
      icon={<BookOpen size={22} aria-hidden />}
      title={ENABLE_COPY.title}
      description={
        <>
          <span>{ENABLE_COPY.body}</span>
          {en.error && <span className="mem-error" role="alert"><TriangleAlert size={14} aria-hidden /> {en.error}</span>}
        </>
      }
      actions={
        <Button variant="primary" busy={en.busy} disabled={en.busy} onClick={() => en.run("enable")}>
          {en.busy ? `Downloading and starting… ${en.elapsed}s` : "Enable memory"}
        </Button>
      }
    />
  );
}

// DownBanner is shown when memory is on but the engine is not answering.
export function DownBanner({ s }: { s: MemoryStatus }) {
  const st = engineState(s);
  if (st === "running" || st === "off") return null;
  const msg = st === "down"
    ? "The storage engine stopped answering. Agents keep working without memory until it is back."
    : st === "restarting"
      ? `The storage engine stopped and is restarting (restart ${s.engram.restarts}). Memory is briefly unavailable.`
      : "The storage engine is starting.";
  return (
    <div className={`mem-banner ${st}`} role="status">
      <TriangleAlert size={15} aria-hidden />
      <span>
        {msg}
        {s.engram.error && <span className="mono mem-banner-err"> {s.engram.error}</span>}
      </span>
    </div>
  );
}
