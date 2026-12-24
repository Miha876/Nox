(() => {
  "use strict";

  const tauri = window.__TAURI__;
  const invoke = tauri && tauri.core ? tauri.core.invoke : null;
  const listen = tauri && tauri.event ? tauri.event.listen : null;
  const currentWindow = tauri && tauri.window ? tauri.window.getCurrentWindow() : null;

  const DRIVER_LABELS = {
    balanced: "TCP 80,443 + QUIC",
    tcp: "Только TCP 80,443",
    extended: "TCP + QUIC + UDP (preset2)"
  };

  const state = {
    snapshot: null,
    strategies: [],
    logs: [],
    view: "home",
    logFilter: "all",
    unreadLogs: false,
    busy: false
  };

  let uptimeInterval = null;

  const els = {
    stage: document.getElementById("stage"),
    aboutBtn: document.getElementById("aboutBtn"),
    aboutPopover: document.getElementById("aboutPopover"),
    closeAboutPopover: document.getElementById("closeAboutPopover"),
    aboutCommit: document.getElementById("aboutCommit"),
    aboutIntegrity: document.getElementById("aboutIntegrity"),
    aboutUac: document.getElementById("aboutUac"),
    btnToTray: document.getElementById("btnToTray"),
    btnMinimize: document.getElementById("btnMinimize"),
    btnClose: document.getElementById("btnClose"),
    dialTicksGroup: document.getElementById("dialTicksGroup"),
    mainSwitch: document.getElementById("mainSwitch"),
    statusHeadline: document.getElementById("statusHeadline"),
    statusMeta: document.getElementById("statusMeta"),
    metricTimer: document.getElementById("metricTimer"),
    metricPid: document.getElementById("metricPid"),
    openStrategyDrawer: document.getElementById("openStrategyDrawer"),
    activeStrategyName: document.getElementById("activeStrategyName"),
    activeStrategyDesc: document.getElementById("activeStrategyDesc"),
    quickAutostart: document.getElementById("quickAutostart"),
    quickAutostartDesc: document.getElementById("quickAutostartDesc"),
    quickGameFilter: document.getElementById("quickGameFilter"),
    quickGameFilterDesc: document.getElementById("quickGameFilterDesc"),
    navBar: document.getElementById("navBar"),
    navBtns: Array.from(document.querySelectorAll(".nav-btn")),
    views: {
      home: document.getElementById("view-home"),
      settings: document.getElementById("view-settings"),
      logs: document.getElementById("view-logs")
    },
    logUnreadDot: document.getElementById("logUnreadDot"),
    engineStatusText: document.getElementById("engineStatusText"),
    footerBundleLabel: document.getElementById("footerBundleLabel"),
    drawerBackdrop: document.getElementById("drawerBackdrop"),
    strategyDrawer: document.getElementById("strategyDrawer"),
    closeStrategyDrawer: document.getElementById("closeStrategyDrawer"),
    strategyList: document.getElementById("strategyList"),
    settingAutostart: document.getElementById("settingAutostart"),
    settingRows: Array.from(document.querySelectorAll("[data-setting]")),
    driverBtns: Array.from(document.querySelectorAll("[data-driver]")),
    btnVerifyIntegrity: document.getElementById("btnVerifyIntegrity"),
    btnResetSettings: document.getElementById("btnResetSettings"),
    logConsole: document.getElementById("logConsole"),
    logCountLabel: document.getElementById("logCountLabel"),
    logIntegrityBadge: document.getElementById("logIntegrityBadge"),
    logFilterBtns: Array.from(document.querySelectorAll("[data-log-filter]")),
    btnCopyLogs: document.getElementById("btnCopyLogs"),
    btnClearLogs: document.getElementById("btnClearLogs"),
    autostartModalBackdrop: document.getElementById("autostartModalBackdrop"),
    btnCancelAutostart: document.getElementById("btnCancelAutostart"),
    btnConfirmAutostart: document.getElementById("btnConfirmAutostart"),
    toastHost: document.getElementById("toastHost")
  };

  function buildDialTicks() {
    const svgNS = "http://www.w3.org/2000/svg";
    const cx = 107;
    const cy = 107;
    for (let i = 0; i < 60; i++) {
      const angle = (i * 6 - 90) * (Math.PI / 180);
      const isMajor = i % 5 === 0;
      const r1 = isMajor ? 97 : 99;
      const r2 = 103.5;
      const line = document.createElementNS(svgNS, "line");
      line.setAttribute("x1", (cx + Math.cos(angle) * r1).toFixed(2));
      line.setAttribute("y1", (cy + Math.sin(angle) * r1).toFixed(2));
      line.setAttribute("x2", (cx + Math.cos(angle) * r2).toFixed(2));
      line.setAttribute("y2", (cy + Math.sin(angle) * r2).toFixed(2));
      line.setAttribute("stroke-width", isMajor ? "1.35" : "0.9");
      line.setAttribute("stroke-linecap", "round");
      if (isMajor) line.setAttribute("opacity", "0.9");
      els.dialTicksGroup.appendChild(line);
    }
  }

  function getStrategy(id) {
    return state.strategies.find((s) => s.id === id) || state.strategies[0] || {
      id: "preset2",
      name: "ALT",
      tag: "Штатная preset2",
      desc: "preset2_example · fake + multidisorder + QUIC"
    };
  }

  function formatDuration(ms) {
    const totalSec = Math.max(0, Math.floor(ms / 1000));
    const h = String(Math.floor(totalSec / 3600)).padStart(2, "0");
    const m = String(Math.floor((totalSec % 3600) / 60)).padStart(2, "0");
    const s = String(totalSec % 60).padStart(2, "0");
    return `${h}:${m}:${s}`;
  }

  function showToast(title, text, isError = false) {
    const toast = document.createElement("div");
    toast.className = isError ? "toast is-error" : "toast";

    const dot = document.createElement("span");
    dot.className = "toast-dot";
    dot.setAttribute("aria-hidden", "true");

    const body = document.createElement("div");
    body.className = "toast-body";

    const titleEl = document.createElement("div");
    titleEl.className = "toast-title";
    titleEl.textContent = title;

    const textEl = document.createElement("div");
    textEl.className = "toast-text";
    textEl.textContent = text;

    body.appendChild(titleEl);
    body.appendChild(textEl);
    toast.appendChild(dot);
    toast.appendChild(body);
    els.toastHost.appendChild(toast);

    while (els.toastHost.children.length > 2) {
      els.toastHost.firstElementChild.remove();
    }

    setTimeout(() => {
      toast.classList.add("is-leaving");
      setTimeout(() => toast.remove(), 220);
    }, 3800);
  }

  function syncUptimeTicker() {
    clearInterval(uptimeInterval);
    uptimeInterval = null;

    const snap = state.snapshot;
    if (!snap || snap.status !== "active" || !snap.started_at_ms) {
      els.metricTimer.textContent = "00:00:00";
      return;
    }

    const updateTimer = () => {
      const current = state.snapshot;
      if (!current || current.status !== "active" || !current.started_at_ms) {
        els.metricTimer.textContent = "00:00:00";
        return;
      }
      els.metricTimer.textContent = formatDuration(Date.now() - current.started_at_ms);
    };

    updateTimer();
    uptimeInterval = setInterval(updateTimer, 1000);
  }

  function renderSnapshot(snap) {
    state.snapshot = snap;
    if (!snap) return;

    const strat = getStrategy(snap.settings.strategy_id);
    const driverLabel = DRIVER_LABELS[snap.settings.driver_mode] || DRIVER_LABELS.balanced;

    els.stage.dataset.state = snap.status;
    els.mainSwitch.setAttribute("aria-pressed", String(snap.status === "active" || snap.status === "connecting"));

    if (snap.status === "idle") {
      els.mainSwitch.setAttribute("aria-label", "Включить обход zapret2");
      els.statusHeadline.textContent = "Остановлен";
      els.statusMeta.textContent = "Нажмите, чтобы запустить winws2";
      els.metricPid.textContent = "—";
      els.engineStatusText.textContent = "winws2 · ожидание";
    } else if (snap.status === "connecting") {
      els.mainSwitch.setAttribute("aria-label", "Отменить запуск zapret2");
      els.statusHeadline.textContent = "Запуск…";
      els.statusMeta.textContent = `Применение ${strat.name} · WinDivert`;
      els.metricPid.textContent = "…";
      els.engineStatusText.textContent = "winws2 · инициализация…";
    } else if (snap.status === "active") {
      els.mainSwitch.setAttribute("aria-label", "Остановить обход zapret2");
      els.statusHeadline.textContent = "Обход активен";
      els.statusMeta.textContent = `${strat.name} · ${driverLabel}`;
      els.metricPid.textContent = snap.pid ? `PID ${snap.pid}` : "активен";
      els.engineStatusText.textContent = snap.pid ? `winws2 · PID ${snap.pid}` : "winws2 · активен";
    } else {
      els.mainSwitch.setAttribute("aria-label", "Повторить запуск zapret2");
      els.statusHeadline.textContent = "Ошибка запуска";
      els.statusMeta.textContent = snap.last_error || "Процесс winws2 завершился с ошибкой";
      els.metricPid.textContent = snap.last_exit_code !== null && snap.last_exit_code !== undefined
        ? `код ${snap.last_exit_code}`
        : "сбой";
      els.engineStatusText.textContent = "winws2 · ошибка";
    }

    syncUptimeTicker();

    // Strategy card
    els.activeStrategyName.textContent = strat.name;
    els.activeStrategyDesc.textContent = strat.desc;
    renderStrategyList();

    // Quick tiles & Settings
    const autostartOn = Boolean(snap.autostart_enabled);
    els.quickAutostart.setAttribute("aria-checked", String(autostartOn));
    els.quickAutostartDesc.textContent = autostartOn ? "В трее при входе" : "Отключена";
    els.settingAutostart.setAttribute("aria-checked", String(autostartOn));

    const gameOn = Boolean(snap.settings.game_filter || snap.settings.driver_mode === "extended");
    els.quickGameFilter.setAttribute("aria-checked", String(gameOn));
    els.quickGameFilterDesc.textContent = gameOn ? "Активен · UDP" : "Discord / STUN / WG";

    els.settingRows.forEach((row) => {
      const key = row.dataset.setting;
      if (key in snap.settings) {
        row.setAttribute("aria-checked", String(Boolean(snap.settings[key])));
      }
    });

    els.driverBtns.forEach((btn) => {
      const selected = btn.dataset.driver === snap.settings.driver_mode;
      btn.classList.toggle("is-selected", selected);
      btn.setAttribute("aria-checked", String(selected));
    });

    // About & integrity metadata
    const shortCommit = (snap.bundle_commit || "").slice(0, 10);
    els.aboutBtn.textContent = `v${snap.app_version || "0.1.0"}`;
    els.aboutCommit.textContent = shortCommit || "12ca9245f2";
    els.aboutIntegrity.textContent = snap.integrity_ok ? "SHA-256 OK" : "Ошибка проверки";
    els.aboutUac.textContent = snap.is_elevated ? "Администратор" : "Ограниченные";
    els.logIntegrityBadge.textContent = snap.integrity_ok
      ? "SHA-256: подтверждено"
      : "SHA-256: требуется проверка";
    els.footerBundleLabel.textContent = `zapret2 · ${shortCommit || "bol-van"}`;
  }

  function renderStrategyList() {
    const selectedId = state.snapshot ? state.snapshot.settings.strategy_id : "preset2";
    const frag = document.createDocumentFragment();
    const svgNS = "http://www.w3.org/2000/svg";

    state.strategies.forEach((item) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "strategy-option";
      if (item.id === selectedId) btn.classList.add("is-selected");

      const main = document.createElement("div");
      main.className = "opt-main";

      const top = document.createElement("div");
      top.className = "opt-top";

      const name = document.createElement("span");
      name.className = "opt-name";
      name.textContent = item.name;

      const tag = document.createElement("span");
      tag.className = "opt-tag";
      tag.textContent = item.tag;

      top.appendChild(name);
      top.appendChild(tag);

      const desc = document.createElement("div");
      desc.className = "opt-desc";
      desc.textContent = item.desc;

      main.appendChild(top);
      main.appendChild(desc);

      const right = document.createElement("div");
      right.className = "opt-right";

      const checkSvg = document.createElementNS(svgNS, "svg");
      checkSvg.setAttribute("class", "opt-check");
      checkSvg.setAttribute("viewBox", "0 0 16 16");
      checkSvg.setAttribute("fill", "none");
      checkSvg.setAttribute("aria-hidden", "true");

      const checkPath = document.createElementNS(svgNS, "path");
      checkPath.setAttribute("d", "M3.4 8.3 6.5 11.4 12.6 4.9");
      checkPath.setAttribute("stroke", "currentColor");
      checkPath.setAttribute("stroke-width", "1.7");
      checkPath.setAttribute("stroke-linecap", "round");
      checkPath.setAttribute("stroke-linejoin", "round");
      checkSvg.appendChild(checkPath);

      right.appendChild(checkSvg);
      btn.appendChild(main);
      btn.appendChild(right);

      btn.addEventListener("click", () => handleSelectStrategy(item.id));
      frag.appendChild(btn);
    });

    els.strategyList.textContent = "";
    els.strategyList.appendChild(frag);
  }

  function renderLogs() {
    const items = state.logs.filter((entry) =>
      state.logFilter === "all" ? true : entry.category === state.logFilter
    );
    els.logCountLabel.textContent = `Записей: ${items.length}`;

    if (!items.length) {
      els.logConsole.textContent = "";
      const empty = document.createElement("div");
      empty.className = "log-empty";
      empty.textContent = "Журнал пуст";
      els.logConsole.appendChild(empty);
      return;
    }

    const frag = document.createDocumentFragment();
    items.forEach((entry) => {
      const row = document.createElement("div");
      row.className = "log-entry";

      const time = document.createElement("span");
      time.className = "log-time";
      time.textContent = entry.time;

      const msg = document.createElement("span");
      msg.className = "log-msg";

      const tag = document.createElement("span");
      const allowedClasses = ["core", "sys", "ok", "warn", "err"];
      const safeTagClass = allowedClasses.includes(entry.tag_class) ? entry.tag_class : "sys";
      tag.className = `log-tag ${safeTagClass}`;
      tag.textContent = `[${entry.tag_text}]`;

      msg.appendChild(tag);
      msg.appendChild(document.createTextNode(entry.message));

      row.appendChild(time);
      row.appendChild(msg);
      frag.appendChild(row);
    });

    els.logConsole.textContent = "";
    els.logConsole.appendChild(frag);
    els.logConsole.scrollTop = els.logConsole.scrollHeight;
  }

  function switchView(viewName) {
    state.view = viewName;
    els.navBar.dataset.tab = viewName;

    els.navBtns.forEach((btn) => {
      const active = btn.dataset.view === viewName;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-selected", String(active));
    });

    Object.entries(els.views).forEach(([key, el]) => {
      el.classList.toggle("is-active", key === viewName);
    });

    if (viewName === "logs") {
      state.unreadLogs = false;
      els.logUnreadDot.classList.remove("is-visible");
      els.logConsole.scrollTop = els.logConsole.scrollHeight;
    }
  }

  function openDrawer() {
    renderStrategyList();
    els.drawerBackdrop.classList.add("is-open");
    els.strategyDrawer.classList.add("is-open");
  }

  function closeDrawer() {
    els.drawerBackdrop.classList.remove("is-open");
    els.strategyDrawer.classList.remove("is-open");
  }

  function toggleAboutPopover(forceState) {
    const next = typeof forceState === "boolean"
      ? forceState
      : !els.aboutPopover.classList.contains("is-open");
    els.aboutPopover.classList.toggle("is-open", next);
    els.aboutBtn.setAttribute("aria-expanded", String(next));
  }

  function openAutostartModal() {
    els.autostartModalBackdrop.classList.add("is-open");
  }

  function closeAutostartModal() {
    els.autostartModalBackdrop.classList.remove("is-open");
  }

  async function callBackend(cmd, args) {
    if (!invoke) {
      throw new Error("Tauri IPC недоступен");
    }
    return invoke(cmd, args);
  }

  async function handleTogglePower() {
    if (state.busy || !state.snapshot) return;
    state.busy = true;
    els.mainSwitch.disabled = true;
    try {
      const isRunning = state.snapshot.status === "active" || state.snapshot.status === "connecting";
      const snap = isRunning
        ? await callBackend("stop_engine")
        : await callBackend("start_engine");
      renderSnapshot(snap);
    } catch (err) {
      showToast("Ошибка winws2", String(err), true);
    } finally {
      state.busy = false;
      els.mainSwitch.disabled = false;
    }
  }

  async function handleSelectStrategy(strategyId) {
    closeDrawer();
    try {
      const snap = await callBackend("select_strategy", { strategyId });
      renderSnapshot(snap);
      const strat = getStrategy(strategyId);
      showToast("Стратегия применена", `${strat.name} · ${strat.tag}`);
    } catch (err) {
      showToast("Не удалось сменить стратегию", String(err), true);
    }
  }

  async function handleDriverMode(driverMode) {
    if (!state.snapshot || state.snapshot.settings.driver_mode === driverMode) return;
    try {
      const snap = await callBackend("set_driver_mode", { driverMode });
      renderSnapshot(snap);
    } catch (err) {
      showToast("Ошибка смены профиля WinDivert", String(err), true);
    }
  }

  async function handleToggleSetting(key) {
    if (!state.snapshot) return;
    const nextVal = !Boolean(state.snapshot.settings[key]);
    try {
      const snap = await callBackend("update_setting", { key, value: nextVal });
      renderSnapshot(snap);
    } catch (err) {
      showToast("Не удалось сохранить настройку", String(err), true);
    }
  }

  async function handleAutostartClick() {
    if (!state.snapshot) return;
    if (state.snapshot.autostart_enabled) {
      try {
        const snap = await callBackend("set_autostart", {
          enabled: false,
          consentConfirmed: false
        });
        renderSnapshot(snap);
        showToast("Автозагрузка отключена", "Задача NoxAutostart удалена из Планировщика");
      } catch (err) {
        showToast("Ошибка отключения автозагрузки", String(err), true);
      }
    } else {
      openAutostartModal();
    }
  }

  async function handleConfirmAutostart() {
    els.btnConfirmAutostart.disabled = true;
    try {
      const snap = await callBackend("set_autostart", {
        enabled: true,
        consentConfirmed: true
      });
      closeAutostartModal();
      renderSnapshot(snap);
      showToast("Автозагрузка включена", "Создана задача NoxAutostart (запуск свёрнутым)");
    } catch (err) {
      closeAutostartModal();
      showToast("Не удалось настроить автозагрузку", String(err), true);
    } finally {
      els.btnConfirmAutostart.disabled = false;
    }
  }

  async function handleVerifyIntegrity() {
    els.btnVerifyIntegrity.disabled = true;
    try {
      const report = await callBackend("verify_integrity");
      if (report.ok) {
        showToast(
          "Целостность подтверждена",
          `Проверено файлов: ${report.checked_files} (${report.source})`
        );
      } else {
        showToast(
          "Проверка целостности не пройдена",
          report.errors[0] || "Обнаружены изменения файлов комплекта",
          true
        );
      }
    } catch (err) {
      showToast("Ошибка проверки файлов", String(err), true);
    } finally {
      els.btnVerifyIntegrity.disabled = false;
    }
  }

  async function handleResetSettings() {
    try {
      const snap = await callBackend("reset_settings");
      renderSnapshot(snap);
      showToast("Настройки сброшены", "Восстановлен профиль ALT и базовые параметры");
    } catch (err) {
      showToast("Ошибка сброса настроек", String(err), true);
    }
  }

  /* Event Bindings */
  els.mainSwitch.addEventListener("click", handleTogglePower);
  els.openStrategyDrawer.addEventListener("click", openDrawer);
  els.closeStrategyDrawer.addEventListener("click", closeDrawer);
  els.drawerBackdrop.addEventListener("click", closeDrawer);

  els.quickAutostart.addEventListener("click", handleAutostartClick);
  els.settingAutostart.addEventListener("click", handleAutostartClick);
  els.btnCancelAutostart.addEventListener("click", closeAutostartModal);
  els.btnConfirmAutostart.addEventListener("click", handleConfirmAutostart);
  els.autostartModalBackdrop.addEventListener("click", (e) => {
    if (e.target === els.autostartModalBackdrop) closeAutostartModal();
  });

  els.quickGameFilter.addEventListener("click", () => handleToggleSetting("game_filter"));
  els.settingRows.forEach((row) => {
    row.addEventListener("click", () => handleToggleSetting(row.dataset.setting));
  });

  els.driverBtns.forEach((btn) => {
    btn.addEventListener("click", () => handleDriverMode(btn.dataset.driver));
  });

  els.btnVerifyIntegrity.addEventListener("click", handleVerifyIntegrity);
  els.btnResetSettings.addEventListener("click", handleResetSettings);

  els.navBtns.forEach((btn) => {
    btn.addEventListener("click", () => {
      closeDrawer();
      switchView(btn.dataset.view);
    });
  });

  els.logFilterBtns.forEach((btn) => {
    btn.addEventListener("click", () => {
      state.logFilter = btn.dataset.logFilter;
      els.logFilterBtns.forEach((b) => b.classList.toggle("is-selected", b === btn));
      renderLogs();
    });
  });

  els.btnClearLogs.addEventListener("click", async () => {
    try {
      await callBackend("clear_logs");
      state.logs = [];
      renderLogs();
      showToast("Журнал очищен", "История событий текущей сессии сброшена");
    } catch (err) {
      showToast("Ошибка очистки журнала", String(err), true);
    }
  });

  els.btnCopyLogs.addEventListener("click", () => {
    const text = state.logs
      .map((l) => `${l.time} [${l.tag_text}] ${l.message}`)
      .join("\n");
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(
        () => showToast("Журнал скопирован", `Скопировано строк: ${state.logs.length}`),
        () => showToast("Буфер обмена недоступен", "Не удалось скопировать журнал", true)
      );
    }
  });

  els.aboutBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    toggleAboutPopover();
  });
  els.closeAboutPopover.addEventListener("click", () => toggleAboutPopover(false));

  els.btnToTray.addEventListener("click", () => {
    callBackend("hide_to_tray").catch(() => {});
  });

  els.btnMinimize.addEventListener("click", () => {
    if (currentWindow) {
      currentWindow.minimize().catch(() => {});
    }
  });

  els.btnClose.addEventListener("click", () => {
    if (state.snapshot && state.snapshot.settings.minimize_to_tray) {
      callBackend("hide_to_tray").catch(() => {});
    } else {
      callBackend("quit_app").catch(() => {});
    }
  });

  document.addEventListener("click", (e) => {
    if (!els.aboutPopover.contains(e.target) && !els.aboutBtn.contains(e.target)) {
      toggleAboutPopover(false);
    }
  });

  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      closeDrawer();
      closeAutostartModal();
      toggleAboutPopover(false);
    }
  });

  /* Bootstrap */
  async function init() {
    buildDialTicks();

    if (listen) {
      await listen("nox://state", (event) => {
        renderSnapshot(event.payload);
      });
      await listen("nox://log", (event) => {
        state.logs.push(event.payload);
        if (state.logs.length > 300) state.logs.shift();
        if (state.view !== "logs") {
          state.unreadLogs = true;
          els.logUnreadDot.classList.add("is-visible");
        }
        renderLogs();
      });
      await listen("nox://navigate", (event) => {
        if (event.payload && event.payload in els.views) {
          closeDrawer();
          switchView(event.payload);
        }
      });
    }

    try {
      const [strategies, snap, logs] = await Promise.all([
        callBackend("get_strategies"),
        callBackend("get_state"),
        callBackend("get_logs")
      ]);
      state.strategies = strategies || [];
      state.logs = logs || [];
      renderSnapshot(snap);
      renderLogs();
    } catch (err) {
      showToast("Ошибка инициализации", String(err), true);
    }
  }

  init();
})();
