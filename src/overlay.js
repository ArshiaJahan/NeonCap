// Region / window / screen picker + recording wireframe.
// All coordinates handed to Rust are PHYSICAL pixels relative to the monitor's top-left.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const q = new URLSearchParams(location.search);
const MON = Number(q.get("mon"));
const MODE = q.get("mode"); // region | window | screen | show
const MON_X = Number(q.get("mx")) || 0; // monitor origin (physical, virtual-desktop coords)
const MON_Y = Number(q.get("my")) || 0;
const MON_W = Number(q.get("mw")) || Math.round(innerWidth * (window.devicePixelRatio || 1));
const MON_H = Number(q.get("mh")) || Math.round(innerHeight * (window.devicePixelRatio || 1));
// Physical px per CSS px, measured from this overlay itself: it covers exactly the monitor
// (MON_W x MON_H physical). Never assume it equals the display scale: Windows' Text size
// setting also zooms the page (at 140% text, 1 CSS px = 1.4 physical px on a 100% display),
// which used to shift and stretch the frame away from what got recorded.
let SX = MON_W / innerWidth, SY = MON_H / innerHeight;
let showT = null; // show mode: the physical target being framed
// The window is sized to the monitor after the page loads: keep the box on the same physical
// rect when the measured scale changes.
window.addEventListener("resize", () => {
  if (!innerWidth || !innerHeight) return;
  const nx = MON_W / innerWidth, ny = MON_H / innerHeight;
  if (Math.abs(nx - SX) < 1e-6 && Math.abs(ny - SY) < 1e-6) return;
  const p = r && { x: r.x * SX, y: r.y * SY, w: r.w * SX, h: r.h * SY };
  SX = nx;
  SY = ny;
  if (showT) return showMode(showT);
  if (MODE === "screen") r = { x: 0, y: 0, w: innerWidth, h: innerHeight };
  else if (p) r = fromPhys(p);
  draw();
});
const MON_NAME = q.get("mname") || `Display ${MON + 1}`;

const $ = (id) => document.getElementById(id);
const box = $("box"), dims = $("dims"), tools = $("tools"), hint = $("hint");

// rect in CSS px
let r = null;
const fromPhys = (p) => ({ x: p.x / SX, y: p.y / SY, w: p.w / SX, h: p.h / SY });
const even = (v) => Math.max(2, Math.round(v / 2) * 2);
const toPhys = (rc) => {
  // Physical, even-sized, clamped to the monitor
  let x = Math.max(0, Math.round(rc.x * SX));
  let y = Math.max(0, Math.round(rc.y * SY));
  let w = even(rc.w * SX), h = even(rc.h * SY);
  w = Math.min(w, MON_W - x - ((MON_W - x) % 2));
  h = Math.min(h, MON_H - y - ((MON_H - y) % 2));
  return { x, y, w, h };
};

function draw() {
  document.body.classList.toggle("has-box", !!r);
  if (!r) { box.classList.add("hidden"); tools.classList.add("hidden"); return; }
  box.classList.remove("hidden");
  Object.assign(box.style, { left: r.x + "px", top: r.y + "px", width: r.w + "px", height: r.h + "px" });
  const p = toPhys(r);
  dims.textContent = `${p.w} × ${p.h}`;
  if (MODE === "region" && !dragging) {
    tools.classList.remove("hidden");
    const tw = tools.offsetWidth || 220, th = tools.offsetHeight || 42;
    let tx = r.x + r.w - tw, ty = r.y + r.h + 10;
    if (ty + th > innerHeight - 4) ty = r.y + r.h - th - 10;
    if (tx < 4) tx = 4;
    tools.style.left = tx + "px";
    tools.style.top = ty + "px";
  } else {
    tools.classList.add("hidden");
  }
}

// ---------------- region mode ----------------
let dragging = null; // {kind:'new'|'move'|handle, sx, sy, r0}
function regionMode() {
  document.body.classList.add("selecting");
  setHint(`Drag to draw the capture area · <b>Enter</b> lock · <b>Esc</b> / right-click cancel`);
  const rx = q.get("rx");
  if (rx !== null) {
    r = fromPhys({ x: Number(rx), y: Number(q.get("ry")), w: Number(q.get("rw")), h: Number(q.get("rh")) });
  }
  draw();

  window.addEventListener("mousedown", (e) => {
    if (e.button !== 0 || tools.contains(e.target) || hint.contains(e.target)) return;
    const h = e.target.dataset?.h;
    if (h) dragging = { kind: h, sx: e.clientX, sy: e.clientY, r0: { ...r } };
    else if (r && box.contains(e.target)) dragging = { kind: "move", sx: e.clientX, sy: e.clientY, r0: { ...r } };
    else { dragging = { kind: "new", sx: e.clientX, sy: e.clientY }; r = { x: e.clientX, y: e.clientY, w: 0, h: 0 }; }
    $("preset").value = "";
    draw();
  });
  window.addEventListener("mousemove", (e) => {
    if (!dragging) return;
    const dx = e.clientX - dragging.sx, dy = e.clientY - dragging.sy;
    const W = innerWidth, H = innerHeight;
    if (dragging.kind === "new") {
      const x0 = dragging.sx, y0 = dragging.sy;
      const x1 = Math.min(Math.max(e.clientX, 0), W), y1 = Math.min(Math.max(e.clientY, 0), H);
      r = { x: Math.min(x0, x1), y: Math.min(y0, y1), w: Math.abs(x1 - x0), h: Math.abs(y1 - y0) };
    } else if (dragging.kind === "move") {
      const o = dragging.r0;
      r = { ...o, x: Math.min(Math.max(o.x + dx, 0), W - o.w), y: Math.min(Math.max(o.y + dy, 0), H - o.h) };
    } else {
      const o = dragging.r0, k = dragging.kind;
      let { x, y, w, h } = o;
      if (k.includes("e")) w = Math.max(16, Math.min(o.w + dx, W - o.x));
      if (k.includes("s")) h = Math.max(16, Math.min(o.h + dy, H - o.y));
      if (k.includes("w")) { const nx = Math.min(Math.max(o.x + dx, 0), o.x + o.w - 16); w = o.w + (o.x - nx); x = nx; }
      if (k.includes("n")) { const ny = Math.min(Math.max(o.y + dy, 0), o.y + o.h - 16); h = o.h + (o.y - ny); y = ny; }
      r = { x, y, w, h };
    }
    draw();
  });
  window.addEventListener("mouseup", () => {
    if (!dragging) return;
    const wasNew = dragging.kind === "new";
    dragging = null;
    if (wasNew && r && (r.w < 8 || r.h < 8)) r = null; // a click, not a drag
    draw();
  });

  $("preset").onchange = (e) => {
    if (!e.target.value) return;
    const [pw, ph] = e.target.value.split("x").map(Number);
    const w = Math.min(pw / SX, innerWidth), h = Math.min(ph / SY, innerHeight);
    const cx = r ? r.x + r.w / 2 : innerWidth / 2, cy = r ? r.y + r.h / 2 : innerHeight / 2;
    r = {
      w, h,
      x: Math.min(Math.max(cx - w / 2, 0), innerWidth - w),
      y: Math.min(Math.max(cy - h / 2, 0), innerHeight - h),
    };
    draw();
  };
  $("ok").onclick = commitRegion;
  $("cancel").onclick = cancel;
  window.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && r) commitRegion();
    if (e.key === "Escape") cancel();
  });
}

function commitRegion() {
  if (!r) return;
  const p = toPhys(r);
  invoke("set_target", {
    target: { kind: "region", monitor: MON, ...p, label: `${MON_NAME} · ${p.w}×${p.h}`, hwnd: 0 },
  });
}

function cancel() { invoke("cancel_select"); }

function setHint(html) {
  hint.innerHTML = `<span>${html}</span><button class="btn x-btn" id="hint-x">✕ Cancel</button>`;
  const x = document.getElementById("hint-x");
  x.addEventListener("mousedown", (e) => e.stopPropagation());
  x.addEventListener("click", (e) => { e.stopPropagation(); cancel(); });
}
window.addEventListener("contextmenu", (e) => { e.preventDefault(); if (MODE !== "show") cancel(); });

// ---------------- window mode ----------------
async function windowMode() {
  setHint(`Click a window to capture it · <b>Esc</b> cancel`);
  const wins = await invoke("list_windows"); // [{hwnd,title,x,y,w,h}] physical virtual-desktop coords, top-most first
  const local = wins.map((w) => ({
    ...w,
    cx: (w.x - MON_X) / SX, cy: (w.y - MON_Y) / SY, cw: w.w / SX, ch: w.h / SY,
  }));
  const pick = document.createElement("div");
  pick.className = "pick";
  pick.style.display = "none";
  const pd = document.createElement("div");
  pd.className = "dims mono";
  pick.appendChild(pd);
  document.body.appendChild(pick);
  let hit = null;
  window.addEventListener("mousemove", (e) => {
    hit = local.find((w) => e.clientX >= w.cx && e.clientX < w.cx + w.cw && e.clientY >= w.cy && e.clientY < w.cy + w.ch) || null;
    if (!hit) { pick.style.display = "none"; return; }
    pick.style.display = "block";
    Object.assign(pick.style, { left: hit.cx + "px", top: hit.cy + "px", width: hit.cw + "px", height: hit.ch + "px" });
    pd.textContent = `${hit.title.slice(0, 60)} · ${hit.w}×${hit.h}`;
  });
  window.addEventListener("click", (e) => {
    if (!hit || hint.contains(e.target)) return;
    // Clip to this monitor (v1 captures one monitor)
    const x0 = Math.max(hit.x - MON_X, 0), y0 = Math.max(hit.y - MON_Y, 0);
    const x1 = Math.min(hit.x - MON_X + hit.w, MON_W), y1 = Math.min(hit.y - MON_Y + hit.h, MON_H);
    const w = Math.floor((x1 - x0) / 2) * 2, h = Math.floor((y1 - y0) / 2) * 2;
    if (w < 16 || h < 16) return;
    invoke("set_target", {
      target: { kind: "window", monitor: MON, x: x0, y: y0, w, h, label: `▣ ${hit.title}`, hwnd: hit.hwnd },
    });
  });
  window.addEventListener("keydown", (e) => { if (e.key === "Escape") cancel(); });
}

// ---------------- screen mode ----------------
function screenMode() {
  setHint(`Click to capture <b>${MON_NAME}</b> (${MON_W}×${MON_H}) · <b>Esc</b> cancel`);
  r = { x: 0, y: 0, w: innerWidth, h: innerHeight };
  box.style.cursor = "pointer";
  draw();
  window.addEventListener("click", (e) => {
    if (hint.contains(e.target)) return;
    invoke("set_target", {
      target: { kind: "screen", monitor: MON, x: 0, y: 0, w: MON_W - (MON_W % 2), h: MON_H - (MON_H % 2), label: `${MON_NAME} · ${MON_W}×${MON_H}`, hwnd: 0 },
    });
  });
  window.addEventListener("keydown", (e) => { if (e.key === "Escape") cancel(); });
}

// ---------------- show mode (click-through wireframe) ----------------
function showMode(t) {
  document.body.classList.remove("selecting");
  document.body.classList.add("show");
  showT = t;
  r = fromPhys(t);
  // The frame's border sits just outside the capture rect: its inner edge is the boundary.
  // Use the border width as actually drawn (it snaps to whole screen pixels).
  box.classList.remove("hidden");
  const bw = parseFloat(getComputedStyle(box).borderLeftWidth) || 2;
  Object.assign(box.style, {
    left: r.x - bw + "px", top: r.y - bw + "px", width: r.w + 2 * bw + "px", height: r.h + 2 * bw + "px",
  });
  box.classList.remove("hidden");
  dims.textContent = `${t.w} × ${t.h}`;
  // Keep the label on-screen if the frame touches the top edge
  dims.style.top = r.y < 24 ? "6px" : "-22px";
  dims.style.left = r.y < 24 ? "6px" : "-1px";
}

listen("overlay-show", (e) => showMode(e.payload));
function applyPhase(ph) {
  document.body.classList.toggle("rec", ph === "recording" || ph === "starting");
  document.body.classList.toggle("paused", ph === "paused");
}
listen("state", (e) => applyPhase(e.payload.phase));
// The frame window is (re)created after state changes, so read the current phase too.
invoke("get_state").then((s) => applyPhase(s.phase)).catch(() => {});

if (MODE === "region") regionMode();
else if (MODE === "window") windowMode();
else if (MODE === "screen") screenMode();
else if (MODE === "show") {
  showMode({ x: Number(q.get("rx")), y: Number(q.get("ry")), w: Number(q.get("rw")), h: Number(q.get("rh")) });
}
window.focus();
