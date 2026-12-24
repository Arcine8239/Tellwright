// A-a: apply the stored theme (whisper.theme) before the first paint, so the window opens on the
// right ground. Runs before any app script; src/lib/utils/theme.ts keeps the key in step.
(function () {
  try {
    var theme = localStorage.getItem("whisper.theme");
    if (theme === "light" || theme === "dark") document.documentElement.dataset.theme = theme;
  } catch (e) {
    // No storage: the OS scheme decides, as the "system" theme does.
  }
})();
