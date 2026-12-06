// microNOTA page, second script: loaded only by the pages that need it, after
// app.js. Every form it touches works without it; it holds no text.
(function () {
  "use strict";
  // The Outlet group: the audio warning shows while the box is ticked (the server always renders
  // it, so without this script it is simply always there).
  var audio = document.querySelector("[data-outlet-audio]");
  var warn = document.querySelector("[data-outlet-warn]");
  if (audio && warn) {
    var sync = function () { warn.hidden = !audio.checked; };
    audio.addEventListener("change", sync);
    sync();
  }
  // The test's progress page: ask again each second and reload once the answer is no longer the
  // progress page (without this script the page reloads itself every 2 s).
  if (document.querySelector("[data-test-wait]")) {
    var poll = function () {
      var x = new XMLHttpRequest();
      x.open("GET", location.pathname);
      x.onload = function () {
        if (x.responseText.indexOf("data-test-wait") < 0) { location.reload(); }
        else { setTimeout(poll, 1000); }
      };
      x.onerror = function () { setTimeout(poll, 1000); };
      x.send();
    };
    setTimeout(poll, 1000);
  }
  // A new token's copy button (hidden in the markup, so without this script there is none). The
  // label that follows a copy comes from the page: data-done.
  var copy = document.querySelector("[data-copy]");
  var source = copy && document.getElementById(copy.getAttribute("data-copy"));
  if (copy && source && navigator.clipboard) {
    copy.hidden = false;
    copy.addEventListener("click", function () {
      navigator.clipboard.writeText(source.textContent).then(function () {
        copy.textContent = copy.getAttribute("data-done");
      });
    });
  }
  // Import data: the form is hidden in the markup (it needs this script); the file goes to the
  // device as the request body, as JSON, and the answer's message is shown; a file that was
  // accepted goes on to the preview the answer names. The page holds the texts: data-wait and
  // data-failed.
  var imp = document.querySelector("[data-import]");
  var said = document.querySelector("[data-import-result]");
  if (imp && said && typeof fetch === "function") {
    imp.hidden = false;
    imp.addEventListener("submit", function (e) {
      e.preventDefault();
      var file = imp.querySelector("input[type=file]").files[0];
      if (!file) { return; }
      var failed = function () { return { message: said.getAttribute("data-failed") }; };
      said.hidden = false;
      said.textContent = said.getAttribute("data-wait");
      fetch("/data/import", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        credentials: "same-origin",
        body: file
      }).then(function (r) { return r.json().catch(failed); }, failed)
        .then(function (j) {
          said.textContent = j.message;
          if (j.next) { location.href = j.next; }
        });
    });
  }
})();
