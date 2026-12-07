import { useEffect, useState, useSyncExternalStore } from "react";

// The theme preference is stored per browser. "system" follows the OS setting.
// index.html applies the resolved theme before first paint so there is no flash.
export type ThemePref = "system" | "light" | "dark";
export type Theme = "light" | "dark";

const KEY = "bc.theme";
const media = window.matchMedia("(prefers-color-scheme: light)");

function readPref(): ThemePref {
  const v = localStorage.getItem(KEY);
  return v === "light" || v === "dark" ? v : "system";
}

function subscribeSystem(cb: () => void) {
  media.addEventListener("change", cb);
  return () => media.removeEventListener("change", cb);
}

export function useTheme(): { pref: ThemePref; theme: Theme; setPref: (p: ThemePref) => void } {
  const [pref, setPrefState] = useState<ThemePref>(readPref);
  const systemLight = useSyncExternalStore(subscribeSystem, () => media.matches);
  const theme: Theme = pref === "system" ? (systemLight ? "light" : "dark") : pref;

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
  }, [theme]);

  const setPref = (p: ThemePref) => {
    if (p === "system") localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, p);
    setPrefState(p);
  };
  return { pref, theme, setPref };
}
