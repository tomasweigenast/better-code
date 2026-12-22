import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { drawerSlot, useDrawerSlot } from "../../drawerSlot";
import { useMemoryStatus, useProjectMemory } from "../../memory/useMemory";
import type { BusEvent, Memory } from "../../types";
import { Button, EmptyState, IconButton, LoaderCircle, Plus, ScanSearch, Settings2, Tooltip } from "../../ui";
import { AddMemoryDialog, ScanDialog } from "./MemoryForm";
import { MemoryDetail } from "./MemoryDetail";
import { MemoryFeed } from "./MemoryFeed";
import { MemoryRows } from "./MemoryRows";
import { DownBanner, EngineBadge, EnablePanel } from "./MemoryState";
import { Proposals } from "./Proposals";

const OWNER = (id: number) => `memory:${id}`;
const isMemoryOwner = (o: string | null) => !!o && o.startsWith("memory:");

interface Props {
  root: string;
  /** The running agent that analyzes the codebase, if any. */
  scan?: string;
  onOpenAgent: (id: string) => void;
  bus: BusEvent[];
  connected: boolean;
  /** The agent selected in this project, if any: opening a memory closes it (one drawer). */
  selectedAgent: string | null;
  onClearAgent: () => void;
}

// MemorySection is the Memory part of a project page: the storage state, the
// pending proposals, the search and list of memories, and the live feed. A
// memory opens in the drawer, the same one plan panels and agents use.
export function MemorySection({ root, scan, onOpenAgent, bus, connected, selectedAgent, onClearAgent }: Props) {
  const st = useMemoryStatus(bus);
  const enabled = !!st.status?.enabled;
  const pm = useProjectMemory(root, bus, enabled);
  const slot = useDrawerSlot();
  const [openId, setOpenId] = useState<number | null>(null);
  const [adding, setAdding] = useState(false);
  const [scanning, setScanning] = useState(false);
  // The button that opened the Add dialog gets the focus back when it closes.
  const addFrom = useRef<HTMLElement | null>(null);

  // A memory belongs to one project: switching projects closes its drawer.
  useEffect(() => {
    setOpenId(null);
    if (isMemoryOwner(drawerSlot.getOwner())) drawerSlot.setOwner(null);
  }, [root]);
  useEffect(() => () => {
    if (isMemoryOwner(drawerSlot.getOwner())) drawerSlot.setOwner(null);
  }, []);
  // Another panel took the drawer, or Esc closed it: forget the open memory.
  useEffect(() => {
    if (openId !== null && slot.owner !== OWNER(openId)) setOpenId(null);
  }, [slot.owner, openId]);

  // Focus goes back to the row that opened the memory when the drawer closes
  // (by its button, Esc, or another panel taking the drawer).
  const returnTo = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (openId === null && returnTo.current) {
      const el = returnTo.current;
      returnTo.current = null;
      if (el.isConnected) el.focus();
    }
  }, [openId]);

  const open = (m: Memory) => {
    if (document.activeElement instanceof HTMLElement && !isMemoryOwner(drawerSlot.getOwner())) {
      returnTo.current = document.activeElement;
    }
    if (selectedAgent) onClearAgent();
    setOpenId(m.id);
    drawerSlot.setOwner(OWNER(m.id));
  };
  const close = () => {
    setOpenId(null);
    if (isMemoryOwner(drawerSlot.getOwner())) drawerSlot.setOwner(null);
  };

  const total = pm.list && !pm.query.trim() ? pm.list.hits?.length ?? 0 : null;
  const pending = pm.proposals?.length ?? 0;

  return (
    <div className="mem">
      <div className="mem-top">
        <div className="mem-top-text">
          {st.status && <EngineBadge s={st.status} />}
          {total !== null && enabled && <span className="mem-stat">{total} {total === 1 ? "memory" : "memories"}</span>}
          {pending > 0 && <span className="mem-stat wait">{pending} to review</span>}
        </div>
        <div className="mem-top-actions">
          {enabled && (scan
            ? <Button size="sm" variant="ghost" className="mem-scan-on" icon={<LoaderCircle size={14} aria-hidden />} onClick={() => onOpenAgent(scan)} title="Open the agent that is analyzing the codebase">Analyzing code…</Button>
            : <Button size="sm" variant="ghost" icon={<ScanSearch size={14} aria-hidden />} onClick={() => setScanning(true)}>Suggest from code</Button>)}
          {enabled && <Button size="sm" variant="ghost" icon={<Plus size={14} aria-hidden />} onClick={() => { addFrom.current = document.activeElement as HTMLElement | null; setAdding(true); }}>Add memory</Button>}
          <Tooltip content="Memory settings (turn it on or off, extraction, model)">
            <IconButton label="Memory settings" icon={<Settings2 size={15} aria-hidden />} onClick={() => { window.location.hash = "settings=general"; }} />
          </Tooltip>
        </div>
      </div>

      {!st.status && st.error && <EmptyState tone="error" compact title="Could not read the memory status" description={st.error} actions={<Button size="sm" onClick={st.reload}>Try again</Button>} />}
      {!st.status && !st.error && <p className="muted" role="status">Loading memory…</p>}

      {st.status && !enabled && <EnablePanel onChanged={st.reload} />}

      {st.status && enabled && (
        <>
          <DownBanner s={st.status} />
          <div className="mem-grid">
            <div className="mem-main">
              {pm.proposalsError && <p className="mem-error" role="alert">Could not load proposals: {pm.proposalsError}</p>}
              {pm.proposals && pm.proposals.length > 0 && (
                <Proposals root={root} proposals={pm.proposals} onDone={() => { pm.reloadProposals(); pm.reloadList(); }} />
              )}
              <MemoryRows pm={pm} selectedId={openId} onOpen={open} error={pm.listError} />
            </div>
            <MemoryFeed items={pm.feed} live={connected} />
          </div>
        </>
      )}

      <ScanDialog root={root} open={scanning} onOpenChange={setScanning} />
      <AddMemoryDialog root={root} open={adding} onSaved={() => pm.reloadList()}
        onOpenChange={(o) => {
          setAdding(o);
          if (!o) window.setTimeout(() => addFrom.current?.isConnected && addFrom.current.focus(), 0);
        }} />

      {openId !== null && slot.owner === OWNER(openId) && slot.host && createPortal(
        <MemoryDetail key={`${root}:${openId}`} root={root} id={openId} bus={bus} onClose={close} onChanged={() => pm.reloadList()} />,
        slot.host,
      )}
    </div>
  );
}
