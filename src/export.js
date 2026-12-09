const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

let ex = null;       // latest export state from Rust
let duration = 0;    // seconds of the source recording
let opts = { preset: "av1", target_mb: 0 };

const PRESET_NAME = { av1: "AV1 · QUALITY (SVT-AV1)", av1_fast: "AV1 · FAST (GPU)", h264: "H.264 · COMPATIBLE" };

function show(view) {
  for (const v of ["run", "done", "opts", "err"]) $("v-" + v).classList.toggle("on", v === view);
  $("title-txt").textContent = { run: "Optimizing…", done: "Ready to share", opts: "Export options", err: "Something broke" }[view];
}

const mb = (b) => b >= 1e9 ? (b / 1e9).toFixed(2) + " GB" : b >= 1e6 ? (b / 1e6).toFixed(b >= 1e8 ? 0 : 1) + " MB" : (b / 1e3).toFixed(0) + " KB";
const tfmt = (s) => {
  const m = Math.floor(s / 60), r = s - m * 60;
  return `${String(m).padStart(2, "0")}:${r.toFixed(1).padStart(4, "0")}`;
};

function render(s) {
  ex = s;
  if (s.duration_s) duration = s.duration_s;
  if (s.status === "running") {
    show("run");
    $("run-preset").textContent = PRESET_NAME[s.preset] + (s.target_mb ? ` · FIT ${s.target_mb} MB` : "") + (s.pass ? ` · PASS ${s.pass}` : "");
    $("bar").style.width = (s.percent || 0).toFixed(1) + "%";
    $("pct").textContent = (s.percent || 0).toFixed(0) + "%";
    $("speed").textContent = s.speed ? s.speed.toFixed(2) + "× realtime" : "—";
    $("eta").textContent = s.eta_s != null ? "ETA " + Math.ceil(s.eta_s) + " s" : "ETA —";
  } else if (s.status === "done") {
    show("done");
    $("size").textContent = mb(s.size_bytes);
    $("ratio").textContent = s.src_bytes ? `${(s.src_bytes / s.size_bytes).toFixed(1)}× smaller than master (${mb(s.src_bytes)})` : "";
    $("meta").innerHTML = [
      PRESET_NAME[s.preset],
      `${s.width}×${s.height} · ${s.fps} fps`,
      `${tfmt(s.out_duration_s || 0)}`,
      s.encode_s ? `encoded in ${s.encode_s.toFixed(1)} s` : "",
    ].filter(Boolean).join("<br>");
    $("path").textContent = s.out_path;
    const src = convertFileSrc(s.out_path);
    if ($("vid-done").dataset.src !== src) { $("vid-done").src = src; $("vid-done").dataset.src = src; }
    $("path").title = s.out_path;
    $("compat").innerHTML = s.preset === "h264"
      ? "H.264 + AAC plays everywhere: every chat app, browser, phone and TV."
      : "AV1 plays in Discord, Chrome, Edge, Firefox, Android and iPhone 15 Pro / M3 Macs and newer. <b>Sharing to WhatsApp, X, older iPhones or Macs? Re-export as H.264 · Compatible.</b>";
  } else if (s.status === "error") {
    show("err");
    $("err").textContent = s.error || "Unknown error";
  } else if (s.status === "idle" && s.has_source) {
    openOptions();
  }
}

function openOptions() {
  $("vid-done").pause();
  show("opts");
  if (ex && ex.preview_path) {
    const src = convertFileSrc(ex.preview_path);
    if ($("vid").dataset.src !== src) { $("vid").src = src; $("vid").dataset.src = src; }
  }
  updTrim();
}

// ---------- trim ----------
function updTrim(which) {
  let a = Number($("tin").value), b = Number($("tout").value);
  if (a > b - 5) {
    if (which === "in") { a = b - 5; $("tin").value = a; } else { b = a + 5; $("tout").value = b; }
  }
  $("trim-sel").style.left = a / 10 + "%";
  $("trim-sel").style.width = (b - a) / 10 + "%";
  const ti = (a / 1000) * duration, to = (b / 1000) * duration;
  $("tin-l").textContent = tfmt(ti);
  $("tout-l").textContent = tfmt(to);
  $("tlen").textContent = duration ? `${(to - ti).toFixed(1)} s selected` : "";
  const v = $("vid");
  if (which && v.readyState >= 1) v.currentTime = which === "in" ? ti : to;
}
$("tin").oninput = () => updTrim("in");
$("tout").oninput = () => updTrim("out");
$("vid").onloadedmetadata = () => { if (!duration) duration = $("vid").duration; updTrim(); };

// ---------- segmented controls ----------
function seg(id, cb) {
  $(id).addEventListener("click", (e) => {
    const b = e.target.closest("button");
    if (!b) return;
    for (const x of $(id).children) x.classList.toggle("on", x === b);
    cb(b.dataset.v);
  });
}
seg("preset", (v) => (opts.preset = v));
seg("fit", (v) => {
  $("fit-custom").classList.toggle("hidden", v !== "custom");
  opts.target_mb = v === "custom" ? Number($("fit-custom").value) || 0 : Number(v);
});
$("fit-custom").oninput = (e) => (opts.target_mb = Number(e.target.value) || 0);

// ---------- actions ----------
const act = (cmd, args) => invoke(cmd, args).catch((e) => { show("err"); $("err").textContent = String(e); });
$("close").onclick = () => invoke("close_export");
$("open-folder").onclick = () => act("open_folder");
$("cancel").onclick = () => act("cancel_export");
$("copy").onclick = async () => {
  await act("copy_file", { path: ex.out_path });
  $("copy").textContent = "✓ Copied — paste anywhere";
  setTimeout(() => ($("copy").textContent = "⧉ Copy file"), 2500);
};
$("reveal").onclick = () => act("reveal_file", { path: ex.out_path });
$("play").onclick = () => act("open_file", { path: ex.out_path });
$("redo").onclick = openOptions;
$("vid-done").onclick = () => $("play").click();
$("retry").onclick = openOptions;
$("back").onclick = () => (ex && ex.out_path ? show("done") : invoke("close_export"));
$("go").onclick = () => {
  const a = Number($("tin").value) / 1000, b = Number($("tout").value) / 1000;
  const trim_in = a > 0 ? a * duration : null;
  const trim_out = b < 1 ? b * duration : null;
  act("start_export", { opts: { preset: opts.preset, target_mb: opts.target_mb || null, trim_in, trim_out } });
};
window.addEventListener("keydown", (e) => { if (e.key === "Escape") invoke("close_export"); });

listen("export", (e) => render(e.payload));
render(await invoke("get_export_state"));
