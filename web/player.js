"use strict";

// macOS 모듈(crates/video-player/src/library.rs)의 VIDEO_EXTENSIONS·TIMELINE_SUFFIX 와 같아야 한다.
const VIDEO_EXTENSIONS = ["mp4", "m4v", "mov"];
const TIMELINE_SUFFIX = ".timeline.json";
const MAX_VIDEOS = 2000;
const REQUEST_TIMEOUT_MS = 15000;
// 사용자가 스크립트 목록을 직접 움직인 뒤 이 시간 동안은 현재 문장으로 자동 스크롤하지 않는다.
const SCRIPT_SCROLL_PAUSE_MS = 4000;

// 원격 API 경로는 crates/video-player/src/protocol.rs 와 같아야 한다.
const API = {
  library: "/api/library",
  rename: "/api/rename",
  move: "/api/move",
  delete: "/api/delete",
  folders: "/api/folders",
  playlists: "/api/playlists",
  videos: "/videos/",
};

const STORAGE = {
  source: "videoPlayer.source",
  server: "videoPlayer.server",
  timelineTab: "videoPlayer.timelineTab",
};

const TIMELINE_TABS = ["chapters", "script"];

const $ = (id) => document.getElementById(id);
const video = $("video");
const placeholder = $("placeholder");
const hint = $("hint");
const sourceLabel = $("source-label");
const statusLine = $("status");
const serverForm = $("server-form");
const serverInput = $("server-input");
const connectButton = $("connect");
const nowTitle = $("now-title");
const pipButton = $("pip");
const timelineSection = $("timeline-section");
const chapterList = $("chapters");
const scriptList = $("script");
const timelineTabs = $("timeline-tabs");
const list = $("videos");
const count = $("count");
const empty = $("empty");
const search = $("search");
const playlistSelect = $("playlist");
const refreshButton = $("refresh");
const manageTools = $("manage-tools");
const manageNote = $("manage-note");
const deletePlaylistButton = $("delete-playlist");
const autoplayState = $("autoplay-state");
const sheet = $("sheet");
const sheetForm = $("sheet-form");
const sheetTitle = $("sheet-title");
const sheetContent = $("sheet-content");
const sheetError = $("sheet-error");
const sheetActions = $("sheet-actions");

const state = {
  source: "remote",
  server: "",
  connected: false,
  library: emptyLibrary(),
  local: { files: new Map(), timelines: new Map(), chosen: false, label: "" },
  playlist: "",
  query: "",
  current: null,
  chapter: -1,
  scriptLine: -1,
  timelineTab: "chapters",
  scriptScrollPausedUntil: 0,
  busy: false,
  objectUrl: null,
  pendingSeek: null,
};

function emptyLibrary() {
  return { videos: [], folders: [], playlists: [] };
}

// ---------- 저장·설정 ----------

function stored(key) {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function store(key, value) {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // 저장소를 쓸 수 없으면 다음에 다시 입력한다.
  }
}

function setting(key, fallback) {
  const value = window.pieceSettings?.[key];
  return typeof value === "boolean" ? value : fallback;
}

// ---------- 이름·형식 ----------

function extensionOf(name) {
  const file = fileOf(name);
  const dot = file.lastIndexOf(".");
  return dot > 0 ? file.slice(dot + 1).toLowerCase() : "";
}

function hasVideoExtension(name) {
  return VIDEO_EXTENSIONS.includes(extensionOf(name));
}

function fileOf(name) {
  return name.slice(name.lastIndexOf("/") + 1);
}

function folderOf(name) {
  const slash = name.lastIndexOf("/");
  return slash >= 0 ? name.slice(0, slash) : "";
}

function joinName(folder, file) {
  return folder ? `${folder}/${file}` : file;
}

function compareNames(a, b) {
  return a.localeCompare(b, "ko", { numeric: true, sensitivity: "base" }) || (a < b ? -1 : a > b ? 1 : 0);
}

function formatTime(seconds) {
  const total = Math.max(0, Math.floor(seconds));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${String(m).padStart(2, "0")}:${s}`;
}

function formatSize(bytes) {
  if (!Number.isFinite(bytes) || bytes <= 0) return "";
  const units = ["B", "KB", "MB", "GB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value >= 10 || unit === 0 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

// protocol.rs 의 normalize_server 와 비슷하지만 http 는 받지 않는다(CSP connect-src 도 https 만 허용).
function normalizeServer(text) {
  const value = text.trim().replace(/\/+$/, "");
  const match = /^(https):\/\/(.*)$/i.exec(value);
  if (!match) {
    throw new Error("서버 주소는 https:// 로 시작해야 합니다");
  }
  if (!match[2] || /[/?#\s]/.test(match[2])) {
    throw new Error("서버 주소는 https://기기.테일넷.ts.net:포트 형식이어야 합니다");
  }
  try {
    new URL(value);
  } catch {
    throw new Error("서버 주소를 해석할 수 없습니다");
  }
  return `${match[1].toLowerCase()}://${match[2]}`;
}

function videoUrl(name) {
  return state.server + API.videos + name.split("/").map(encodeURIComponent).join("/");
}

// library.rs 의 check_relative 와 같은 규칙(빈 조각, 숨김 조각, ., .. 거절).
function checkRelative(text) {
  if (!text || text.startsWith("/") || /[\0\\]/.test(text)) return false;
  return text.split("/").every((part) => part && part !== "." && part !== ".." && !part.startsWith("."));
}

function parseChapters(value) {
  if (!Array.isArray(value)) return [];
  return value
    .filter((c) => c && Number.isFinite(c.time) && c.time >= 0 && typeof c.title === "string")
    .map((c) => ({ time: c.time, title: c.title }))
    .sort((a, b) => a.time - b.time);
}

// protocol.rs 의 ScriptLine{time, text}. 빈 문장은 버린다.
function parseScript(value) {
  if (!Array.isArray(value)) return [];
  return value
    .filter((line) => line && Number.isFinite(line.time) && line.time >= 0 && typeof line.text === "string" && line.text.trim())
    .map((line) => ({ time: line.time, text: line.text.trim() }))
    .sort((a, b) => a.time - b.time);
}

function parseLibrary(data) {
  if (!data || !Array.isArray(data.videos)) throw new Error("서버 응답 형식이 올바르지 않습니다");
  const videos = data.videos
    .filter((v) => v && typeof v.name === "string" && v.name)
    .map((v) => ({
      name: v.name,
      size: Number(v.size) || 0,
      modified: Number(v.modified) || 0,
      timeline: parseChapters(v.timeline),
      script: parseScript(v.script),
    }))
    .sort((a, b) => compareNames(a.name, b.name));
  const folders = (Array.isArray(data.folders) ? data.folders : [])
    .filter((f) => typeof f === "string" && f)
    .sort(compareNames);
  const playlists = (Array.isArray(data.playlists) ? data.playlists : [])
    .filter((p) => p && typeof p.name === "string")
    .map((p) => ({ name: p.name, items: (Array.isArray(p.items) ? p.items : []).filter((i) => typeof i === "string") }));
  return { videos, folders, playlists };
}

// ---------- 상태 표시 ----------

function showStatus(message, kind = "info") {
  if (!message) {
    statusLine.hidden = true;
    statusLine.textContent = "";
    return;
  }
  statusLine.hidden = false;
  statusLine.textContent = message;
  statusLine.className = `status ${kind}`;
  statusLine.setAttribute("role", kind === "error" ? "alert" : "status");
}

function setBusy(busy) {
  state.busy = busy;
  for (const button of [connectButton, refreshButton, ...manageTools.querySelectorAll("button")]) {
    button.disabled = busy;
  }
  for (const button of sheet.querySelectorAll("button")) button.disabled = busy;
}

// ---------- 원격 API ----------

async function request(path, method = "GET", body) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), REQUEST_TIMEOUT_MS);
  let response;
  try {
    response = await fetch(state.server + path, {
      method,
      headers: body === undefined ? undefined : { "Content-Type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
      cache: "no-store",
      signal: controller.signal,
    });
  } catch (error) {
    throw new Error(
      error?.name === "AbortError"
        ? "서버가 응답하지 않습니다. 잠시 뒤 다시 시도하세요."
        : "서버에 연결하지 못했습니다. iPhone 의 Tailscale 연결, 서버 주소, Mac 의 공유 상태를 확인하세요.",
    );
  } finally {
    clearTimeout(timer);
  }
  let data = null;
  try {
    data = await response.json();
  } catch {
    data = null;
  }
  if (!response.ok) {
    throw new Error(typeof data?.error === "string" && data.error ? data.error : `서버 오류 (${response.status})`);
  }
  return parseLibrary(data);
}

async function connect(server) {
  state.server = server;
  setBusy(true);
  showStatus("목록을 불러오는 중…");
  try {
    const library = await request(API.library);
    store(STORAGE.server, server);
    state.connected = true;
    applyLibrary(library);
    showStatus(library.videos.length === 0 ? "서버에 영상이 없습니다." : "");
  } catch (error) {
    state.connected = false;
    applyLibrary(emptyLibrary());
    showStatus(error.message, "error");
  } finally {
    setBusy(false);
    renderAll();
  }
}

// 바꾸는 요청을 보내고 돌아온 라이브러리를 적용한다. 성공하면 true.
async function mutate(path, method, body, { moved, done } = {}) {
  setBusy(true);
  sheetError.hidden = true;
  try {
    const library = await request(path, method, body);
    applyLibrary(library, moved);
    if (done) done(library);
    closeSheet();
    showStatus("");
    return true;
  } catch (error) {
    if (sheet.open) {
      sheetError.textContent = error.message;
      sheetError.hidden = false;
    } else {
      showStatus(error.message, "error");
    }
    return false;
  } finally {
    setBusy(false);
    renderAll();
  }
}

// ---------- 라이브러리 ----------

function findVideo(name) {
  return state.library.videos.find((v) => v.name === name) ?? null;
}

function currentPlaylist() {
  return state.library.playlists.find((p) => p.name === state.playlist) ?? null;
}

function applyLibrary(library, moved) {
  state.library = library;
  if (state.playlist && !currentPlaylist()) state.playlist = "";
  if (!state.current) return;
  if (moved && moved.from === state.current && moved.to !== moved.from && findVideo(moved.to)) {
    relocateCurrent(moved.to);
  } else if (!findVideo(state.current)) {
    unload();
    state.current = null;
    showStatus("재생 중이던 영상이 목록에서 사라졌습니다.");
  }
}

// 보이는 목록: 재생목록 순서(중복 제거), 검색어(이름·폴더 경로) 반영.
function visibleVideos() {
  const playlist = currentPlaylist();
  let entries;
  if (playlist) {
    const seen = new Set();
    entries = [];
    for (const item of playlist.items) {
      const entry = findVideo(item);
      if (entry && !seen.has(item)) {
        seen.add(item);
        entries.push(entry);
      }
    }
  } else {
    entries = state.library.videos;
  }
  const query = state.query.trim().toLowerCase();
  return query ? entries.filter((v) => v.name.toLowerCase().includes(query)) : entries;
}

// ---------- 이 기기 소스 ----------

function relativeName(file) {
  // 폴더 선택은 "폴더/하위/파일" 형식이다. 고른 폴더 이름은 빼고 그 아래 경로만 쓴다.
  const path = file.webkitRelativePath || file.name;
  const parts = path.split("/");
  return parts.length > 1 ? parts.slice(1).join("/") : path;
}

function chooseLocal(files, fromFolder) {
  const all = Array.from(files);
  if (all.length === 0) return;
  const videoFiles = new Map();
  const timelines = new Map();
  for (const file of all) {
    const name = relativeName(file);
    if (name.split("/").some((part) => part.startsWith("."))) continue;
    if (name.toLowerCase().endsWith(TIMELINE_SUFFIX)) timelines.set(name, file);
    else if (hasVideoExtension(name) && videoFiles.size < MAX_VIDEOS) videoFiles.set(name, file);
  }
  const videos = [...videoFiles.entries()]
    .map(([name, file]) => ({ name, size: file.size, modified: Math.floor(file.lastModified / 1000), timeline: [], script: [] }))
    .sort((a, b) => compareNames(a.name, b.name));
  const folders = [...new Set(videos.map((v) => folderOf(v.name)).filter(Boolean))].sort(compareNames);
  unload();
  state.current = null;
  state.local = {
    files: videoFiles,
    timelines,
    chosen: true,
    label: fromFolder ? all[0].webkitRelativePath.split("/")[0] || "선택한 폴더" : `선택한 파일 ${all.length}개`,
  };
  state.library = { videos, folders, playlists: [] };
  state.playlist = "";
  showStatus(videos.length === 0 ? "재생할 영상(mp4·m4v·mov)이 없습니다." : "");
  renderAll();
  if (videos.length > 0) play(videos[0].name);
}

async function loadLocalTimeline(entry) {
  const file = state.local.timelines.get(entry.name + TIMELINE_SUFFIX);
  if (!file) return;
  try {
    // 버전 1 파일은 chapters 만, 버전 2 부터 script 도 있다.
    const data = JSON.parse(await file.text());
    entry.timeline = parseChapters(data?.chapters);
    entry.script = parseScript(data?.script);
  } catch {
    entry.timeline = [];
    entry.script = [];
    showStatus(`타임라인 파일을 읽지 못했습니다: ${fileOf(entry.name)}${TIMELINE_SUFFIX}`, "error");
  }
  if (state.current === entry.name) {
    renderTimeline();
    renderList();
  }
}

// ---------- 재생 ----------

function unload() {
  if (!video.paused) video.pause();
  video.removeAttribute("src");
  video.load();
  if (state.objectUrl) {
    // 미디어 로더가 이전 요청을 마무리할 수 있게 조금 뒤에 해제한다(바로 해제하면 WebKit 이 해제된 blob 을 읽으려다 오류를 남긴다).
    const retired = state.objectUrl;
    setTimeout(() => URL.revokeObjectURL(retired), 5000);
  }
  state.objectUrl = null;
  state.pendingSeek = null;
  state.chapter = -1;
  state.scriptLine = -1;
}

function play(name) {
  const entry = findVideo(name);
  if (!entry) return;
  unload();
  state.current = name;
  if (state.source === "local") {
    const file = state.local.files.get(name);
    if (!file) return;
    state.objectUrl = URL.createObjectURL(file);
    video.src = state.objectUrl;
  } else {
    video.src = videoUrl(name);
  }
  renderAll();
  video.play().catch(() => {
    // 자동 재생이 막히면 사용자가 재생 버튼을 누른다.
  });
  if (state.source === "local") loadLocalTimeline(entry);
}

// 재생 중인 영상의 이름이 바뀌거나 옮겨지면 같은 위치에서 이어 본다.
function relocateCurrent(name) {
  const position = video.currentTime;
  const wasPlaying = !video.paused;
  state.current = name;
  state.pendingSeek = position;
  video.src = videoUrl(name);
  if (wasPlaying) video.play().catch(() => {});
}

function seekTo(time) {
  if (!state.current) return;
  if (video.readyState >= 1) video.currentTime = time;
  else state.pendingSeek = time;
  if (video.paused) video.play().catch(() => {});
  updateChapter();
}

// 지금 재생 위치가 속한 항목(시작 시각이 지난 마지막 항목)의 번호. 없으면 -1.
function activeIndex(points) {
  let index = -1;
  for (let i = 0; i < points.length; i += 1) {
    if (points[i].time <= video.currentTime + 0.05) index = i;
    else break;
  }
  return index;
}

function markCurrent(list, index) {
  list.querySelectorAll("button").forEach((button, i) => button.setAttribute("aria-current", String(i === index)));
}

function updateChapter() {
  const entry = findVideo(state.current);
  const chapter = activeIndex(entry?.timeline ?? []);
  if (chapter !== state.chapter) {
    state.chapter = chapter;
    markCurrent(chapterList, chapter);
  }
  const line = activeIndex(entry?.script ?? []);
  if (line !== state.scriptLine) {
    state.scriptLine = line;
    markCurrent(scriptList, line);
    revealScriptLine(false);
  }
}

// 재생 중인 문장이 스크립트 목록 안에 보이도록 목록만 스크롤한다(페이지는 움직이지 않는다).
function revealScriptLine(immediate) {
  if (scriptList.hidden || state.scriptLine < 0) return;
  if (!immediate && Date.now() < state.scriptScrollPausedUntil) return;
  const button = scriptList.querySelectorAll("button")[state.scriptLine];
  if (!button) return;
  const box = scriptList.getBoundingClientRect();
  const row = button.getBoundingClientRect();
  const margin = Math.min(48, box.height / 4);
  if (row.top >= box.top + margin && row.bottom <= box.bottom - margin) return;
  // 현재 문장을 목록 위쪽 1/3 지점에 둔다.
  const top = scriptList.scrollTop + (row.top - box.top) - box.height / 3;
  scriptList.scrollTo({ top: Math.max(0, top), behavior: immediate ? "auto" : "smooth" });
}

function pauseScriptScroll() {
  state.scriptScrollPausedUntil = Date.now() + SCRIPT_SCROLL_PAUSE_MS;
}

function playNext() {
  if (!setting("autoplayNext", true) || !state.current) return;
  const entries = visibleVideos();
  const index = entries.findIndex((v) => v.name === state.current);
  if (index >= 0 && index + 1 < entries.length) play(entries[index + 1].name);
}

// ---------- PiP ----------

function pipSupported() {
  return (
    (document.pictureInPictureEnabled && typeof video.requestPictureInPicture === "function") ||
    (typeof video.webkitSupportsPresentationMode === "function" && video.webkitSupportsPresentationMode("picture-in-picture"))
  );
}

function inPip() {
  return document.pictureInPictureElement === video || video.webkitPresentationMode === "picture-in-picture";
}

async function togglePip() {
  try {
    if (document.pictureInPictureEnabled && typeof video.requestPictureInPicture === "function") {
      if (document.pictureInPictureElement) await document.exitPictureInPicture();
      else await video.requestPictureInPicture();
    } else {
      video.webkitSetPresentationMode(inPip() ? "inline" : "picture-in-picture");
    }
  } catch (error) {
    showStatus(`PiP 를 시작하지 못했습니다: ${error?.message || "알 수 없는 오류"}`, "error");
  }
  renderPip();
}

function renderPip() {
  pipButton.hidden = !pipSupported();
  pipButton.disabled = !state.current;
  pipButton.textContent = inPip() ? "PiP 끄기" : "PiP";
}

// ---------- 화면 ----------

function renderAll() {
  renderSource();
  renderPlayer();
  renderTimeline();
  renderList();
  renderPip();
}

function renderSource() {
  const remote = state.source === "remote";
  $("source-remote").setAttribute("aria-pressed", String(remote));
  $("source-local").setAttribute("aria-pressed", String(!remote));
  $("remote-panel").hidden = !remote;
  $("local-panel").hidden = remote;
  sourceLabel.textContent = remote
    ? state.connected
      ? state.server.replace(/^https?:\/\//, "")
      : "연결 안 됨"
    : state.local.chosen
      ? state.local.label
      : "폴더를 선택하지 않음";
  manageTools.hidden = !remote || !state.connected;
  manageNote.hidden = remote;
  refreshButton.hidden = !remote || !state.server;
  playlistSelect.hidden = !remote || !state.connected;
  deletePlaylistButton.hidden = !currentPlaylist();
}

function renderPlayer() {
  const playing = Boolean(state.current);
  video.hidden = !playing;
  placeholder.hidden = playing;
  nowTitle.hidden = !playing;
  nowTitle.textContent = playing ? fileOf(state.current) : "";
  if (!playing) {
    const remote = state.source === "remote";
    hint.textContent = remote
      ? state.connected
        ? state.library.videos.length === 0
          ? "서버에 영상이 없습니다"
          : "목록에서 영상을 선택하세요"
        : "Mac 의 공유 주소를 입력하세요"
      : !state.local.chosen
        ? "영상이 있는 폴더를 선택하세요"
        : state.library.videos.length === 0
          ? "재생할 영상(mp4·m4v·mov)이 없습니다"
          : "목록에서 영상을 선택하세요";
  }
}

function timelineButton(time, text, className) {
  const button = document.createElement("button");
  button.type = "button";
  const label = document.createElement("span");
  label.className = "time";
  label.textContent = formatTime(time);
  const body = document.createElement("span");
  body.className = className;
  body.textContent = text;
  button.append(label, body);
  button.addEventListener("click", () => seekTo(time));
  const item = document.createElement("li");
  item.append(button);
  return item;
}

function renderTimeline() {
  const entry = findVideo(state.current);
  const hasChapters = Boolean(entry?.timeline.length);
  const hasScript = Boolean(entry?.script.length);
  // 둘 다 없으면 영역을 숨기고, 한쪽만 있으면 그쪽만 보인다.
  timelineSection.hidden = !hasChapters && !hasScript;
  if (!entry) {
    chapterList.replaceChildren();
    scriptList.replaceChildren();
    return;
  }
  chapterList.replaceChildren(...entry.timeline.map((c) => timelineButton(c.time, c.title, "chapter-title")));
  scriptList.replaceChildren(...entry.script.map((line) => timelineButton(line.time, line.text, "script-text")));
  state.chapter = -1;
  state.scriptLine = -1;
  renderTimelineTab();
  updateChapter();
}

// 보일 탭: 고른 탭에 내용이 있으면 그것, 없으면 내용이 있는 쪽.
function shownTimelineTab(entry) {
  const has = { chapters: Boolean(entry?.timeline.length), script: Boolean(entry?.script.length) };
  if (has[state.timelineTab]) return state.timelineTab;
  return TIMELINE_TABS.find((tab) => has[tab]) ?? state.timelineTab;
}

function renderTimelineTab() {
  const entry = findVideo(state.current);
  const shown = shownTimelineTab(entry);
  timelineTabs.hidden = !(entry?.timeline.length && entry?.script.length);
  for (const button of timelineTabs.querySelectorAll("[data-timeline-tab]")) {
    button.setAttribute("aria-pressed", String(button.dataset.timelineTab === shown));
  }
  chapterList.hidden = shown !== "chapters";
  scriptList.hidden = shown !== "script";
  if (shown === "script") revealScriptLine(true);
}

function setTimelineTab(tab) {
  if (!TIMELINE_TABS.includes(tab)) return;
  state.timelineTab = tab;
  store(STORAGE.timelineTab, tab);
  renderTimelineTab();
}

function renderPlaylists() {
  const options = [new Option(`전체 영상 (${state.library.videos.length})`, "")];
  for (const playlist of state.library.playlists) {
    options.push(new Option(`${playlist.name} (${playlist.items.length})`, playlist.name));
  }
  playlistSelect.replaceChildren(...options);
  playlistSelect.value = state.playlist;
}

function renderList() {
  renderPlaylists();
  const entries = visibleVideos();
  const total = currentPlaylist() ? currentPlaylist().items.length : state.library.videos.length;
  count.textContent = total > 0 ? (entries.length === total ? `${total}개` : `${entries.length}/${total}개`) : "";
  autoplayState.textContent = setting("autoplayNext", true) ? "다음 영상 자동 재생" : "자동 재생 꺼짐";
  const manageable = state.source === "remote" && state.connected;
  list.replaceChildren(
    ...entries.map((entry) => {
      const item = document.createElement("li");
      item.setAttribute("aria-current", String(entry.name === state.current));
      const button = document.createElement("button");
      button.type = "button";
      button.className = "item";
      const file = document.createElement("span");
      file.className = "file";
      file.textContent = fileOf(entry.name);
      const meta = document.createElement("span");
      meta.className = "meta";
      meta.textContent = [
        folderOf(entry.name),
        formatSize(entry.size),
        entry.timeline.length ? `챕터 ${entry.timeline.length}` : "",
        entry.script.length ? `스크립트 ${entry.script.length}문장` : "",
      ]
        .filter(Boolean)
        .join(" · ");
      button.append(file, meta);
      button.addEventListener("click", () => play(entry.name));
      item.append(button);
      if (manageable) {
        const more = document.createElement("button");
        more.type = "button";
        more.className = "more";
        more.textContent = "⋯";
        more.setAttribute("aria-label", `${fileOf(entry.name)} 메뉴`);
        more.addEventListener("click", () => openItemMenu(entry.name));
        item.append(more);
      }
      return item;
    }),
  );
  const loaded = state.source === "remote" ? state.connected : state.local.chosen;
  let message = "";
  if (loaded && entries.length === 0) {
    message = state.query.trim()
      ? "검색 결과가 없습니다."
      : currentPlaylist()
        ? "재생목록이 비어 있습니다. 영상의 ⋯ 메뉴에서 추가하세요."
        : "영상이 없습니다.";
  }
  empty.textContent = message;
  empty.hidden = !message;
}

// ---------- 시트(화면 내 입력) ----------

function button(label, onClick, className = "button secondary") {
  const element = document.createElement("button");
  element.type = "button";
  element.className = className;
  element.textContent = label;
  element.addEventListener("click", onClick);
  return element;
}

let sheetSubmit = null;

function openSheet(title, content, actions, onSubmit = null) {
  sheetTitle.textContent = title;
  sheetContent.replaceChildren(...content);
  sheetActions.replaceChildren(...actions);
  sheetError.hidden = true;
  sheetSubmit = onSubmit;
  if (!sheet.open) sheet.showModal();
  const field = sheetContent.querySelector("input, select");
  if (field) {
    field.focus();
    if (field.select) field.select();
  }
}

function closeSheet() {
  sheetSubmit = null;
  if (sheet.open) sheet.close();
}

function sheetFail(message) {
  sheetError.textContent = message;
  sheetError.hidden = false;
}

function cancelButton() {
  return button("취소", closeSheet);
}

function submitButton(label, className = "button") {
  const element = document.createElement("button");
  element.type = "submit";
  element.className = className;
  element.textContent = label;
  return element;
}

function textField(value, placeholder) {
  const input = document.createElement("input");
  input.type = "text";
  input.value = value;
  input.placeholder = placeholder;
  input.autocomplete = "off";
  input.setAttribute("autocapitalize", "off");
  input.spellcheck = false;
  return input;
}

function paragraph(text, className = "") {
  const p = document.createElement("p");
  p.textContent = text;
  if (className) p.className = className;
  return p;
}

function openItemMenu(name) {
  const menu = document.createElement("div");
  menu.className = "sheet-menu";
  menu.append(
    button("이름 변경", () => openRename(name)),
    button("폴더로 이동", () => openMove(name)),
  );
  for (const playlist of state.library.playlists) {
    const included = playlist.items.includes(name);
    menu.append(
      button(included ? `‘${playlist.name}’에서 빼기` : `‘${playlist.name}’에 추가`, () =>
        savePlaylists(
          state.library.playlists.map((p) =>
            p.name !== playlist.name ? p : { name: p.name, items: included ? p.items.filter((i) => i !== name) : [...p.items, name] },
          ),
        ),
      ),
    );
  }
  const playlist = currentPlaylist();
  const position = playlist ? playlist.items.indexOf(name) : -1;
  if (playlist && position >= 0) {
    if (position > 0) menu.append(button("재생목록에서 위로", () => reorder(playlist, position, -1)));
    if (position < playlist.items.length - 1) menu.append(button("재생목록에서 아래로", () => reorder(playlist, position, 1)));
  }
  if (state.library.playlists.length === 0) menu.append(paragraph("재생목록에 넣으려면 먼저 ‘새 재생목록’을 만드세요.", "note muted"));
  menu.append(button("삭제", () => openDelete(name), "button secondary danger"));
  const folder = folderOf(name);
  openSheet(fileOf(name), [...(folder ? [paragraph(folder, "muted")] : []), menu], [cancelButton()]);
}

function openRename(name) {
  const file = fileOf(name);
  const extension = extensionOf(name);
  const input = textField(extension ? file.slice(0, -(extension.length + 1)) : file, "새 이름");
  openSheet(
    "이름 변경",
    [input, paragraph(`확장자를 빼고 쓰면 원래 확장자(.${extension})를 붙입니다.`, "note muted")],
    [cancelButton(), submitButton("변경")],
    () => {
      const newName = input.value.trim();
      if (!newName) return sheetFail("새 이름을 입력하세요.");
      if (newName.includes("/")) return sheetFail("이름에는 / 를 쓸 수 없습니다. 폴더 이동을 쓰세요.");
      const finalFile = hasVideoExtension(newName) ? newName : `${newName}.${extension}`;
      if (!checkRelative(finalFile)) return sheetFail("쓸 수 없는 이름입니다(.으로 시작하는 이름 등).");
      mutate(API.rename, "POST", { name, newName }, { moved: { from: name, to: joinName(folderOf(name), finalFile) } });
    },
  );
}

function openMove(name) {
  const select = document.createElement("select");
  select.setAttribute("aria-label", "옮길 폴더");
  select.append(new Option("(최상위 폴더)", ""));
  for (const folder of state.library.folders) select.append(new Option(folder, folder));
  select.value = folderOf(name);
  openSheet(
    "폴더로 이동",
    [paragraph(fileOf(name)), select, ...(state.library.folders.length === 0 ? [paragraph("하위 폴더가 없습니다. ‘새 폴더’로 먼저 만드세요.", "note muted")] : [])],
    [cancelButton(), submitButton("이동")],
    () => {
      const folder = select.value;
      if (folder === folderOf(name)) return sheetFail("이미 이 폴더에 있습니다.");
      mutate(API.move, "POST", { name, folder }, { moved: { from: name, to: joinName(folder, fileOf(name)) } });
    },
  );
}

function openDelete(name) {
  openSheet(
    "영상 삭제",
    [paragraph(`‘${fileOf(name)}’을(를) Mac 의 휴지통으로 옮깁니다. 타임라인 파일도 함께 옮기고 재생목록에서 뺍니다.`)],
    [cancelButton(), submitButton("삭제", "button primary-danger")],
    () => mutate(API.delete, "POST", { name }),
  );
}

function openNewFolder() {
  const input = textField("", "예: 강의/1주차");
  openSheet("새 폴더", [input, paragraph("영상 폴더 아래에 만듭니다. / 로 하위 폴더를 함께 만들 수 있습니다.", "note muted")], [cancelButton(), submitButton("만들기")], () => {
    const folder = input.value.trim().replace(/^\/+|\/+$/g, "");
    if (!folder) return sheetFail("폴더 이름을 입력하세요.");
    if (!checkRelative(folder)) return sheetFail("쓸 수 없는 폴더 이름입니다(빈 조각, .으로 시작하는 조각 등).");
    if (state.library.folders.includes(folder)) return sheetFail("이미 있는 폴더입니다.");
    mutate(API.folders, "POST", { folder });
  });
}

function openNewPlaylist() {
  const input = textField("", "재생목록 이름");
  openSheet("새 재생목록", [input], [cancelButton(), submitButton("만들기")], () => {
    const name = input.value.trim();
    if (!name) return sheetFail("재생목록 이름을 입력하세요.");
    if (state.library.playlists.some((p) => p.name === name)) return sheetFail("같은 이름의 재생목록이 있습니다.");
    savePlaylists([...state.library.playlists, { name, items: [] }], name);
  });
}

function openDeletePlaylist() {
  const playlist = currentPlaylist();
  if (!playlist) return;
  openSheet(
    "재생목록 삭제",
    [paragraph(`‘${playlist.name}’ 재생목록을 삭제합니다. 영상 파일은 그대로 남습니다.`)],
    [cancelButton(), submitButton("삭제", "button primary-danger")],
    () => savePlaylists(state.library.playlists.filter((p) => p.name !== playlist.name), ""),
  );
}

function reorder(playlist, index, delta) {
  const items = [...playlist.items];
  const [item] = items.splice(index, 1);
  items.splice(index + delta, 0, item);
  savePlaylists(state.library.playlists.map((p) => (p.name === playlist.name ? { name: p.name, items } : p)));
}

function savePlaylists(playlists, select) {
  return mutate(API.playlists, "PUT", { playlists }, {
    done: () => {
      if (select !== undefined) state.playlist = select;
    },
  });
}

// ---------- 소스 전환 ----------

function setSource(source) {
  if (state.source === source) return;
  closeSheet();
  unload();
  state.source = source;
  state.current = null;
  state.playlist = "";
  state.query = "";
  search.value = "";
  state.library = emptyLibrary();
  state.connected = false;
  state.local = { files: new Map(), timelines: new Map(), chosen: false, label: "" };
  store(STORAGE.source, source);
  showStatus("");
  renderAll();
  if (source === "remote" && state.server) connect(state.server);
}

// ---------- 이벤트 ----------

for (const element of document.querySelectorAll("[data-source]")) {
  element.addEventListener("click", () => setSource(element.dataset.source));
}

serverForm.addEventListener("submit", (event) => {
  event.preventDefault();
  if (state.busy) return;
  let server;
  try {
    server = normalizeServer(serverInput.value);
  } catch (error) {
    showStatus(error.message, "error");
    return;
  }
  serverInput.value = server;
  unload();
  state.current = null;
  state.playlist = "";
  connect(server);
});

refreshButton.addEventListener("click", () => {
  if (state.server && !state.busy) connect(state.server);
});

search.addEventListener("input", () => {
  state.query = search.value;
  renderList();
});

playlistSelect.addEventListener("change", () => {
  state.playlist = playlistSelect.value;
  renderAll();
});

$("new-folder").addEventListener("click", openNewFolder);
$("new-playlist").addEventListener("click", openNewPlaylist);
deletePlaylistButton.addEventListener("click", openDeletePlaylist);
pipButton.addEventListener("click", togglePip);

for (const element of timelineTabs.querySelectorAll("[data-timeline-tab]")) {
  element.addEventListener("click", () => setTimelineTab(element.dataset.timelineTab));
}

// 사용자가 스크립트 목록을 직접 움직이는 동안은 자동 스크롤을 잠시 멈춘다.
// 자동 스크롤 자체도 scroll 이벤트를 내므로 scroll 이 아니라 입력 이벤트로 판단한다.
// 문장을 누르는 것(탭)은 스크롤이 아니므로 멈추지 않는다.
for (const type of ["touchmove", "wheel", "keydown"]) {
  scriptList.addEventListener(type, pauseScriptScroll, { passive: true });
}
scriptList.addEventListener("pointerdown", (event) => {
  // 문장 버튼이 아닌 곳(스크롤 막대 등)을 잡으면 직접 스크롤로 본다.
  if (event.target === scriptList) pauseScriptScroll();
});

sheetForm.addEventListener("submit", (event) => {
  event.preventDefault();
  if (!state.busy && sheetSubmit) sheetSubmit();
});

sheet.addEventListener("click", (event) => {
  // 바깥(배경)을 누르면 닫는다.
  if (event.target === sheet && !state.busy) closeSheet();
});

for (const [id, fromFolder] of [["pick-folder", true], ["pick-files", false]]) {
  const input = $(id);
  input.addEventListener("change", () => {
    chooseLocal(input.files ?? [], fromFolder);
    input.value = "";
  });
}

video.addEventListener("loadedmetadata", () => {
  if (state.pendingSeek !== null) {
    video.currentTime = Math.min(state.pendingSeek, video.duration || state.pendingSeek);
    state.pendingSeek = null;
  }
});

video.addEventListener("timeupdate", updateChapter);
video.addEventListener("seeked", updateChapter);

// 자동 재생 설정(autoplayNext)은 보드가 바꾸면 window.pieceSettings 가 갱신되므로 끝날 때마다 읽는다.
video.addEventListener("ended", playNext);

video.addEventListener("error", () => {
  if (!state.current || !video.getAttribute("src")) return;
  showStatus(
    state.source === "remote"
      ? "이 영상을 재생할 수 없습니다. 서버 연결이나 파일 형식을 확인하세요."
      : "이 영상을 재생할 수 없습니다. 파일 형식을 확인하세요.",
    "error",
  );
});

video.addEventListener("enterpictureinpicture", renderPip);
video.addEventListener("leavepictureinpicture", renderPip);
video.addEventListener("webkitpresentationmodechanged", renderPip);

window.addEventListener("piece-settings-change", renderList);

// ---------- 시작 ----------

state.source = stored(STORAGE.source) === "local" ? "local" : "remote";
state.timelineTab = TIMELINE_TABS.includes(stored(STORAGE.timelineTab)) ? stored(STORAGE.timelineTab) : "chapters";
const savedServer = stored(STORAGE.server);
if (savedServer) {
  try {
    state.server = normalizeServer(savedServer);
    serverInput.value = state.server;
  } catch {
    state.server = "";
  }
}
renderAll();
if (state.source === "remote" && state.server) connect(state.server);
