import React from "react";

import NoticeChip from "./NoticeChip";
import { KeepDictationsIndicator } from "./KeepDictationsIndicator";
import { openSection } from "@/app/sectionNav";
import { DownloadLine } from "@/components/settings/ai/DownloadLine";
import "../shell/shell.css";

/** The panel's top edge: what needs saying, and nothing at all when nothing does. */
const Footer: React.FC = () => (
  // No model picker here: models live on Dictation › Models (d149).
  <div className="shell-notices">
    {/* While the user keeps their last dictations, this says so (CoS ruling, VB LM-M2). */}
    <KeepDictationsIndicator />
    <NoticeChip />
    <DownloadLine onOpen={() => openSection("aimodels")} />
  </div>
);

export default Footer;
