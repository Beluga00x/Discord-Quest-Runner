const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

let allQuests = [];
let activeFilter = "accepted";
let searchQuery = "";
let logCount = 0;
let isDiscordConnected = false;
let isRunnerActive = false;
let isRunnerPaused = false;
let isAcceptingAll = false;
let lockedTargetQuestId = null;
let pendingRestartAction = null;
let lastQuestSignature = "";
let lastActiveUserId = "";
let detectedChannel = "";
let detectedUsername = "";

// Live smooth timer state for the currently active quest
let activeQuestId = null;
let liveDisplaySec = 0;
let liveServerSec = 0;
let liveTotalSec = 0;
let liveLastTickMs = 0;

const connDot = document.getElementById("conn-dot");
const connText = document.getElementById("conn-text");
const brandNameEl = document.getElementById("brand-name");
const questsGrid = document.getElementById("quests-grid");
const consoleLogs = document.getElementById("console-logs");
const drawerLatest = document.getElementById("drawer-latest");
const logCountEl = document.getElementById("log-count");
const logDrawer = document.getElementById("log-drawer");
const drawerArrow = document.getElementById("drawer-arrow");

const statReady = document.getElementById("stat-ready");
const statUnclaimed = document.getElementById("stat-unclaimed");
const statClaimed = document.getElementById("stat-claimed");

const smartBanner = document.getElementById("smart-banner");
const smartStepBadge = document.getElementById("smart-step-badge");
const smartMsg = document.getElementById("smart-msg");
const smartActionSlot = document.getElementById("smart-action-slot");

const heroRing = document.getElementById("hero-ring");
const heroPct = document.getElementById("hero-pct");
const heroState = document.getElementById("hero-state");
const heroQueue = document.getElementById("hero-queue");
const heroNativeExe = document.getElementById("hero-native-exe");
const heroTitle = document.getElementById("hero-title");
const heroSub = document.getElementById("hero-sub");
const heroTimer = document.getElementById("hero-timer");
const heroBarFill = document.getElementById("hero-bar-fill");
const heroSyncNote = document.getElementById("hero-sync-note");

const runAllBtn = document.getElementById("run-all-btn");
const stopAllBtn = document.getElementById("stop-all-btn");
const refreshBtn = document.getElementById("refresh-btn");
const claimAllBtn = document.getElementById("claim-all-btn");
const restartDiscordBtn = document.getElementById("restart-discord-btn");
const openSettingsBtn = document.getElementById("open-settings-btn");
const questSearchInput = document.getElementById("quest-search-input");
const optAutoclaim = document.getElementById("opt-autoclaim");

const settingsModal = document.getElementById("settings-modal");
const setCloseBtn = document.getElementById("set-close-btn");
const setDoneBtn = document.getElementById("set-done-btn");
const setRescanBtn = document.getElementById("set-rescan-btn");
const setActiveInfo = document.getElementById("set-active-info");
const setClientBadge = document.getElementById("set-client-badge");
const setTokenInput = document.getElementById("set-token-input");
const setSaveTokenBtn = document.getElementById("set-save-token-btn");
const setClearBtn = document.getElementById("set-clear-btn");


const restartModal = document.getElementById("restart-modal");
const modalTitle = document.getElementById("modal-title");
const modalDesc = document.getElementById("modal-desc");
const modalCancelBtn = document.getElementById("modal-cancel-btn");
const modalConfirmBtn = document.getElementById("modal-confirm-btn");

const detailsModal = document.getElementById("details-modal");
const detCloseBtn = document.getElementById("det-close-btn");

const RING_CIRCUMFERENCE = 175.93;

function addLog(msg) {
  logCount++;
  logCountEl.textContent = String(logCount);
  drawerLatest.textContent = msg;
  const line = document.createElement("div");
  line.className = "log-line";
  const now = new Date().toLocaleTimeString();
  line.innerHTML = `<span class="log-time">[${now}]</span>${escapeHtml(msg)}`;
  consoleLogs.appendChild(line);
  while (consoleLogs.children.length > 150) {
    consoleLogs.removeChild(consoleLogs.firstChild);
  }
  consoleLogs.scrollTop = consoleLogs.scrollHeight;
}

function escapeHtml(str) {
  return String(str)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
}

function fmtTime(sec) {
  const s = Math.max(0, Math.floor(sec || 0));
  const m = Math.floor(s / 60);
  const r = s % 60;
  return `${String(m).padStart(2, "0")}:${String(r).padStart(2, "0")}`;
}

function setHeroProgress(pct, doneSec, totalSec, serverSec) {
  const clamped = Math.max(0, Math.min(100, Number(pct || 0)));
  const offset = RING_CIRCUMFERENCE - (clamped / 100) * RING_CIRCUMFERENCE;
  heroRing.style.strokeDashoffset = String(offset.toFixed(2));
  heroRing.style.stroke = clamped >= 100 ? "#34d399" : "#38bdf8";
  heroPct.textContent = `${Math.round(clamped)}%`;
  heroBarFill.style.width = `${clamped.toFixed(1)}%`;
  if (typeof doneSec === "number" && typeof totalSec === "number") {
    heroTimer.textContent = `${fmtTime(doneSec)} / ${fmtTime(totalSec)}`;
  }
  if (typeof serverSec === "number") {
    heroSyncNote.textContent = `Server synced: ${fmtTime(serverSec)}`;
  }
}

// Smooth 1-second visual ticker while waiting for Discord's 30s server heartbeat
setInterval(() => {
  if (!activeQuestId || liveTotalSec <= 0) return;
  const now = Date.now();
  const delta = Math.max(0, Math.min(5, (now - liveLastTickMs) / 1000));
  liveLastTickMs = now;

  const q = allQuests.find(x => x.id === activeQuestId);
  if (!q || !q.isRunning || q.completed) return;

  // Never drift more than 14s ahead of last confirmed Discord server value
  const ceiling = Math.min(Math.max(0, liveTotalSec - 1), liveServerSec + 14);
  if (liveDisplaySec < ceiling) {
    liveDisplaySec = Math.min(ceiling, liveDisplaySec + delta);
    const pct = (liveDisplaySec / liveTotalSec) * 100;
    setHeroProgress(pct, liveDisplaySec, liveTotalSec, liveServerSec);

    q.secondsDone = liveDisplaySec;
    const fillEl = document.getElementById(`q-fill-${q.id}`);
    const metaEl = document.getElementById(`q-meta-${q.id}`);
    if (fillEl) fillEl.style.width = `${pct.toFixed(1)}%`;
    if (metaEl) metaEl.innerHTML = `<span>${fmtTime(liveDisplaySec)} / ${fmtTime(liveTotalSec)}</span><strong>${Math.round(pct)}%</strong>`;
  }
}, 1000);

function taskLabel(t) {
  switch (t) {
    case "PLAY_ON_DESKTOP": return "Desktop Game";
    case "WATCH_VIDEO": return "Video Quest";
    case "WATCH_VIDEO_ON_MOBILE": return "Mobile Video";
    case "STREAM_ON_DESKTOP": return "Stream Game";
    case "PLAY_ACTIVITY": return "Activity";
    default: return t || "Quest";
  }
}

function isVideoQuest(q) {
  return q && (q.taskType === "WATCH_VIDEO" || q.taskType === "WATCH_VIDEO_ON_MOBILE");
}

function updateSmartGuide() {
  const acceptedReady = allQuests.filter(q => q.enrolled && !q.completed && !q.expired);
  const unacceptedList = allQuests.filter(q => !q.enrolled && !q.completed && !q.expired);
  const unclaimed = allQuests.filter(q => q.completed && !q.claimed);

  if (!isDiscordConnected) {
    smartBanner.classList.remove("ready");
    smartStepBadge.textContent = "STEP 1";
    smartMsg.innerHTML = "Connect to Discord first so BELUGA can sync your quests (asks permission before restarting).";
    smartActionSlot.innerHTML = `<button class="pill-btn primary sm" onclick="document.getElementById('restart-discord-btn').click()">↻ Connect Discord</button>`;
    return;
  }

  if (isRunnerActive) {
    smartBanner.classList.add("ready");
    smartStepBadge.textContent = "RUNNING";
    smartMsg.innerHTML = "Quests are currently <b>running automatically</b>. You can monitor progress below or click <b>■ Stop</b>.";
    smartActionSlot.innerHTML = `<button class="pill-btn danger sm" onclick="document.getElementById('stop-all-btn').click()">■ Stop</button>`;
    return;
  }

  if (isAcceptingAll) {
    smartBanner.classList.add("ready");
    smartStepBadge.textContent = "STEP 2";
    smartMsg.innerHTML = "Accepting quests safely (with rate-limit protection)...";
    smartActionSlot.innerHTML = `<button class="pill-btn primary sm" disabled>⏳ Accepting...</button>`;
    return;
  }

  if (acceptedReady.length > 0) {
    smartBanner.classList.add("ready");
    smartStepBadge.textContent = "STEP 3";
    smartMsg.innerHTML = `You have <b>${acceptedReady.length} accepted quest(s)</b> ready. Click <b>▶ Start All</b> to start!`;
    smartActionSlot.innerHTML = `<button class="pill-btn primary sm" onclick="document.getElementById('run-all-btn').click()">▶ Start All</button>`;
  } else if (unacceptedList.length > 0) {
    smartBanner.classList.remove("ready");
    smartStepBadge.textContent = "STEP 2";
    smartMsg.innerHTML = `You have <b>${unacceptedList.length} unaccepted quest(s)</b>. Click <b>✓ Accept Quests</b> first, then start in Step 3.`;
    smartActionSlot.innerHTML = `<button class="pill-btn primary sm" onclick="acceptAllQuests()">✓ Accept Quests</button>`;
  } else if (unclaimed.length > 0) {
    smartBanner.classList.add("ready");
    smartStepBadge.textContent = "CLAIM";
    smartMsg.innerHTML = `<b>${unclaimed.length} quest(s)</b> finished! Claim your rewards in Discord or click <b>Claim All</b>.`;
    smartActionSlot.innerHTML = `<button class="pill-btn mint sm" onclick="claimAllQuests()">Claim All</button>`;
  } else {
    smartBanner.classList.remove("ready");
    smartStepBadge.textContent = "STEP 2";
    smartMsg.innerHTML = "No new quests found right now. Open <b>Not Accepted</b> tab or check back later.";
    smartActionSlot.innerHTML = `<button class="pill-btn ghost sm" onclick="document.querySelector('[data-filter=&quot;available&quot;]').click()">Accept Quests</button>`;
  }
}

function showConfirmModal({ title, desc, note, cancelText, confirmText, onConfirm }) {
  modalTitle.textContent = title;
  modalDesc.textContent = desc;
  const noteEl = restartModal.querySelector(".modal-note");
  if (noteEl) {
    if (note) {
      noteEl.innerHTML = note;
      noteEl.style.display = "block";
    } else {
      noteEl.style.display = "none";
    }
  }
  modalCancelBtn.textContent = cancelText || "Cancel";
  modalConfirmBtn.textContent = confirmText || "Confirm";
  pendingRestartAction = onConfirm;
  restartModal.classList.add("open");
}

function askRestartPermission(titleText, descText, onApproved) {
  showConfirmModal({
    title: titleText,
    desc: descText,
    note: "• Any active voice call or screen share will briefly disconnect.<br/>• Your Discord login and settings remain 100% safe.",
    cancelText: "Not Now",
    confirmText: "Yes, Restart & Connect",
    onConfirm: onApproved
  });
}

modalCancelBtn.addEventListener("click", () => {
  restartModal.classList.remove("open");
  pendingRestartAction = null;
  addLog("Action cancelled by user.");
});

modalConfirmBtn.addEventListener("click", async () => {
  restartModal.classList.remove("open");
  const action = pendingRestartAction;
  pendingRestartAction = null;
  if (typeof action === "function") {
    await action();
  }
});

detCloseBtn.addEventListener("click", () => detailsModal.classList.remove("open"));
detailsModal.addEventListener("click", (e) => {
  if (e.target === detailsModal) detailsModal.classList.remove("open");
});

window.openQuestDetails = (questId) => {
  const q = allQuests.find(x => x.id === questId);
  if (!q) return;

  const shownVal = (q.id === activeQuestId && liveDisplaySec > q.secondsDone && !q.completed) ? liveDisplaySec : q.secondsDone; const pct = q.secondsNeeded > 0 ? Math.min(100, (shownVal / q.secondsNeeded) * 100) : 0;
  document.getElementById("det-task-type").textContent = taskLabel(q.taskType);
  document.getElementById("det-title").textContent = q.questName;
  document.getElementById("det-desc").textContent = q.description || `Complete the ${taskLabel(q.taskType)} objective for ${q.appName} to earn ${q.rewardName}.`;
  document.getElementById("det-reward").textContent = q.rewardName || "Discord Reward";
  document.getElementById("det-appid").textContent = `${q.appName} (ID: ${q.appId || "N/A"})`;
  document.getElementById("det-progress").textContent = `${fmtTime(shownVal)} / ${fmtTime(q.secondsNeeded)} (${pct.toFixed(1)}%)`;
  document.getElementById("det-expires").textContent = q.expiresLabel || "Active";
  document.getElementById("det-status").textContent = q.claimed
    ? "Reward Claimed ✓"
    : q.completed
      ? "Completed (Ready to Claim)"
      : q.secondsDone > 0
        ? `In Progress (${Math.round(pct)}% completed)`
        : q.enrolled
          ? "Accepted & Ready to Run"
          : "Not Accepted Yet";

  const actionsEl = document.getElementById("det-actions");
  if (q.claimed) {
    actionsEl.innerHTML = `<button class="pill-btn ghost" onclick="document.getElementById('details-modal').classList.remove('open')">Close</button>`;
  } else if (q.completed) {
    actionsEl.innerHTML = `
      <button class="pill-btn ghost" onclick="document.getElementById('details-modal').classList.remove('open')">Close</button>
      <button class="pill-btn mint" onclick="document.getElementById('details-modal').classList.remove('open'); claimSingleQuest('${q.id}')">Claim Reward</button>
    `;
  } else if (!q.enrolled) {
    actionsEl.innerHTML = `
      <button class="pill-btn ghost" onclick="document.getElementById('details-modal').classList.remove('open')">Close</button>
      <button class="pill-btn primary" onclick="document.getElementById('details-modal').classList.remove('open'); acceptQuest('${q.id}')">Accept Quest</button>
    `;
  } else {
    const label = q.secondsDone > 0 ? `▶ Resume (${Math.round(pct)}%)` : "▶ Run This Quest";
    actionsEl.innerHTML = `
      <button class="pill-btn ghost" onclick="document.getElementById('details-modal').classList.remove('open')">Close</button>
      <button class="pill-btn primary" onclick="document.getElementById('details-modal').classList.remove('open'); runSingleQuest('${q.id}')">${label}</button>
    `;
  }

  detailsModal.classList.add("open");
};

function renderQuests() {
  const acceptedList = allQuests.filter(q => q.enrolled && !q.completed && !q.expired);
  const availableList = allQuests.filter(q => !q.enrolled && !q.completed && !q.expired);
  const completedList = allQuests.filter(q => q.completed && !q.claimed);
  const claimedList = allQuests.filter(q => q.claimed);

  statReady.textContent = String(acceptedList.length);
  statUnclaimed.textContent = String(completedList.length);
  statClaimed.textContent = String(claimedList.length);

  document.getElementById("tab-cnt-accepted").textContent = String(acceptedList.length);
  document.getElementById("tab-cnt-available").textContent = String(availableList.length);
  document.getElementById("tab-cnt-completed").textContent = String(completedList.length);
  document.getElementById("tab-cnt-claimed").textContent = String(claimedList.length);

  updateSmartGuide();

  let filtered = acceptedList;
  if (activeFilter === "available") filtered = availableList;
  else if (activeFilter === "completed") filtered = completedList;
  else if (activeFilter === "claimed") filtered = claimedList;

  if (searchQuery) {
    filtered = filtered.filter(q =>
      `${q.questName} ${q.appName} ${q.rewardName}`.toLowerCase().includes(searchQuery)
    );
  }

  const naBar = document.getElementById("not-accepted-bar");
  const naBarText = document.getElementById("na-bar-text");
  const acceptAllBtn = document.getElementById("accept-all-btn");
  if (naBar && naBarText && acceptAllBtn) {
    if (activeFilter === "available" && (filtered.length > 0 || isAcceptingAll)) {
      naBar.style.display = "flex";
      naBarText.textContent = `✦ ${filtered.length} unaccepted quest(s) ready to accept`;
      if (!isAcceptingAll) {
        acceptAllBtn.disabled = false;
        acceptAllBtn.textContent = `✓ Accept All (${filtered.length})`;
      }
    } else {
      naBar.style.display = "none";
    }
  }

  if (filtered.length === 0) {
    const emptyHints = {
      accepted: "No accepted quests in your queue right now.<br/>Switch to <b>Not Accepted</b> or accept a quest in Discord, then click <b>↻ Sync</b>.",
      available: "No unaccepted quests found. Click <b>↻ Sync</b> to refresh from Discord.",
      completed: "No completed quests waiting to be claimed.",
      claimed: "No claimed quests yet."
    };
    questsGrid.innerHTML = `<div class="empty-card">${emptyHints[activeFilter] || "No quests found."}</div>`;
    return;
  }

  questsGrid.innerHTML = filtered.map(q => {
    const shownVal = (q.id === activeQuestId && liveDisplaySec > q.secondsDone && !q.completed) ? liveDisplaySec : q.secondsDone; const pct = q.secondsNeeded > 0 ? Math.min(100, (shownVal / q.secondsNeeded) * 100) : 0;
    const isPartial = q.enrolled && !q.completed && q.secondsDone > 0;

    let stateClass = isPartial ? "partial" : "";
    let stateText = isPartial ? `${Math.round(pct)}% DONE` : (q.enrolled ? "ACCEPTED" : "NOT ACCEPTED");
    let btnHtml = isPartial
      ? `<button class="qc-action resume" onclick="event.stopPropagation(); runSingleQuest('${q.id}')">▶ Resume</button>`
      : `<button class="qc-action" onclick="event.stopPropagation(); runSingleQuest('${q.id}')">▶ Run</button>`;

    if (q.isRunning) {
      stateClass = "running";
      stateText = "RUNNING";
      btnHtml = `<span style="font-size:10.5px;color:#38bdf8;font-weight:700;">Running...</span>`;
    } else if (q.claimed) {
      stateClass = "claimed";
      stateText = "CLAIMED ✓";
      btnHtml = `<button class="qc-action" disabled>Claimed</button>`;
    } else if (q.completed) {
      stateClass = "completed";
      stateText = "COMPLETED";
      btnHtml = `<button class="qc-action claim" onclick="event.stopPropagation(); claimSingleQuest('${q.id}')">Claim</button>`;
    } else if (!q.enrolled) {
      if (q.isInteractive) {
        stateClass = "interactive";
        stateText = "INTERACTIVE";
      }
      btnHtml = `<button id="q-accept-${q.id}" class="qc-action accept" onclick="event.stopPropagation(); acceptQuest('${q.id}')">Accept</button>`;
    } else if (q.isInteractive) {
      stateClass = "interactive";
      stateText = "INTERACTIVE";
      btnHtml = `<button class="qc-action accept" onclick="event.stopPropagation(); openQuestInDiscord('${q.id}')">Open</button>`;
    }

    return `
      <div class="q-card ${q.isRunning ? "running" : ""}" onclick="openQuestDetails('${q.id}')">
        <div>
          <div class="qc-head">
            <span class="qc-chip">${escapeHtml(taskLabel(q.taskType))}</span>
            <span class="qc-state ${stateClass}">${stateText}</span>
          </div>
          <div class="qc-title" title="${escapeHtml(q.questName)}">${escapeHtml(q.questName)}</div>
          <div class="qc-game">${escapeHtml(q.appName)}</div>
          <div class="qc-reward">★ ${escapeHtml(q.rewardName || "Discord Reward")}</div>
        </div>
        <div>
          <div class="qc-meta" id="q-meta-${q.id}">
            <span>${fmtTime(shownVal)} / ${fmtTime(q.secondsNeeded)}</span>
            <strong>${Math.round(pct)}%</strong>
          </div>
          <div class="qc-track">
            <div class="qc-fill ${q.completed ? "done" : ""}" id="q-fill-${q.id}" style="width: ${pct.toFixed(1)}%;"></div>
          </div>
          <div class="qc-foot">
            <span class="qc-exp">${q.expiresLabel ? "Ends " + escapeHtml(q.expiresLabel) : ""}</span>
            ${btnHtml}
          </div>
        </div>
      </div>
    `;
  }).join("");
}

async function ensureConnectedWithPermission() {
  const status = await invoke("check_discord_connection");
  if (status.connected) {
    isDiscordConnected = true;
    return true;
  }

  try {
    const rescan = await invoke("rescan_discord_accounts");
    if (rescan && rescan.connected) {
      isDiscordConnected = true;
      return true;
    }
  } catch (_) { }

  addLog("No Discord / Phoenix session detected. Open ⚙ Settings to enter a manual token.");
  if (settingsModal) settingsModal.classList.add("open");
  return false;
}

window.openQuestInDiscord = async (questId) => {
  if (!(await ensureConnectedWithPermission())) return;
  addLog(`Opening quest ${questId} in Discord...`);
  try {
    await invoke("open_quest_in_discord", { questId });
  } catch (err) {
    addLog(`Open quest error: ${err}`);
  }
};

window.acceptQuest = async (questId) => {
  if (!(await ensureConnectedWithPermission())) return;
  const q = allQuests.find(x => x.id === questId);
  const btn = document.getElementById(`q-accept-${questId}`);
  if (btn) {
    btn.disabled = true;
    btn.textContent = "⏳...";
  }
  addLog(`Accepting quest: ${q ? q.questName : questId}...`);
  try {
    const res = await invoke("accept_quest", { questId, skipRefresh: false });
    if (res && res.ok) {
      if (q) q.enrolled = true;
      lastQuestSignature = "";
      renderQuests();
    } else {
      const msg = res?.message || "Needs confirmation in Discord";
      if (heroSub) heroSub.textContent = msg;
      addLog(msg);
      if (res?.needsDiscord) {
        await invoke("open_quest_in_discord", { questId });
      }
      if (btn) {
        btn.disabled = false;
        btn.textContent = "Accept";
      }
    }
  } catch (err) {
    addLog(`Accept quest error: ${err}`);
    if (heroSub) heroSub.textContent = `Accept error: ${err}`;
    if (btn) {
      btn.disabled = false;
      btn.textContent = "Accept";
    }
  }
};

window.acceptAllQuests = async () => {
  if (isAcceptingAll) return;
  if (!(await ensureConnectedWithPermission())) return;

  let targets = allQuests.filter(q => !q.enrolled && !q.completed && !q.expired);
  if (searchQuery) {
    targets = targets.filter(q =>
      `${q.questName} ${q.appName} ${q.rewardName}`.toLowerCase().includes(searchQuery)
    );
  }
  if (targets.length === 0) return;

  isAcceptingAll = true;
  const acceptAllBtn = document.getElementById("accept-all-btn");
  if (acceptAllBtn) acceptAllBtn.disabled = true;

  let acceptedOk = 0;
  let skipped = 0;
  addLog(`Starting Accept All for ${targets.length} quest(s) with rate-limit protection...`);

  try {
    for (let i = 0; i < targets.length; i++) {
      const q = targets[i];
      if (acceptAllBtn) {
        acceptAllBtn.textContent = `⏳ Accepting ${i + 1} / ${targets.length}...`;
      }
      try {
        const res = await invoke("accept_quest", { questId: q.id, skipRefresh: true });
        if (res && res.ok) {
          q.enrolled = true;
          acceptedOk += 1;
          addLog(`Accepted (${i + 1}/${targets.length}): ${q.questName}`);
          renderQuests();
        } else {
          skipped += 1;
          addLog(`Skipped ${q.questName}: ${res?.message || "Needs manual confirmation"}`);
          if (res?.rateLimited) {
            await new Promise(r => setTimeout(r, 3000));
          }
        }
      } catch (err) {
        skipped += 1;
        addLog(`Accept error (${q.questName}): ${err}`);
      }

      if (i < targets.length - 1) {
        const delayMs = 1200 + Math.floor(Math.random() * 400);
        await new Promise(r => setTimeout(r, delayMs));
      }
    }
  } finally {
    isAcceptingAll = false;
    try {
      await invoke("refresh_quests", { silent: true });
    } catch (_) { }
    addLog(`Accept All finished: ${acceptedOk} accepted, ${skipped} skipped.`);
    renderQuests();
  }
};

window.runSingleQuest = async (questId) => {
  if (isRunnerActive) {
    if (questId === activeQuestId) return;
    const currentQ = allQuests.find(x => x.id === activeQuestId);
    const nextQ = allQuests.find(x => x.id === questId);
    const currentName = currentQ ? currentQ.questName : "Current quest";
    const nextName = nextQ ? nextQ.questName : "this quest";
    showConfirmModal({
      title: "Overwrite Running Quest?",
      desc: `"${currentName}" is currently running. Do you want to stop it and start "${nextName}" instead?`,
      note: "• Any progress already synced to Discord will be saved.",
      cancelText: "Keep Running",
      confirmText: "Yes, Switch Quest",
      onConfirm: async () => {
        addLog(`Stopping "${currentName}" to start "${nextName}"...`);
        isRunnerActive = false;
        activeQuestId = null;
        liveServerSec = 0;
        liveDisplaySec = 0;
        liveTotalSec = 0;
        allQuests.forEach(item => { item.isRunning = false; });
        try { await invoke("stop_quests"); } catch (_) { }
        await new Promise(r => setTimeout(r, 350));
        await window.runSingleQuest(questId);
      }
    });
    return;
  }
  if (!(await ensureConnectedWithPermission())) return;
  isRunnerActive = true;
  lockedTargetQuestId = questId;
  runAllBtn.disabled = true;
  runAllBtn.textContent = "⏳ Starting...";
  stopAllBtn.disabled = false;
  heroState.textContent = "STARTING";
  heroState.className = "live-tag running";
  const q = allQuests.find(x => x.id === questId);
  if (q) {
    activeQuestId = q.id;
    liveServerSec = q.secondsDone || 0;
    liveDisplaySec = q.secondsDone || 0;
    liveTotalSec = q.secondsNeeded || 0;
    liveLastTickMs = Date.now();
    q.isRunning = true;
    heroTitle.textContent = q.questName;
    heroSub.textContent = `Starting ${q.questName}...`;
    renderQuests();
  } else {
    updateSmartGuide();
  }
  addLog(`Starting quest ${questId}...`);
  try {
    await invoke("run_quests", {
      targetQuestId: questId,
      autoClaim: optAutoclaim.checked
    });
  } catch (err) {
    isRunnerActive = false;
    lockedTargetQuestId = null;
    activeQuestId = null;
    liveServerSec = 0;
    liveDisplaySec = 0;
    liveTotalSec = 0;
    if (q) q.isRunning = false;
    runAllBtn.disabled = false;
    runAllBtn.textContent = "▶ Start All";
    stopAllBtn.disabled = true;
    renderQuests();
    addLog(`Run error: ${err}`);
  }
};

window.claimAllQuests = async () => {
  if (!(await ensureConnectedWithPermission())) return;
  const firstUnclaimed = allQuests.find(q => q.completed && !q.claimed);
  const questId = firstUnclaimed ? firstUnclaimed.id : "";
  addLog("Opening Discord to claim completed quest rewards (captcha verification required in Discord)...");
  try {
    await invoke("open_quest_in_discord", { questId });
  } catch (err) {
    addLog(`Open Discord error: ${err}`);
  }
};

window.claimSingleQuest = async (questId) => {
  if (!(await ensureConnectedWithPermission())) return;
  const q = allQuests.find(x => x.id === questId);
  addLog(`Opening ${q ? q.questName : questId} in Discord to claim reward...`);
  try {
    await invoke("open_quest_in_discord", { questId });
  } catch (err) {
    addLog(`Open Discord error: ${err}`);
  }
};

document.getElementById("drawer-toggle").addEventListener("click", () => {
  logDrawer.classList.toggle("open");
  drawerArrow.textContent = logDrawer.classList.contains("open") ? "▼" : "▲";
});

document.querySelectorAll(".side-tab").forEach(btn => {
  btn.addEventListener("click", () => {
    document.querySelectorAll(".side-tab").forEach(b => b.classList.remove("active"));
    btn.classList.add("active");
    activeFilter = btn.dataset.filter;
    renderQuests();
  });
});



listen("studio-event", (event) => {
  const data = event.payload || {};
  const kind = data.kind || "";

  if (data.log) addLog(data.log);

  if (kind === "QUEST_LIST" && Array.isArray(data.quests)) {
    if (brandNameEl && data.user?.username) {
      brandNameEl.textContent = data.user.username;
      brandNameEl.title = data.user.handle ? `${data.user.username} (@${data.user.handle})` : data.user.username;
    }
    if (data.user?.id && data.user.id !== lastActiveUserId) {
      const switched = Boolean(lastActiveUserId);
      lastActiveUserId = data.user.id;
      if (switched) loadAccountsPanel();
    }
    const newList = data.quests.map(q => {
      if (isRunnerActive && q.id === activeQuestId && !q.completed) {
        q.isRunning = true;
        const serverDone = q.secondsDone || 0;
        if (serverDone > liveServerSec) {
          liveServerSec = serverDone;
          if (serverDone > liveDisplaySec) liveDisplaySec = serverDone;
        } else if (liveServerSec > serverDone) {
          q.secondsDone = liveServerSec;
        }
      }
      return q;
    });
    const sig = newList.map(q => `${q.id}:${Math.floor(q.secondsDone || 0)}:${q.enrolled}:${q.completed}:${q.claimed}:${q.isRunning}`).join("|");
    allQuests = newList;
    if (sig !== lastQuestSignature) {
      lastQuestSignature = sig;
      renderQuests();
    }
    try {
      localStorage.setItem("beluga_cached_quests", JSON.stringify({ userId: data.user?.id || "", quests: newList }));
    } catch (_) { }
  } else if (kind === "PROGRESS") {
    if (lockedTargetQuestId && data.questId && data.questId !== lockedTargetQuestId) {
      return;
    }
    const q = allQuests.find(x => x.id === data.questId);
    if (q) {
      if (data.enrolled === true) q.enrolled = true;
      const incomingSec = typeof data.secondsDone === "number" ? data.secondsDone : null;
      const isCompletionEvent = Boolean(data.completed || data.claimed);

      if (isCompletionEvent) {
        if (incomingSec !== null) {
          q.secondsDone = incomingSec;
        } else if (q.secondsNeeded > 0) {
          q.secondsDone = q.secondsNeeded;
        }
        q.completed = true;
        q.isRunning = false;
        if (data.claimed) {
          q.claimed = true;
        }
        if (activeQuestId === q.id) {
          activeQuestId = null;
          liveServerSec = 0;
          liveDisplaySec = 0;
          liveTotalSec = 0;
        }

        const totalSec = q.secondsNeeded || 0;
        const doneSec = totalSec > 0 ? totalSec : (q.secondsDone || 0);
        const pct = totalSec > 0 ? Math.min(100, (doneSec / totalSec) * 100) : 100;
        heroTitle.textContent = q.questName;
        if (data.detail) heroSub.textContent = data.detail;
        if (typeof data.remainingCount === "number") {
          heroQueue.textContent = `Queue: ${data.remainingCount}`;
        }
        setHeroProgress(pct, doneSec, totalSec, doneSec);
        renderQuests();
      } else {
        const isSwitchingQuest = activeQuestId !== q.id;
        if (isSwitchingQuest) {
          allQuests.forEach(item => {
            item.isRunning = item.id === q.id;
          });
          activeQuestId = q.id;
          const startSec = incomingSec !== null ? incomingSec : (q.secondsDone || 0);
          q.secondsDone = startSec;
          liveServerSec = startSec;
          liveDisplaySec = startSec;
          liveTotalSec = q.secondsNeeded || 0;
          liveLastTickMs = Date.now();
        } else {
          q.isRunning = true;
          liveTotalSec = q.secondsNeeded || 0;
          if (incomingSec !== null) {
            q.secondsDone = incomingSec;
            liveServerSec = incomingSec;
            if (incomingSec > liveDisplaySec) {
              liveDisplaySec = incomingSec;
            }
            liveLastTickMs = Date.now();
          }
        }

        const shownSec = Math.max(q.secondsDone || 0, liveDisplaySec);
        const pct = q.secondsNeeded > 0 ? Math.min(100, (shownSec / q.secondsNeeded) * 100) : 0;
        heroTitle.textContent = q.questName;
        if (data.detail) heroSub.textContent = data.detail;
        if (typeof data.remainingCount === "number") {
          heroQueue.textContent = `Queue: ${data.remainingCount}`;
        }
        setHeroProgress(pct, shownSec, q.secondsNeeded, liveServerSec);
        renderQuests();
      }
    }
  } else if (kind === "STATE") {
    const running = Boolean(data.running);
    isRunnerActive = running;
    isRunnerPaused = running && String(data.stateLabel || "").toLowerCase() === "paused";
    runAllBtn.disabled = running;
    runAllBtn.textContent = running ? (isRunnerPaused ? "⏸ Paused" : "● Running...") : "▶ Start All";
    stopAllBtn.disabled = !running;
    heroState.textContent = (data.stateLabel || (running ? "RUNNING" : "IDLE")).toUpperCase();
    heroState.className = `live-tag ${running ? "running" : data.stateLabel === "Completed" ? "done" : ""}`;
    if (typeof data.remainingCount === "number") {
      heroQueue.textContent = `Queue: ${data.remainingCount}`;
    }
    if (data.detail) heroSub.textContent = data.detail;
    if (!running) {
      lockedTargetQuestId = null;
      activeQuestId = null;
      liveServerSec = 0;
      liveDisplaySec = 0;
      liveTotalSec = 0;
      allQuests.forEach(q => q.isRunning = false);
      heroTitle.textContent = "No quest running right now";
      if (heroNativeExe) heroNativeExe.textContent = "Ready";
      if (!data.detail) {
        heroSub.innerHTML = "Click <b>▶ Start All</b> above (or <b>▶ Run / Resume</b> on any quest card) to complete quests automatically.";
      }
      setHeroProgress(0, 0, 0, 0);
      renderQuests();
    } else {
      updateSmartGuide();
    }
  } else if (kind === "ENGINE_INFO") {
    if (data.exePath) {
      heroNativeExe.textContent = `Process: ${data.exePath}`;
    } else if (data.procStatus) {
      heroNativeExe.textContent = data.procStatus;
    }
  } else if (kind === "CONNECTION") {
    isDiscordConnected = Boolean(data.connected);
    if (!isDiscordConnected && brandNameEl) {
      brandNameEl.textContent = "BELUGA";
      brandNameEl.title = "";
    }
    if (data.connected) {
      connDot.className = "status-dot green";
      connText.textContent = data.label ? `Connected • ${data.label}` : "Connected • Direct API";
      if (setActiveInfo) setActiveInfo.textContent = data.label || "Connected";
      if (setClientBadge && data.label) {
        setClientBadge.textContent = data.label.split("•")[0].trim().toUpperCase();
      }
    } else {
      connDot.className = "status-dot amber";
      connText.textContent = data.label || "Not Connected";
      if (setActiveInfo) setActiveInfo.textContent = "Not Connected";
    }
    updateSmartGuide();
  }
});

runAllBtn.addEventListener("click", async () => {
  if (isRunnerActive) return;
  runAllBtn.disabled = true;
  runAllBtn.textContent = "⏳ Starting...";
  if (!(await ensureConnectedWithPermission())) {
    runAllBtn.disabled = false;
    runAllBtn.textContent = "▶ Start All";
    return;
  }
  isRunnerActive = true;
  lockedTargetQuestId = null;
  activeQuestId = null;
  liveServerSec = 0;
  liveDisplaySec = 0;
  liveTotalSec = 0;
  setHeroProgress(0, 0, 0, 0);
  stopAllBtn.disabled = false;
  heroState.textContent = "STARTING";
  heroState.className = "live-tag running";
  heroSub.textContent = "Connecting to Discord & queuing quests...";
  updateSmartGuide();
  addLog("Starting all ready quests (including unaccepted video quests)...");
  try {
    await invoke("run_quests", {
      targetQuestId: null,
      autoClaim: optAutoclaim.checked
    });
  } catch (err) {
    isRunnerActive = false;
    runAllBtn.disabled = false;
    runAllBtn.textContent = "▶ Start All";
    stopAllBtn.disabled = true;
    updateSmartGuide();
    addLog(`Run error: ${err}`);
  }
});

stopAllBtn.addEventListener("click", async () => {
  isRunnerActive = false;
  lockedTargetQuestId = null;
  activeQuestId = null;
  liveServerSec = 0;
  liveDisplaySec = 0;
  liveTotalSec = 0;
  runAllBtn.disabled = false;
  runAllBtn.textContent = "▶ Start All";
  stopAllBtn.disabled = true;
  allQuests.forEach(q => q.isRunning = false);
  renderQuests();
  addLog("Stopping active quests...");
  try {
    await invoke("stop_quests");
  } catch (err) {
    addLog(`Stop error: ${err}`);
  }
});

refreshBtn.addEventListener("click", async () => {
  if (!(await ensureConnectedWithPermission())) return;
  addLog("Syncing quests from Discord...");
  try {
    await invoke("refresh_quests");
  } catch (err) {
    addLog(`Sync error: ${err}`);
  }
});

if (claimAllBtn) { claimAllBtn.addEventListener("click", () => window.claimAllQuests()); }

function avatarUrlFor(acc) {
  if (acc && acc.id && acc.avatar) {
    return `https://cdn.discordapp.com/avatars/${acc.id}/${acc.avatar}.png?size=64`;
  }
  const idx = acc && acc.id ? Number(BigInt(acc.id) % 5n) : 0;
  return `https://cdn.discordapp.com/embed/avatars/${idx}.png`;
}

function renderAccountsPanel(accounts) {
  const hdrEl = document.getElementById("acc-list-hdr");
  const listEl = document.getElementById("acc-list");
  const cardEl = document.getElementById("acc-active-card");
  if (!hdrEl || !listEl || !cardEl || !Array.isArray(accounts)) return;

  hdrEl.textContent = `ACCOUNTS (${accounts.length})`;
  const active = accounts.find(a => a.active) || accounts[0];
  if (active) {
    cardEl.style.display = "flex";
    document.getElementById("acc-active-ava").src = avatarUrlFor(active);
    document.getElementById("acc-active-name").textContent = active.username || active.handle;
    document.getElementById("acc-active-handle").textContent = `@${active.handle || active.username}`;
    document.getElementById("acc-active-id").textContent = `ID: ${active.id}`;
  } else {
    cardEl.style.display = "none";
  }

  listEl.innerHTML = accounts.map(acc => `
    <div class="acc-row ${acc.active ? "is-active" : ""}">
      <div class="acc-row-left">
        <img class="acc-mini-ava" src="${avatarUrlFor(acc)}" alt="" />
        <span class="acc-row-name" title="@${escapeHtml(acc.handle || acc.username)} (${escapeHtml(acc.channel)})">@${escapeHtml(acc.handle || acc.username)}</span>
      </div>
      ${acc.active
        ? `<span class="acc-btn-active">Active</span>`
        : `<button class="acc-btn-switch" onclick="switchAccount('${acc.id}')">Switch</button>`}
    </div>
  `).join("");
}

async function loadAccountsPanel() {
  try {
    const accounts = await invoke("get_accounts");
    renderAccountsPanel(accounts);
    try {
      localStorage.setItem("beluga_cached_accounts", JSON.stringify(accounts));
    } catch (_) { }
  } catch (_) { }
}

window.switchAccount = async (userId) => {
  addLog("Switching Discord account...");
  try {
    const res = await invoke("switch_account", { userId });
    if (res && res.connected) {
      isDiscordConnected = true;
      connDot.className = "status-dot green";
      connText.textContent = `Connected • ${res.channel} • ${res.username}`;
      if (setActiveInfo) setActiveInfo.textContent = `${res.channel} • ${res.username}`;
      lastQuestSignature = "";
      await loadAccountsPanel();
    }
  } catch (err) {
    addLog(`Switch account error: ${err}`);
  }
};

restartDiscordBtn.addEventListener("click", async () => {
  addLog("Re-scanning Discord & Phoenix clients for active account...");
  try {
    const res = await invoke("rescan_discord_accounts");
    if (res && res.connected) {
      isDiscordConnected = true;
      connDot.className = "status-dot green";
      connText.textContent = `Connected • ${res.channel || "discord"} • ${res.username || ""}`;
      await loadAccountsPanel();
    }
  } catch (err) {
    addLog(`Re-scan error: ${err}`);
  }
});

questSearchInput?.addEventListener("input", (e) => {
  searchQuery = (e.target.value || "").trim().toLowerCase();
  renderQuests();
});

openSettingsBtn?.addEventListener("click", () => {
  if (settingsModal) settingsModal.classList.add("open");
});
setCloseBtn?.addEventListener("click", () => settingsModal?.classList.remove("open"));
setDoneBtn?.addEventListener("click", () => settingsModal?.classList.remove("open"));
settingsModal?.addEventListener("click", (e) => {
  if (e.target === settingsModal) settingsModal.classList.remove("open");
});
setRescanBtn?.addEventListener("click", async () => {
  setRescanBtn.disabled = true;
  setRescanBtn.textContent = "Scanning...";
  try {
    const res = await invoke("rescan_discord_accounts");
    if (res && res.connected) {
      isDiscordConnected = true;
      if (setActiveInfo) setActiveInfo.textContent = `${res.channel} • ${res.username}`;
      if (setClientBadge) setClientBadge.textContent = String(res.channel || "AUTO").toUpperCase();
    }
  } catch (err) {
    addLog(`Re-scan failed: ${err}`);
  } finally {
    setRescanBtn.disabled = false;
    setRescanBtn.textContent = "↻ Re-Scan Clients";
  }
});
setSaveTokenBtn?.addEventListener("click", async () => {
  const tok = (setTokenInput?.value || "").trim();
  if (!tok) return;
  setSaveTokenBtn.disabled = true;
  try {
    const res = await invoke("save_manual_token", { token: tok });
    if (res && res.connected) {
      isDiscordConnected = true;
      if (setTokenInput) setTokenInput.value = "";
      if (setActiveInfo) setActiveInfo.textContent = `manual • ${res.username}`;
      await invoke("refresh_quests", { silent: false });
      settingsModal?.classList.remove("open");
    }
  } catch (err) {
    addLog(`Manual token error: ${err}`);
  } finally {
    setSaveTokenBtn.disabled = false;
  }
});
setClearBtn?.addEventListener("click", async () => {
  try {
    await invoke("clear_saved_session");
    isDiscordConnected = false;
    allQuests = [];
    lastQuestSignature = "";
    renderQuests();
  } catch (err) {
    addLog(`Clear session error: ${err}`);
  }
});

// Hydrate cached accounts & quests immediately (first frame paint) before DOMContentLoaded
try {
  const cachedAcc = JSON.parse(localStorage.getItem("beluga_cached_accounts") || "null");
  if (Array.isArray(cachedAcc) && cachedAcc.length > 0) {
    renderAccountsPanel(cachedAcc);
  }
  const cachedQ = JSON.parse(localStorage.getItem("beluga_cached_quests") || "null");
  if (cachedQ && Array.isArray(cachedQ.quests) && cachedQ.quests.length > 0) {
    allQuests = cachedQ.quests;
    lastQuestSignature = allQuests.map(q => `${q.id}:${Math.floor(q.secondsDone || 0)}:${q.enrolled}:${q.completed}:${q.claimed}:${q.isRunning}`).join("|");
    renderQuests();
  }
} catch (_) { }

window.addEventListener("DOMContentLoaded", async () => {
  try {
    const status = await invoke("check_discord_connection");
    isDiscordConnected = status.connected;
    if (status.connected) {
      connDot.className = "status-dot green";
      const label = status.channel ? `${status.channel} • ${status.username}` : "Direct API";
      connText.textContent = `Connected • ${label}`;
      if (setActiveInfo) setActiveInfo.textContent = label;
      if (setClientBadge && status.channel) setClientBadge.textContent = status.channel.toUpperCase();
      await invoke("refresh_quests", { silent: true });
      setTimeout(loadAccountsPanel, 80);
    } else {
      connDot.className = "status-dot amber";
      connText.textContent = "Not Connected";
      updateSmartGuide();
    }
  } catch (err) {
    addLog(`Startup check error: ${err}`);
  }
});

// --- GitHub Release Update Checker (Manual Update Only) ---
let latestReleaseData = null;

async function checkForGitHubUpdates() {
  try {
    const info = await invoke("check_github_update");
    const verChip = document.getElementById("app-ver-chip");
    if (verChip && info.currentVersion) {
      verChip.textContent = `v${fmtDisplayVer(info.currentVersion)}`;
    }
    if (info && info.updateAvailable) {
      latestReleaseData = info;
      const topPill = document.getElementById("top-update-pill");
      if (topPill) {
        topPill.style.display = "inline-block";
        topPill.textContent = `⬆ v${info.latestVersion}`;
      }
      showUpdatePopup(info);
      addLog(`GitHub update available: v${info.latestVersion} (manual update ready).`);
    }
  } catch (_) { }
}

setTimeout(checkForGitHubUpdates, 4500);
// --- Dedicated App Updates Panel & Manual Check ---
const updatesPanel = document.getElementById("updates-panel");
const manualCheckBtn = document.getElementById("manual-check-upd-btn");
const manualInstallBtn = document.getElementById("manual-install-upd-btn");
const manualOpenGhBtn = document.getElementById("manual-open-gh-btn");
const updCardVer = document.getElementById("upd-card-ver");
const updCardDesc = document.getElementById("upd-card-desc");
const updNotesEl = document.getElementById("upd-release-notes");
const updDotBadge = document.getElementById("upd-dot-badge");

document.querySelectorAll(".side-tab").forEach(btn => {
  btn.addEventListener("click", () => {
    if (btn.dataset.filter === "updates") {
      questsGrid.style.display = "none";
      if (updatesPanel) updatesPanel.style.display = "flex";
    } else {
      if (updatesPanel) updatesPanel.style.display = "none";
      questsGrid.style.display = "grid";
    }
  });
});

function fmtDisplayVer(v) {
  if (!v || v === "2.0.1") return "2.01";
  return v;
}

async function runManualUpdateCheck(isUserClick) {
  if (manualCheckBtn) {
    manualCheckBtn.disabled = true;
    manualCheckBtn.textContent = "Checking GitHub...";
  }
  if (isUserClick && updCardDesc) {
    updCardDesc.textContent = "Checking Beluga00x/Discord-Quest-Runner on GitHub for new releases...";
  }
  try {
    const info = await invoke("check_github_update");
    if (updCardVer && info.currentVersion) {
      updCardVer.textContent = `Current version: v${fmtDisplayVer(info.currentVersion)} (GitHub: Beluga00x/Discord-Quest-Runner)`;
    }
    if (info && info.updateAvailable) {
      latestReleaseData = info;
      if (updDotBadge) updDotBadge.style.display = "inline";
      if (updCardDesc) {
        updCardDesc.innerHTML = `<strong style="color:#34d399;">New update v${escapeHtml(info.latestVersion)} is available!</strong> Click 'Install Update Now' to update manually.`;
      }
      if (manualInstallBtn) manualInstallBtn.style.display = "inline-block";
      if (manualOpenGhBtn) manualOpenGhBtn.style.display = "inline-block";
      if (updNotesEl && info.notes) {
        updNotesEl.style.display = "block";
        updNotesEl.textContent = info.notes;
      }
      if (isUserClick) addLog(`Update found: v${info.latestVersion} is available on GitHub!`);
    } else {
      if (updDotBadge) updDotBadge.style.display = "none";
      if (manualInstallBtn) manualInstallBtn.style.display = "none";
      if (manualOpenGhBtn) manualOpenGhBtn.style.display = "inline-block";
      if (updCardDesc) {
        updCardDesc.innerHTML = `<span style="color:#34d399;font-weight:600;">✓ You are running the latest version (v${escapeHtml(fmtDisplayVer(info.currentVersion))}).</span>`;
      }
      if (isUserClick) addLog(`Checked GitHub: v${fmtDisplayVer(info.currentVersion)} is up to date.`);
    }
  } catch (err) {
    if (updCardDesc) {
      updCardDesc.textContent = `Could not reach GitHub Releases right now (${err}).`;
    }
    if (isUserClick) addLog(`Update check failed: ${err}`);
  } finally {
    if (manualCheckBtn) {
      manualCheckBtn.disabled = false;
      manualCheckBtn.textContent = "Check for Updates";
    }
  }
}

manualCheckBtn?.addEventListener("click", () => runManualUpdateCheck(true));

manualInstallBtn?.addEventListener("click", async () => {
  if (!latestReleaseData) return;
  manualInstallBtn.disabled = true;
  manualInstallBtn.textContent = "Downloading Update...";
  addLog(`Downloading v${latestReleaseData.latestVersion} from GitHub...`);
  try {
    await invoke("install_manual_update", {
      downloadUrl: latestReleaseData.downloadUrl || "",
      releaseUrl: latestReleaseData.releaseUrl
    });
  } catch (err) {
    addLog(`Update install error: ${err}`);
    manualInstallBtn.disabled = false;
    manualInstallBtn.textContent = "⬇ Install Update Now";
  }
});

manualOpenGhBtn?.addEventListener("click", async () => {
  const url = latestReleaseData?.releaseUrl || "https://github.com/Beluga00x/Discord-Quest-Runner/releases";
  await invoke("install_manual_update", { downloadUrl: "", releaseUrl: url });
});

// Deferred so startup CPU/network goes 100% to Discord quest sync first
// --- Real-Time GitHub Repository Live Sync (Polls every 2m with quick retry on startup) ---
let lastKnownSha = null;
let ghRetryCount = 0;

async function syncGitHubLive() {
  const pill = document.getElementById("gh-live-pill");
  const connVal = document.getElementById("gh-conn-val");
  const relVal = document.getElementById("gh-rel-val");
  const commitVal = document.getElementById("gh-commit-val");
  const syncTime = document.getElementById("gh-sync-time");

  try {
    const st = await invoke("get_github_live_status");
    if (st && st.connected) {
      ghRetryCount = 0;
      if (pill) {
        pill.classList.remove("offline");
        pill.textContent = `● GitHub Live (${st.latestRelease})`;
      }
      if (connVal) {
        connVal.style.color = "#34d399";
        connVal.textContent = `● Connected (${st.repoName})`;
      }
      if (relVal) relVal.textContent = st.latestRelease;
      if (commitVal) commitVal.textContent = `[${st.latestCommitSha}] ${st.latestCommitMsg}`;
      if (syncTime) syncTime.textContent = new Date().toLocaleTimeString();

      if (lastKnownSha && lastKnownSha !== st.latestCommitSha) {
        addLog(`GitHub Live: New commit [${st.latestCommitSha}] detected on ${st.repoName}!`);
        await runManualUpdateCheck(false);
      }
      lastKnownSha = st.latestCommitSha;
    }
  } catch (err) {
    if (lastKnownSha) {
      if (pill) {
        pill.classList.remove("offline");
        pill.textContent = "● GitHub Live (Cached)";
      }
      if (connVal) {
        connVal.style.color = "#38bdf8";
        connVal.textContent = "● Connected (Cached Sync)";
      }
    } else {
      if (pill) {
        pill.classList.add("offline");
        pill.textContent = "● GitHub Offline";
      }
      if (connVal) {
        connVal.style.color = "#fb7185";
        connVal.textContent = "● Disconnected (Retrying...)";
      }
      if (ghRetryCount < 3) {
        ghRetryCount += 1;
        setTimeout(syncGitHubLive, 5000);
      }
    }
  }
}

setTimeout(syncGitHubLive, 5000);
setInterval(() => {
  syncGitHubLive();
  runManualUpdateCheck(false);
}, 120000);
// --- Startup Auto-Check Update Popup Modal ---
let updatePopupShownOnce = false;
const updPopupModal = document.getElementById("update-popup-modal");

function showUpdatePopup(info) {
  if (!info || !info.updateAvailable || updatePopupShownOnce) return;
  updatePopupShownOnce = true;
  document.getElementById("upd-pop-title").textContent = `Update v${info.latestVersion} Available!`;
  document.getElementById("upd-pop-desc").textContent = `A newer version (v${info.latestVersion}) is available on GitHub. You are currently on v${fmtDisplayVer(info.currentVersion)}.`;
  document.getElementById("upd-pop-notes").textContent = info.notes || "Bug fixes and improvements.";
  if (updPopupModal) updPopupModal.classList.add("open");
}

document.getElementById("upd-pop-close")?.addEventListener("click", () => updPopupModal?.classList.remove("open"));
document.getElementById("upd-pop-later")?.addEventListener("click", () => updPopupModal?.classList.remove("open"));
document.getElementById("upd-pop-gh")?.addEventListener("click", async () => {
  const url = latestReleaseData?.releaseUrl || "https://github.com/Beluga00x/Discord-Quest-Runner/releases";
  await invoke("install_manual_update", { downloadUrl: "", releaseUrl: url });
});
document.getElementById("upd-pop-install")?.addEventListener("click", async () => {
  if (!latestReleaseData) return;
  const btn = document.getElementById("upd-pop-install");
  btn.disabled = true;
  btn.textContent = "Downloading...";
  try {
    await invoke("install_manual_update", {
      downloadUrl: latestReleaseData.downloadUrl || "",
      releaseUrl: latestReleaseData.releaseUrl
    });
  } catch (err) {
    addLog(`Update error: ${err}`);
    btn.disabled = false;
    btn.textContent = "⬇ Install Update Now";
  }
});

document.getElementById("top-update-pill")?.addEventListener("click", () => {
  if (latestReleaseData && updPopupModal) {
    updPopupModal.classList.add("open");
  }
});
// Disable default WebView2 right-click context menu & browser shortcuts (keep input copy/paste working)
document.addEventListener("contextmenu", (e) => {
  if (e.target && (e.target.tagName === "INPUT" || e.target.tagName === "TEXTAREA")) return;
  e.preventDefault();
});

document.addEventListener("keydown", (e) => {
  if (
    e.key === "F5" ||
    (e.ctrlKey && ["r", "R", "p", "P", "s", "S", "u", "U"].includes(e.key)) ||
    (e.ctrlKey && e.shiftKey && ["i", "I", "j", "J", "c", "C"].includes(e.key))
  ) {
    e.preventDefault();
  }
});
// --- BELUGA 1-Second Auto-Sync Loop ---
let autoSyncInFlight = false;

async function runAutoSyncTick() {
  if (autoSyncInFlight) return;
  if (!isDiscordConnected) return;
  if (document.hidden) return;

  autoSyncInFlight = true;
  try {
    await invoke("refresh_quests", { silent: true });
  } catch (_) {
    // Ignore transient poll errors during active quest execution
  } finally {
    autoSyncInFlight = false;
  }
}

setInterval(runAutoSyncTick, 1000);
