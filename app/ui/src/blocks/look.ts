/** Blocks where one figure is the point: their title is a quiet line above it, not a heading. */
const FIGURES = new Set(["stat", "stat_group", "sparkline", "gauge", "timer", "stopwatch", "countdown", "pomodoro", "counter", "slider", "rating", "weather", "info_tile", "line_chart"]);
export const isFigure = (type: string) => FIGURES.has(type);
