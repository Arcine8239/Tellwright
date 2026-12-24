// Writes catalogue.json next to this file. Run: npm run blocks:catalogue
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { catalogueJson } from "./catalogue";

const out = resolve(__dirname, "catalogue.json");
writeFileSync(out, JSON.stringify(catalogueJson(), null, 2) + "\n");
console.log(`wrote ${out}`);
