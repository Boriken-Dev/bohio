// The mode and the look of a page built with caney for the first paint: before any of the app runs, caney_splash.css
// draws the splash by what this leaves on <html>. In the head, before that style sheet. The app keeps the mode and the
// look in force (`Appearance`, of package:caney/appearance.dart). Until it has, the page is drawn as it is written: in
// the system's colours, or in those of its own `<html data-caney-mode="dark">` (or "light").
//
// The look's own ground is drawn where the page lists its looks, before this script, in <meta name="caney-looks">:
// [[id, light, dark], ...], the app's default first (`pageWithLookGrounds`, of package:caney/testing.dart).
(function () {
  var root = document.documentElement;
  function kept(name) {
    try {
      return window.localStorage.getItem("caney." + name + ":" + new URL(document.baseURI).pathname);
    } catch (error) {
      return null; // A page that may keep nothing is drawn as it is written.
    }
  }

  var mode = kept("mode");
  if (mode === "light" || mode === "dark") root.setAttribute("data-caney-mode", mode);
  else if (mode === "system") root.removeAttribute("data-caney-mode");

  var listed = document.querySelector('meta[name="caney-looks"]');
  if (!listed) return;
  var looks;
  try {
    looks = JSON.parse(listed.content);
  } catch (error) {
    return;
  }
  var hex = /^#[0-9a-f]{6}$/i;
  if (!Array.isArray(looks) || !looks.length || !looks.every(function (one) {
    return Array.isArray(one) && one.length === 3 && typeof one[0] === "string" &&
      typeof one[1] === "string" && hex.test(one[1]) &&
      typeof one[2] === "string" && hex.test(one[2]);
  })) return;
  var id = kept("look");
  // Only a listed look's colours are drawn, and they are the page's: nothing of what is kept reaches the page.
  var look = looks.find(function (one) { return one[0] === id; }) || looks[0];
  root.style.setProperty("--caney-look-light", look[1]);
  root.style.setProperty("--caney-look-dark", look[2]);
})();
