import { useSyncExternalStore } from "react";

// drawerSlot is the one right-hand drawer. It shows either the agent console
// or a plan panel (plan settings, a stage, steps, multi-edit). The plan panel
// is rendered into the drawer's host element through a portal, so it keeps
// the drawer's width, rail and overlay behaviour and sits in the same React tree.
type Slot = { host: HTMLElement | null; owner: string | null };

let state: Slot = { host: null, owner: null };
const subs = new Set<() => void>();
const emit = (next: Partial<Slot>) => {
  state = { ...state, ...next };
  subs.forEach((f) => f());
};

export const drawerSlot = {
  setHost(host: HTMLElement | null) {
    if (host !== state.host) emit({ host });
  },
  getOwner(): string | null {
    return state.owner;
  },
  // setOwner names the plan whose panel is open (null: none).
  setOwner(owner: string | null) {
    if (owner !== state.owner) emit({ owner });
  },
};

const subscribe = (f: () => void) => {
  subs.add(f);
  return () => subs.delete(f);
};

export function useDrawerSlot(): Slot {
  return useSyncExternalStore(subscribe, () => state);
}
