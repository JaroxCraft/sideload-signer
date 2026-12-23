// iPhones and iPads (iPadOS calls itself a Mac with touch). Runs before the first paint, so the
// install buttons are there at once.
if (
  /iPhone|iPad|iPod/.test(navigator.userAgent) ||
  (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1)
)
  document.documentElement.classList.add("on-ios");
