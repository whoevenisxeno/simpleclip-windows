"use strict";
// Everything from the vault is put on the page as text, never as HTML.

const FILES = "Other files";
const $ = (s) => document.querySelector(s);

const memory = {
  get(key, or) { try { return localStorage.getItem(`sc.${key}`) ?? or; } catch { return or; } },
  set(key, value) { try { localStorage.setItem(`sc.${key}`, value); } catch { /* private window */ } },
};

function h(tag, props, ...kids) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props || {})) {
    if (value == null || value === false) continue;
    if (key.startsWith("on")) el.addEventListener(key.slice(2), value);
    else if (key === "class") el.className = value;
    else el.setAttribute(key, value === true ? "" : value);
  }
  el.append(...kids.flat().filter((k) => k != null && k !== false && k !== ""));
  return el;
}

function icon(name) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("class", "ic");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(ns, "use");
  use.setAttribute("href", `#i-${name}`);
  svg.append(use);
  return svg;
}

const stack = (cls, front) => h("div", { class: `stack ${cls}` }, h("i", { class: "l b2" }), h("i", { class: "l b1" }), front);

let toastTimer;
function toast(text) {
  const el = $("#toast");
  // An open dialog covers the page, so the note has to be inside it.
  ($("#watch").open ? $("#watch") : document.body).append(el);
  el.textContent = text;
  requestAnimationFrame(() => el.classList.add("on"));
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.remove("on"), 3200);
}

// -- words ---------------------------------------------------------------

function sizeText(n) {
  if (n < 1e3) return `${n} B`;
  if (n < 1e6) return `${(n / 1e3).toFixed(0)} KB`;
  if (n < 1e9) return `${(n / 1e6).toFixed(1)} MB`;
  return `${(n / 1e9).toFixed(1)} GB`;
}

// Not "hover: none": some phones with a pen say they can hover.
const touch = matchMedia("(pointer: coarse)").matches;
const pad = (n) => String(n).padStart(2, "0");

function clock(seconds) {
  const s = Math.max(0, Math.floor(seconds || 0));
  const m = Math.floor(s / 60);
  return s >= 3600 ? `${Math.floor(m / 60)}:${pad(m % 60)}:${pad(s % 60)}` : `${m}:${pad(s % 60)}`;
}

function midnight(back = 0) {
  const d = new Date();
  d.setHours(0, 0, 0, 0);
  d.setDate(d.getDate() - back);
  return d.getTime() / 1000;
}

function when(ts) {
  const d = new Date(ts * 1000);
  let day = d.toLocaleDateString("en-GB", { weekday: "short", day: "numeric", month: "short", year: "numeric" }).replace(",", "");
  if (ts >= midnight() && ts < midnight(-1)) day = "Today";
  else if (ts >= midnight(1) && ts < midnight()) day = "Yesterday";
  return `${day} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

const amount = (n, one, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
const total = (items) => items.reduce((sum, i) => sum + i.size, 0);
const counted = (items) => `${amount(items.length, "clip")} \u2022 ${sizeText(total(items))}`;
const capital = (s) => s.charAt(0).toUpperCase() + s.slice(1);

// The app's own rules for names it made itself: sc-<game>-<date>-<time>.
const stemOf = (name) => (name.includes(".") ? name.slice(0, name.lastIndexOf(".")) : name);
const ownName = (stem) => stem === "sc" || stem.startsWith("sc-");
function gameOf(stem) {
  if (!ownName(stem)) return "Other";
  const parts = stem.split("-").slice(1);
  while (parts.length && /^(\d+|\d+mb|trim.*)$/.test(parts[parts.length - 1])) parts.pop();
  return capital(parts.join(" ")) || "Desktop";
}

// -- the vault -----------------------------------------------------------

class SignedOut extends Error {}

async function ask(path, body) {
  let answer;
  try {
    answer = await fetch(path, body === undefined ? {} : {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body),
    });
  } catch { throw new Error("The vault can't be reached. Check your connection."); }
  const value = await answer.json().catch(() => ({}));
  if (answer.ok) return value;
  const text = `${capital(value.error || "the vault did not answer")}.`;
  throw answer.status === 401 ? new SignedOut(text) : new Error(text);
}

const parentOf = (path) => path.slice(0, path.lastIndexOf("/"));
const link = (path) => `#/${path.split("/").map(encodeURIComponent).join("/")}`;
const fileUrl = (path) => `/v1/file?path=${encodeURIComponent(path)}`;
const viewUrl = (clip) => `${fileUrl(clip.path)}&view=1&v=${clip.sha}`;
const thumbUrl = (clip) => `/v1/thumb?path=${encodeURIComponent(clip.path)}&v=${clip.sha}`;

const vault = { info: null, key: false, clips: [], files: [], folders: [], raw: "", at: 0 };

function read(place, e) {
  const path = `${place}/${e.path}`;
  const stem = stemOf(e.name);
  const meta = e.meta || {};
  const game = meta.game || gameOf(stem);
  return {
    path, place, game, name: e.name, size: e.size, sha: e.sha, thumb: e.thumb, seconds: e.seconds,
    folder: parentOf(path), owner: e.owner, ts: meta.taken || e.added, note: meta.note || "", tags: meta.tags || [], mine: e.can_change,
    title: ownName(stem) ? game : stem,
    picture: /\.(png|jpe?g)$/i.test(e.name),
  };
}

/** Returns true if anything changed since last time. */
async function load() {
  const [info, account] = await Promise.all([ask("/v1/info"), ask("/v1/web/account")]);
  const places = info.role === "viewer" ? ["shared"] : ["shared", "mine"];
  const lists = await Promise.all(places.map((p) => ask(`/v1/all?path=${p}`)));
  const raw = JSON.stringify([info, lists]);
  vault.at = Date.now();
  vault.key = account.how === "key";
  if (raw === vault.raw) return false;
  Object.assign(vault, { info, raw, clips: [], files: [], folders: [] });
  places.forEach((place, n) => {
    for (const e of lists[n].entries) {
      const kept = e.path === FILES || e.path.startsWith(`${FILES}/`);
      if (!e.dir) (kept || e.other ? vault.files : vault.clips).push(read(place, e));
      else if (!kept) vault.folders.push(`${place}/${e.path}`);
    }
  });
  const order = (a, b) => b.ts - a.ts || a.path.localeCompare(b.path);
  vault.clips.sort(order);
  vault.files.sort(order);
  return true;
}

// -- the page ------------------------------------------------------------

const PLACES = { shared: "Shared", mine: "My folder", files: FILES, settings: "Settings" };
const words = (a, b) => a.localeCompare(b, undefined, { numeric: true, sensitivity: "base" });
const newest = (a, b) => b.ts - a.ts;
// Each way to sort, for clips and for folders. The arrow turns it round.
const SORTS = {
  date: ["Date", newest, newest],
  name: ["Name", (a, b) => words(a.title, b.title), (a, b) => words(a.name, b.name)],
  size: ["Size", (a, b) => b.size - a.size, (a, b) => b.size - a.size],
  game: ["Game", (a, b) => words(a.game, b.game), (a, b) => words(a.name, b.name)],
  person: ["Person", (a, b) => words(a.owner, b.owner), (a, b) => words(a.name, b.name)],
};
const view = { place: "shared", folder: "shared", sort: memory.get("sort", "date"), back: memory.get("back", "") === "1", only: null, search: "", shown: [] };

const inside = (folder) => (item) => item.folder === folder || item.folder.startsWith(`${folder}/`);

function drawSide() {
  const { info } = vault;
  const count = (place) => vault.clips.filter((c) => c.place === place).length;
  const rows = [["shared", "clips", count("shared")]];
  if (info.role !== "viewer") rows.push(["mine", "person", count("mine")]);
  if (vault.files.length) rows.push(["files", "files", vault.files.length]);
  rows.push(["settings", "settings"]);
  $("#nav").replaceChildren(...rows.map(([place, glyph, n]) => h("a", {
    class: "nav", href: `#/${place}`, "aria-current": view.place === place && "page",
  }, icon(glyph), PLACES[place], n != null && h("em", {}, String(n)))));
  $("#vault-name").textContent = info.name;
  document.title = info.name;
  const share = info.quota ? info.used / info.quota : 0;
  const lit = info.used ? Math.min(15, Math.max(1, Math.round(share * 15))) : 0;
  $("#meter").replaceChildren(...Array.from({ length: 15 }, (_, n) => h("i", { class: n < lit && "on" })));
  $("#space").textContent = `${sizeText(info.used)} of ${sizeText(info.quota).replace(".0", "")} used`;
  $("#who").textContent = info.user;
}

function thumb(clip) {
  const box = h("span", { class: "thumb" }, icon("clips"));
  if (clip?.thumb) {
    box.append(h("img", { src: thumbUrl(clip), alt: "", loading: "lazy", decoding: "async", onerror: (e) => e.target.remove() }));
  }
  return box;
}

function dot(tag) {
  const el = h("i", { class: "dot" });
  el.style.background = `rgb(${tag.color.map(Number).join(" ")})`;
  return el;
}

function detail(item) {
  return h("span", { class: "dim" }, [when(item.ts), sizeText(item.size), item.place === "shared" && item.owner].filter(Boolean).join(" \u2022 "));
}

function card(clip) {
  const pic = thumb(clip);
  if (!clip.picture) pic.append(h("span", { class: "go" }, icon("play")));
  if (clip.seconds) pic.append(h("span", { class: "len" }, clock(clip.seconds)));
  return h("a", { class: "clip", href: link(clip.path) }, pic, h("b", {}, clip.title), detail(clip),
    clip.tags.length > 0 && h("span", { class: "tags" }, clip.tags.map((t) => h("span", {}, dot(t), t.name))));
}

/** A folder with what it holds. It is as new as its newest clip. */
function folderOf(path) {
  const clips = vault.clips.filter(inside(path));
  return { path, clips, name: path.split("/").pop(), ts: clips[0]?.ts || 0, size: total(clips) };
}

function folderCard({ path, clips, name }) {
  const front = thumb(clips.find((c) => c.thumb));
  front.classList.add("front");
  return h("a", { class: "clip folder", href: link(path) }, stack("", front), h("b", {}, name),
    h("span", { class: "dim" }, clips.length ? counted(clips) : "Empty"));
}

function section(title, hint, content) {
  return h("section", { class: "group" }, h("header", {}, h("h2", {}, title), h("span", { class: "dim" }, hint)), content);
}

const grid = (cards) => h("div", { class: "grid" }, cards);

function empty(title, text, ...more) {
  return h("div", { class: "none" }, stack("", h("div", { class: "front" })), h("h2", {}, title), h("p", {}, text), more);
}

/** The part below the search box, redrawn while typing. */
function drawResults() {
  const box = $("#results");
  if (!box) return;
  const wanted = view.search.toLowerCase().split(/\s+/).filter(Boolean);
  const matches = (c) => {
    const text = [c.title, c.name, c.game, c.owner, c.note, c.folder, ...c.tags.map((t) => t.name)].join(" ").toLowerCase();
    return wanted.every((w) => text.includes(w));
  };
  const all = vault.clips.filter(inside(view.folder));
  const uses = new Map();
  for (const tag of all.flatMap((c) => c.tags)) uses.set(tag.name, { tag, n: (uses.get(tag.name)?.n || 0) + 1 });
  if (!uses.has(view.only)) view.only = null;
  // A search or a tag looks through the folders below as well.
  const deep = wanted.length > 0 || view.only !== null;
  const [, byClip, byFolder] = SORTS[view.sort];
  const sorted = (items, by) => items.sort((a, b) => (by(a, b) || newest(a, b)) * (view.back ? -1 : 1));
  const found = sorted(all.filter((c) => (deep ? !view.only || c.tags.some((t) => t.name === view.only) : c.folder === view.folder) && matches(c)), byClip);
  const folders = deep ? [] : sorted(vault.folders.filter((f) => parentOf(f) === view.folder).map(folderOf), byFolder);
  const out = [];
  view.shown = found;

  if (uses.size) {
    const chip = (label, value) => h("button", {
      class: "chip", "aria-pressed": String(view.only === value), onclick: () => { view.only = value; drawResults(); },
    }, label);
    out.push(h("div", { class: "chips", role: "group", "aria-label": "Show one tag" }, chip("All", null),
      [...uses.values()].sort((a, b) => b.n - a.n).map(({ tag, n }) => { const el = chip(`${tag.name} ${n}`, tag.name); el.prepend(dot(tag)); return el; })));
  }
  if (folders.length) out.push(section("Folders", amount(folders.length, "folder"), grid(folders.map(folderCard))));
  if (found.length) out.push(section(deep ? "Found" : "Clips", counted(found), grid(found.map(card))));
  else if (wanted.length) {
    out.push(empty("Nothing found", `No clip here matches "${view.search.trim()}".`, h("button", {
      class: "btn",
      onclick: () => { view.search = ""; $("#search").value = ""; $("#search").focus(); drawResults(); },
    }, "Clear search")));
  } else if (!folders.length) {
    let text = "Send a clip to the vault from SimpleClip and it shows up here.";
    if (view.place === "mine") text = "Only you see this folder here. Send a clip to it from SimpleClip and it shows up.";
    else if (vault.info.role === "viewer") text = "When someone adds a clip it shows up here.";
    out.push(empty("No clips here yet", text));
  }
  box.replaceChildren(...out);
}

function heading(title, hint, crumb) {
  const refresh = h("button", {
    class: "btn sq", title: "Refresh", "aria-label": "Refresh",
    onclick: async () => {
      refresh.disabled = true;
      if (await update()) toast("Up to date");
      refresh.disabled = false;
    },
  }, icon("refresh"));
  return h("div", { class: "top" }, h("div", {}, crumb, h("h1", {}, title), h("span", { class: "dim" }, hint)), refresh);
}

function drawClips() {
  const parts = view.folder.split("/");
  const crumb = parts.length > 1 && h("nav", { class: "crumb", "aria-label": "Folder" }, parts.slice(0, -1).flatMap((part, n) => [
    n > 0 && h("span", {}, "/"), h("a", { href: link(parts.slice(0, n + 1).join("/")) }, n ? part : PLACES[part]),
  ]));
  const modes = Object.keys(SORTS).filter((key) => key !== "person" || view.place === "shared");
  if (!modes.includes(view.sort)) view.sort = "date";
  const flip = h("button", { class: "btn sq flip", title: "Reverse the order", "aria-label": "Reverse the order", onclick: () => sortBy(view.sort, !view.back) }, icon("down"));
  const seg = h("div", { class: "seg", role: "group", "aria-label": "Sort by" }, modes.map((key) => h("button", {
    "data-sort": key, onclick: () => sortBy(key, view.sort === key && !view.back),
  }, SORTS[key][0])));
  const sortBy = (sort, back) => {
    Object.assign(view, { sort, back });
    memory.set("sort", sort);
    memory.set("back", back ? "1" : "");
    for (const b of seg.children) b.setAttribute("aria-pressed", String(b.dataset.sort === sort));
    flip.setAttribute("aria-pressed", String(back));
    if ($("#results")) drawResults();
  };
  sortBy(view.sort, view.back);
  const search = h("input", {
    class: "field", id: "search", type: "search", placeholder: "Search", "aria-label": "Search clips", value: view.search, autocomplete: "off",
    oninput: () => { view.search = search.value; drawResults(); },
  });
  $("#main").replaceChildren(
    heading(parts.length > 1 ? parts[parts.length - 1] : PLACES[view.place], counted(vault.clips.filter(inside(view.folder))), crumb),
    h("div", { class: "tools" }, h("div", { class: "find" }, icon("search"), search), h("div", { class: "sort" }, seg, flip)),
    h("div", { id: "results" }));
  drawResults();
}

function drawFiles() {
  const groups = new Map();
  for (const file of vault.files) {
    const [place, ...rest] = file.folder.split("/");
    if (rest[0] === FILES) rest.shift();
    const key = [PLACES[place], ...rest].join(" / ");
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(file);
  }
  const row = (f) => h("div", { class: "item" }, icon("files"), h("div", {}, h("b", {}, f.name), detail(f)),
    h("a", { class: "btn sq", href: fileUrl(f.path), download: f.name, title: "Download", "aria-label": `Download ${f.name}` }, icon("download")));
  const rows = [...groups].sort((a, b) => a[0].localeCompare(b[0]));
  $("#main").replaceChildren(
    heading(FILES, `${amount(vault.files.length, "file")} \u2022 ${sizeText(total(vault.files))}`),
    ...(rows.length ? rows.map(([name, files]) => section(name, amount(files.length, "file"), h("div", { class: "list" }, files.map(row))))
      : [empty("No other files", "Files that are not clips show up here.")]));
}

// -- settings ------------------------------------------------------------

const ENDS = { stop: "Stop", next: "Play the next", again: "Repeat" };

const setting = (title, text, control) => h("div", { class: "item" }, h("div", {}, h("b", {}, title), h("span", { class: "dim" }, text)), control);

/** Runs a change, then shows the settings as they are now. */
async function change(button, path, body, done, error) {
  button.disabled = true;
  if (error) error.textContent = "";
  try {
    await ask(`/v1/web/${path}`, body);
    toast(done);
    await drawSettings();
  } catch (problem) {
    if (error && !(problem instanceof SignedOut)) error.textContent = problem.message; else fail(problem);
  }
  button.disabled = false;
}

function passwordForm(account) {
  const name = vault.info.user;
  const field = (id, label, complete) => h("div", {}, h("label", { class: "lbl", for: id }, label),
    h("input", { class: "field", id, type: "password", autocomplete: complete, maxlength: 200, minlength: complete === "new-password" && 8, "aria-describedby": "password-error", required: true }));
  const fresh = field("fresh", "New password", "new-password");
  const again = field("again", "New password once more", "new-password");
  const value = (box) => box.querySelector("input").value;
  const error = h("p", { id: "password-error", class: "bad", role: "alert" });
  const save = h("button", { class: "btn pri" }, account.password ? "Change password" : "Set password");
  const remove = account.password && h("button", {
    class: "btn", type: "button",
    onclick: () => {
      if (confirm("Remove your password? Only your vault key will open the vault then.")) change(remove, "password", { password: null }, "Password removed", error);
    },
  }, "Remove");
  return h("form", {
    class: "list form",
    onsubmit: (e) => {
      e.preventDefault();
      if (value(fresh) !== value(again)) { error.textContent = "The two new passwords are not the same."; again.querySelector("input").select(); return; }
      change(save, "password", { password: value(fresh) }, account.password ? "Password changed" : "Password set", error);
    },
  }, h("p", { class: "mut" }, "Sign in on this page with the name ", h("b", {}, name), " and this password, without the full key. It can only watch: settings and the app need the key."),
  // For password managers, which need to know whose password this is.
  h("input", { type: "text", autocomplete: "username", value: name, hidden: true, readonly: true }),
  h("div", { class: "pair" }, fresh, again), error, h("div", { class: "do" }, save, remove));
}

function deviceList(sessions) {
  const others = sessions.length > 1 && h("button", {
    class: "btn", onclick: () => change(others, "signout", {}, "Signed out everywhere else"),
  }, "Sign out all others");
  return [h("div", { class: "list" }, sessions.map((s) => {
    const out = !s.here && h("button", {
      class: "btn", "aria-label": `Sign out ${s.browser}`, onclick: () => change(out, "signout", { id: s.id }, "Signed out"),
    }, "Sign out");
    return setting(s.browser, `${s.here ? "This device \u2022 " : ""}Signed in ${when(s.began)} with ${s.how === "key" ? "the vault key" : "the password"}`, out);
  })), others && h("div", { class: "after" }, others)];
}

async function drawSettings() {
  if (!$("#settings")) $("#main").replaceChildren(h("h1", {}, PLACES.settings), h("div", { id: "settings" }));
  const box = $("#settings");
  let account;
  try { account = await ask("/v1/web/account"); } catch (error) {
    if (error instanceof SignedOut) { fail(error); return; }
    box.replaceChildren(empty("The settings didn't open", error.message, h("button", { class: "btn", onclick: drawSettings }, "Try again")));
    return;
  }
  // Someone may have gone elsewhere, or signed out, meanwhile.
  if (!box.isConnected || !vault.info) return;
  const { info } = vault;
  const end = memory.get("end", "stop");
  const ends = h("div", { class: "seg", role: "group", "aria-label": "When a clip ends" }, Object.entries(ENDS).map(([key, label]) => h("button", {
    "aria-pressed": String(key === end),
    onclick: (e) => {
      memory.set("end", key);
      for (const b of ends.children) b.setAttribute("aria-pressed", String(b === e.currentTarget));
    },
  }, label)));
  const kinds = h("input", {
    type: "checkbox", class: "sw", role: "switch", "aria-label": "Other kinds of files", checked: info.other_files_setting,
    onchange: async () => {
      const allowed = kinds.checked;
      kinds.disabled = true;
      try {
        await ask("/v1/web/other-files", { other_files: allowed });
        info.other_files_setting = allowed;
        toast(allowed ? "Other files are allowed" : "Only clips and pictures are allowed");
      } catch (error) { kinds.checked = !allowed; fail(error); }
      kinds.disabled = false;
    },
  });
  const strong = account.how === "key";
  box.replaceChildren(...[
    !strong && section("Sign-in", "With your password", h("div", { class: "list" },
      setting("Watching only", "Sign out and in again with your vault key to change the password, see your devices, tag clips or change the vault."))),
    strong && section("Password", account.password ? "On" : "Not set", passwordForm(account)),
    strong && section("Signed in", amount(account.sessions.length, "device"), h("div", {}, deviceList(account.sessions))),
    section("Watching", "On this device", h("div", { class: "list" }, setting("When a clip ends", "Playing the next one leaves full screen.", ends))),
    section("Vault", info.name, h("div", { class: "list" },
      setting("Space", `${sizeText(info.used)} of ${sizeText(info.quota)} used, ${sizeText(info.user_used)} by you`),
      info.role === "admin" && strong
        && setting("Other kinds of files", "Members may add any file, not only clips and pictures.", kinds))),
  ].filter(Boolean));
}

function draw() {
  drawSide();
  if (view.place === "settings") drawSettings(); else if (view.place === "files") drawFiles(); else drawClips();
}

// -- watching ------------------------------------------------------------

const watch = { clip: null, video: null, fromPage: false };
const SPEEDS = [1, 1.5, 2, 0.25, 0.5];

/** Tells the vault's log why a clip would not play, once per clip. */
function reportTrouble(video, clip, why) {
  if (video.reported) return;
  video.reported = true;
  const what = `${why}, ready ${video.readyState}, network ${video.networkState}, error ${video.error?.code || 0} ${video.error?.message || ""}, ${clip.path}`;
  ask("/v1/web/trouble", { what }).catch(() => {});
}

function cantPlay(video, clip, area) {
  return async () => {
    if (watch.video !== video) return;
    area.classList.remove("loading");
    // A sign-in that ran out looks the same to a video as a broken file.
    try { await ask("/v1/info"); } catch (error) { fail(error); return; }
    if (watch.video !== video || area.querySelector(".sorry")) return;
    reportTrouble(video, clip, "failed");
    video.pause();
    area.append(h("div", { class: "sorry" }, h("h2", {}, "This browser can't play this clip"), h("p", {}, "Download it to watch it on your device.")));
  };
}

function watchLoading(video, clip, sorry) {
  video.addEventListener("error", sorry);
  video.loop = memory.get("end", "stop") === "again";
  video.addEventListener("ended", () => { if (watch.video === video && memory.get("end", "stop") === "next") watch.step(1); });
  // Sound but no picture means the browser lacks the video format.
  video.addEventListener("loadeddata", () => { if (!video.videoWidth) sorry(); });
  setTimeout(() => { if (watch.video === video && !video.paused && video.readyState < 3) reportTrouble(video, clip, "slow after 15 s"); }, 15_000);
}

/** Phones get their own player. It knows about full screen, turning the phone
 *  and slow connections in ways a page can't. */
function phonePlayer(clip) {
  const video = h("video", { src: viewUrl(clip), controls: true, playsinline: true, preload: "auto", poster: clip.thumb && thumbUrl(clip) });
  const area = h("div", { class: "view" }, video);
  video.addEventListener("loadedmetadata", () => area.classList.toggle("tall", video.videoHeight > video.videoWidth));
  watchLoading(video, clip, cantPlay(video, clip, area));
  Object.assign(watch, {
    video,
    playPause: () => { if (video.paused) video.play().catch(() => {}); else video.pause(); },
    fullscreen: () => (video.requestFullscreen ? video.requestFullscreen().catch(() => {}) : video.webkitEnterFullscreen?.()),
  });
  video.play().catch(() => {});
  return h("div", { class: "front screen phone" }, area);
}

function player(clip) {
  const video = h("video", { src: viewUrl(clip), playsinline: true, preload: "auto", poster: clip.thumb && thumbUrl(clip) });
  const volume = Number(memory.get("volume", "1"));
  video.volume = volume >= 0 && volume <= 1 ? volume : 1;
  video.muted = memory.get("muted", "") === "1";

  const area = h("div", { class: "view loading" }, video, h("div", { class: "spin", "aria-hidden": "true" }, Array.from({ length: 5 }, () => h("i"))),
    h("div", { class: "tap", "aria-hidden": "true" }, icon("play")));
  const toggle = h("button", { class: "toggle", onclick: () => playPause() });
  const now = h("div", { class: "time" });
  const seek = h("input", { class: "seek", type: "range", min: 0, max: 1, step: "any", value: 0, "aria-label": "Position" });
  const mute = h("button", { onclick: () => { video.muted = !video.muted; } });
  const vol = h("input", { class: "vol", type: "range", min: 0, max: 1, step: 0.01, "aria-label": "Volume" });
  const speed = h("button", {
    class: "speed", title: "Speed", "aria-label": "Speed 1x",
    onclick: () => { video.playbackRate = SPEEDS[(SPEEDS.indexOf(video.playbackRate) + 1) % SPEEDS.length]; },
  }, "1x");
  const full = h("button", { title: "Full screen (F)", "aria-label": "Full screen", onclick: () => fullscreen() }, icon("full"));
  const screen = h("div", { class: "front screen" }, area, h("div", { class: "ctl" }, toggle, now, seek, mute, vol, speed, full));

  const length = () => (Number.isFinite(video.duration) ? video.duration : clip.seconds || 0);
  const playPause = () => { if (video.paused) video.play().catch(() => {}); else video.pause(); };
  const fullscreen = () => {
    if (document.fullscreenElement) document.exitFullscreen();
    else if (screen.requestFullscreen) {
      screen.requestFullscreen().catch(() => {});
    }
    else video.webkitEnterFullscreen?.();
  };
  const tick = () => {
    const all = length();
    const at = video.currentTime;
    now.replaceChildren(clock(at), h("span", {}, ` / ${clock(all)}`));
    seek.max = all || 1;
    seek.value = at;
    seek.setAttribute("aria-valuetext", `${clock(at)} of ${clock(all)}`);
    let got = 0;
    for (let n = 0; n < video.buffered.length; n += 1) {
      if (video.buffered.start(n) <= at + 0.1) got = Math.max(got, video.buffered.end(n));
    }
    seek.style.setProperty("--at", `${all ? (at / all) * 100 : 0}%`);
    seek.style.setProperty("--got", `${all ? (got / all) * 100 : 0}%`);
  };
  const state = () => {
    const word = video.paused ? "Play" : "Pause";
    area.classList.toggle("still", video.paused);
    if (video.paused) screen.classList.remove("idle");
    toggle.replaceChildren(icon(word.toLowerCase()));
    toggle.setAttribute("aria-label", word);
    toggle.title = `${word} (Space)`;
  };
  const sound = () => {
    const off = video.muted || video.volume === 0;
    const word = off ? "Unmute" : "Mute";
    mute.replaceChildren(icon(off ? "muted" : "sound"));
    mute.setAttribute("aria-label", word);
    mute.title = `${word} (M)`;
    vol.value = off ? 0 : video.volume;
    vol.style.setProperty("--at", `${vol.value * 100}%`);
    memory.set("volume", String(video.volume));
    memory.set("muted", video.muted ? "1" : "");
  };
  // timeupdate comes four times a second, which makes the playhead jump.
  const smooth = () => {
    if (watch.video !== video) return;
    if (!video.paused) tick();
    requestAnimationFrame(smooth);
  };

  const on = (names, run) => { for (const name of names.split(" ")) video.addEventListener(name, run); };
  on("click", playPause);
  on("dblclick", fullscreen);
  on("play pause ended", state);
  on("timeupdate progress durationchange seeked", tick);
  on("volumechange", sound);
  on("ratechange", () => { speed.textContent = `${video.playbackRate}x`; speed.setAttribute("aria-label", `Speed ${video.playbackRate}x`); });
  on("waiting seeking", () => area.classList.add("loading"));
  on("playing canplay seeked", () => area.classList.remove("loading"));
  watchLoading(video, clip, cantPlay(video, clip, area));
  on("loadedmetadata", () => area.classList.toggle("tall", video.videoHeight > video.videoWidth));
  seek.addEventListener("input", () => { video.currentTime = Number(seek.value); tick(); });
  vol.addEventListener("input", () => { video.volume = Number(vol.value); video.muted = false; });
  let idle;
  screen.addEventListener("pointermove", () => {
    screen.classList.remove("idle");
    clearTimeout(idle);
    idle = setTimeout(() => { if (!video.paused) screen.classList.add("idle"); }, 2200);
  });

  Object.assign(watch, { video, playPause, fullscreen });
  state();
  sound();
  tick();
  smooth();
  video.play().catch(() => {});
  return screen;
}

/** Sideways for the next or previous clip, down to close. */
function swipes(area) {
  let from = null;
  area.addEventListener("touchstart", (e) => {
    const t = e.touches[0];
    // The edges belong to the phone's own back gesture.
    const edge = t.clientX < 24 || t.clientX > innerWidth - 24;
    // The lower part holds the player's own controls.
    const box = area.getBoundingClientRect();
    const controls = !watch.clip?.picture && t.clientY > box.top + box.height * 0.65;
    from = e.touches.length === 1 && !edge && !controls && !document.fullscreenElement && !watch.video?.webkitDisplayingFullscreen ? { x: t.clientX, y: t.clientY, top: $("#watch").scrollTop } : null;
  }, { passive: true });
  area.addEventListener("touchend", (e) => {
    if (!from) return;
    const x = e.changedTouches[0].clientX - from.x;
    const y = e.changedTouches[0].clientY - from.y;
    const { top } = from;
    from = null;
    if (Math.abs(x) > 60 && Math.abs(x) > Math.abs(y) * 1.5) watch.step(x < 0 ? 1 : -1);
    else if (y > 90 && y > Math.abs(x) * 1.5 && top <= 0) closeClip();
  }, { passive: true });
}

function stopVideo() {
  const { video } = watch;
  watch.video = null;
  if (!video) return;
  // Letting go of the address ends the download at once.
  video.pause();
  video.removeAttribute("src");
  video.load();
}

// The colours SimpleClip offers for its own bookmarks.
const COLORS = [[0xff, 0x45, 0x3a], [0xff, 0x9f, 0x0a], [0xff, 0xd6, 0x0a], [0x30, 0xd1, 0x58], [0x64, 0xd2, 0xff], [0x0a, 0x84, 0xff], [0xbf, 0x5a, 0xf2], [0xff, 0x37, 0x5f]];
const FUNNY = { name: "Funny", color: COLORS[2] };

/** Every tag in the vault, the most used first. */
function allTags() {
  const found = new Map();
  for (const tag of vault.clips.flatMap((c) => c.tags)) {
    const known = found.get(tag.name) || { tag, uses: 0 };
    known.uses += 1;
    found.set(tag.name, known);
  }
  if (!found.has(FUNNY.name)) found.set(FUNNY.name, { tag: FUNNY, uses: 0 });
  return [...found.values()].sort((a, b) => b.uses - a.uses).map((k) => k.tag);
}

/** The tags under a clip: tap one to add it or take it off. */
function tagBar(clip) {
  if (!clip.mine || !vault.key) {
    return clip.tags.length > 0 && h("div", { class: "chips" }, clip.tags.map((t) => h("span", { class: "chip" }, dot(t), t.name)));
  }
  // The order stays while a clip is open, so nothing moves under a finger.
  const tags = allTags();
  const bar = h("div", { class: "chips tagbar", role: "group", "aria-label": "Tags" });
  let last = Promise.resolve();
  const put = (tag) => {
    const has = (t) => t.name === tag.name;
    const on = !clip.tags.some(has);
    clip.tags = on ? [...clip.tags, tag] : clip.tags.filter((t) => !has(t));
    fill();
    // One after the other, so the answers come in the order of the taps.
    last = last.then(async () => {
      try { await ask("/v1/web/tag", { path: clip.path, tag, on }); } catch (error) {
        clip.tags = on ? clip.tags.filter((t) => !has(t)) : [...clip.tags, tag];
        fill();
        fail(error);
      }
      vault.raw = "";
      if (vault.info) drawResults();
    });
  };
  const add = () => {
    const name = h("input", { class: "field", maxlength: 30, placeholder: "New tag", "aria-label": "New tag", autocomplete: "off", enterkeyhint: "done" });
    const form = h("form", {
      onsubmit: (e) => {
        e.preventDefault();
        const text = name.value.trim();
        const known = tags.find((t) => t.name.toLowerCase() === text.toLowerCase());
        const tag = known || { name: text, color: COLORS[tags.length % COLORS.length] };
        if (text && !known) tags.push(tag);
        if (text && !clip.tags.some((t) => t.name === tag.name)) put(tag); else fill();
      },
    }, name);
    name.addEventListener("keydown", (e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); fill(); bar.lastChild.focus(); } });
    name.addEventListener("blur", () => { if (!name.value.trim() && form.isConnected) fill(); });
    bar.lastChild.replaceWith(form);
    name.focus();
  };
  function fill() {
    const at = [...bar.children].indexOf(document.activeElement);
    bar.replaceChildren(...tags.map((tag, n) => h("button", {
      class: "chip", "aria-pressed": String(clip.tags.some((t) => t.name === tag.name)), title: n < 9 && !touch && `Press ${n + 1}`, onclick: () => put(tag),
    }, dot(tag), tag.name)), h("button", { class: "chip", onclick: add }, "+ New"));
    if (at >= 0) bar.children[at]?.focus();
  }
  fill();
  watch.tag = (n) => tags[n] && put(tags[n]);
  return bar;
}

function openClip(clip) {
  stopVideo();
  watch.clip = clip;
  watch.tag = null;
  const dialog = $("#watch");
  const list = view.shown.includes(clip) ? view.shown : vault.clips.filter(inside(clip.folder));
  const at = list.indexOf(clip);
  watch.step = (by) => {
    if (!list[at + by]) return;
    location.replace(link(list[at + by].path));
    // At once, because phones only allow sound while the tap is being handled.
    route();
  };
  const step = (by, glyph, label) => h("button", {
    class: "btn sq", disabled: !list[at + by], title: label, "aria-label": label, onclick: () => watch.step(by),
  }, icon(glyph));
  const front = clip.picture
    ? h("div", { class: "front screen" }, h("div", { class: "view" }, h("img", { src: viewUrl(clip), alt: clip.title })))
    : (touch ? phonePlayer : player)(clip);
  swipes(front.querySelector(".view"));
  const row = (label, value) => value && h("div", {}, h("dt", {}, label), h("dd", {}, value));
  const shared = clip.place === "shared";
  dialog.replaceChildren(
    h("div", { class: "wbar" },
      h("div", { class: "brand" }, h("img", { src: "/icon.svg", alt: "", width: 30, height: 30 }), h("span", { class: "name" }, "SimpleClip")),
      h("span", { class: "dim" }, `${at + 1} of ${list.length}`), step(-1, "left", "Previous clip (P)"), step(1, "right", "Next clip (N)"),
      h("button", { class: "btn sq", title: "Close (Esc)", "aria-label": "Close", onclick: closeClip }, icon("close"))),
    h("div", { class: "wbody" }, stack("stage land", front),
      h("div", { class: "about" },
        h("h1", { id: "watch-title" }, clip.title),
        tagBar(clip),
        h("div", { class: "do" },
          h("a", { class: "btn pri", href: fileUrl(clip.path), download: clip.name }, icon("download"), "Download"),
          shared && h("button", { class: "btn", onclick: () => copyLink(clip) }, icon("link"), touch && navigator.share ? "Share link" : "Copy link")),
        clip.note && h("div", {}, h("span", { class: "lbl" }, "Note"), h("p", { class: "note" }, clip.note)),
        h("dl", {},
          row("Date", when(clip.ts)),
          row("Game", clip.game !== "Other" && clip.game),
          row("Length", clip.seconds && clock(clip.seconds)),
          row("Size", sizeText(clip.size)),
          row("Added by", shared && clip.owner),
          row("Folder", clip.folder.split("/").slice(1).join(" / ") || PLACES[clip.place])))));
  if (!dialog.open) {
    dialog.showModal();
    watch.opened = performance.now();
  }
  dialog.scrollTop = 0;
  document.body.classList.add("lock");
  // On a phone nothing needs a focus ring until a keyboard is used.
  (touch ? dialog : dialog.querySelector(".toggle"))?.focus();
}

async function copyLink(clip) {
  const url = location.origin + location.pathname + link(clip.path);
  if (touch && navigator.share) {
    try { await navigator.share({ title: clip.title, url }); } catch { /* closed again */ }
    return;
  }
  try {
    await navigator.clipboard.writeText(url);
    toast("Link copied. It opens for anyone with a key to this vault.");
  } catch { prompt("Copy this link", url); }
}

/** Leaves the clip for the page it was opened from. */
function closeClip() {
  if (watch.fromPage) history.back();
  else location.replace(link(view.folder));
}

function hideClip() {
  const { clip } = watch;
  stopVideo();
  watch.clip = null;
  document.body.append($("#toast"));
  if ($("#watch").open) $("#watch").close();
  $("#watch").replaceChildren();
  document.body.classList.remove("lock");
  if (clip) document.querySelector(`a.clip[href="${CSS.escape(link(clip.path))}"]`)?.focus({ preventScroll: true });
}

// The second of two quick taps on a clip must not press what appeared under it.
$("#watch").addEventListener("click", (e) => {
  if (performance.now() - watch.opened > 450) return;
  e.preventDefault();
  e.stopPropagation();
}, true);
$("#watch").addEventListener("cancel", (e) => { e.preventDefault(); closeClip(); });
$("#watch").addEventListener("keydown", (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey || e.target.matches(".tagbar input")) return;
  const { video } = watch;
  const key = e.key.toLowerCase();
  const range = e.target.matches("input[type=range]");
  const onVolume = e.target.matches(".vol");
  if (key === "n") watch.step(1);
  else if (key === "p") watch.step(-1);
  else if (watch.tag && /^[1-9]$/.test(key)) watch.tag(key - 1);
  else if (!video) {
    if (key === "arrowright") watch.step(1);
    else if (key === "arrowleft") watch.step(-1);
    else return;
  } else if (key === "k" || (key === " " && !e.target.matches("button, a"))) watch.playPause();
  else if (key === "f") watch.fullscreen();
  else if (key === "m") video.muted = !video.muted;
  else if (key === "arrowleft" && !onVolume) video.currentTime = Math.max(0, video.currentTime - 5);
  else if (key === "arrowright" && !onVolume) video.currentTime = Math.min(video.duration || 0, video.currentTime + 5);
  else if (key === "arrowup" && !range) { video.muted = false; video.volume = Math.min(1, video.volume + 0.1); }
  else if (key === "arrowdown" && !range) video.volume = Math.max(0, video.volume - 0.1);
  else return;
  e.preventDefault();
});

// -- where we are --------------------------------------------------------

// The folder on the page now, "" for none.
let drawn = "";

function show(place, folder) {
  if (drawn === folder) return;
  if (drawn) {
    view.search = "";
    window.scrollTo(0, 0);
  }
  Object.assign(view, { place, folder, only: null });
  drawn = folder;
  draw();
}

function route() {
  if (!vault.info) return;
  let parts = [];
  try { parts = location.hash.replace(/^#\/?/, "").split("/").filter(Boolean).map(decodeURIComponent); } catch { /* not an address of ours */ }
  const place = Object.hasOwn(PLACES, parts[0] ?? "") ? parts[0] : "shared";
  const path = [place, ...parts.slice(1)].join("/");
  const clip = vault.clips.find((c) => c.path === path);
  if (clip) {
    if (!watch.clip) watch.fromPage = Boolean(drawn);
    // A link straight to a clip: put its folder behind it.
    if (!drawn) show(clip.place, clip.folder);
    if (watch.clip !== clip) openClip(clip);
    return;
  }
  hideClip();
  if (place === "files" || place === "settings") show(place, place);
  else if (path === place || vault.folders.includes(path)) show(place, path);
  else {
    toast("That is not in the vault any more");
    history.replaceState(null, "", link(place));
    show(place, place);
  }
}

/** Asks the vault again. Returns false if that failed. */
async function update() {
  try {
    if (await load() && drawn) {
      // Never redraw the settings under someone who is typing a password.
      if (view.place === "settings") { drawSide(); return true; }
      const typing = document.activeElement?.id === "search";
      draw();
      if (typing) $("#search")?.focus();
    }
    return true;
  } catch (error) {
    fail(error);
    return false;
  }
}

function fail(error) {
  if (error instanceof SignedOut) signedOut("Your sign-in ended. Sign in again.");
  else toast(error.message);
}

function signedOut(message = "") {
  hideClip();
  drawn = "";
  Object.assign(vault, { info: null, raw: "", clips: [], files: [], folders: [] });
  $("#main").replaceChildren();
  $("#app").hidden = true;
  $("#login").hidden = false;
  $("#login .stack").className = "stack door land";
  $("#key-error").textContent = message;
  // On a phone this would throw the keyboard over the page.
  chooseWay(way);
}

function waiting() {
  $("#login").hidden = true;
  $("#app").hidden = false;
  $("#main").replaceChildren(h("h1", {}, "Opening the vault"),
    h("div", { class: "group grid wait" }, Array.from({ length: 6 }, () => h("div", { class: "clip" }, h("span", { class: "thumb" })))));
}

async function start() {
  try {
    await load();
    $("#login").hidden = true;
    $("#app").hidden = false;
    route();
  } catch (error) {
    if (error instanceof SignedOut) { signedOut(); return; }
    waiting();
    $("#main").replaceChildren(empty("The vault didn't open", error.message,
      h("button", { class: "btn", onclick: () => { waiting(); start(); } }, "Try again")));
  }
}

const WAYS = {
  password: "Use the name and password you got from the vault's owner.",
  key: "Use the vault key you have in SimpleClip.",
};
let way = memory.get("way", "key") === "password" ? "password" : "key";

function chooseWay(next) {
  way = next;
  $("#how").textContent = WAYS[way];
  for (const b of document.querySelectorAll("[data-how]")) b.setAttribute("aria-pressed", String(b.dataset.how === way));
  for (const key of Object.keys(WAYS)) {
    $(`#with-${key}`).hidden = key !== way;
    $(`#with-${key}`).disabled = key !== way;
  }
  if (!touch) $(way === "key" ? "#key" : "#name").focus();
}
for (const b of document.querySelectorAll("[data-how]")) {
  b.addEventListener("click", () => { $("#key-error").textContent = ""; chooseWay(b.dataset.how); });
}

$("#key-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const button = $("#enter");
  button.disabled = true;
  $("#key-error").textContent = "";
  try {
    await ask("/v1/web/login", {
      ...(way === "key" ? { key: $("#key").value } : { name: $("#name").value, password: $("#password").value }),
      keep: $("#keep").checked,
    });
    memory.set("way", way);
    $("#key").value = "";
    $("#password").value = "";
    $("#login .stack").className = "stack door leaving";
    const calm = matchMedia("(prefers-reduced-motion:reduce)").matches;
    await new Promise((done) => { setTimeout(done, calm ? 0 : 280); });
    waiting();
    await start();
  } catch (error) {
    $("#key-error").textContent = error.message;
    $(way === "key" ? "#key" : "#password").select();
  }
  button.disabled = false;
});

$("#leave").addEventListener("click", async () => {
  try { await ask("/v1/web/logout", {}); } catch (error) { toast(error.message); return; }
  signedOut();
});

$("#main").addEventListener("click", (e) => {
  const card = e.target.closest("a.clip");
  if (!card || e.button || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  location.hash = card.getAttribute("href");
  // At once, because phones only allow sound while the tap is being handled.
  route();
});
window.addEventListener("hashchange", route);
document.addEventListener("visibilitychange", () => {
  if (!document.hidden && vault.info && !watch.clip && Date.now() - vault.at > 60_000) update();
});
start();
