const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
let state = null;
let tickBase = { at: 0, ms: 0 };
let toastTimer = null;

function fmt(ms) {
  const s = Math.floor(ms / 1000);
  const h = String(Math.floor(s / 3600)).padStart(2, "0");
  const m = String(Math.floor((s % 3600) / 60)).padStart(2, "0");
  const ss = String(s % 60).padStart(2, "0");
  return `${h}:${m}:${ss}`;
}

function toast(msg, err = false) {
  const t = $("toast");
  t.textContent = msg;
  t.classList.toggle("err", err);
  t.classList.add("show");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.classList.remove("show"), Math.max(err ? 4200 : 2200, msg.length * 70));
}

function render(s) {
  state = s;
  const b = document.body.classList;
  b.toggle("recording", s.phase === "recording");
  b.toggle("paused", s.phase === "paused");
  b.toggle("busy", s.phase === "starting" || s.phase === "stopping");
  b.toggle("collapsed", !!s.collapsed);

  const active = s.phase === "recording" || s.phase === "paused";
  tickBase = { at: performance.now(), ms: s.elapsed_ms };
  if (!active) $("timer").textContent = fmt(s.phase === "idle" ? 0 : s.elapsed_ms);

  $("status").textContent = {
    idle: s.target ? "ARMED" : "STANDBY",
    starting: "SPOOLING",
    recording: "● REC",
    paused: "PAUSED",
    stopping: "SEALING",
  }[s.phase] || s.phase.toUpperCase();

  const info = $("src-info");
  if (s.target) {
    info.textContent = s.target.label;
    info.title = s.target.label;
    info.classList.add("set");
  } else {
    info.textContent = "NO TARGET";
    info.title = "";
    info.classList.remove("set");
  }

  $("tg-sys").classList.toggle("on", s.sys_audio);
  $("tg-mic").classList.toggle("on", s.mic);
  $("ghost").classList.toggle("on", s.ghost);
  $("ghost").title = s.ghost
    ? "Ghost ON: NEONCAP is hidden from recordings" + (s.remote ? ` and from ${s.remote}` : "") + ". Click to show it."
    : "Ghost OFF: NEONCAP is visible to capture" + (s.remote ? ` (needed to see it over ${s.remote})` : "") + ". Click to hide it from recordings.";
  $("fps30").classList.toggle("on", s.fps === 30);
  $("fps60").classList.toggle("on", s.fps === 60);

  for (const id of ["src-region", "src-window", "src-screen", "tg-sys", "tg-mic", "fps30", "fps60"]) {
    $(id).disabled = s.phase !== "idle";
  }
  $("pause").disabled = !active;
  $("stop").disabled = !active;
  $("pause-txt").textContent = s.phase === "paused" ? "Resume" : "Pause";
  $("pause-ico").innerHTML = s.phase === "paused"
    ? '<path d="M7 5l12 7-12 7z"/>'
    : '<path d="M9 5v14M15 5v14"/>';
  $("last").disabled = !s.last_recording;
  $("rec").title = active ? "Stop and export (Ctrl+Shift+R)" : "Record (Ctrl+Shift+R)";
}

function tick() {
  if (state && state.phase === "recording") {
    $("timer").textContent = fmt(tickBase.ms + (performance.now() - tickBase.at));
  } else if (state && state.phase === "paused") {
    $("timer").textContent = fmt(tickBase.ms);
  }
  requestAnimationFrame(tick);
}

async function call(cmd, args) {
  try {
    return await invoke(cmd, args);
  } catch (e) {
    toast(String(e), true);
    throw e;
  }
}

function setOpts(patch) {
  call("set_options", { opts: { fps: state.fps, sys_audio: state.sys_audio, mic: state.mic, ...patch } });
}

$("src-region").onclick = () => call("begin_select", { mode: "region" });
$("src-window").onclick = () => call("begin_select", { mode: "window" });
$("src-screen").onclick = () => call("begin_select", { mode: "screen" });
$("tg-sys").onclick = () => setOpts({ sys_audio: !state.sys_audio });
$("tg-mic").onclick = () => setOpts({ mic: !state.mic });
$("fps30").onclick = () => setOpts({ fps: 30 });
$("fps60").onclick = () => setOpts({ fps: 60 });
$("rec").onclick = () => call("toggle_record");
$("pause").onclick = () => call("toggle_pause");
$("stop").onclick = () => call("stop_recording");
$("shot").onclick = () => call("screenshot");
$("folder").onclick = () => call("open_folder");
$("last").onclick = () => call("show_export");
$("quit").onclick = () => call("quit_app");
$("ghost").onclick = () => call("set_ghost", { on: !state.ghost });
$("collapse").onclick = () => call("set_collapsed", { collapsed: true });
$("strip").onclick = () => call("set_collapsed", { collapsed: false });

// Snap to the nearest screen edge after the user drags the header.
let dragging = false;
document.querySelector(".head").addEventListener("mousedown", () => { dragging = true; });
window.addEventListener("mouseup", () => {
  if (dragging) {
    dragging = false;
    setTimeout(() => invoke("snap_sidebar").catch(() => {}), 60);
  }
});

listen("state", (e) => render(e.payload));
listen("toast", (e) => toast(e.payload.msg, e.payload.err));

render(await call("get_state"));
requestAnimationFrame(tick);


// ───────────── fit to width ─────────────
// Windows' "Text size" setting (Accessibility) enlarges text in the webview but not the sidebar
// itself, so labels used to spill past the edge. Measure that text scale and zoom the contents just
// enough that everything fits the sidebar's width and height (no zoom when it already fits).
const DESIGN_W = 112;
function textScale() {
  const p = document.createElement("span");
  p.style.cssText = "position:absolute;visibility:hidden;font-size:100px;line-height:1;white-space:nowrap";
  p.textContent = "M";
  document.body.appendChild(p);
  const s = p.getBoundingClientRect().height / 100;
  p.remove();
  return Math.max(1, s);
}
function fitSidebar() {
  const bar = document.getElementById("bar"), fit = document.getElementById("fit");
  if (!bar || !fit || bar.offsetParent === null && getComputedStyle(bar).display === "none") return;
  let z = Math.min(1, innerWidth / DESIGN_W / textScale());
  fit.style.zoom = z;
  // then make sure it fits the height too
  for (let i = 0; i < 3; i++) {
    const room = bar.clientHeight - 18, need = fit.getBoundingClientRect().height;
    if (need <= room || need <= 0) break;
    z = z * room / need;
    fit.style.zoom = z;
  }
}
window.addEventListener("resize", fitSidebar);
new MutationObserver(fitSidebar).observe(document.body, { attributes: true, attributeFilter: ["class"] });
fitSidebar();
setTimeout(fitSidebar, 300);
