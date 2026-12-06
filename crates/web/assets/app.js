// microNOTA page script: comfort only, every action also works
// without it (every key follows a link or a form), except setting the clock, which
// needs the browser's time, and INVERT, whose choice lives in this browser.
"use strict";

// INVERT: the page is dark unless this browser asked for light. The button only exists with the
// script, since without it there is nothing to remember the choice.
var root = document.documentElement;
function setTheme(light) {
  root.setAttribute("data-theme", light ? "light" : "dark");
  document.querySelectorAll("button[data-invert]").forEach(function (button) {
    button.setAttribute("aria-pressed", String(light));
  });
}
function toggleTheme() {
  var light = root.getAttribute("data-theme") !== "light";
  setTheme(light);
  try { localStorage.setItem("invert", light ? "1" : "0"); } catch (_) {}
}
var stored = null;
try { stored = localStorage.getItem("invert"); } catch (_) {}
setTheme(stored === "1");
document.querySelectorAll("button[data-invert]").forEach(function (button) {
  button.hidden = false;
  button.addEventListener("click", toggleTheme);
});

// The toast: the page's own notice goes after a while like the device's.
var notice = document.querySelector("main .toast");
if (notice) setTimeout(function () { notice.remove(); }, 4000);

// A link with data-confirm (delete, remove) asks in the page, then posts what its confirmation
// page would have posted: the link's path, its query as fields.
document.addEventListener("click", function (e) {
  var link = e.target.closest ? e.target.closest("a[data-confirm]") : null;
  if (!link || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  if (!window.confirm(link.getAttribute("data-confirm"))) return;
  var url = new URL(link.href, location.href);
  var form = document.createElement("form");
  form.method = "post";
  form.action = url.pathname;
  url.searchParams.forEach(function (value, name) {
    var field = document.createElement("input");
    field.type = "hidden";
    field.name = name;
    field.value = value;
    form.appendChild(field);
  });
  document.body.appendChild(form);
  form.submit();
});

// The edit card: the page's open dialog becomes modal; Escape, Close and the dimmed
// page close it, asking first (data-unsaved) when a field differs from what was saved.
// Close while none differs; Save (moved down, bound to its form) and Cancel while one
// does, the differing fields marked.
var card = document.querySelector("[data-card]");
if (card) {
  var dialog = card.querySelector("dialog");
  var changed = false;
  var differs = function (f) {
    if (f.options) {
      var was = [].map.call(f.options, function (o) { return o.defaultSelected; });
      if (!f.multiple && was.indexOf(true) < 0) was[0] = true;
      return [].some.call(f.options, function (o, i) { return o.selected !== was[i]; });
    }
    if (f.type === "checkbox" || f.type === "radio") return f.checked !== f.defaultChecked;
    return f.value !== f.defaultValue;
  };
  var first = dialog.querySelector("input:not([type=hidden]), textarea, select");
  var form = first && first.form;
  var shutter = card.querySelector("[data-close-card]");
  var cancel = card.querySelector("[data-cancel]");
  var save = form && form.querySelector("button[type=submit]");
  var show = function () {
    changed = false;
    dialog.querySelectorAll("input, textarea, select").forEach(function (f) {
      var d = differs(f);
      f.classList.toggle("changed", d);
      changed = changed || d;
    });
    if (save) save.hidden = cancel.hidden = !(shutter.hidden = changed);
  };
  if (save) {
    form.id = "cardform";
    save.setAttribute("form", form.id);
    shutter.parentNode.insertBefore(save, shutter);
    show();
  }
  var shut = function () {
    if (changed && !window.confirm(card.getAttribute("data-unsaved"))) return;
    location.href = card.getAttribute("data-close");
  };
  dialog.addEventListener("input", show);
  dialog.addEventListener("submit", function () { changed = false; });
  card.addEventListener("click", function (e) {
    var hit = e.target.closest ? e.target.closest("a.backdrop, .closer a") : null;
    if (!hit && e.target !== dialog) return;
    if (hit && (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey)) return;
    e.preventDefault();
    if (hit && hit === cancel) {
      form.reset();
      changed = false;
    }
    shut();
  });
  if (dialog.showModal) {
    var backdrop = card.querySelector("a.backdrop");
    if (backdrop) backdrop.remove();
    dialog.removeAttribute("open");
    dialog.showModal();
    dialog.addEventListener("cancel", function (e) {
      e.preventDefault();
      shut();
    });
  }
}

// The keyboard is the two buttons: ↓/j NEXT and ↑/k previous move the cursor row,
// Enter acts on it (follows its link, submits its form), Esc/Backspace is BACK (the header's
// link), 1…7 follow the rail, Space plays or pauses the memo, i is INVERT. Text fields keep
// their keys; focus is never trapped.
var cursor = -1;
function rows() {
  return Array.prototype.slice.call(document.querySelectorAll("main .row"));
}
function moveCursor(step) {
  var all = rows();
  if (!all.length) return;
  all.forEach(function (row) { row.classList.remove("cur"); });
  if (cursor < 0 || cursor >= all.length) cursor = step > 0 ? -1 : all.length;
  cursor = (cursor + step + all.length) % all.length;
  all[cursor].classList.add("cur");
  all[cursor].scrollIntoView({ block: "nearest" });
}
function act() {
  var row = rows()[cursor];
  if (!row) return;
  if (row.tagName === "A") return row.click();
  var target = row.tagName === "FORM" ? row : row.querySelector("form, a");
  if (!target) return;
  if (target.tagName === "A") return target.click();
  var button = target.querySelector("button");
  if (button) button.click(); else target.submit();
}
document.addEventListener("keydown", function (e) {
  if (card) return;
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  if (e.target.closest && e.target.closest("input, select, textarea, [contenteditable]")) return;
  var key = e.key;
  if (key === "ArrowDown" || key === "j") moveCursor(1);
  else if (key === "ArrowUp" || key === "k") moveCursor(-1);
  else if (key === "Enter") {
    if (e.target.closest && e.target.closest("a, button")) return;
    act();
  } else if (key === "Escape" || key === "Backspace") {
    var back = document.querySelector("a[data-back]");
    if (back) location.href = back.href;
  } else if (/^[1-7]$/.test(key)) {
    var n = document.querySelector('.rail nav [data-n="' + key + '"]');
    if (n) n.parentNode.click();
  } else if (key === " ") {
    var audio = document.querySelector("audio");
    if (!audio) return;
    if (audio.paused) audio.play(); else audio.pause();
  } else if (key === "i") toggleTheme();
  else return;
  e.preventDefault();
});

// One memo plays at a time.
document.addEventListener("play", function (e) {
  document.querySelectorAll("audio").forEach(function (audio) {
    if (audio !== e.target) audio.pause();
  });
}, true);

// No zone saved yet: preselect the browser's. A name the list does not hold may be
// an alias the device knows; it is offered as it is.
var browserZone = window.Intl ? Intl.DateTimeFormat().resolvedOptions().timeZone : "";
if (browserZone) {
  document.querySelectorAll("select[data-browser]").forEach(function (zone) {
    var known = Array.prototype.some.call(zone.options, function (option) {
      return option.value === browserZone;
    });
    if (!known) zone.add(new Option(browserZone, browserZone));
    zone.value = browserZone;
  });
}

// The clock from this browser.
document.querySelectorAll("form[data-clock]").forEach(function (form) {
  form.hidden = false;
  form.addEventListener("submit", function () {
    form.elements.utc.value = String(Date.now());
  });
});

var weekGrid = document.querySelector(".cal[data-monday]");
// The week keeps its place over the reload a drop or its Undo causes: the scroll,
// counted from the grid (the Undo bar above it comes and goes), waits in sessionStorage for the
// next load of the same week, once, if it is recent.
var gridTop = function () { return weekGrid.getBoundingClientRect().top + scrollY; };
var keepPlace = function () {
  try {
    sessionStorage.setItem("place", [weekGrid.getAttribute("data-monday"), scrollY - gridTop(), Date.now()].join(" "));
  } catch (_) {}
};
if (weekGrid) {
  var place = [];
  try {
    place = (sessionStorage.getItem("place") || "").split(" ");
    sessionStorage.removeItem("place");
  } catch (_) {}
  if (place[0] === weekGrid.getAttribute("data-monday") && Math.abs(Date.now() - place[2]) < 30000) {
    scrollTo(0, gridTop() + +place[1]);
  }
  document.addEventListener("submit", function (e) {
    if (e.target.classList && e.target.classList.contains("undobar")) keepPlace();
  });
}
// Drag and drop in the week: comfort on top of the edit card and the move
// endpoints; the numbers come from the grid (data-*). A press that moves less than data-start-px, or
// a touch lifted before data-hold-ms, is a tap and follows its link. An event's body moves, its
// bottom edge (data-resize) resizes, a DUE chip moves to another day. The drop snaps to data-step
// minutes and posts a form to the link's data-move; the redirect shows the page with its toast and Undo.
if (weekGrid && window.PointerEvent) {
  var DAY = 1440;
  var attr = function (el, name) { return el.getAttribute("data-" + name); };
  var step = +attr(weekGrid, "step");
  var held = null;
  var swallow = false;
  // Minutes of a "YYYY-MM-DD[THH:MM]" on a wall clock; only differences are used.
  var minutes = function (text) {
    var p = text.split(/[-T:]/);
    return Date.UTC(+p[0], p[1] - 1, +p[2], +p[3] || 0, +p[4] || 0) / 60000;
  };
  var written = function (min, timed) {
    return new Date(min * 60000).toISOString().slice(0, timed ? 16 : 10);
  };
  var snap = function (min) { return Math.round(min / step) * step; };
  var column = function (d, cell) { return d.cells.indexOf(cell); };

  var reset = function (d) {
    clearTimeout(d.timer);
    d.el.classList.remove("drag");
    if (d.style === null) d.el.removeAttribute("style"); else d.el.setAttribute("style", d.style);
    if (d.over) d.over.classList.remove("over");
  };
  var begin = function () {
    if (!held) return;
    held.on = true;
    held.el.classList.add("drag");
    try { held.el.setPointerCapture(held.id); } catch (_) {}
  };
  var cellAt = function (d, x) {
    var best = null, gap = Infinity;
    d.cells.forEach(function (cell) {
      var r = cell.getBoundingClientRect();
      var away = x < r.left ? r.left - x : x > r.right ? x - r.right : 0;
      if (away < gap) { gap = away; best = cell; }
    });
    return best;
  };

  // The strip over a resizable event's bottom edge shows the dotted line on hover.
  weekGrid.querySelectorAll(".ev[data-resize]").forEach(function (el) {
    el.appendChild(document.createElement("i")).className = "rz";
  });

  weekGrid.addEventListener("pointerdown", function (e) {
    var el = e.target.closest ? e.target.closest("[data-move]") : null;
    if (!el || held || (e.pointerType === "mouse" && e.button !== 0)) return;
    var box = el.getBoundingClientRect();
    var cls = el.parentNode.classList[0];
    held = {
      el: el, id: e.pointerId, x: e.clientX, y: e.clientY, on: false, over: null,
      touch: e.pointerType !== "mouse", style: el.getAttribute("style"), height: box.height,
      edge: el.hasAttribute("data-resize") && e.clientY > box.bottom - Math.min(8, box.height / 3),
      cells: Array.prototype.filter.call(weekGrid.children, function (c) {
        return c.classList.contains(cls) && !c.classList.contains("k");
      })
    };
    if (held.touch) held.timer = setTimeout(begin, +attr(weekGrid, "hold-ms"));
  });

  document.addEventListener("pointermove", function (e) {
    if (!held || e.pointerId !== held.id) return;
    var dx = e.clientX - held.x, dy = e.clientY - held.y;
    if (!held.on) {
      if (Math.hypot(dx, dy) < +attr(weekGrid, "start-px")) return;
      if (held.touch) { clearTimeout(held.timer); held = null; return; }
      begin();
    }
    if (held.edge) {
      held.el.style.height = Math.max(8, held.height + dy) + "px";
      return;
    }
    held.el.style.transform = "translate(" + dx + "px," + dy + "px)";
    var over = cellAt(held, e.clientX);
    if (held.over && held.over !== over) held.over.classList.remove("over");
    held.over = over;
    over.classList.add("over");
  });

  // What the drop changes, as the fields of the move endpoint; null when nothing changes.
  var changes = function (d, e) {
    var el = d.el, start = attr(el, "start");
    var col = column(d, cellAt(d, e.clientX));
    var days = d.edge ? 0 : col - column(d, el.parentNode);
    if (!start) {
      return days ? { date: written(minutes(attr(weekGrid, "monday")) + col * DAY) } : null;
    }
    var end = attr(el, "end"), length = attr(el, "length"), from = minutes(start);
    var raw = (e.clientY - d.y) * 60 / +attr(weekGrid, "hour-px");
    var timed = start.indexOf("T") > 0, fields = { start: start };
    if (d.edge) {
      var was = end ? minutes(end) : from + +length;
      var to = Math.max(snap(was + raw), from + step);
      if (to === was) return null;
      if (end) fields.end = written(to, true); else fields.length = String(to - from);
      return fields;
    }
    var moved = timed ? snap(from + days * DAY + raw) : from + days * DAY;
    if (moved === from) return null;
    fields.start = written(moved, timed);
    if (end) {
      var clock = end.indexOf("T") > 0;
      var shift = clock ? moved - from : (Math.floor(moved / DAY) - Math.floor(from / DAY)) * DAY;
      fields.end = written(minutes(end) + shift, clock);
    } else if (length) fields.length = length;
    return fields;
  };

  document.addEventListener("pointerup", function (e) {
    if (!held || e.pointerId !== held.id) return;
    var d = held;
    held = null;
    clearTimeout(d.timer);
    if (!d.on) return;
    swallow = true;
    setTimeout(function () { swallow = false; }, 60);
    var fields = changes(d, e);
    if (!fields) return reset(d);
    fields.seen = attr(d.el, "seen");
    var form = document.createElement("form");
    form.method = "post";
    form.action = attr(d.el, "move");
    Object.keys(fields).forEach(function (name) {
      var field = document.createElement("input");
      field.type = "hidden";
      field.name = name;
      field.value = fields[name];
      form.appendChild(field);
    });
    document.body.appendChild(form);
    keepPlace();
    form.submit();
  });
  document.addEventListener("pointercancel", function (e) {
    if (!held || e.pointerId !== held.id) return;
    reset(held);
    held = null;
  });
  document.addEventListener("click", function (e) {
    if (!swallow) return;
    swallow = false;
    e.preventDefault();
    e.stopPropagation();
  }, true);
  document.addEventListener("touchmove", function (e) {
    if (held && held.on) e.preventDefault();
  }, { passive: false });
  weekGrid.addEventListener("contextmenu", function (e) { if (held) e.preventDefault(); });
  weekGrid.addEventListener("dragstart", function (e) {
    if (e.target.closest && e.target.closest("[data-move]")) e.preventDefault();
  });
}
