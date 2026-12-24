// jsdom does not implement scrollIntoView; components that scroll (the chat
// log auto-scrolls to the newest line) would otherwise throw under test.
// Stub it as a no-op so the real behavior is exercised only in a browser.
if (typeof Element !== "undefined" && !Element.prototype.scrollIntoView) {
  Element.prototype.scrollIntoView = function scrollIntoView() {};
}