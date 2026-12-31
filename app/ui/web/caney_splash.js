// The splash of a page built with caney: follows the stages caney_bootstrap.js reports, says so when the start is slow or fails, and
// goes away at the app's first frame.
(function () {
  var splash = document.getElementById("caney-splash");
  if (!splash) return;
  var text = splash.querySelector(".caney-splash-text");
  var stages = ["script", "engine", "app"];
  // The words are the page's (`data-text-script`, `data-text-engine`, `data-text-app`, `data-text-slow`, `data-text-failed`,
  // `data-text-reload`); where it gives none, the text that is there (stages) or these, in Spanish for a page of that `lang`.
  var plain = /^es(-|$)/i.test(document.documentElement.lang)
    ? { loading: "Cargando…", slow: "La app se está tardando más de lo normal.", failed: "No se pudo abrir la app.", reload: "Cargar de nuevo" }
    : { loading: "Loading…", slow: "The app is taking longer than usual to start.", failed: "The app could not start.", reload: "Reload" };
  // The page's first bytes say it in English, unless the app wrote its own there.
  if (text && text.textContent.trim() === "Loading…") text.textContent = plain.loading;
  function words(name) {
    return splash.getAttribute("data-text-" + name) || plain[name] || "";
  }
  // Seconds without a word from the start before it is called slow: `data-slow-seconds`, 20 where the page gives none, 0 for never.
  var seconds = 20;
  var given = splash.getAttribute("data-slow-seconds");
  if (given !== null && given.trim() !== "" && isFinite(Number(given)) && Number(given) >= 0) seconds = Number(given);
  // What the slow words took the place of.
  var before = "";
  var timer = 0;
  var button = null;
  var failed = false;

  function say(message) {
    if (text) text.textContent = message;
  }
  // The button loads the page again; it is made on the first need and shown while the splash is slow or failed.
  function offer() {
    if (!button) {
      button = document.createElement("button");
      button.type = "button";
      button.className = "caney-splash-reload";
      button.addEventListener("click", function () {
        location.reload();
      });
      splash.append(button);
    }
    button.textContent = words("reload");
    button.hidden = false;
    // Only where nothing else of the page has the focus.
    var active = document.activeElement;
    if (!active || active === document.body || active === document.documentElement) button.focus();
  }
  function calm() {
    clearTimeout(timer);
    if (seconds > 0) timer = setTimeout(slow, seconds * 1000);
    if (splash.getAttribute("data-state") === "slow") {
      splash.removeAttribute("data-state");
      say(before);
      if (button) button.hidden = true;
    }
  }
  function slow() {
    if (failed) return;
    before = text ? text.textContent : "";
    splash.setAttribute("data-state", "slow");
    say(words("slow"));
    offer();
  }
  function fail() {
    failed = true;
    clearTimeout(timer);
    splash.setAttribute("data-state", "failed");
    say(words("failed"));
    offer();
  }
  calm();

  // The stage is a number for the style sheet. Any word from the start puts the slow time back.
  window.addEventListener("caney-load", function (event) {
    if (event.detail === "failed") {
      fail();
      return;
    }
    var index = stages.indexOf(event.detail);
    if (index < 0 || failed) return;
    splash.setAttribute("data-stage", String(index + 1));
    var own = splash.getAttribute("data-text-" + stages[index]);
    // Clears the slow words first, so the stage's own are the ones left.
    calm();
    if (own) say(own);
  });
  function remove() {
    clearTimeout(timer);
    splash.classList.add("caney-done");
    // The fade lasts as long as the style sheet says, and nothing waits for the splash to go.
    setTimeout(function () {
      splash.remove();
    }, 200);
  }
  // Captured on the window, since the engine dispatches the event on an element that need not bubble it.
  window.addEventListener("flutter-first-frame", remove, { capture: true, once: true });
})();
