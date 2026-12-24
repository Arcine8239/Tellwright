import { z } from "zod/v4";
import { def, fields, Short, Icon, DateTime, HttpUrl, HttpsUrl } from "./common";
import { emptyList } from "./text";

const Image = HttpsUrl.describe(
  "https URL of an image the user already sees on a page, on a public host. http, localhost and IP addresses are refused.",
);
const Condition = z.enum([
  "clear",
  "partly_cloudy",
  "cloudy",
  "rain",
  "showers",
  "storm",
  "snow",
  "fog",
  "wind",
]);

export const mediaBlocks = [
  def({
    type: "link",
    title: "Link",
    category: "media",
    summary: "One link card: title, site and a short description.",
    use_when: "A single page worth coming back to.",
    size: "s",
    schema: fields({
      title: Short(160),
      url: HttpUrl,
      description: z.string().max(300).optional(),
    }),
    example: { title: "Bookings", url: "https://bookings.example.com", description: "Rota and invoices" },
  }),
  def({
    type: "bookmarks",
    append: "links",
    title: "Bookmarks",
    category: "media",
    summary: "A list of links with site names.",
    use_when: "Several pages to keep together: reading list, sources, tools.",
    size: "s",
    schema: fields({
      links: z
        .array(
          z.strictObject({
            title: Short(160),
            url: HttpUrl,
            note: z.string().max(200).optional(),
          }),
        )
        .max(100),
    }),
    example: {
      title: "Planting sources",
      links: [
        { title: "Climate report summary", url: "https://example.com/climate" },
        { title: "Supplier list", url: "https://suppliers.example.com", note: "Use the studio login" },
      ],
    },
    isEmpty: emptyList("links"),
  }),
  def({
    type: "image",
    title: "Image",
    category: "media",
    summary: "One picture with a caption.",
    use_when: "A picture the user wants to keep in view: a diagram, a product, a map screenshot.",
    size: "m",
    schema: fields({
      src: Image,
      alt: Short(200).describe("What the picture shows, for screen readers."),
      caption: z.string().max(200).optional(),
      fit: z.enum(["cover", "contain"]).optional(),
      link: HttpUrl.optional(),
    }),
    example: {
      src: "https://example.com/diagram.png",
      alt: "Diagram of the water cycle",
      caption: "Water cycle, from the field guide",
    },
  }),
  def({
    type: "gallery",
    title: "Gallery",
    category: "media",
    summary: "A grid of pictures.",
    use_when: "Several pictures to compare or browse.",
    size: "l",
    schema: fields({
      images: z
        .array(z.strictObject({ src: Image, alt: Short(200), caption: z.string().max(120).optional() }))
        .max(40),
    }),
    example: {
      images: [
        { src: "https://example.com/a.jpg", alt: "Option A sofa" },
        { src: "https://example.com/b.jpg", alt: "Option B sofa" },
      ],
    },
    isEmpty: emptyList("images"),
  }),
  def({
    type: "embed",
    title: "Media card",
    category: "media",
    summary: "A preview card for a video, map, document or post, opened in the browser.",
    use_when: "Something that plays or lives elsewhere (YouTube, Maps, a doc). It is a card, never an inline frame.",
    size: "m",
    schema: fields({
      url: HttpUrl,
      kind: z.enum(["video", "map", "doc", "post", "audio", "other"]).default("other"),
      provider: z.string().max(40).optional().describe("Site name, e.g. YouTube"),
      thumbnail: Image.optional(),
      description: z.string().max(300).optional(),
      duration: z.string().max(20).optional().describe("e.g. 12:40"),
    }),
    example: {
      title: "Pruning apple trees, explained",
      url: "https://www.youtube.com/watch?v=example",
      kind: "video",
      provider: "YouTube",
      duration: "12:40",
    },
  }),
  def({
    type: "file",
    title: "File",
    category: "media",
    summary: "A card for a file in the user's Tellwright folders, with a button to show it in its folder.",
    use_when: "Pointing the user at a note, export or download Tellwright keeps.",
    size: "s",
    schema: fields({
      name: Short(200),
      path: Short(1000)
        // A drive path only: no network share (\\host\share leaks the user's credentials when Explorer opens
        // it), no \\?\ device path, no relative path, no alternate data stream ("file.txt:stream") (SM5).
        .regex(/^[A-Za-z]:\\[^:*?"<>|\r\n]+$/)
        .describe(
          "Full path of a file inside the user's Tellwright folders, like C:\\Users\\…\\Whisper\\notes\\x.md. The user can only show it in its folder; it is never opened or run.",
        ),
      size_bytes: z.int().min(0).optional(),
      kind: z.string().max(30).optional().describe("e.g. PDF, Spreadsheet"),
      modified_at: DateTime.optional(),
    }),
    example: {
      name: "Site report.docx",
      path: "C:\\Users\\me\\Documents\\Whisper\\notes\\Site report.docx",
      size_bytes: 48213,
      kind: "Word document",
    },
  }),
  def({
    type: "contact",
    title: "Contact",
    category: "media",
    summary: "A person's card: name, role, email, phone.",
    use_when: "Someone the user needs to reach.",
    size: "s",
    schema: fields({
      name: Short(80),
      role: z.string().max(80).optional(),
      org: z.string().max(80).optional(),
      email: z.email().optional(),
      phone: z.string().max(30).optional(),
      note: z.string().max(300).optional(),
    }),
    example: { name: "Mira Lowell", role: "Garden designer", email: "mira@example.com", note: "Best reached Wed lunch" },
  }),
  def({
    type: "location",
    title: "Place",
    category: "media",
    summary: "A place with its address and a link to open it in maps.",
    use_when: "Where something is: a venue, a shop, a meeting point.",
    size: "s",
    schema: fields({
      name: Short(120),
      address: z.string().max(300).optional(),
      note: z.string().max(300).optional(),
      maps_url: HttpUrl.optional(),
      hours: z.string().max(120).optional(),
    }),
    example: {
      name: "Harbour Hall",
      address: "12 Example Street, Port Ellery",
      hours: "Open till 9pm",
      maps_url: "https://maps.example.com/?q=Harbour+Hall",
    },
  }),
  def({
    type: "headlines",
    title: "Headlines",
    category: "media",
    summary: "News-style list: title, source, time and a one-line summary.",
    use_when: "Results of 'what's new about X': news, posts, announcements.",
    size: "m",
    schema: fields({
      items: z
        .array(
          z.strictObject({
            title: Short(200),
            url: HttpUrl.optional(),
            source: z.string().max(60).optional(),
            at: DateTime.optional(),
            summary: z.string().max(400).optional(),
          }),
        )
        .max(50),
    }),
    example: {
      title: "Studio notices",
      items: [
        { title: "Open studio moved to Friday", source: "Studio", at: "2026-11-29T08:00:00+09:00" },
        { title: "Workshop closes early Thursday", source: "Studio" },
      ],
    },
    isEmpty: emptyList("items"),
  }),
  def({
    type: "weather",
    title: "Weather",
    category: "info",
    summary: "Current weather for a place, with a short forecast.",
    use_when: "Weather you looked up for the user.",
    size: "s",
    schema: fields({
      location: Short(80),
      temp: z.number(),
      unit: z.enum(["C", "F"]).default("C"),
      condition: Condition,
      high: z.number().optional(),
      low: z.number().optional(),
      feels_like: z.number().optional(),
      humidity: z.number().min(0).max(100).optional(),
      wind: z.string().max(30).optional().describe("e.g. 15 km/h NE"),
      rain_chance: z.number().min(0).max(100).optional(),
      forecast: z
        .array(
          z.strictObject({
            day: Short(12),
            condition: Condition,
            high: z.number(),
            low: z.number(),
          }),
        )
        .max(7)
        .optional(),
      updated_at: DateTime.optional(),
    }),
    example: {
      location: "Port Ellery",
      temp: 27,
      condition: "partly_cloudy",
      high: 30,
      low: 21,
      rain_chance: 40,
      forecast: [
        { day: "Mon", condition: "storm", high: 29, low: 21 },
        { day: "Tue", condition: "clear", high: 31, low: 22 },
      ],
    },
  }),
  def({
    type: "info_tile",
    title: "Info tile",
    category: "info",
    summary: "A small tile: icon, label and a value, optionally a link.",
    use_when: "One fact that isn't a number to chart: next bus, wifi password, room number.",
    size: "s",
    schema: fields({
      label: Short(60),
      value: Short(120),
      icon: Icon.optional(),
      caption: z.string().max(120).optional(),
      url: HttpUrl.optional(),
    }),
    example: { label: "Next bus", value: "4:12 pm", icon: "car", caption: "Stop 8, by the gate" },
  }),
];
