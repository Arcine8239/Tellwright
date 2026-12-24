// Dev-only data for the gallery: full, believable content (thin samples hide layout bugs), then the hard cases.
type Fields = Record<string, unknown>;
export type Sample = { type: string; fields: Fields; size?: "s" | "m" | "l" | "wide" };

/** A dashboard someone would really keep. */
export const HOME_BLOCKS = ["stat_group", "bar_chart", "checklist", "timer", "agenda", "weather", "reminder", "line_chart", "progress", "note", "habit_tracker", "gauge"];

const DAY = 86_400_000;
const HOUR = 3_600_000;
const MIN = 60_000;

export function richSamples(now: number): Record<string, Fields> {
  const iso = (ms: number) => new Date(now + ms).toISOString();
  const day = (n: number) => {
    const d = new Date(now + n * DAY);
    return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
  };
  const month = day(0).slice(0, 7);
  const wd = (n: number) => new Intl.DateTimeFormat("en", { weekday: "short" }).format(new Date(now + n * DAY));
  const run = (n: number, skip: number[]) => Array.from({ length: n }, (_, i) => i).filter((i) => !skip.includes(i)).map((i) => day(-i));
  return {
    text: {
      title: "Trip notes",
      body: "Flights are **booked**: out Monday 07:10, back Friday 18:45. The hotel holds the room until 10pm, so a late landing is fine.\n\n- Pack the charger and the spare battery\n- Print both tickets\n- Ask Tomas for the office wifi\n\nSee the [booking page](https://example.com/booking) for the seat map.",
    },
    heading: { text: "This week", caption: "Three reports due, two of them before Friday lunch" },
    note: { title: "Remember", body: "Framer moved to **Tuesday 3pm**.\nAsk about the oak edge.\nBring the old print.", color: "yellow" },
    quote: { text: "Measure twice, cut once.", author: "Mira Lowell", source: "Workshop notes" },
    callout: { tone: "warning", title: "Report due", body: "The site report is due **tomorrow 9am**. Two of five sections are still empty." },
    code: { title: "Update script", code: "git pull --rebase\nnpm ci\nnpm test -- --maxWorkers=2\nif ($LASTEXITCODE -ne 0) { throw 'tests failed' }\nnpm run build", language: "powershell", filename: "update.ps1" },
    divider: { label: "Later" },
    tags: { title: "Labels", tags: [{ label: "garden" }, { label: "urgent", tone: "danger" }, { label: "two people" }, { label: "delivered", tone: "success" }, { label: "needs a quote", tone: "warning" }, { label: "spring" }] },
    list: { title: "Gift ideas", items: ["Book light for reading in bed", "Merino hiking socks", "Cooking class for two", "The green teapot from the market", "A framed map of the coast walk"] },
    checklist: {
      title: "Shopping",
      items: [
        { text: "Milk, 2 L", done: true },
        { text: "Free-range eggs", done: true },
        { text: "Sourdough from the corner bakery", done: false, due: day(0) },
        { text: "Coriander and two limes", done: false },
        { text: "Dishwasher tablets", done: false, due: day(2) },
        { text: "Birthday candles", done: false },
      ],
    },
    kanban: {
      title: "Studio work",
      columns: [
        { name: "To do", cards: [{ title: "Garden plan write-up", due: day(3) }, { title: "Pick shrubs for the shade", tags: ["garden"] }, { title: "Book the meeting room" }] },
        { name: "Doing", cards: [{ title: "Brochure draft", tags: ["print", "draft 2"], due: day(1) }, { title: "Site report", tags: ["garden"] }] },
        { name: "Done", cards: [{ title: "Logo sketches" }, { title: "Soil test results", tags: ["site"] }] },
      ],
    },
    rich_list: {
      title: "Unread",
      items: [
        { title: "Tomas", detail: "Site visit moved to 5pm, bring boots and the long tape", meta: "16:05", icon: "mail" },
        { title: "Mira Lowell", detail: "Plan comments are up", meta: "Fri", icon: "file", url: "https://example.com/comments" },
        { title: "Lena", detail: "Did you book the table?", meta: "Fri", icon: "phone" },
        { title: "Bank", detail: "A payment of $420 was declined", meta: "Thu", tone: "danger", icon: "alert" },
      ],
    },
    key_value: {
      title: "Port Ellery flight",
      items: [
        { key: "Flight", value: "EX 204" },
        { key: "Departs", value: "Mon 07:10, gate 8" },
        { key: "Seat", value: "14A, window" },
        { key: "Booking ref", value: "X7K2PQ", copyable: true },
        { key: "Bag", value: "1 x 23 kg" },
      ],
    },
    ranked_list: {
      title: "Hours by project",
      items: [
        { label: "Garden plan", value: 14, note: "Report and two drawings" },
        { label: "Brochure", value: 9, note: "Brochure draft" },
        { label: "Logo", value: 6 },
        { label: "Orchard", value: 3 },
      ],
    },
    steps: { title: "Passport renewal", steps: [{ label: "Fill the form", note: "Saved as a draft" }, { label: "Upload a photo" }, { label: "Pay the fee", note: "$346, card only" }, { label: "Book the interview" }], current: 2 },
    table: {
      title: "Laptops under $2,500",
      columns: [
        { key: "name", label: "Model" },
        { key: "price", label: "Price", type: "number", align: "end" },
        { key: "kg", label: "Weight", type: "number", align: "end" },
        { key: "stock", label: "Stock", type: "status" },
        { key: "fit", label: "Match", type: "progress" },
        { key: "url", label: "Shop", type: "link" },
      ],
      rows: [
        { name: "Aero 14", price: 1899, kg: 1.31, stock: "in stock", fit: 92, url: "https://example.com/aero" },
        { name: "Slate 13", price: 1499, kg: 1.18, stock: "low", fit: 84, url: "https://example.com/slate" },
        { name: "Forge 16", price: 2349, kg: 2.1, stock: "out of stock", fit: 61, url: "https://example.com/forge" },
        { name: "Pebble 14", price: 1129, kg: 1.46, stock: "in stock", fit: 47, url: "https://example.com/pebble" },
      ],
    },
    notes_table: { title: "Dates to keep", columns: ["What", "When", "Where"], rows: [["Framer", "Tue 3pm", "The studio"], ["Lena's birthday", "12 Dec", "Dinner at ours"], ["Car service", "Thu 8am", "Drop the keys in the box"]] },
    matrix: {
      title: "Priorities",
      x_label: "Urgent",
      y_label: "Important",
      quadrants: [
        { title: "Do now", items: ["Site report", "Pay the phone bill"], tone: "danger" },
        { title: "Plan", items: ["Orchard project", "Summer stall", "First aid course"] },
        { title: "Quick wins", items: ["Reply to Tomas", "Return the hedge trimmer"] },
        { title: "Drop", items: ["Re-sort photos"] },
      ],
    },
    timer: { label: "Pasta", seconds: 600, started_at: iso(-95_000) },
    reminder: {
      title: "Reminders",
      items: [
        { text: "Take the bins out", due: iso(-20 * MIN), done: false },
        { text: "Email Mira about Friday", due: iso(90 * MIN), done: false },
        { text: "Pay the phone bill", due: iso(3 * DAY), done: false },
      ],
    },
    stopwatch: { label: "Run", elapsed_ms: 754_000, laps: [372_000, 382_000] },
    countdown: { label: "Open studio week", target: iso(12 * DAY + 5 * HOUR) },
    pomodoro: { focus_minutes: 25, break_minutes: 5, rounds: 4, round: 2, phase: "focus", started_at: iso(-7 * MIN) },
    clock: { title: "Team", zones: [{ label: "Tokyo", tz: "Asia/Tokyo" }, { label: "London", tz: "Europe/London" }, { label: "New York", tz: "America/New_York" }] },
    calendar: {
      month,
      events: [
        { date: `${month}-02`, title: "Garden plan due", tone: "warning" },
        { date: `${month}-08`, title: "Open studio week", time: "09:00", tone: "danger" },
        { date: `${month}-12`, title: "Lena's birthday" },
        { date: `${month}-12`, title: "Dinner, table for six", time: "19:00" },
        { date: day(0), title: "Pick up the hire car", time: "15:30" },
        { date: `${month}-28`, title: "Coast walk", tone: "success" },
      ],
    },
    agenda: {
      title: "Today",
      events: [
        { title: "Stand-up", start: iso(-3 * HOUR), end: iso(-2.75 * HOUR) },
        { title: "Garden plan", start: iso(-20 * MIN), end: iso(50 * MIN), location: "S2" },
        { title: "Climbing club", start: iso(4 * HOUR), end: iso(5.5 * HOUR), location: "North hall" },
        { title: "Open studio week", start: iso(4 * DAY), all_day: true },
      ],
    },
    timeline: { title: "Orchard project", items: [{ date: day(-34), title: "Shortlist sites", done: true }, { date: day(-12), title: "First visit", note: "Took photos of the old wall", done: true }, { date: day(6), title: "Site drawings", note: "Second draft to Mira" }, { date: day(41), title: "Submit" }] },
    habit_tracker: { title: "Habits", habits: [{ name: "Read 20 min", days: run(24, [4, 7, 12, 13, 18]) }, { name: "Guitar", days: [1, 2, 4, 6, 11, 15].map((n) => day(-n)) }, { name: "Bed by eleven", days: run(9, []) }] },
    stat: { label: "Savings", value: 2340, unit: "$", delta: 120, delta_label: "this month", trend: [1900, 1980, 2050, 2010, 2110, 2180, 2220, 2340] },
    stat_group: { stats: [{ label: "Meetings this week", value: 12, delta: 3 }, { label: "Sleep", value: 7.5, unit: "h", delta: 0.4 }, { label: "Steps", value: 8412, delta: -900 }, { label: "Water", value: 1.6, unit: "L" }] },
    line_chart: {
      title: "Resting heart rate",
      unit: "bpm",
      area: true,
      series: [{ name: "Rate", points: [64, 63, 65, 62, 61, 62, 60, 59, 61, 60, 58, 57, 59, 58].map((y, i) => ({ x: new Intl.DateTimeFormat("en", { day: "numeric", month: "short" }).format(new Date(now + (i - 13) * DAY)), y })) }],
    },
    bar_chart: { title: "Spoken words", bars: [-6, -5, -4, -3, -2, -1, 0].map((n, i) => ({ label: wd(n), value: [1240, 2310, 860, 3120, 1980, 420, 2684][i] })) },
    donut_chart: { title: "Where the week went", unit: "h", slices: [{ label: "Garden", value: 21 }, { label: "Sport", value: 6.5 }, { label: "Screens", value: 12 }, { label: "Family", value: 9 }] },
    sparkline: { label: "Typing speed", values: [62, 61, 66, 68, 65, 70, 74, 72, 78], value_label: "78 wpm" },
    progress: { title: "Goals", items: [{ label: "Trip fund", value: 640, max: 1000, unit: "$" }, { label: "Book", value: 212, max: 380, unit: "pages" }, { label: "Field hours", value: 100, max: 100, unit: "h" }] },
    gauge: { label: "Disk used", value: 78, unit: "%", warn_at: 75, bad_at: 90 },
    heatmap: { title: "Guitar", unit: "h", days: Array.from({ length: 170 }, (_, i) => ({ date: day(-i), value: [3, 1, 4, 0, 2, 5, 0, 1, 3, 6, 2][(i * 7 + (i >> 2)) % 11]! })) },
    status_list: {
      title: "Orders",
      items: [
        { label: "Headphones", state: "ok", detail: "Delivered", updated_at: iso(-26 * HOUR) },
        { label: "Desk lamp", state: "busy", detail: "Out for delivery", updated_at: iso(-40 * MIN) },
        { label: "Phone case", state: "warn", detail: "Delayed two days" },
        { label: "Keyboard", state: "error", detail: "Payment failed" },
        { label: "Notebook", state: "idle", detail: "Not sent yet" },
      ],
    },
    activity_feed: {
      title: "Studio",
      entries: [
        { at: iso(-4 * MIN), text: "New invoice posted for the garden plan", icon: "wallet" },
        { at: iso(-3 * HOUR), text: "replied about Saturday's site visit", actor: "Tomas", icon: "mail" },
        { at: iso(-26 * HOUR), text: "shared the plant list with the whole crew", actor: "Mira Lowell", icon: "file" },
        { at: iso(-50 * HOUR), text: "Rota changed for next week" },
      ],
    },
    log: {
      title: "Invoice check",
      lines: [
        { at: iso(-5 * MIN), level: "info", text: "Opened ledger.example.com" },
        { at: iso(-5 * MIN + 4000), level: "warn", text: "Login page asked for a code" },
        { at: iso(-4 * MIN), level: "info", text: "Read 6 invoices from the table" },
        { at: iso(-4 * MIN + 900), level: "error", text: "Row 4 had no total" },
        { at: iso(-4 * MIN + 1500), level: "debug", text: "retry 1 of 3" },
      ],
    },
    link: { title: "Van service", url: "https://vans.example.com/rota", description: "Rota, invoices and the notice board" },
    bookmarks: { title: "Research", links: [{ title: "Plant database", url: "https://plants.example.com", note: "Use the studio login" }, { title: "Soil maps", url: "https://papers.example.com/soil" }, { title: "Area calculator", url: "https://graph.example.com" }] },
    image: { src: "https://example.com/diagram.png", alt: "Diagram of the water cycle", caption: "Water cycle, from the field guide" },
    gallery: { title: "Sofas", images: [{ src: "https://example.com/a.jpg", alt: "Option A sofa", caption: "Two-seat, oak legs" }, { src: "https://example.com/b.jpg", alt: "Option B sofa" }, { src: "https://example.com/c.jpg", alt: "Option C sofa" }, { src: "https://example.com/d.jpg", alt: "Option D sofa" }] },
    embed: { url: "https://www.youtube.com/watch?v=example", kind: "video", title: "How bridges carry load", provider: "YouTube", duration: "12:40" },
    file: { name: "Site report.docx", path: "C:\\Users\\me\\Documents\\Whisper\\notes\\Site report.docx", size_bytes: 48213, kind: "Word document" },
    contact: { name: "Mira Lowell", role: "Garden designer", org: "Elmwick Studio", email: "mira@example.com", phone: "+1 555 0142", note: "Best reached at Wednesday lunch" },
    location: { name: "Harbour Hall", address: "12 Example Street, Port Ellery", hours: "Open till 9pm", note: "Park on the harbour side", maps_url: "https://maps.example.com/?q=Harbour" },
    headlines: { title: "Notices", items: [{ title: "Open studio moved to Friday", source: "Studio", at: iso(-2 * HOUR), url: "https://example.com/1" }, { title: "Workshop closes early on Thursday for stocktake", source: "Studio", at: iso(-9 * HOUR) }, { title: "Summer market stalls on sale", source: "Market office", url: "https://example.com/3" }] },
    weather: { location: "Port Ellery", temp: 27, condition: "partly_cloudy", high: 30, low: 21, rain_chance: 40, updated_at: iso(-12 * MIN), forecast: [{ day: wd(1), condition: "storm", high: 29, low: 21 }, { day: wd(2), condition: "clear", high: 31, low: 22 }, { day: wd(3), condition: "clear", high: 33, low: 23 }, { day: wd(4), condition: "rain", high: 26, low: 19 }, { day: wd(5), condition: "cloudy", high: 27, low: 18 }] },
    info_tile: { label: "Next bus", value: "4:12 pm", icon: "car", caption: "Stop 8, by the gate" },
    form: {
      title: "Log a workout",
      fields: [
        { key: "kind", label: "Workout", kind: "select", options: ["Run", "Gym", "Swim"], required: true },
        { key: "minutes", label: "Minutes", kind: "number", placeholder: "45" },
        { key: "notes", label: "Notes", kind: "textarea", placeholder: "How it felt" },
        { key: "again", label: "Remind me tomorrow", kind: "checkbox" },
      ],
      submit_label: "Log it",
      submit_job: "Add a {kind} workout of {minutes} minutes to my workouts table. Notes: {notes}",
    },
    toggles: { title: "Before bed", items: [{ label: "Alarm set", on: true }, { label: "Bag packed", on: false }, { label: "Phone on the charger", on: true }] },
    slider: { label: "Energy today", value: 6, min: 0, max: 10 },
    counter: { label: "Water", value: 5, target: 8, unit: "glasses" },
    rating: { label: "Lasagne recipe", value: 4, note: "Less salt next time" },
    actions: { title: "Ask Tellwright", buttons: [{ label: "Check my invoices", icon: "wallet", job: "Check my email for new invoices" }, { label: "Plan my week", icon: "calendar", job: "Make an agenda of my week from the rota" }, { label: "Tidy downloads", icon: "file", job: "Sort my Downloads folder by type and list what you moved" }] },
    tabs: { title: "Next up", tabs: [{ label: "Garden plan", body: "Report due **Wednesday**. Sections left:\n\n- Method\n- Planting dates" }, { label: "Brochure", body: "Pick six shrubs for the shade." }, { label: "Logo", body: "Nothing due." }] },
    accordion: { title: "Trip", sections: [{ title: "Flights", body: "EX 204, Monday 07:10. Return Friday 18:45.", open: true }, { title: "Hotel", body: "Check in from 2pm" }, { title: "Things to see", body: "The river walk" }] },
  };
}

const LONG = "Pneumonoultramicroscopicsilicovolcanoconiosis and other very long words that a page name can hold";
const DEEP = "https://a-really-long-subdomain.of-a-long-example-domain.example.com/with/a/very/long/path/that/never/ends?and=a&query=string";

/** The hard cases: long words, big and small numbers, everything at its limit, and every clock state. */
export function stressSamples(now: number): Sample[] {
  const iso = (ms: number) => new Date(now + ms).toISOString();
  const many = <T,>(n: number, f: (i: number) => T) => Array.from({ length: n }, (_, i) => f(i));
  return [
    { type: "timer", fields: { label: "Tea", seconds: 180, started_at: iso(-10 * MIN) } },
    { type: "timer", fields: { label: "Long bake, paused", seconds: 9000, paused_remaining: 7265 } },
    { type: "countdown", fields: { label: "Results", target: iso(47 * MIN) } },
    { type: "countdown", fields: { label: "The holiday", target: iso(-3 * DAY) } },
    { type: "stopwatch", fields: { label: "Plank", elapsed_ms: 0, started_at: iso(-42_000) } },
    { type: "pomodoro", fields: { focus_minutes: 25, break_minutes: 5, rounds: 8, round: 5, phase: "break", started_at: iso(-2 * MIN) } },
    { type: "stat", fields: { label: "Company value, all share classes, before the raise", value: 1234567890123, unit: "$", delta: -45_000_000, trend: [9, 8, 7, 7, 3] } },
    { type: "stat", fields: { label: "Status", value: "Waiting for the bank to answer", unit: "" } },
    { type: "gauge", fields: { label: "Memory", value: 97, unit: "%", warn_at: 85, bad_at: 90 } },
    { type: "gauge", fields: { label: "Temperature", value: -4, unit: "°C", min: -20, max: 40 } },
    { type: "counter", fields: { label: "Steps", value: 12000, target: 10000 } },
    { type: "info_tile", fields: { label: LONG.slice(0, 60), value: LONG } },
    { type: "bar_chart", fields: { title: "Profit by month", unit: "$", bars: [["Jan", 420], ["Feb", -180], ["Mar", 260], ["Apr", -90], ["May", 610]].map(([label, value]) => ({ label, value })) } },
    { type: "bar_chart", fields: { title: "Signed, sideways", horizontal: true, bars: [["Rent and utilities for the flat", -940], ["Wages", 1650], ["Food", -310]].map(([label, value]) => ({ label, value })) } },
    { type: "bar_chart", fields: { title: "All below zero", unit: "$", bars: [["Jan", -420], ["Feb", -180], ["Mar", -45]].map(([label, value]) => ({ label, value })) } },
    { type: "bar_chart", fields: { title: "All zero", bars: ["a", "b", "c"].map((label) => ({ label, value: 0 })) } },
    { type: "bar_chart", fields: { title: "Many bars", bars: many(18, (i) => ({ label: `Item ${i + 1}`, value: (i * 37) % 90 })) } },
    {
      type: "line_chart",
      size: "l",
      fields: {
        title: "Five series",
        unit: "h",
        series: many(5, (s) => ({ name: ["Garden", "Sport", "Screens", "Family", "Sleep debt"][s], points: many(12, (i) => ({ x: `w${i + 1}`, y: Math.round((10 + s * 6 + 4 * Math.sin(i / 1.7 + s)) * 10) / 10 })) })),
      },
    },
    { type: "line_chart", fields: { title: "One point", series: [{ name: "Only", points: [{ x: "Mon", y: 5 }] }] } },
    { type: "line_chart", fields: { title: "Below zero", unit: "°C", series: [{ name: "Night", points: [3, -1, -6, -4, 2, 5].map((y, i) => ({ x: `d${i + 1}`, y })) }] } },
    { type: "donut_chart", fields: { title: "Nine slices", slices: many(9, (i) => ({ label: `Part ${i + 1}`, value: 9 - i })) } },
    { type: "donut_chart", fields: { title: "One slice", unit: "h", slices: [{ label: "All of it", value: 4 }] } },
    { type: "checklist", fields: { title: LONG.slice(0, 80), items: [{ text: LONG, done: false, due: iso(0).slice(0, 10) }, { text: DEEP, done: true }] } },
    { type: "key_value", fields: { title: "Long values", items: [{ key: LONG.slice(0, 60), value: DEEP, copyable: true }, { key: "x", value: "y" }] } },
    { type: "status_list", fields: { title: "Long status", items: [{ label: LONG.slice(0, 80), state: "error", detail: "The remote server closed the connection before it sent anything back" }] } },
    { type: "ranked_list", fields: { title: "Text values", items: [{ label: "Northwind 810", value: "$129" }, { label: "Bluebird 920", value: "$154" }, { label: LONG, value: "$1,188.40 with bags" }] } },
    { type: "callout", fields: { tone: "danger", title: "Card declined", body: "The hotel could not take the deposit. **Pay again before 6pm** or the room goes." } },
    { type: "callout", fields: { tone: "success", body: "All five reports are in." } },
    { type: "stat_group", size: "wide", fields: { stats: many(6, (i) => ({ label: ["Revenue", "Costs", "Orders", "Refunds", "New people", "Waiting"][i], value: [1284000, 942100, 18220, 31, 402, "3 days"][i], unit: i < 2 ? "$" : undefined, delta: [4, -2, 12, 3, 0, undefined][i], good: i === 3 ? "down" : "up" })) } },
    { type: "table", size: "wide", fields: { title: "Wide table", columns: many(9, (i) => ({ key: `c${i}`, label: `Column ${i + 1}`, type: i ? "number" : "text", align: i ? "end" : "start" })), rows: many(5, (r) => Object.fromEntries(many(9, (i) => [`c${i}`, i ? r * 1000 + i * 37 : r ? `Row ${r + 1}` : LONG]))) } },
    // Long words beside short columns: the long one gives way.
    { type: "notes_table", fields: { title: "Jobs for the garden", columns: ["What has to happen, in full, with every detail written out", "When"], rows: [["Ask the van service to bring the raised beds, the compost and both ladders to the community garden", "Thursday the 11th, after lunch"], ["https://bookings.garden.example/deliveries/2026/round-4/greenhouse/order-07/confirmation?draft=true", "—"]] } },
    {
      type: "table",
      fields: {
        title: "Deliveries",
        columns: [{ key: "what", label: "What" }, { key: "day", label: "Day", type: "date" }, { key: "time", label: "Time" }, { key: "cost", label: "Cost", type: "number" }, { key: "paid", label: "Paid", type: "check" }],
        rows: [
          { what: "Forty bags of compost for the community garden, left by the side gate", day: `${iso(0).slice(0, 4)}-11-28`, time: "10:30 am", cost: 1146.5, paid: true },
          { what: "Van service", day: `${iso(0).slice(0, 4)}-12-02`, time: "4 pm", cost: 89, paid: false },
        ],
      },
    },
    { type: "notes_table", fields: { title: "أعمال الحديقة", columns: ["المهمة", "الموعد", "المبلغ"], rows: [["اطلب من خدمة النقل إحضار أحواض الزراعة والسماد والسلالم إلى حديقة الحي", "الخميس 8:30", "146.50"], ["סידור הכלים במחסן לפני סוף השבוע", "12:00", "89"]] } },
    { type: "tabs", fields: { title: "Many tabs", tabs: many(8, (i) => ({ label: `Topic ${i + 1}`, body: "Words." })) } },
    { type: "note", fields: { body: "- first\n- second\n\nA much longer line that has to wrap over the ruled paper and still sit on its lines.", color: "blue", accent: "aqua" } },
    { type: "slider", fields: { label: "Volume", value: 0, min: 0, max: 100, accent: "cobalt" } },
    { type: "progress", fields: { title: "Accent, coral", accent: "coral", items: [{ label: "Raised", value: 72, max: 100, unit: "%" }, { label: "Not started", value: 0, max: 10 }] } },
    { type: "heatmap", fields: { title: "Nothing yet, almost", accent: "foam", days: [{ date: iso(-9 * DAY).slice(0, 10), value: 2 }, { date: iso(-2 * DAY).slice(0, 10), value: 5 }] } },
    { type: "quote", fields: { text: "We moved the bench three times before lunch, and once more after it, and only then did anyone sit down on it and say that the first place had been the best one.", author: "Mira Lowell" } },
  ];
}

/** A weekday or a date with a time, in several scripts. */
export const DATES = ["Thu 8:30 am", "Wednesday, 10:30 am", "الخميس 8:30", "יום חמישי 12:00", "木曜日 午前8:30", "วันพฤหัสบดี 8:30", "четверг, 18:30", "गुरुवार 8:30"];
export const DATE_SENTENCE = "Meet the van by the side gate on Thursday 11 June at 8:30 am and bring the list of plants";
/** One table for each, as a column is as wide as its widest cell: once to edit, once to read. */
export const dateSamples = (): Sample[] =>
  DATES.flatMap((date) => [
    { type: "notes_table", fields: { title: "Dates", columns: ["What", "When", "Note"], rows: [["Bring the raised beds and both ladders to the community garden", date, DATE_SENTENCE]] } },
    { type: "table", fields: { title: "Dates", columns: ["What", "When", "Note"].map((label, i) => ({ key: `c${i}`, label })), rows: [{ c0: "Bring the raised beds and both ladders to the community garden", c1: date, c2: DATE_SENTENCE }] } },
  ]);
/** Left-to-right and right-to-left text in the same columns, beside numbers, dates, bars and signs. */
const MIXED = ["Bring both ladders to the community garden before the van comes", "اطلب من خدمة النقل إحضار أحواض الزراعة والسماد إلى حديقة الحي", "Compost", "سماد", "דשא"];
const MIXED_WHEN = ["Thu 8:30 am", "الخميس 8:30", "12:00", "غدا", "—"];
export const mixedSamples = (): Sample[] => [
  { type: "notes_table", fields: { title: "Mixed, to edit", columns: ["What", "الموعد", "Cost"], rows: MIXED.map((what, i) => [what, MIXED_WHEN[i]!, `${i * 146}.50`]) } },
  {
    type: "table",
    size: "wide",
    fields: {
      title: "Mixed, to read",
      columns: [{ key: "what", label: "المهمة" }, { key: "when", label: "When" }, { key: "cost", label: "Cost", type: "number" }, { key: "left", label: "المبلغ", type: "number", align: "end" }, { key: "paid", label: "Paid", type: "check" }, { key: "state", label: "State", type: "status" }, { key: "done", label: "Done", type: "progress" }],
      rows: MIXED.map((what, i) => ({ what, when: MIXED_WHEN[i]!, cost: i * 1146.5, left: 89 - i * 20, paid: i % 2 === 0, state: ["in stock", "متأخر", "low", "paid", "تم"][i]!, done: i * 25 })),
    },
  },
];
