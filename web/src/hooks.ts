import { useCallback, useEffect, useState } from "react";
import { checkHealth } from "./lib/api";

/** True while the browser says it has a network connection. */
export function useOnline(): boolean {
  const [online, setOnline] = useState(() => navigator.onLine);
  useEffect(() => {
    const on = () => setOnline(true);
    const off = () => setOnline(false);
    window.addEventListener("online", on);
    window.addEventListener("offline", off);
    return () => {
      window.removeEventListener("online", on);
      window.removeEventListener("offline", off);
    };
  }, []);
  return online;
}

/** Asks GET /health every 10 seconds, or now with `recheck`. null = not checked yet. */
export function useApiHealth(): { apiUp: boolean | null; recheck: () => Promise<boolean> } {
  const [ok, setOk] = useState<boolean | null>(null);
  useEffect(() => {
    let alive = true;
    const check = () => checkHealth().then((v) => alive && setOk(v));
    check();
    const timer = setInterval(check, 10_000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, []);
  const recheck = useCallback(async () => {
    const up = await checkHealth();
    setOk(up);
    return up;
  }, []);
  return { apiUp: ok, recheck };
}

/** Makes a temporary in-memory URL so an <img> can show a local file. Freed when the file changes. */
export function useObjectUrl(file: File | null): string | null {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    if (!file) {
      setUrl(null);
      return;
    }
    const u = URL.createObjectURL(file);
    setUrl(u);
    return () => URL.revokeObjectURL(u);
  }, [file]);
  return url;
}
