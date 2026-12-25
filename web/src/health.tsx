import { createContext, useContext, type ReactNode } from "react";
import { useApiHealth, useOnline } from "./hooks";

interface Health {
  online: boolean;
  /** null until the first /health check answers. */
  apiUp: boolean | null;
  /** Checks /health now. Resolves to whether it answered. */
  recheck: () => Promise<boolean>;
}

const HealthContext = createContext<Health>({ online: true, apiUp: null, recheck: async () => false });

/** Runs one /health poll for the whole app, shared by the nav, the sandbox and the docs. */
export function HealthProvider({ children }: { children: ReactNode }) {
  const online = useOnline();
  const { apiUp, recheck } = useApiHealth();
  return <HealthContext.Provider value={{ online, apiUp, recheck }}>{children}</HealthContext.Provider>;
}

export const useHealth = () => useContext(HealthContext);
