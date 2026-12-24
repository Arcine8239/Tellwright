import { Trans, useTranslation } from "react-i18next";
import { PageName } from "./RequestTarget";
import type { readScript } from "./target";
import { Isolated } from "./Isolated";

type Script = NonNullable<ReturnType<typeof readScript>>;

/**
 * A page-script approval (t6-27 G15): "Run a script on this page", the page, and the code itself in
 * a monospace, scrollable block. The card's "Risky action" tag is its one red mark (design pass 3). The code is page-facing and agent-written, so it is only
 * ever rendered as text.
 */
export function ScriptLine({ script }: { script: Script }) {
  const { t } = useTranslation();
  const run = (
    <span className="agent-target__element">
      <strong>{t("agent.requests.script.run")}</strong>
    </span>
  );
  const page = script.page && <PageName page={script.page} />;
  return (
    <>
      <p className="agent-target">
        {page ? <Trans i18nKey="agent.requests.script.onPage" components={{ run, page }} /> : run}
      </p>
      {!page && (
        <p className="agent-request__hint">
          {t(script.everyTab ? "agent.requests.script.anyTab" : "agent.requests.script.unknownSite")}
        </p>
      )}
      {script.capped && <p className="agent-request__hint">{t("agent.requests.script.capped")}</p>}
      {script.code ? (
        <pre className="agent-request__detail agent-script" dir="ltr" tabIndex={0} aria-label={t("agent.requests.script.label")}>
          <Isolated text={script.code} />
        </pre>
      ) : (
        <p className="agent-request__hint">{t("agent.requests.script.missing")}</p>
      )}
    </>
  );
}
