// The fixed icon set the agent can name (schema/common.ts ICON_NAMES), drawn with lucide.
import type { LucideIcon } from "lucide-react";
import {
  Star,
  Heart,
  Flag,
  Bell,
  Calendar,
  Clock,
  Timer,
  Check,
  TriangleAlert,
  Info,
  Lightbulb,
  BookOpen,
  Bookmark,
  File,
  Folder,
  Link,
  Mail,
  Phone,
  User,
  Users,
  House,
  MapPin,
  Globe,
  ShoppingCart,
  Wallet,
  ChartColumn,
  TrendingUp,
  TrendingDown,
  Zap,
  Coffee,
  Music,
  Camera,
  Code,
  Terminal,
  GraduationCap,
  Briefcase,
  Plane,
  Car,
  Sun,
  Moon,
  Cloud,
  CloudRain,
  CloudSnow,
  Wind,
  Thermometer,
  Dumbbell,
  Pill,
  Utensils,
  Gift,
  Target,
  Sparkles,
  Search,
  Play,
  Copy,
  ExternalLink,
} from "lucide-react";
import { Tile, type Area } from "../design/primitives";
import type { ICON_NAMES } from "./schema/common";

export const ICONS: Record<(typeof ICON_NAMES)[number], LucideIcon> = {
  star: Star,
  heart: Heart,
  flag: Flag,
  bell: Bell,
  calendar: Calendar,
  clock: Clock,
  timer: Timer,
  check: Check,
  alert: TriangleAlert,
  info: Info,
  lightbulb: Lightbulb,
  book: BookOpen,
  bookmark: Bookmark,
  file: File,
  folder: Folder,
  link: Link,
  mail: Mail,
  phone: Phone,
  user: User,
  users: Users,
  home: House,
  map_pin: MapPin,
  globe: Globe,
  cart: ShoppingCart,
  wallet: Wallet,
  chart: ChartColumn,
  trending_up: TrendingUp,
  trending_down: TrendingDown,
  zap: Zap,
  coffee: Coffee,
  music: Music,
  camera: Camera,
  code: Code,
  terminal: Terminal,
  graduation: GraduationCap,
  briefcase: Briefcase,
  plane: Plane,
  car: Car,
  sun: Sun,
  moon: Moon,
  cloud: Cloud,
  rain: CloudRain,
  snow: CloudSnow,
  wind: Wind,
  thermometer: Thermometer,
  dumbbell: Dumbbell,
  pill: Pill,
  utensils: Utensils,
  gift: Gift,
  target: Target,
  sparkles: Sparkles,
  search: Search,
  play: Play,
  copy: Copy,
  external: ExternalLink,
};

export function BlockIcon({ name, size = 16 }: { name?: string; size?: number }) {
  const I = name ? ICONS[name as keyof typeof ICONS] : undefined;
  return I ? <I size={size} strokeWidth={1.75} aria-hidden className="wb-icon" /> : null;
}

/** Which colour an icon's tile takes: what the thing is, never how it is going. */
const TILES: Record<Area, readonly (keyof typeof ICONS)[]> = {
  home: ["star", "flag", "bell", "clock", "timer", "lightbulb", "home", "cart", "zap", "coffee", "sun", "thermometer", "dumbbell", "utensils", "gift"],
  meetings: ["calendar", "check", "phone", "map_pin", "wallet", "bookmark", "link", "globe", "target", "rain", "snow"],
  dictation: ["book", "graduation", "heart", "music", "pill", "play", "sparkles"],
  agent: ["file", "folder", "mail", "chart", "trending_up", "trending_down", "plane", "car", "user", "users", "moon"],
  settings: ["alert", "info", "camera", "code", "terminal", "briefcase", "search", "copy", "external", "cloud", "wind"],
};
const TILE_OF = new Map(Object.entries(TILES).flatMap(([area, names]) => names.map((n) => [n as string, area as Area])));

/** An icon the agent named, on its coloured tile. Nothing for a name this build doesn't know. */
export function IconTile({ name }: { name?: string }) {
  const area = name ? TILE_OF.get(name) : undefined;
  return area ? (
    <Tile area={area}>
      <BlockIcon name={name} size={17} />
    </Tile>
  ) : null;
}

const LETTER_AREAS: readonly Area[] = ["agent", "home", "meetings", "dictation"];

/** A site or a person as a letter on a tile; the same name always has the same colour. */
export function LetterTile({ of, letters }: { of: string; letters: string }) {
  let h = 0;
  for (const c of of) h = (h * 31 + c.codePointAt(0)!) >>> 0;
  return <Tile area={LETTER_AREAS[h % LETTER_AREAS.length]!}>{letters}</Tile>;
}
