import BrandMark from "./BrandMark";

/** The product's name: a brand, not translated. */
const PRODUCT_NAME = "Tellwright";

/** The Tellwright wordmark: the brand mark and the name in the display face. */
const TextLogo = ({ className }: { className?: string }) => (
  <span
    className={`flex items-center gap-2.5 font-w-display text-[18px] font-[650] tracking-[-0.01em] text-w-ink ${className ?? ""}`}
  >
    <BrandMark />
    {PRODUCT_NAME}
  </span>
);

export default TextLogo;
