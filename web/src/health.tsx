import { createContext, useContext, type ReactNode } from "react";
import { useApiHealth, useOnline } from "./hooks";

interface Health {
  online: boolean;
  /** null until the first /health check answers. */
  apiUp: boolean | null;
}

const HealthContext = createContext<Health>({ online: true, apiUp: null });

/** Runs one /health poll for the whole app, shared by the nav, the sandbox and the docs. */
export function HealthProvider({ children }: { children: ReactNode }) {
  const online = useOnline();
  const apiUp = useApiHealth();
  return <HealthContext.Provider value={{ online, apiUp }}>{children}</HealthContext.Provider>;
}

export const useHealth = () => useContext(HealthContext);
