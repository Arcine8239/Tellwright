import { useTranslation } from "react-i18next";

/** Who was in a meeting, as one phrase: "Alex, Jordan and Mei"; past three, "Alex, Jordan and 2
 *  others". Names come from the call's page, so each is set apart from the text around it (`bdi`). */
export const People = ({ names }: { names: string[] }) => {
  const { t, i18n } = useTranslation();
  const shown = names.length > 3 ? [...names.slice(0, 2), t("meetings.others", { count: names.length - 2 })] : names;
  const parts = new Intl.ListFormat(i18n.language, { type: "conjunction" }).formatToParts(shown);
  return (
    <>
      {parts.map((part, i) => (part.type === "element" ? <bdi key={i}>{part.value}</bdi> : part.value))}
    </>
  );
};
