"use strict";

// macOS 모듈(crates/video-player/src/library.rs)의 VIDEO_EXTENSIONS 와 같아야 한다.
const VIDEO_EXTENSIONS = ["mp4", "m4v", "mov"];
const MAX_VIDEOS = 2000;

const video = document.getElementById("video");
const placeholder = document.getElementById("placeholder");
const hint = document.getElementById("hint");
const folderName = document.getElementById("folder-name");
const list = document.getElementById("videos");
const count = document.getElementById("count");

let videos = [];
let current = -1;
let objectUrl = null;
let chosen = false;

function setting(key, fallback) {
  const value = window.pieceSettings?.[key];
  return typeof value === "boolean" ? value : fallback;
}

function isVideo(file) {
  const extension = file.name.split(".").pop()?.toLowerCase();
  return VIDEO_EXTENSIONS.includes(extension) && !file.name.startsWith(".");
}

function relativeName(file) {
  // 폴더 선택은 "폴더/하위/파일" 형식이다. 고른 폴더 이름은 빼고 그 아래 경로만 보인다.
  const path = file.webkitRelativePath || file.name;
  const parts = path.split("/");
  return parts.length > 1 ? parts.slice(1).join("/") : path;
}

function compareNames(a, b) {
  const left = a.name.toLowerCase();
  const right = b.name.toLowerCase();
  return left < right ? -1 : left > right ? 1 : a.name < b.name ? -1 : a.name > b.name ? 1 : 0;
}

function choose(files, fromFolder) {
  const all = Array.from(files);
  const picked = all
    .filter((file) => isVideo(file) && !relativeName(file).split("/").some((part) => part.startsWith(".")))
    .map((file) => ({ name: relativeName(file), file }))
    .sort(compareNames)
    .slice(0, MAX_VIDEOS);
  if (all.length === 0) return;
  const folder = fromFolder ? all[0].webkitRelativePath.split("/")[0] : "";
  folderName.textContent = folder || `선택한 파일 ${all.length}개`;
  chosen = true;
  videos = picked;
  current = -1;
  unload();
  render();
  if (videos.length > 0) play(0);
}

function unload() {
  video.pause();
  video.removeAttribute("src");
  video.load();
  if (objectUrl) URL.revokeObjectURL(objectUrl);
  objectUrl = null;
}

function play(index) {
  const entry = videos[index];
  if (!entry) return;
  unload();
  current = index;
  objectUrl = URL.createObjectURL(entry.file);
  video.src = objectUrl;
  render();
  video.play().catch(() => {
    // 자동 재생이 막히면 사용자가 재생 버튼을 누른다.
  });
}

function render() {
  count.textContent = videos.length > 0 ? `${videos.length}개` : "";
  list.replaceChildren(
    ...videos.map((entry, index) => {
      const item = document.createElement("li");
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = entry.name;
      button.setAttribute("aria-current", String(index === current));
      button.addEventListener("click", () => play(index));
      item.append(button);
      return item;
    }),
  );
  const playing = current >= 0;
  video.hidden = !playing;
  placeholder.hidden = playing;
  if (!playing) {
    hint.textContent =
      !chosen
        ? "영상이 있는 폴더를 선택하세요"
        : videos.length === 0
          ? "재생할 영상(mp4·m4v·mov)이 없습니다"
          : "목록에서 영상을 선택하세요";
  }
}

// 자동 재생 설정(autoplayNext)은 보드가 바꾸면 window.pieceSettings 가 갱신되므로 끝날 때마다 읽는다.
video.addEventListener("ended", () => {
  if (setting("autoplayNext", true) && current + 1 < videos.length) play(current + 1);
});

video.addEventListener("error", () => {
  hint.textContent = "이 영상을 재생할 수 없습니다";
  video.hidden = true;
  placeholder.hidden = false;
});

for (const [id, fromFolder] of [["pick-folder", true], ["pick-files", false]]) {
  const input = document.getElementById(id);
  input.addEventListener("change", () => {
    choose(input.files ?? [], fromFolder);
    input.value = "";
  });
}

render();
