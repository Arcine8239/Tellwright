import { Mark } from "@/design/primitives";

/**
 * The brand mark in every place the brand shows (the app's wordmark, first run's rail): one
 * component, so they can't drift apart (t9-vf-95). The drawing is the design layer's Mark.
 */
const BrandMark = () => <Mark size={28} className="flex-none text-w-ink" />;

export default BrandMark;
