// Starts the engine for a page built with caney, in multi-view mode when measured to work, so that a window the app opens in
// the browser is another view of the running app (caney's WindowsHost.run reads what this leaves on `window`).
(function () {
  // The shims a pop-up view needs were measured in Chromium (Chrome, Edge), Gecko (Firefox) and WebKit (Safari on a Mac).
  // Chromium reports "Chromium" through `navigator.userAgentData`. Gecko has no `userAgentData` and is recognised by
  // `window.mozInnerScreenX` and `-moz-orient`. Safari has none either and is recognised by the `safari` object, a
  // `GestureEvent`, no `TouchEvent` and no touch points. Safari of an iPhone or iPad has touch and no `safari` object, though an
  // iPad's names itself a Mac's: a window is a tab there and its keyboard was not measured, so it stays one view.
  const measuredEngines = ["Chromium", "Gecko", "WebKit"];
  const knownOptions = ["viewsReason", "config", "engines", "engineFiles", "monospace"];
  // How long the first frame waits for the monospace face once the engine is ready. Its files were asked as the engine's
  // were, so they are mostly there; one later than this is taken in as it comes, and the text is laid out again.
  const faceWait = 500;

  // The engine's own files come from the build: CanvasKit from `canvaskit/` and the fonts for glyphs the app's fonts lack from
  // `assets/fonts/fallback/`, both below `<base href>`, so a network reaching nothing but the page's server still paints.
  // `engineFiles: "cdn"` opts into Flutter's CDN defaults.
  function engineSettings(files) {
    if (files === "cdn") return {};
    if (files !== undefined && files !== "build") {
      throw new Error(`Unknown caneyStart engineFiles: ${JSON.stringify(files)} (use "build" or "cdn")`);
    }
    return {
      canvasKitBaseUrl: new URL("canvaskit/", document.baseURI).href,
      fontFallbackBaseUrl: new URL("assets/fonts/fallback/", document.baseURI).href,
    };
  }

  // The monospace face `dart run caney:fonts` puts into the build: the bytes of those of its files that loaded. caney's
  // Dart takes them from `window.caneyMonospace` and gives them the family `monospace`, which a page has not.
  async function monospaceFace() {
    const failed = [];
    const files = await Promise.all(
      ["regular.ttf", "bold.ttf"].map(async (name) => {
        try {
          const response = await fetch(new URL(`assets/fonts/monospace/${name}`, document.baseURI));
          if (!response.ok) throw new Error(`HTTP ${response.status}`);
          const bytes = new Uint8Array(await response.arrayBuffer());
          // TrueType or OpenType by its first bytes: a server may answer a missing file with the page itself.
          const mark = String.fromCharCode(...bytes.subarray(0, 4));
          if (!["\0\x01\0\0", "OTTO", "true"].includes(mark)) throw new Error("not a font");
          return bytes;
        } catch (error) {
          failed.push(`${name}: ${error.message}`);
          return null;
        }
      }),
    );
    if (failed.length > 0) {
      console.warn(`caney: the monospace face did not load (${failed.sort().join(", ")}); \`dart run caney:fonts\` puts it in web/`);
    }
    return files.filter((bytes) => bytes !== null);
  }

  // Where the start has got to, for the splash (caney_splash.js): "script", "engine" and "app", or "failed".
  function reached(stage) {
    window.dispatchEvent(new CustomEvent("caney-load", { detail: stage }));
  }

  // Why this page starts no views, or null when it does. `caneyViewsReason` leaves it for the app (caney's WebWindowFallback):
  // app reason, "frame", "engine" (not on the list, or no `window.open`), else "views".
  function viewsReason(options) {
    if (typeof options.viewsReason === "function") {
      const reason = options.viewsReason();
      if (reason !== null && reason !== undefined) return reason;
    }
    if (window.top !== window) return "frame";
    if (typeof window.open !== "function") return "engine";
    const asked = new URLSearchParams(location.search).get("caney_windows");
    if (asked === "views") return null;
    const engines = Array.isArray(options.engines) ? options.engines : measuredEngines;
    const brands = (navigator.userAgentData?.brands ?? []).map((each) => each.brand);
    if (typeof window.mozInnerScreenX === "number" && CSS?.supports?.("-moz-orient", "vertical")) {
      brands.push("Gecko");
    }
    if (
      typeof window.safari === "object" &&
      typeof window.GestureEvent === "function" &&
      typeof window.TouchEvent === "undefined" &&
      navigator.maxTouchPoints === 0
    ) {
      brands.push("WebKit");
    }
    return brands.some((each) => engines.includes(each)) ? null : "engine";
  }

  // Starts the engine and resolves once the app's view is added; rejects with what failed in the chain it waits on itself (the
  // option check, the loader, `initializeEngine`, `runApp`, `addView`). A script that fails to load never reaches this chain: the
  // loader does not settle then, and the splash's slow words are what a person sees.
  async function start(opts) {
    for (const key of Object.keys(opts)) {
      if (!knownOptions.includes(key)) {
        throw new Error(`Unknown caneyStart option: ${key}`);
      }
    }
    const settings = { ...engineSettings(opts.engineFiles), ...opts.config };
    if (opts.monospace !== undefined && typeof opts.monospace !== "boolean") {
      throw new Error(`Unknown caneyStart monospace: ${JSON.stringify(opts.monospace)} (use true or false)`);
    }
    // Asked for here, so that it arrives beside the engine.
    const face = opts.monospace ? monospaceFace() : undefined;
    window.caneyMonospace = face;

    await new Promise((resolve, reject) => {
      _flutter.loader
        .load({
          config: settings,
          onEntrypointLoaded: async (initializer) => {
            try {
              reached("script");
              const reason = viewsReason(opts);
              const views = reason === null;
              window.caneyViewsReason = reason ?? "views";
              const engine = await initializer.initializeEngine({ ...settings, multiViewEnabled: views });
              reached("engine");
              if (face) {
                await Promise.race([face, new Promise((done) => setTimeout(done, faceWait))]);
              }
              // The app's main() runs inside runApp() and reads this; the engine's handle exists only once it returns.
              window.caneyMultiView = views;
              const app = await engine.runApp();
              reached("app");
              if (views) {
                // The page's own view fills the window; the app's windows are views added to the documents of the browser windows it opens.
                const host = document.createElement("div");
                host.style.cssText = "position:fixed;inset:0";
                document.body.append(host);
                window.caneyMainView = app.addView({ hostElement: host });
                window.caneyApp = app;
              }
              resolve();
            } catch (error) {
              reject(error);
            }
          },
        })
        .catch(reject);
    });
  }

  // The promise it returns rejects with what failed, and the splash is told ("failed"). The error is not logged here: the browser
  // reports a rejection nobody handles, once, as it would any, and an app that handles the promise reports nothing.
  function caneyStart(options) {
    const started = start(options ?? {});
    started.catch(() => reached("failed"));
    return started.then((value) => value);
  }

  window.caneyStart = caneyStart;
})();
