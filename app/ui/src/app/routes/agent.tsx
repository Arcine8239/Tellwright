import { useState } from "react";
import { useTranslation } from "react-i18next";
import { AgentPanel } from "@/agent/Panel";
import { DownloadModels } from "@/components/settings/ai/DownloadModels";
import "@/agent/agent.css";

/** The agent tab: the agent panel (t8 G3-ICON). Under its title, a card to download the agent's program
 *  while it isn't here (and nothing once it is); below the panel, that the agent can be wrong. */
export const AgentRoute = () => {
  const { t } = useTranslation();
  const [missing, setMissing] = useState(false);
  return (
    <div className="flex flex-col gap-4">
      {/* The core starts the agent once its program lands, and the panel's status follows. */}
      <AgentPanel quiet={missing} program={<DownloadModels set="agent" onDone={() => {}} card={{}} onNeeded={setMissing} />} />
      <p className="w-hint">{t("agent.aiNotice")}</p>
    </div>
  );
};
