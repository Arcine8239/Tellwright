import { Trans, useTranslation } from "react-i18next";
import { TriangleAlert } from "lucide-react";
import type { Target } from "./target";

/**
 * The page of an approval: its real host first, then the title it gives itself (vc-t6-26fe-L2). A page
 * chooses its title, so it never reads as the address.
 */
export function PageName({ page }: { page: NonNullable<Target["page"]> }) {
  const title = page.title && <em dir="auto">{page.title}</em>;
  return (
    <span className="agent-target__page">
      {page.host ? <bdi>{page.host}</bdi> : title}
      {page.host && title && (
        <>
          {" "}
          <Trans i18nKey="agent.requests.target.pageTitle" components={{ title }} />
        </>
      )}
    </span>
  );
}

/**
 * A BrowserOS element approval as a plain sentence (t6-26 G12): "Click 'Send' (button) on
 * mail.google.com (Gmail – Inbox)". A risky element is red with a warning icon; one Whisper couldn't
 * identify is risky too and asks the user to check the page. Every name and title is page-made, so it
 * is only ever rendered as text, never passed through the translation's markup.
 */
export function TargetLine({ target }: { target: Target }) {
  const { t } = useTranslation();
  const el = target.element;
  const element =
    el?.kind === "named" ? (
      <>
        <span className="agent-target__element" data-risky={target.risky || undefined} dir="auto">
          {target.risky && <TriangleAlert size={14} strokeWidth={2.25} aria-hidden />}
          <strong>{t("agent.requests.target.quoted", { name: el.name })}</strong>
        </span>{" "}
        <bdi>{t("agent.requests.target.role", { role: el.role })}</bdi>
      </>
    ) : (
      <span className="agent-target__element" data-risky={target.risky || undefined}>
        {target.risky && <TriangleAlert size={14} strokeWidth={2.25} aria-hidden />}
        <bdi>
          {el?.kind === "unnamed"
            ? t("agent.requests.target.unnamed", { role: el.role })
            : t("agent.requests.target.unknown")}
        </bdi>
      </span>
    );
  const page = target.page && <PageName page={target.page} />;
  // vc-t6-26fe-L4: upload, download, execute_action and the like name no element, so there is none to
  // fail to identify. They read as the page they act on, or leave it to the card's summary.
  if (!el) {
    return page ? (
      <p className="agent-target">
        <Trans i18nKey="agent.requests.target.onPage" components={{ page }} />
      </p>
    ) : null;
  }
  const key = `agent.requests.target.${target.verb}${page ? "" : "_nopage"}`;
  return (
    <>
      <p className="agent-target">
        <Trans i18nKey={key} components={{ el: element, page: page ?? <></> }} />
      </p>
      {el.kind === "unknown" && <p className="agent-request__hint">{t("agent.requests.target.unknownHint")}</p>}
    </>
  );
}
