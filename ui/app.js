const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const startBtn = document.getElementById("start-btn");
const claimBtn = document.getElementById("claim-btn");
const stopBtn = document.getElementById("stop-btn");
const badgeEl = document.getElementById("status-badge");
const questNameEl = document.getElementById("quest-name");
const counterEl = document.getElementById("quest-counter");
const progressFillEl = document.getElementById("progress-fill");
const progressTextEl = document.getElementById("progress-text");
const detailEl = document.getElementById("detail-text");

function setBadge(text, type) {
  badgeEl.textContent = text;
  badgeEl.className = `badge ${type}`;
}

function setProgress(pct) {
  const clamped = Math.max(0, Math.min(100, Number(pct || 0)));
  progressFillEl.style.width = `${clamped}%`;
  progressTextEl.textContent = `${clamped.toFixed(1)}%`;
}

function setRunningState(running) {
  startBtn.disabled = running;
  stopBtn.disabled = !running;
  startBtn.textContent = running ? "RUNNING..." : "START";
}

listen("quest-ui", (event) => {
  const data = event.payload || {};
  const status = data.status || "";

  if (data.questName) questNameEl.textContent = data.questName;
  if (typeof data.completed === "number" && typeof data.total === "number") {
    counterEl.textContent = `Completed: ${data.completed} / ${data.total}`;
  }
  if (typeof data.percent === "number") {
    setProgress(data.percent);
  }
  if (data.detail) {
    detailEl.textContent = data.detail;
  }

  switch (status) {
    case "RESTARTING":
      setBadge("RESTARTING", "restarting");
      startBtn.disabled = true;
      startBtn.textContent = "RESTARTING...";
      break;
    case "READY":
      setBadge("READY", "ready");
      setRunningState(false);
      break;
    case "RUNNING":
    case "NEED_REAL_GAME":
      setBadge("RUNNING", "running");
      setRunningState(true);
      break;
    case "EMPTY":
      setBadge("NO QUESTS", "idle");
      questNameEl.textContent = "No Active Quests";
      setProgress(0);
      setRunningState(false);
      break;
    case "ALL_DONE":
      setBadge("COMPLETED", "ready");
      questNameEl.textContent = "All Quests Completed!";
      setProgress(100);
      setRunningState(false);
      break;
    case "CLAIMED":
      setBadge("CLAIMED", "ready");
      claimBtn.disabled = false;
      claimBtn.textContent = "CLAIM";
      break;
    case "STOPPED":
      setBadge("STOPPED", "idle");
      questNameEl.textContent = "Stopped";
      setRunningState(false);
      break;
    case "ERROR":
      setBadge("ERROR", "error");
      claimBtn.disabled = false;
      claimBtn.textContent = "CLAIM";
      setRunningState(false);
      break;
  }
});

startBtn.addEventListener("click", async () => {
  setRunningState(true);
  setBadge("CHECKING", "running");
  detailEl.textContent = "Checking Discord connection...";
  try {
    await invoke("start_quests");
  } catch (err) {
    setBadge("ERROR", "error");
    detailEl.textContent = String(err);
    setRunningState(false);
  }
});

claimBtn.addEventListener("click", async () => {
  claimBtn.disabled = true;
  claimBtn.textContent = "CLAIMING...";
  detailEl.textContent = "Checking completed quests to claim...";
  try {
    await invoke("claim_rewards");
  } catch (err) {
    setBadge("ERROR", "error");
    detailEl.textContent = String(err);
  } finally {
    claimBtn.disabled = false;
    claimBtn.textContent = "CLAIM";
  }
});

stopBtn.addEventListener("click", async () => {
  detailEl.textContent = "Stopping active quests...";
  try {
    await invoke("stop_quests");
  } catch (err) {
    detailEl.textContent = String(err);
  }
});

window.addEventListener("DOMContentLoaded", async () => {
  try {
    const res = await invoke("check_setup");
    if (res.ready) {
      setBadge("READY", "ready");
      detailEl.textContent = "Ready. Accept quests in Discord & click START, or click CLAIM.";
    } else {
      setBadge("SETUP NEEDED", "restarting");
      detailEl.textContent = "Click START to configure & restart Discord automatically.";
    }
  } catch (err) {
    setBadge("ERROR", "error");
    detailEl.textContent = String(err);
  }
});
