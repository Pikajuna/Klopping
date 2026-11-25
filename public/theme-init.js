// Apply the saved color scheme before React mounts so there is no theme flash.
// Kept as a file (not an inline script) so the Content Security Policy can forbid inline scripts.
try {
  var stored = localStorage.getItem("color-scheme");
  var scheme = stored === "light" || stored === "dark" ? stored : "dark";
  var meta = document.querySelector('meta[name="color-scheme"]');
  if (meta) meta.content = scheme;
  document.documentElement.dataset.theme = scheme;
} catch (e) {}
