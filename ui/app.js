(() => {
  "use strict";

  const tauri = window.__TAURI__;
  const invoke = tauri && tauri.core ? tauri.core.invoke : null;
  const listen = tauri && tauri.event ? tauri.event.listen : null;
  const currentWindow = tauri && tauri.window ? tauri.window.getCurrentWindow() : null;

  const DEFAULT_APP_VERSION = "0.2.7";
  const DEFAULT_ACCENT_COLOR = "#8b5cf6";
  const MAX_LOG_ENTRIES = 300;
  const INTRO_DURATION_MS = 2600;

  const DRIVER_LABELS = {
    balanced: "Стандартный",
    tcp: "Только сайты",
    extended: "Полный"
  };

  const state = {
    snapshot: null,
    strategies: [],
    logs: [],
    view: "home",
    logFilter: "all",
    unreadLogs: false,
    busy: false,
    autostartBusy: false,
    benchmarkRunning: false,
    benchmarkStarting: false,
    benchmarkFirstRun: false,
    benchmarkCancelling: false,
    benchmarkOverlayOpen: false,
    lastReport: null,
    expandedStrategies: new Set(),
    introPending: false,
    introRunBenchmarkAfter: false,
    introActive: false,
    introMode: null,
    introSkipped: false,
    introRunToken: 0,
    pendingNavigation: null,
    pendingUpdate: null,
    updateDismissed: false
  };

  let uptimeInterval = null;
  let introTimer = null;
  let introFocusWatchInterval = null;
  let introCheckInFlight = false;
  let introCheckQueued = false;
  let appearanceSaveQueue = Promise.resolve();
  let appearanceSeq = 0;

  const els = {
    stage: document.getElementById("stage"),
    noxWindow: document.getElementById("noxWindow"),
    orbRipple: document.getElementById("orbRipple"),
    aboutBtn: document.getElementById("aboutBtn"),
    aboutPopover: document.getElementById("aboutPopover"),
    closeAboutPopover: document.getElementById("closeAboutPopover"),
    aboutVersion: document.getElementById("aboutVersion"),
    btnToTray: document.getElementById("btnToTray"),
    btnMinimize: document.getElementById("btnMinimize"),
    btnClose: document.getElementById("btnClose"),
    dialTicksGroup: document.getElementById("dialTicksGroup"),
    mainSwitch: document.getElementById("mainSwitch"),
    statusHeadline: document.getElementById("statusHeadline"),
    statusMeta: document.getElementById("statusMeta"),
    metricTimer: document.getElementById("metricTimer"),
    openStrategyDrawer: document.getElementById("openStrategyDrawer"),
    activeStrategyName: document.getElementById("activeStrategyName"),
    activeStrategyDesc: document.getElementById("activeStrategyDesc"),
    quickAutostart: document.getElementById("quickAutostart"),
    quickAutostartDesc: document.getElementById("quickAutostartDesc"),
    quickAutoPauseVpn: document.getElementById("quickAutoPauseVpn"),
    quickAutoPauseVpnDesc: document.getElementById("quickAutoPauseVpnDesc"),
    driverSegmentThumb: document.getElementById("driverSegmentThumb"),
    themeSegmentThumb: document.getElementById("themeSegmentThumb"),
    themeBtns: Array.from(document.querySelectorAll("[data-theme-choice]")),
    accentSwatches: Array.from(document.querySelectorAll("[data-accent]")),
    accentCustomLabel: document.getElementById("accentCustomLabel"),
    accentColorInput: document.getElementById("accentColorInput"),
    accentHexLabel: document.getElementById("accentHexLabel"),
    navBar: document.getElementById("navBar"),
    navBtns: Array.from(document.querySelectorAll(".nav-btn")),
    views: {
      home: document.getElementById("view-home"),
      settings: document.getElementById("view-settings"),
      logs: document.getElementById("view-logs")
    },
    logUnreadDot: document.getElementById("logUnreadDot"),
    drawerBackdrop: document.getElementById("drawerBackdrop"),
    strategyDrawer: document.getElementById("strategyDrawer"),
    closeStrategyDrawer: document.getElementById("closeStrategyDrawer"),
    btnDrawerRunBenchmark: document.getElementById("btnDrawerRunBenchmark"),
    btnDrawerShowReport: document.getElementById("btnDrawerShowReport"),
    strategyList: document.getElementById("strategyList"),
    settingAutostart: document.getElementById("settingAutostart"),
    settingGameFilterHint: document.getElementById("settingGameFilterHint"),
    settingRows: Array.from(document.querySelectorAll("[data-setting]")),
    driverBtns: Array.from(document.querySelectorAll("[data-driver]")),
    btnSettingsBenchmark: document.getElementById("btnSettingsBenchmark"),
    btnVerifyIntegrity: document.getElementById("btnVerifyIntegrity"),
    btnResetSettings: document.getElementById("btnResetSettings"),
    logConsole: document.getElementById("logConsole"),
    logCountLabel: document.getElementById("logCountLabel"),
    logFilterBtns: Array.from(document.querySelectorAll("[data-log-filter]")),
    btnCopyLogs: document.getElementById("btnCopyLogs"),
    btnClearLogs: document.getElementById("btnClearLogs"),
    autostartModalBackdrop: document.getElementById("autostartModalBackdrop"),
    btnCancelAutostart: document.getElementById("btnCancelAutostart"),
    btnConfirmAutostart: document.getElementById("btnConfirmAutostart"),
    introOverlay: document.getElementById("introOverlay"),
    introSub: document.getElementById("introSub"),
    btnSkipIntro: document.getElementById("btnSkipIntro"),
    benchmarkOverlay: document.getElementById("benchmarkOverlay"),
    benchmarkTitle: document.getElementById("benchmarkTitle"),
    benchmarkSubtitle: document.getElementById("benchmarkSubtitle"),
    btnCloseBenchmark: document.getElementById("btnCloseBenchmark"),
    benchmarkRunningPane: document.getElementById("benchmarkRunningPane"),
    benchmarkResultsPane: document.getElementById("benchmarkResultsPane"),
    benchCurrentStrat: document.getElementById("benchCurrentStrat"),
    benchStepBadge: document.getElementById("benchStepBadge"),
    benchPhaseText: document.getElementById("benchPhaseText"),
    benchPercent: document.getElementById("benchPercent"),
    benchProgressBar: document.getElementById("benchProgressBar"),
    benchProgressFill: document.getElementById("benchProgressFill"),
    benchLiveList: document.getElementById("benchLiveList"),
    btnCancelBenchmark: document.getElementById("btnCancelBenchmark"),
    benchSummaryBanner: document.getElementById("benchSummaryBanner"),
    benchSummaryTitle: document.getElementById("benchSummaryTitle"),
    benchSummaryMeta: document.getElementById("benchSummaryMeta"),
    btnApplyRecommended: document.getElementById("btnApplyRecommended"),
    benchResultsList: document.getElementById("benchResultsList"),
    btnRetestBenchmark: document.getElementById("btnRetestBenchmark"),
    btnDoneBenchmark: document.getElementById("btnDoneBenchmark"),
    updateModalBackdrop: document.getElementById("updateModalBackdrop"),
    updateCurrentVer: document.getElementById("updateCurrentVer"),
    updateLatestVer: document.getElementById("updateLatestVer"),
    updateReleaseMeta: document.getElementById("updateReleaseMeta"),
    updateModalNote: document.getElementById("updateModalNote"),
    btnUpdateInstall: document.getElementById("btnUpdateInstall"),
    btnUpdateLater: document.getElementById("btnUpdateLater"),
    btnUpdateOpen: document.getElementById("btnUpdateOpen"),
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
      line.setAttribute("class", isMajor ? "dial-tick is-major" : "dial-tick");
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
      tag: "Основной",
      desc: "Универсальный профиль по умолчанию"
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

  function isDrawerOpen() {
    return els.strategyDrawer.classList.contains("is-open");
  }

  function isAboutPopoverOpen() {
    return els.aboutPopover.classList.contains("is-open");
  }

  function isAutostartModalOpen() {
    return els.autostartModalBackdrop.classList.contains("is-open");
  }

  function isUpdateModalOpen() {
    return els.updateModalBackdrop.classList.contains("is-open");
  }

  function isExtendedDriverMode(settings) {
    return Boolean(settings && settings.driver_mode === "extended");
  }

  function isUdpFilterEffective(settings) {
    return Boolean(settings && (settings.game_filter || settings.driver_mode === "extended"));
  }

  function syncControlDisabledStates() {
    const isBench = Boolean(state.benchmarkRunning || state.benchmarkStarting);
    const engineLocked = isBench || state.busy;
    const settings = state.snapshot && state.snapshot.settings ? state.snapshot.settings : null;
    const extendedMode = isExtendedDriverMode(settings);

    els.mainSwitch.disabled = engineLocked;
    els.openStrategyDrawer.disabled = engineLocked;
    if (els.quickAutoPauseVpn) {
      els.quickAutoPauseVpn.disabled = isBench;
    }
    els.btnSettingsBenchmark.disabled = engineLocked;
    els.btnDrawerRunBenchmark.disabled = engineLocked;
    els.btnResetSettings.disabled = engineLocked;
    els.btnRetestBenchmark.disabled = engineLocked;
    if (els.btnApplyRecommended) {
      els.btnApplyRecommended.disabled = engineLocked;
    }
    els.quickAutostart.disabled = state.autostartBusy;
    els.settingAutostart.disabled = state.autostartBusy;

    els.driverBtns.forEach((btn) => {
      btn.disabled = engineLocked;
    });
    els.settingRows.forEach((row) => {
      const key = row.dataset.setting;
      if (key === "game_filter") {
        row.disabled = engineLocked || extendedMode;
      } else if (key === "use_youtube_hostlist") {
        row.disabled = engineLocked;
      }
    });
    els.strategyList.querySelectorAll(".strategy-option").forEach((btn) => {
      btn.disabled = engineLocked;
    });
    els.benchResultsList.querySelectorAll(".bench-apply-mini").forEach((btn) => {
      btn.disabled = engineLocked;
    });
  }

  function isWinnerApplied(report, winnerId, activeId) {
    if (!report || !winnerId) return false;
    if (report.applied) {
      return !activeId || activeId === winnerId;
    }
    return Boolean(
      activeId &&
      activeId === winnerId &&
      report.previous_strategy_id !== winnerId
    );
  }

  function syncBenchmarkApplyLabels() {
    const activeId = state.snapshot && state.snapshot.settings
      ? state.snapshot.settings.strategy_id
      : null;
    els.benchResultsList.querySelectorAll(".bench-apply-mini").forEach((btn) => {
      const isCurrent = activeId && btn.dataset.strategyId === activeId;
      btn.textContent = isCurrent ? "Выбрано" : "Применить";
    });
    if (state.lastReport) {
      els.benchResultsList.querySelectorAll(".bench-winner-tag").forEach((badge) => {
        const appliedWinner = isWinnerApplied(state.lastReport, badge.dataset.winnerId, activeId);
        badge.textContent = appliedWinner ? "Применён" : "Реком.";
        badge.title = appliedWinner
          ? "Применённая стратегия"
          : "Рекомендована по HTTPS";
      });
      if (state.benchmarkOverlayOpen && !els.benchmarkResultsPane.hidden) {
        syncBenchmarkSummary(state.lastReport);
      }
    }
  }

  function parseHexRgb(hex) {
    if (typeof hex !== "string") return null;
    const match = /^#([0-9a-fA-F]{6})$/.exec(hex.trim());
    if (!match) return null;
    const n = parseInt(match[1], 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }

  function mixRgb(rgb, target, amount) {
    return [
      Math.round(rgb[0] + (target[0] - rgb[0]) * amount),
      Math.round(rgb[1] + (target[1] - rgb[1]) * amount),
      Math.round(rgb[2] + (target[2] - rgb[2]) * amount)
    ];
  }

  function rgbToHex(rgb) {
    return (
      "#" +
      rgb
        .map((c) => Math.max(0, Math.min(255, c)).toString(16).padStart(2, "0"))
        .join("")
    );
  }

  function relativeLuminance(rgb) {
    const lin = rgb.map((c) => {
      const s = c / 255;
      return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
    });
    return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
  }

  function contrastRatio(lumA, lumB) {
    const hi = Math.max(lumA, lumB);
    const lo = Math.min(lumA, lumB);
    return (hi + 0.05) / (lo + 0.05);
  }

  function tuneAccentTextForContrast(baseRgb, bgRgb, targetRgb, minRatio) {
    const bgLum = relativeLuminance(bgRgb);
    let candidate = baseRgb;
    if (contrastRatio(relativeLuminance(candidate), bgLum) >= minRatio) {
      return rgbToHex(candidate);
    }
    for (let step = 1; step <= 20; step++) {
      candidate = mixRgb(baseRgb, targetRgb, step * 0.05);
      if (contrastRatio(relativeLuminance(candidate), bgLum) >= minRatio) {
        return rgbToHex(candidate);
      }
    }
    return rgbToHex(targetRgb);
  }

  function chooseOnSolidColor(surfaceRgb) {
    const lum = relativeLuminance(surfaceRgb);
    const whiteLum = relativeLuminance([255, 255, 255]);
    const darkLum = relativeLuminance([20, 22, 34]);
    const cWhite = contrastRatio(lum, whiteLum);
    const cDark = contrastRatio(lum, darkLum);
    if (Math.max(cWhite, cDark) >= 4.5) {
      return cWhite >= cDark ? "#ffffff" : "#141622";
    }
    const cBlack = contrastRatio(lum, 0);
    return cWhite >= cBlack ? "#ffffff" : "#000000";
  }

  function applyAppearance(theme, rawAccent) {
    const mode = theme === "light" ? "light" : "dark";
    const parsed = parseHexRgb(rawAccent);
    const accentHex = parsed ? rawAccent.trim().toLowerCase() : DEFAULT_ACCENT_COLOR;
    const rgb = parsed || parseHexRgb(DEFAULT_ACCENT_COLOR);

    const hi = mixRgb(rgb, [255, 255, 255], 0.50);
    const soft = mixRgb(rgb, [255, 255, 255], 0.74);
    const deep = mixRgb(rgb, [15, 16, 24], 0.42);
    const solidSurface = mixRgb(rgb, deep, 0.35);
    const onSolid = chooseOnSolidColor(solidSurface);
    const tintText =
      mode === "light"
        ? tuneAccentTextForContrast(rgb, [244, 243, 250], [15, 16, 24], 4.5)
        : tuneAccentTextForContrast(rgb, [23, 22, 36], [255, 255, 255], 4.5);

    const rootStyle = document.documentElement.style;
    rootStyle.setProperty("--accent", accentHex);
    rootStyle.setProperty("--accent-rgb", rgb.join(", "));
    rootStyle.setProperty("--accent-hi", rgbToHex(hi));
    rootStyle.setProperty("--accent-hi-rgb", hi.join(", "));
    rootStyle.setProperty("--accent-soft", rgbToHex(soft));
    rootStyle.setProperty("--accent-soft-rgb", soft.join(", "));
    rootStyle.setProperty("--accent-deep", rgbToHex(deep));
    rootStyle.setProperty("--accent-deep-rgb", deep.join(", "));
    rootStyle.setProperty("--accent-on-solid", onSolid);
    rootStyle.setProperty("--accent-tint-text", tintText);

    if (els.stage) els.stage.dataset.theme = mode;
    document.documentElement.dataset.theme = mode;

    els.themeBtns.forEach((btn) => {
      const selected = btn.dataset.themeChoice === mode;
      btn.classList.toggle("is-selected", selected);
      btn.setAttribute("aria-checked", String(selected));
    });
    if (els.themeSegmentThumb) {
      els.themeSegmentThumb.style.transform =
        mode === "light" ? "translateX(100%)" : "translateX(0%)";
    }

    let matchedPreset = false;
    els.accentSwatches.forEach((btn) => {
      const selected = btn.dataset.accent.toLowerCase() === accentHex;
      if (selected) matchedPreset = true;
      btn.classList.toggle("is-selected", selected);
      btn.setAttribute("aria-checked", String(selected));
    });
    if (els.accentCustomLabel) {
      els.accentCustomLabel.classList.toggle("is-selected", !matchedPreset);
    }
    if (els.accentColorInput && els.accentColorInput.value.toLowerCase() !== accentHex) {
      els.accentColorInput.value = accentHex;
    }
    if (els.accentHexLabel) {
      els.accentHexLabel.textContent = accentHex;
    }
  }

  function enqueueAppearanceUpdate(optimisticTheme, optimisticAccent, callFn, errTitle) {
    const seq = ++appearanceSeq;
    const prevTheme =
      state.snapshot && state.snapshot.settings
        ? state.snapshot.settings.theme || "dark"
        : "dark";
    const prevAccent =
      state.snapshot && state.snapshot.settings
        ? state.snapshot.settings.accent_color || DEFAULT_ACCENT_COLOR
        : DEFAULT_ACCENT_COLOR;

    applyAppearance(optimisticTheme, optimisticAccent);

    appearanceSaveQueue = appearanceSaveQueue
      .then(async () => {
        const snap = await callFn();
        if (seq === appearanceSeq && snap) {
          renderSnapshot(snap);
        } else if (snap) {
          state.snapshot = snap;
        }
      })
      .catch((err) => {
        if (seq === appearanceSeq) {
          const fallbackTheme =
            state.snapshot && state.snapshot.settings
              ? state.snapshot.settings.theme || prevTheme
              : prevTheme;
          const fallbackAccent =
            state.snapshot && state.snapshot.settings
              ? state.snapshot.settings.accent_color || prevAccent
              : prevAccent;
          applyAppearance(fallbackTheme, fallbackAccent);
          showToast(errTitle, String(err), true);
        }
      });

    return appearanceSaveQueue;
  }

  function handleSelectTheme(theme) {
    if (!state.snapshot) return;
    const accent = state.snapshot.settings.accent_color || DEFAULT_ACCENT_COLOR;
    return enqueueAppearanceUpdate(
      theme,
      accent,
      () => callBackend("set_theme", { theme }),
      "Не удалось сменить тему"
    );
  }

  function handleSelectAccent(accentColor) {
    if (!state.snapshot) return;
    const theme = state.snapshot.settings.theme || "dark";
    return enqueueAppearanceUpdate(
      theme,
      accentColor,
      () => callBackend("set_accent_color", { accentColor }),
      "Не удалось сохранить цвет акцента"
    );
  }

  function renderSnapshot(snap) {
    if (!snap || !snap.settings) return;
    state.snapshot = snap;

    const strat = getStrategy(snap.settings.strategy_id);
    const driverLabel = DRIVER_LABELS[snap.settings.driver_mode] || DRIVER_LABELS.balanced;
    if (snap.benchmark_running) {
      state.benchmarkStarting = false;
    }
    const isBench = Boolean(snap.benchmark_running || state.benchmarkStarting);
    state.benchmarkRunning = Boolean(snap.benchmark_running);

    if (state.introPending) {
      if (!snap.should_show_intro) {
        disarmPendingIntro();
      } else {
        state.introRunBenchmarkAfter = Boolean(snap.should_run_initial_benchmark);
      }
    }

    els.stage.dataset.state = isBench ? "connecting" : snap.status;
    applyAppearance(snap.settings.theme || "dark", snap.settings.accent_color || DEFAULT_ACCENT_COLOR);
    els.mainSwitch.setAttribute(
      "aria-pressed",
      String(!isBench && (snap.status === "active" || snap.status === "connecting" || snap.status === "paused"))
    );

    if (isBench) {
      els.mainSwitch.setAttribute("aria-label", "Идёт подбор стратегии");
      els.statusHeadline.textContent = "Подбор стратегии…";
      els.statusMeta.textContent = "Проверка 6 профилей";
    } else if (snap.status === "idle") {
      els.mainSwitch.setAttribute("aria-label", "Включить обход");
      els.statusHeadline.textContent = "Остановлен";
      els.statusMeta.textContent = "Нажмите, чтобы включить";
    } else if (snap.status === "connecting") {
      els.mainSwitch.setAttribute("aria-label", "Отменить подключение");
      els.statusHeadline.textContent = "Подключение…";
      els.statusMeta.textContent = strat.name;
    } else if (snap.status === "paused") {
      els.mainSwitch.setAttribute("aria-label", "Остановить обход");
      els.statusHeadline.textContent = "Пауза · Активен VPN";
      els.statusMeta.textContent = snap.active_vpn_name
        ? `${snap.active_vpn_name} · включится сам`
        : "Включится сам после отключения VPN";
    } else if (snap.status === "active") {
      els.mainSwitch.setAttribute("aria-label", "Остановить обход");
      els.statusHeadline.textContent = "Обход активен";
      els.statusMeta.textContent = `${strat.name} · ${driverLabel}`;
    } else {
      els.mainSwitch.setAttribute("aria-label", "Повторить запуск");
      els.statusHeadline.textContent = "Ошибка запуска";
      els.statusMeta.textContent = snap.last_error || "Не удалось включить обход";
    }

    syncUptimeTicker();

    // Strategy card
    els.activeStrategyName.textContent = strat.name;
    els.activeStrategyDesc.textContent = strat.desc;
    renderStrategyList();
    syncBenchmarkApplyLabels();

    const hasReport = Boolean(
      (state.lastReport && state.lastReport.results && state.lastReport.results.length > 0) ||
      snap.has_benchmark_report
    );
    els.btnDrawerShowReport.hidden = !hasReport;

    // Quick tiles & Settings
    const autostartOn = Boolean(snap.autostart_enabled);
    els.quickAutostart.setAttribute("aria-checked", String(autostartOn));
    els.quickAutostartDesc.textContent = autostartOn ? "В трее при входе" : "Отключена";
    els.settingAutostart.setAttribute("aria-checked", String(autostartOn));

    const extendedMode = isExtendedDriverMode(snap.settings);
    const udpEffective = isUdpFilterEffective(snap.settings);
    if (els.quickAutoPauseVpn && els.quickAutoPauseVpnDesc) {
      const autoPauseOn = snap.settings.auto_pause_on_vpn !== false;
      els.quickAutoPauseVpn.setAttribute("aria-checked", String(autoPauseOn));
      els.quickAutoPauseVpnDesc.textContent = autoPauseOn ? "Уступает VPN" : "Отключена";
    }

    if (els.settingGameFilterHint) {
      els.settingGameFilterHint.textContent = extendedMode
        ? "Всегда включён в режиме «Полный»"
        : "Для подключения к VPN на базе WireGuard";
    }

    els.settingRows.forEach((row) => {
      const key = row.dataset.setting;
      if (key === "game_filter") {
        row.setAttribute("aria-checked", String(udpEffective));
        if (extendedMode) {
          row.title = "В режиме «Полный» обход VPN всегда включён";
        } else {
          row.removeAttribute("title");
        }
      } else if (key === "auto_pause_on_vpn") {
        row.setAttribute("aria-checked", String(snap.settings.auto_pause_on_vpn !== false));
      } else if (key in snap.settings) {
        row.setAttribute("aria-checked", String(Boolean(snap.settings[key])));
      }
    });

    const driverOrder = ["balanced", "tcp", "extended"];
    const driverIdx = Math.max(0, driverOrder.indexOf(snap.settings.driver_mode));
    if (els.driverSegmentThumb) {
      els.driverSegmentThumb.style.transform = `translateX(${driverIdx * 100}%)`;
    }
    els.driverBtns.forEach((btn) => {
      const selected = btn.dataset.driver === snap.settings.driver_mode;
      btn.classList.toggle("is-selected", selected);
      btn.setAttribute("aria-checked", String(selected));
    });

    // About metadata
    const appVer = snap.app_version || DEFAULT_APP_VERSION;
    els.aboutBtn.textContent = `v${appVer}`;
    if (els.introSub) {
      els.introSub.textContent = `v${appVer}`;
    }
    if (els.aboutVersion) {
      els.aboutVersion.textContent = `v${appVer}`;
    }

    syncControlDisabledStates();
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

  function isLogNearBottom() {
    if (!els.logConsole) return true;
    return (
      els.logConsole.scrollHeight -
        els.logConsole.scrollTop -
        els.logConsole.clientHeight <=
      24
    );
  }

  function maskSensitiveLogText(text) {
    if (!text) return "";
    const keepIpv4 = new Set(["127.0.0.1", "0.0.0.0", "1.1.1.1", "8.8.8.8", "8.8.4.4", "9.9.9.9"]);
    let out = String(text);
    out = out.replace(/([A-Za-z]:\\Users\\)[^\\/\r\n]+/gi, "$1[user]");
    out = out.replace(/\b(\d{1,3}(?:\.\d{1,3}){3})\b/g, (ip) => {
      if (keepIpv4.has(ip)) return ip;
      const parts = ip.split(".").map((n) => Number(n));
      if (parts.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return ip;
      return "[ip]";
    });
    out = out.replace(/\b(?:[0-9a-f]{1,4}:){2,7}[0-9a-f]{1,4}\b/gi, "[ipv6]");
    return out;
  }

  function createLogEntryNode(entry) {
    const row = document.createElement("div");
    row.className = "log-entry";
    if (entry.id !== undefined && entry.id !== null) {
      row.dataset.logId = String(entry.id);
    }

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
    return row;
  }

  function renderLogs(forceScroll = false) {
    const shouldStick = forceScroll || isLogNearBottom();
    const prevScrollTop = els.logConsole.scrollTop;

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
      frag.appendChild(createLogEntryNode(entry));
    });

    els.logConsole.textContent = "";
    els.logConsole.appendChild(frag);
    if (shouldStick) {
      els.logConsole.scrollTop = els.logConsole.scrollHeight;
    } else {
      els.logConsole.scrollTop = prevScrollTop;
    }
  }

  function appendLogEntry(entry, evictedEntry) {
    const wasNearBottom = isLogNearBottom();
    const prevScrollTop = els.logConsole.scrollTop;

    if (evictedEntry && evictedEntry.id !== undefined && evictedEntry.id !== null) {
      const oldNode = els.logConsole.querySelector(
        `[data-log-id="${String(evictedEntry.id)}"]`
      );
      if (oldNode) {
        oldNode.remove();
      }
    }

    const matchesFilter =
      state.logFilter === "all" || entry.category === state.logFilter;
    const filteredCount =
      state.logFilter === "all"
        ? state.logs.length
        : state.logs.filter((item) => item.category === state.logFilter).length;
    els.logCountLabel.textContent = `Записей: ${filteredCount}`;

    if (!matchesFilter) {
      if (!els.logConsole.querySelector(".log-entry") && !els.logConsole.querySelector(".log-empty")) {
        const empty = document.createElement("div");
        empty.className = "log-empty";
        empty.textContent = "Журнал пуст";
        els.logConsole.appendChild(empty);
      }
      return;
    }

    const empty = els.logConsole.querySelector(".log-empty");
    if (empty) {
      empty.remove();
    }

    els.logConsole.appendChild(createLogEntryNode(entry));
    while (els.logConsole.children.length > MAX_LOG_ENTRIES) {
      els.logConsole.removeChild(els.logConsole.firstElementChild);
    }

    if (wasNearBottom) {
      els.logConsole.scrollTop = els.logConsole.scrollHeight;
    } else {
      els.logConsole.scrollTop = prevScrollTop;
    }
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
    if (state.benchmarkRunning || state.benchmarkStarting || state.busy || state.introActive || state.introPending) {
      return;
    }
    toggleAboutPopover(false);
    closeAutostartModal();
    closeUpdateModal(false);
    renderStrategyList();
    els.strategyDrawer.inert = false;
    els.strategyDrawer.removeAttribute("inert");
    els.strategyDrawer.setAttribute("aria-hidden", "false");
    els.drawerBackdrop.classList.add("is-open");
    els.strategyDrawer.classList.add("is-open");
  }

  function closeDrawer(deferUpdateModal = false) {
    if (!isDrawerOpen()) return;
    const activeEl = document.activeElement;
    if (activeEl && els.strategyDrawer.contains(activeEl)) {
      if (els.openStrategyDrawer && !els.openStrategyDrawer.disabled) {
        els.openStrategyDrawer.focus();
      }
      if (els.strategyDrawer.contains(document.activeElement) && typeof activeEl.blur === "function") {
        activeEl.blur();
      }
    }
    els.strategyDrawer.inert = true;
    els.strategyDrawer.setAttribute("inert", "");
    els.strategyDrawer.setAttribute("aria-hidden", "true");
    els.drawerBackdrop.classList.remove("is-open");
    els.strategyDrawer.classList.remove("is-open");
    if (!deferUpdateModal) {
      maybeShowUpdateModal();
    }
  }

  function toggleAboutPopover(forceState) {
    const next = typeof forceState === "boolean"
      ? forceState
      : !els.aboutPopover.classList.contains("is-open");
    if (next && (state.introActive || state.introPending)) {
      return;
    }
    els.aboutPopover.classList.toggle("is-open", next);
    els.aboutBtn.setAttribute("aria-expanded", String(next));
  }

  function openAutostartModal() {
    if (state.introActive || state.introPending || state.autostartBusy) return;
    toggleAboutPopover(false);
    closeDrawer(true);
    closeUpdateModal(false);
    els.autostartModalBackdrop.classList.add("is-open");
  }

  function closeAutostartModal(deferUpdateModal = false) {
    if (!isAutostartModalOpen()) return;
    els.autostartModalBackdrop.classList.remove("is-open");
    if (!deferUpdateModal) {
      maybeShowUpdateModal();
    }
  }

  /* ================= INTRO & BENCHMARK UI ================= */
  function openBenchmarkOverlay(mode) {
    closeDrawer(true);
    toggleAboutPopover(false);
    closeAutostartModal(true);
    closeUpdateModal(false);
    state.benchmarkOverlayOpen = true;
    els.benchmarkOverlay.classList.add("is-open");
    els.benchmarkOverlay.setAttribute("aria-hidden", "false");

    const isRunning = mode === "running";
    els.benchmarkRunningPane.hidden = !isRunning;
    els.benchmarkResultsPane.hidden = isRunning;
    els.btnCloseBenchmark.hidden = isRunning;

    if (isRunning) {
      els.benchmarkTitle.textContent = state.benchmarkFirstRun
        ? "Первичный подбор ALT"
        : "Тестирование стратегий ALT";
      els.benchmarkSubtitle.textContent = "Последовательный тест 6 профилей · 16 целей";
      els.btnCancelBenchmark.disabled = false;
      els.btnCancelBenchmark.textContent = state.benchmarkFirstRun
        ? "Пропустить и отменить"
        : "Отменить тест";
    } else {
      els.benchmarkTitle.textContent = "Результаты теста ALT";
      els.benchmarkSubtitle.textContent = "Нажмите на профиль, чтобы раскрыть все 16 целей";
    }
  }

  function closeBenchmarkOverlay() {
    if (state.benchmarkRunning || state.benchmarkStarting) return;
    state.benchmarkOverlayOpen = false;
    els.benchmarkOverlay.classList.remove("is-open");
    els.benchmarkOverlay.setAttribute("aria-hidden", "true");
    maybeShowUpdateModal();
  }

  function renderBenchmarkProgress(progress) {
    if (!progress) return;
    if (!state.benchmarkOverlayOpen) {
      openBenchmarkOverlay("running");
    }

    const pct = Math.max(0, Math.min(100, Number(progress.overall_percent) || 0));
    els.benchCurrentStrat.textContent = progress.current_strategy_name || "ALT";
    els.benchStepBadge.textContent = `${progress.strategy_index || 1} / ${progress.strategy_total || 6}`;
    els.benchPercent.textContent = `${pct}%`;
    els.benchProgressFill.style.width = `${pct}%`;
    els.benchProgressBar.setAttribute("aria-valuenow", String(pct));

    if (state.benchmarkCancelling) {
      els.benchPhaseText.textContent = "Отмена теста и восстановление профиля…";
    } else if (progress.phase === "starting_engine") {
      els.benchPhaseText.textContent = `Запуск профиля ${progress.current_strategy_name}…`;
    } else if (progress.phase === "probing") {
      els.benchPhaseText.textContent = `Проверка целей: ${progress.target_completed} / ${progress.target_total}`;
    } else if (progress.phase === "restoring") {
      els.benchPhaseText.textContent = state.benchmarkFirstRun
        ? "Завершение и применение лучшего профиля…"
        : `Восстановление прежнего профиля (${progress.current_strategy_name || "ALT"})…`;
    } else {
      els.benchPhaseText.textContent = "Тестирование…";
    }

    const completed = Array.isArray(progress.completed_results) ? progress.completed_results : [];
    els.benchLiveList.textContent = "";

    if (!completed.length) {
      const empty = document.createElement("div");
      empty.className = "bench-live-empty";
      empty.textContent = "Идёт проверка первого профиля…";
      els.benchLiveList.appendChild(empty);
      return;
    }

    const frag = document.createDocumentFragment();
    completed.forEach((item) => {
      const row = document.createElement("div");
      row.className = "bench-live-row";

      const name = document.createElement("span");
      name.className = "bench-live-name";
      name.textContent = item.strategy_name;

      const metrics = document.createElement("span");
      metrics.className = "bench-live-metrics";
      if (!item.engine_started) {
        metrics.textContent = "ошибка запуска";
      } else {
        const ms = item.avg_priority_http_ms ?? item.avg_http_ms;
        const msLabel = ms ? `${ms} мс` : "—";
        metrics.textContent = `DC ${item.discord_ok}/${item.discord_total} · YT ${item.youtube_ok}/${item.youtube_total} · ${msLabel}`;
      }

      row.appendChild(name);
      row.appendChild(metrics);
      frag.appendChild(row);
    });
    els.benchLiveList.appendChild(frag);
    els.benchLiveList.scrollTop = els.benchLiveList.scrollHeight;
  }

  function metricClass(ok, total) {
    if (total === 0) return "";
    if (ok === total) return "is-ok";
    if (ok > 0) return "is-warn";
    return "is-err";
  }

  function syncBenchmarkSummary(report) {
    if (!report) return;
    els.benchSummaryBanner.className = "bench-summary-banner";
    const sec = Math.max(1, Math.round((report.duration_ms || 0) / 1000));
    const prevName = getStrategy(report.previous_strategy_id).name;
    const activeId = state.snapshot && state.snapshot.settings
      ? state.snapshot.settings.strategy_id
      : null;

    if (els.btnApplyRecommended) {
      els.btnApplyRecommended.hidden = true;
      els.btnApplyRecommended.dataset.strategyId = "";
    }

    if (report.winner_id) {
      const best = (report.results || []).find((r) => r.strategy_id === report.winner_id);
      const ms = best ? (best.avg_priority_http_ms ?? best.avg_http_ms) : null;
      const msPart = ms ? ` · ${ms} мс` : "";
      const metricsPart = best
        ? `Discord ${best.discord_ok}/${best.discord_total} (HTTPS) · YouTube ${best.youtube_ok}/${best.youtube_total} · Сайты ${best.other_http_ok}/${best.other_http_total}${msPart}`
        : "";

      els.benchSummaryBanner.classList.add("is-winner");

      if (report.applied && (!activeId || activeId === report.winner_id)) {
        els.benchSummaryTitle.textContent = `Лучшая стратегия применена: ${report.winner_name}`;
        els.benchSummaryMeta.textContent = metricsPart
          ? `${metricsPart} · применено автоматически (${sec} с)`
          : `Выбор сохранён в настройках (${sec} с)`;
      } else if (report.saved_winner && report.paused_by_vpn) {
        els.benchSummaryTitle.textContent = `Стратегия сохранена (на паузе): ${report.winner_name}`;
        els.benchSummaryMeta.textContent = metricsPart
          ? `${metricsPart} · включится после отключения VPN (${sec} с)`
          : `Сохранено; движок на паузе из-за VPN (${sec} с)`;
      } else if (report.restored_previous === false && !report.applied) {
        els.benchSummaryBanner.classList.remove("is-winner");
        els.benchSummaryBanner.classList.add("is-warn");
        els.benchSummaryTitle.textContent = `Не удалось восстановить ${prevName}`;
        els.benchSummaryMeta.textContent = metricsPart
          ? `Рекомендована ${report.winner_name} · ${metricsPart} (${sec} с)`
          : `Проверьте журнал событий (${sec} с)`;
      } else if (activeId === report.winner_id && report.previous_strategy_id !== report.winner_id) {
        els.benchSummaryTitle.textContent = `Применена стратегия: ${report.winner_name}`;
        els.benchSummaryMeta.textContent = metricsPart
          ? `${metricsPart} · применено вручную (${sec} с)`
          : `Стратегия применена вручную (${sec} с)`;
      } else if (activeId === report.winner_id && report.previous_strategy_id === report.winner_id) {
        const restoreNote = report.previous_was_active
          ? `Восстановлен ${prevName} (обход активен)`
          : `Восстановлен ${prevName}`;
        els.benchSummaryTitle.textContent = `Рекомендована по HTTPS: ${report.winner_name} (текущая)`;
        els.benchSummaryMeta.textContent = metricsPart
          ? `${restoreNote} · ${metricsPart} (${sec} с)`
          : `${restoreNote} (${sec} с)`;
      } else {
        const restoreNote = report.previous_was_active
          ? `Восстановлен ${prevName} (обход активен)`
          : `Восстановлен ${prevName}`;
        els.benchSummaryTitle.textContent = `Рекомендована по HTTPS: ${report.winner_name}`;
        els.benchSummaryMeta.textContent = metricsPart
          ? `${restoreNote} · ${metricsPart} (${sec} с)`
          : `${restoreNote} (${sec} с)`;

        if (els.btnApplyRecommended) {
          els.btnApplyRecommended.hidden = false;
          els.btnApplyRecommended.dataset.strategyId = report.winner_id;
          els.btnApplyRecommended.textContent = `Применить ${report.winner_name}`;
        }
      }
    } else if (report.cancelled) {
      els.benchSummaryTitle.textContent = "Тестирование отменено";
      els.benchSummaryMeta.textContent = `Восстановлен прежний профиль ${prevName}${report.previous_was_active ? " (обход снова запущен)" : ""}.`;
    } else if (report.error) {
      els.benchSummaryBanner.classList.add("is-warn");
      els.benchSummaryTitle.textContent = "Тест не выполнен";
      els.benchSummaryMeta.textContent = `${report.error}. Сохранён профиль ${prevName}.`;
    } else {
      els.benchSummaryBanner.classList.add("is-warn");
      els.benchSummaryTitle.textContent = "Победитель не выбран";
      els.benchSummaryMeta.textContent = `Ни один профиль не дал успешных HTTPS-проверок — восстановлен профиль ${prevName}.`;
    }
  }

  function renderBenchmarkReport(report) {
    state.lastReport = report;
    state.benchmarkRunning = false;
    state.benchmarkStarting = false;
    state.benchmarkCancelling = false;
    state.expandedStrategies.clear();

    openBenchmarkOverlay("results");
    syncBenchmarkSummary(report);
    renderBenchmarkTableRows(report);
  }

  function renderBenchmarkTableRows(report) {
    const svgNS = "http://www.w3.org/2000/svg";
    const rows = Array.isArray(report.results) ? report.results : [];
    els.benchResultsList.textContent = "";

    if (!rows.length) {
      const empty = document.createElement("div");
      empty.className = "bench-live-empty";
      empty.textContent = "Нет завершённых проверок профилей ALT.";
      els.benchResultsList.appendChild(empty);
      return;
    }

    const frag = document.createDocumentFragment();
    rows.forEach((item, index) => {
      const isWinner = report.winner_id && item.strategy_id === report.winner_id;
      const card = document.createElement("div");
      card.className = "bench-result-card";
      if (isWinner) card.classList.add("is-winner");
      if (state.expandedStrategies.has(item.strategy_id)) card.classList.add("is-expanded");

      const rowBtn = document.createElement("button");
      rowBtn.type = "button";
      rowBtn.className = "bench-row-btn";
      rowBtn.setAttribute("aria-expanded", String(state.expandedStrategies.has(item.strategy_id)));

      const nameCell = document.createElement("div");
      nameCell.className = "bench-cell-name";

      const rank = document.createElement("span");
      rank.className = "bench-rank";
      rank.textContent = `#${index + 1}`;

      const stratName = document.createElement("span");
      stratName.className = "bench-strat-name";
      stratName.textContent = item.strategy_name;

      nameCell.appendChild(rank);
      nameCell.appendChild(stratName);

      if (isWinner) {
        const badge = document.createElement("span");
        badge.className = "bench-winner-tag";
        badge.dataset.winnerId = item.strategy_id;
        const activeId = state.snapshot && state.snapshot.settings
          ? state.snapshot.settings.strategy_id
          : null;
        const appliedWinner = isWinnerApplied(report, item.strategy_id, activeId);
        badge.textContent = appliedWinner ? "Применён" : "Реком.";
        badge.title = appliedWinner
          ? "Применённая стратегия"
          : "Рекомендована по HTTPS";
        nameCell.appendChild(badge);
      }

      const dcCell = document.createElement("span");
      dcCell.className = `bench-cell-num ${item.engine_started ? metricClass(item.discord_ok, item.discord_total) : "is-err"}`;
      dcCell.textContent = item.engine_started ? `${item.discord_ok}/${item.discord_total}` : "сбой";

      const ytCell = document.createElement("span");
      ytCell.className = `bench-cell-num ${item.engine_started ? metricClass(item.youtube_ok, item.youtube_total) : "is-err"}`;
      ytCell.textContent = item.engine_started ? `${item.youtube_ok}/${item.youtube_total}` : "—";

      const otherCell = document.createElement("span");
      otherCell.className = `bench-cell-num ${item.engine_started ? metricClass(item.other_http_ok, item.other_http_total) : "is-err"}`;
      otherCell.textContent = item.engine_started ? `${item.other_http_ok}/${item.other_http_total}` : "—";

      const msVal = item.avg_priority_http_ms ?? item.avg_http_ms;
      const msCell = document.createElement("span");
      msCell.className = "bench-cell-num";
      msCell.textContent = msVal ? `${msVal} мс` : "—";

      const chev = document.createElementNS(svgNS, "svg");
      chev.setAttribute("class", "bench-chevron");
      chev.setAttribute("viewBox", "0 0 16 16");
      chev.setAttribute("fill", "none");
      chev.setAttribute("aria-hidden", "true");
      const chevPath = document.createElementNS(svgNS, "path");
      chevPath.setAttribute("d", "M4 6.2 8 10.2 12 6.2");
      chevPath.setAttribute("stroke", "currentColor");
      chevPath.setAttribute("stroke-width", "1.5");
      chevPath.setAttribute("stroke-linecap", "round");
      chevPath.setAttribute("stroke-linejoin", "round");
      chev.appendChild(chevPath);

      rowBtn.appendChild(nameCell);
      rowBtn.appendChild(dcCell);
      rowBtn.appendChild(ytCell);
      rowBtn.appendChild(otherCell);
      rowBtn.appendChild(msCell);
      rowBtn.appendChild(chev);

      const details = document.createElement("div");
      details.className = "bench-details";

      const detailsTop = document.createElement("div");
      detailsTop.className = "bench-details-top";

      const detailSummary = document.createElement("span");
      if (!item.engine_started) {
        detailSummary.textContent = item.engine_error || "Не удалось запустить профиль";
      } else {
        const pingPart = item.avg_ping_ms ? `${item.avg_ping_ms} мс` : "—";
        detailSummary.textContent = `HTTPS ${item.http_ok_total}/${item.http_total} · Ping ${item.ping_ok_total}/${item.ping_total} (${pingPart})`;
      }

      const applyBtn = document.createElement("button");
      applyBtn.type = "button";
      applyBtn.className = "bench-apply-mini";
      applyBtn.dataset.strategyId = item.strategy_id;
      const activeId = state.snapshot && state.snapshot.settings
        ? state.snapshot.settings.strategy_id
        : null;
      applyBtn.textContent = activeId === item.strategy_id ? "Выбрано" : "Применить";
      applyBtn.disabled = Boolean(state.busy || state.benchmarkRunning || state.benchmarkStarting);
      applyBtn.addEventListener("click", async (ev) => {
        ev.stopPropagation();
        await handleSelectStrategy(item.strategy_id);
      });

      detailsTop.appendChild(detailSummary);
      detailsTop.appendChild(applyBtn);
      details.appendChild(detailsTop);

      const targetsList = document.createElement("div");
      targetsList.className = "bench-targets-list";

      (item.targets || []).forEach((t) => {
        const tRow = document.createElement("div");
        tRow.className = "bench-target-item";

        const left = document.createElement("div");
        left.className = "bench-target-left";

        const tName = document.createElement("span");
        tName.className = "bench-target-name";
        tName.textContent = t.label;

        const tHost = document.createElement("span");
        tHost.className = "bench-target-host";
        tHost.textContent = t.url || `PING ${t.host}`;

        left.appendChild(tName);
        left.appendChild(tHost);

        const badges = document.createElement("div");
        badges.className = "bench-target-badges";

        if (t.kind === "https_and_ping") {
          const httpBadge = document.createElement("span");
          if (t.http_ok) {
            httpBadge.className = "t-badge ok";
            const codePart = t.http_status ? `${t.http_status}` : "TLS";
            const msPart = t.http_ms ? ` · ${t.http_ms}мс` : "";
            httpBadge.textContent = `${codePart}${msPart}`;
          } else {
            httpBadge.className = "t-badge err";
            httpBadge.textContent = t.http_error || "HTTPS сбой";
          }
          badges.appendChild(httpBadge);
        }

        const pingBadge = document.createElement("span");
        if (t.ping_ok && t.ping_ms) {
          pingBadge.className = t.kind === "ping_only" ? "t-badge ok" : "t-badge muted";
          pingBadge.textContent = `ping ${t.ping_ms}мс`;
        } else {
          pingBadge.className = "t-badge muted";
          pingBadge.textContent = "ICMP —";
        }
        badges.appendChild(pingBadge);

        tRow.appendChild(left);
        tRow.appendChild(badges);
        targetsList.appendChild(tRow);
      });

      details.appendChild(targetsList);

      rowBtn.addEventListener("click", () => {
        const expanded = card.classList.toggle("is-expanded");
        rowBtn.setAttribute("aria-expanded", String(expanded));
        if (expanded) {
          state.expandedStrategies.add(item.strategy_id);
        } else {
          state.expandedStrategies.delete(item.strategy_id);
        }
      });

      card.appendChild(rowBtn);
      card.appendChild(details);
      frag.appendChild(card);
    });

    els.benchResultsList.appendChild(frag);
    syncControlDisabledStates();
  }

  async function startAltBenchmark(isFirstRun) {
    if (state.benchmarkRunning || state.benchmarkStarting || state.busy) return;
    state.benchmarkFirstRun = Boolean(isFirstRun);
    state.benchmarkCancelling = false;
    state.benchmarkStarting = true;
    syncControlDisabledStates();

    els.benchCurrentStrat.textContent = "ALT";
    els.benchStepBadge.textContent = "1 / 6";
    els.benchPhaseText.textContent = "Подготовка проверки…";
    els.benchPercent.textContent = "0%";
    els.benchProgressFill.style.width = "0%";
    els.benchProgressBar.setAttribute("aria-valuenow", "0");
    els.benchLiveList.textContent = "";
    const waiting = document.createElement("div");
    waiting.className = "bench-live-empty";
    waiting.textContent = "Выполняется проверка первого профиля…";
    els.benchLiveList.appendChild(waiting);

    openBenchmarkOverlay("running");

    try {
      await callBackend("start_alt_benchmark", { isFirstRun: Boolean(isFirstRun) });
      state.benchmarkStarting = false;
      syncControlDisabledStates();
    } catch (err) {
      state.benchmarkStarting = false;
      state.benchmarkRunning = false;
      syncControlDisabledStates();
      closeBenchmarkOverlay();
      showToast("Не удалось запустить тест ALT", String(err), true);
    }
  }

  async function handleCancelBenchmark() {
    if ((!state.benchmarkRunning && !state.benchmarkStarting) || state.benchmarkCancelling) return;
    state.benchmarkCancelling = true;
    els.btnCancelBenchmark.disabled = true;
    els.btnCancelBenchmark.textContent = "Отмена…";
    els.benchPhaseText.textContent = "Отмена теста и восстановление профиля…";
    try {
      await callBackend("cancel_alt_benchmark");
    } catch (err) {
      state.benchmarkCancelling = false;
      els.btnCancelBenchmark.disabled = false;
      els.btnCancelBenchmark.textContent = state.benchmarkFirstRun
        ? "Пропустить и отменить"
        : "Отменить тест";
      showToast("Ошибка отмены теста", String(err), true);
    }
  }

  function applyPendingNavigation() {
    if (state.pendingNavigation && state.pendingNavigation in els.views) {
      const target = state.pendingNavigation;
      state.pendingNavigation = null;
      switchView(target);
    }
  }

  function waitForPaintFrames() {
    return new Promise((resolve) => {
      requestAnimationFrame(() => {
        requestAnimationFrame(() => resolve());
      });
    });
  }

  async function getWindowDisplayState() {
    try {
      const winState = await callBackend("get_window_display_state");
      if (winState && typeof winState.visible === "boolean") {
        return winState;
      }
    } catch (_) {}
    return {
      visible: document.visibilityState === "visible",
      minimized: false,
      focused: document.hasFocus()
    };
  }

  async function isWindowVisibleNow() {
    if (document.visibilityState !== "visible") {
      return false;
    }
    const st = await getWindowDisplayState();
    return Boolean(st.visible && !st.minimized);
  }

  async function isWindowDisplayReady() {
    if (document.visibilityState !== "visible") {
      return false;
    }
    const st = await getWindowDisplayState();
    return Boolean(st.visible && !st.minimized && (st.focused || document.hasFocus()));
  }

  function stopIntroFocusWatch() {
    if (introFocusWatchInterval !== null) {
      clearInterval(introFocusWatchInterval);
      introFocusWatchInterval = null;
    }
  }

  function startIntroFocusWatch() {
    if (introFocusWatchInterval !== null) return;
    introFocusWatchInterval = setInterval(() => {
      if (!state.introPending || state.introActive) {
        stopIntroFocusWatch();
        return;
      }
      tryStartPendingIntro();
    }, 150);
  }

  function disarmPendingIntro() {
    stopIntroFocusWatch();
    state.introPending = false;
    if (!state.introActive) {
      els.introOverlay.classList.remove("is-armed", "is-open");
      els.introOverlay.setAttribute("aria-hidden", "true");
    }
  }

  function armPendingIntro(snap) {
    state.introPending = true;
    state.introRunBenchmarkAfter = Boolean(snap && snap.should_run_initial_benchmark);
    state.introSkipped = false;

    const appVer = (snap && snap.app_version) || DEFAULT_APP_VERSION;
    if (els.introSub) {
      els.introSub.textContent = `v${appVer}`;
    }
    els.btnSkipIntro.textContent = state.introRunBenchmarkAfter
      ? "Пропустить подбор"
      : "Пропустить";

    els.introOverlay.classList.remove("is-open");
    els.introOverlay.classList.add("is-armed");
    els.introOverlay.setAttribute("aria-hidden", "false");

    tryStartPendingIntro();
  }

  async function tryStartPendingIntro() {
    if (!state.introPending || state.introActive) return;
    if (introCheckInFlight) {
      introCheckQueued = true;
      return;
    }
    introCheckInFlight = true;
    try {
      const st = await getWindowDisplayState();
      if (!state.introPending || state.introActive) return;

      const visible = Boolean(st.visible && !st.minimized && document.visibilityState === "visible");
      if (!visible) {
        stopIntroFocusWatch();
        return;
      }

      const focused = Boolean(st.focused || document.hasFocus());
      if (!focused) {
        startIntroFocusWatch();
        return;
      }

      stopIntroFocusWatch();
      await startIntroOverlay("install", state.introRunBenchmarkAfter);
    } finally {
      introCheckInFlight = false;
      if (introCheckQueued && state.introPending && !state.introActive) {
        introCheckQueued = false;
        tryStartPendingIntro();
      } else {
        introCheckQueued = false;
      }
    }
  }

  async function startIntroOverlay(mode, runBenchmarkAfter) {
    if (mode === "replay" && (state.benchmarkRunning || state.benchmarkStarting || state.introActive)) {
      return;
    }

    closeDrawer(true);
    toggleAboutPopover(false);
    closeAutostartModal(true);
    closeUpdateModal(false);

    clearTimeout(introTimer);
    introTimer = null;
    stopIntroFocusWatch();

    const token = ++state.introRunToken;
    state.introPending = false;
    state.introActive = true;
    state.introMode = mode;
    state.introRunBenchmarkAfter = Boolean(runBenchmarkAfter);
    state.introSkipped = false;
    syncControlDisabledStates();

    const appVer = (state.snapshot && state.snapshot.app_version) || DEFAULT_APP_VERSION;
    if (els.introSub) {
      els.introSub.textContent = `v${appVer}`;
    }
    if (mode === "replay") {
      els.btnSkipIntro.textContent = "Закрыть";
    } else if (state.introRunBenchmarkAfter) {
      els.btnSkipIntro.textContent = "Пропустить подбор";
    } else {
      els.btnSkipIntro.textContent = "Пропустить";
    }

    // Сбрасываем класс is-open и принудительно пересчитываем layout,
    // чтобы повторный просмотр и первый показ всегда стартовали с 0-го кадра.
    els.introOverlay.classList.remove("is-open");
    els.introOverlay.classList.add("is-armed");
    els.introOverlay.setAttribute("aria-hidden", "false");
    void els.introOverlay.offsetWidth;

    await waitForPaintFrames();
    if (token !== state.introRunToken || !state.introActive || state.introSkipped) {
      return;
    }

    if (mode === "install") {
      const stillReady = await isWindowDisplayReady();
      if (token !== state.introRunToken || !state.introActive || state.introSkipped) {
        return;
      }
      if (!stillReady) {
        state.introActive = false;
        state.introMode = null;
        state.introPending = true;
        els.introOverlay.classList.remove("is-open");
        syncControlDisabledStates();
        if (await isWindowVisibleNow()) {
          startIntroFocusWatch();
        }
        return;
      }
    }

    els.introOverlay.classList.add("is-open");

    // Дожидаемся кадра отрисовки самой заставки до запуска таймера >= 2.4 с
    await new Promise((resolve) => requestAnimationFrame(() => resolve()));
    if (token !== state.introRunToken || !state.introActive || state.introSkipped) {
      return;
    }

    // Единая длительность (>= 2.4 с) и для обычной анимации, и для prefers-reduced-motion
    introTimer = setTimeout(() => {
      finishIntroOverlay(token);
    }, INTRO_DURATION_MS);
  }

  async function finishIntroOverlay(token) {
    if (token !== state.introRunToken || !state.introActive || state.introSkipped) {
      return;
    }

    const mode = state.introMode;
    const shouldBenchmark = state.introRunBenchmarkAfter;

    if (mode === "install") {
      const visibleNow = await isWindowVisibleNow();
      if (token !== state.introRunToken || !state.introActive || state.introSkipped) {
        return;
      }
      if (!visibleNow) {
        // Окно скрыли в трей до завершения заставки — покажем её заново при открытии, без теста в фоне
        state.introActive = false;
        state.introMode = null;
        state.introPending = true;
        els.introOverlay.classList.remove("is-open");
        els.introOverlay.classList.add("is-armed");
        syncControlDisabledStates();
        return;
      }
    }

    state.introActive = false;
    state.introMode = null;
    els.introOverlay.classList.remove("is-open", "is-armed");
    els.introOverlay.setAttribute("aria-hidden", "true");
    syncControlDisabledStates();

    if (mode === "replay") {
      applyPendingNavigation();
      maybeShowUpdateModal();
      return;
    }

    try {
      const snap = await callBackend("mark_intro_shown");
      renderSnapshot(snap);
    } catch (_) {}

    if (shouldBenchmark) {
      const canRun = state.snapshot ? Boolean(state.snapshot.should_run_initial_benchmark) : true;
      if (canRun && (await isWindowVisibleNow())) {
        startAltBenchmark(true);
        return;
      }
    }

    applyPendingNavigation();
    maybeShowUpdateModal();
  }

  async function handleSkipIntro() {
    const mode = state.introMode;
    const wasPending = state.introPending && !state.introActive;
    const shouldBenchmark = state.introRunBenchmarkAfter;

    clearTimeout(introTimer);
    introTimer = null;
    stopIntroFocusWatch();

    state.introRunToken += 1;
    state.introSkipped = true;
    state.introActive = false;
    state.introPending = false;
    state.introMode = null;

    els.introOverlay.classList.remove("is-open", "is-armed");
    els.introOverlay.setAttribute("aria-hidden", "true");
    syncControlDisabledStates();

    if (mode === "replay") {
      applyPendingNavigation();
      maybeShowUpdateModal();
      return;
    }

    if (mode === "install" || wasPending) {
      try {
        const cmd = shouldBenchmark ? "skip_first_launch_onboarding" : "mark_intro_shown";
        const snap = await callBackend(cmd);
        renderSnapshot(snap);
      } catch (_) {}
    }

    applyPendingNavigation();
    maybeShowUpdateModal();
  }

  function handleReplayIntro() {
    startIntroOverlay("replay", false);
  }

  /* ================= UPDATE NOTIFICATION MODAL ================= */
  function maybeShowUpdateModal() {
    if (!state.pendingUpdate || state.updateDismissed) return;
    if (
      state.introPending ||
      state.introActive ||
      state.benchmarkOverlayOpen ||
      state.benchmarkRunning ||
      state.benchmarkStarting ||
      isAutostartModalOpen() ||
      isDrawerOpen()
    ) {
      return;
    }

    toggleAboutPopover(false);
    const info = state.pendingUpdate;
    const canAutoInstall = Boolean(info.installer_url && info.sha256sums_url);
    els.updateCurrentVer.textContent = `v${info.current_version}`;
    els.updateLatestVer.textContent = `v${info.latest_version}`;
    els.updateReleaseMeta.textContent = info.release_name
      ? `Доступен стабильный релиз: ${info.release_name}.`
      : `Доступен новый стабильный релиз Nox v${info.latest_version} на GitHub.`;

    if (els.btnUpdateInstall) {
      els.btnUpdateInstall.hidden = !canAutoInstall;
      els.btnUpdateInstall.disabled = false;
      els.btnUpdateInstall.textContent = "Обновить сейчас";
    }
    if (els.updateModalNote) {
      els.updateModalNote.textContent = canAutoInstall
        ? "Nox скачает официальный установщик с GitHub, сверит SHA-256 и аттестацию происхождения сборки, затем запустит обновление с сохранением настроек."
        : "Автоустановка недоступна для этого релиза (не найден SHA256SUMS.txt). Нажмите «Открыть GitHub», чтобы скачать обновление вручную.";
    }
    if (els.btnUpdateOpen) {
      els.btnUpdateOpen.disabled = false;
      els.btnUpdateOpen.classList.toggle("btn-primary", !canAutoInstall);
      els.btnUpdateOpen.classList.toggle("btn-secondary", canAutoInstall);
    }
    if (els.btnUpdateLater) {
      els.btnUpdateLater.disabled = false;
    }
    els.updateModalBackdrop.classList.add("is-open");
  }

  function closeUpdateModal(dismiss) {
    if (state.updateInstalling) return;
    if (dismiss && isUpdateModalOpen()) {
      state.updateDismissed = true;
    }
    els.updateModalBackdrop.classList.remove("is-open");
  }

  async function handleInstallUpdate() {
    if (state.updateInstalling) return;
    state.updateInstalling = true;

    if (els.btnUpdateInstall) {
      els.btnUpdateInstall.disabled = true;
      els.btnUpdateInstall.textContent = "Скачивание и проверка…";
    }
    if (els.btnUpdateOpen) els.btnUpdateOpen.disabled = true;
    if (els.btnUpdateLater) els.btnUpdateLater.disabled = true;

    try {
      await callBackend("install_available_update");
      if (els.btnUpdateInstall) {
        els.btnUpdateInstall.textContent = "Запуск установщика…";
      }
    } catch (err) {
      state.updateInstalling = false;
      if (els.btnUpdateInstall) {
        els.btnUpdateInstall.disabled = false;
        els.btnUpdateInstall.textContent = "Обновить сейчас";
      }
      if (els.btnUpdateOpen) els.btnUpdateOpen.disabled = false;
      if (els.btnUpdateLater) els.btnUpdateLater.disabled = false;
      showToast("Не удалось обновить Nox", String(err), true);
    }
  }

  async function handleOpenReleasePage() {
    closeUpdateModal(true);
    try {
      await callBackend("open_release_page");
    } catch (err) {
      showToast("Не удалось открыть браузер", String(err), true);
    }
  }

  async function callBackend(cmd, args) {
    if (!invoke) {
      throw new Error("Tauri IPC недоступен");
    }
    return invoke(cmd, args);
  }

  function fireOrbRipple() {
    if (!els.orbRipple) return;
    els.orbRipple.classList.remove("is-firing");
    void els.orbRipple.offsetWidth;
    els.orbRipple.classList.add("is-firing");
  }

  async function handleTogglePower() {
    if (state.busy || state.benchmarkRunning || state.benchmarkStarting || !state.snapshot) return;
    fireOrbRipple();
    state.busy = true;
    syncControlDisabledStates();
    try {
      const isRunning =
        state.snapshot.status === "active" ||
        state.snapshot.status === "connecting" ||
        state.snapshot.status === "paused";
      const snap = isRunning
        ? await callBackend("stop_engine")
        : await callBackend("start_engine");
      renderSnapshot(snap);
    } catch (err) {
      showToast("Не удалось запустить обход", String(err), true);
    } finally {
      state.busy = false;
      syncControlDisabledStates();
    }
  }

  async function handleSelectStrategy(strategyId) {
    if (state.busy || state.benchmarkRunning || state.benchmarkStarting) return;
    state.busy = true;
    syncControlDisabledStates();
    closeDrawer(true);
    try {
      const snap = await callBackend("select_strategy", { strategyId });
      renderSnapshot(snap);
      const strat = getStrategy(strategyId);
      showToast("Стратегия применена", `${strat.name} · ${strat.tag}`);
    } catch (err) {
      showToast("Не удалось сменить стратегию", String(err), true);
    } finally {
      state.busy = false;
      syncControlDisabledStates();
      maybeShowUpdateModal();
    }
  }

  async function handleDriverMode(driverMode) {
    if (
      state.busy ||
      state.benchmarkRunning ||
      state.benchmarkStarting ||
      !state.snapshot ||
      state.snapshot.settings.driver_mode === driverMode
    ) {
      return;
    }
    state.busy = true;
    syncControlDisabledStates();
    try {
      const snap = await callBackend("set_driver_mode", { driverMode });
      renderSnapshot(snap);
    } catch (err) {
      showToast("Ошибка смены режима работы", String(err), true);
    } finally {
      state.busy = false;
      syncControlDisabledStates();
    }
  }

  async function handleToggleSetting(key) {
    if (!state.snapshot) return;
    if (key === "game_filter" && isExtendedDriverMode(state.snapshot.settings)) {
      return;
    }
    const affectsEngine =
      key === "game_filter" ||
      key === "use_youtube_hostlist";
    if (affectsEngine && (state.busy || state.benchmarkRunning || state.benchmarkStarting)) {
      return;
    }
    const nextVal = !Boolean(state.snapshot.settings[key]);
    if (affectsEngine) {
      state.busy = true;
      syncControlDisabledStates();
    }
    try {
      const snap = await callBackend("update_setting", { key, value: nextVal });
      renderSnapshot(snap);
    } catch (err) {
      showToast("Не удалось сохранить настройку", String(err), true);
    } finally {
      if (affectsEngine) {
        state.busy = false;
        syncControlDisabledStates();
      }
    }
  }

  async function handleAutostartClick() {
    if (!state.snapshot || state.autostartBusy) return;
    if (state.snapshot.autostart_enabled) {
      state.autostartBusy = true;
      syncControlDisabledStates();
      try {
        const snap = await callBackend("set_autostart", {
          enabled: false,
          consentConfirmed: false
        });
        renderSnapshot(snap);
        showToast("Автозагрузка отключена", "Задача NoxAutostart удалена из Планировщика");
      } catch (err) {
        showToast("Ошибка отключения автозагрузки", String(err), true);
      } finally {
        state.autostartBusy = false;
        syncControlDisabledStates();
      }
    } else {
      openAutostartModal();
    }
  }

  async function handleConfirmAutostart() {
    if (state.autostartBusy) return;
    state.autostartBusy = true;
    els.btnConfirmAutostart.disabled = true;
    syncControlDisabledStates();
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
      state.autostartBusy = false;
      els.btnConfirmAutostart.disabled = false;
      syncControlDisabledStates();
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
    if (state.busy || state.benchmarkRunning || state.benchmarkStarting) return;
    state.busy = true;
    syncControlDisabledStates();
    try {
      const snap = await callBackend("reset_settings");
      renderSnapshot(snap);
      showToast("Настройки сброшены", "Восстановлен профиль ALT и базовые параметры");
    } catch (err) {
      showToast("Ошибка сброса настроек", String(err), true);
    } finally {
      state.busy = false;
      syncControlDisabledStates();
    }
  }

  /* Event Bindings */
  els.mainSwitch.addEventListener("click", handleTogglePower);
  els.openStrategyDrawer.addEventListener("click", openDrawer);
  els.closeStrategyDrawer.addEventListener("click", () => closeDrawer());
  els.drawerBackdrop.addEventListener("click", () => closeDrawer());
  els.btnDrawerRunBenchmark.addEventListener("click", () => startAltBenchmark(false));
  els.btnDrawerShowReport.addEventListener("click", async () => {
    closeDrawer(true);
    if (state.lastReport) {
      renderBenchmarkReport(state.lastReport);
      return;
    }
    try {
      const rep = await callBackend("get_last_benchmark_report");
      if (rep) renderBenchmarkReport(rep);
    } catch (_) {}
  });
  els.btnSettingsBenchmark.addEventListener("click", () => startAltBenchmark(false));
  els.btnSkipIntro.addEventListener("click", handleSkipIntro);
  els.introOverlay.addEventListener("click", (e) => {
    if (e.target === els.btnSkipIntro || els.btnSkipIntro.contains(e.target)) return;
    if (state.introPending && !state.introActive) {
      tryStartPendingIntro();
    }
  });
  els.btnCancelBenchmark.addEventListener("click", handleCancelBenchmark);
  els.btnCloseBenchmark.addEventListener("click", closeBenchmarkOverlay);
  els.btnDoneBenchmark.addEventListener("click", closeBenchmarkOverlay);
  els.btnRetestBenchmark.addEventListener("click", () => startAltBenchmark(false));
  if (els.btnApplyRecommended) {
    els.btnApplyRecommended.addEventListener("click", async () => {
      const strategyId = els.btnApplyRecommended.dataset.strategyId;
      if (strategyId) {
        await handleSelectStrategy(strategyId);
      }
    });
  }

  els.themeBtns.forEach((btn) => {
    btn.addEventListener("click", () => handleSelectTheme(btn.dataset.themeChoice));
  });
  els.accentSwatches.forEach((btn) => {
    btn.addEventListener("click", () => handleSelectAccent(btn.dataset.accent));
  });
  if (els.accentColorInput) {
    els.accentColorInput.addEventListener("input", () => {
      const mode =
        state.snapshot && state.snapshot.settings
          ? state.snapshot.settings.theme || "dark"
          : "dark";
      applyAppearance(mode, els.accentColorInput.value);
    });
    els.accentColorInput.addEventListener("change", () => {
      handleSelectAccent(els.accentColorInput.value);
    });
  }

  if (els.btnUpdateInstall) {
    els.btnUpdateInstall.addEventListener("click", handleInstallUpdate);
  }
  els.btnUpdateLater.addEventListener("click", () => closeUpdateModal(true));
  els.btnUpdateOpen.addEventListener("click", handleOpenReleasePage);
  els.updateModalBackdrop.addEventListener("click", (e) => {
    if (e.target === els.updateModalBackdrop) closeUpdateModal(true);
  });

  els.quickAutostart.addEventListener("click", handleAutostartClick);
  els.settingAutostart.addEventListener("click", handleAutostartClick);
  els.btnCancelAutostart.addEventListener("click", () => closeAutostartModal());
  els.btnConfirmAutostart.addEventListener("click", handleConfirmAutostart);
  els.autostartModalBackdrop.addEventListener("click", (e) => {
    if (e.target === els.autostartModalBackdrop) closeAutostartModal();
  });

  if (els.quickAutoPauseVpn) {
    els.quickAutoPauseVpn.addEventListener("click", () => handleToggleSetting("auto_pause_on_vpn"));
  }
  if (els.noxWindow) {
    els.noxWindow.addEventListener("pointermove", (e) => {
      const rect = els.noxWindow.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;
      const x = ((e.clientX - rect.left) / rect.width) * 100;
      const y = ((e.clientY - rect.top) / rect.height) * 100;
      els.noxWindow.style.setProperty("--ptr-x", `${x}%`);
      els.noxWindow.style.setProperty("--ptr-y", `${y}%`);
    });
  }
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
      .map((l) => `${l.time} [${l.tag_text}] ${maskSensitiveLogText(l.message)}`)
      .join("\n");
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(
        () =>
          showToast(
            "Журнал скопирован",
            `Строк: ${state.logs.length} (личные пути и IP скрыты)`
          ),
        () => showToast("Буфер обмена недоступен", "Не удалось скопировать журнал", true)
      );
    } else {
      showToast("Буфер обмена недоступен", "Не удалось скопировать журнал", true);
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

  window.addEventListener("focus", () => {
    if (state.introPending && !state.introActive) {
      tryStartPendingIntro();
    }
  });

  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible" && state.introPending && !state.introActive) {
      tryStartPendingIntro();
    }
  });

  document.addEventListener("keydown", (e) => {
    if (e.key !== "Escape") return;
    if (state.introActive) {
      if (state.introMode === "replay") {
        handleSkipIntro();
      }
      return;
    }
    if (state.introPending) {
      return;
    }
    if (isAutostartModalOpen()) {
      closeAutostartModal();
      return;
    }
    if (isUpdateModalOpen()) {
      closeUpdateModal(true);
      return;
    }
    if (isAboutPopoverOpen()) {
      toggleAboutPopover(false);
      return;
    }
    if (isDrawerOpen()) {
      closeDrawer();
      return;
    }
    if (state.benchmarkOverlayOpen && !state.benchmarkRunning && !state.benchmarkStarting) {
      closeBenchmarkOverlay();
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
        let evicted = null;
        if (state.logs.length > MAX_LOG_ENTRIES) {
          evicted = state.logs.shift();
        }
        if (state.view !== "logs") {
          state.unreadLogs = true;
          els.logUnreadDot.classList.add("is-visible");
        }
        appendLogEntry(event.payload, evicted);
      });
      await listen("nox://navigate", (event) => {
        if (event.payload && event.payload in els.views) {
          if (state.introActive || state.introPending) {
            state.pendingNavigation = event.payload;
            return;
          }
          closeDrawer();
          if (state.benchmarkOverlayOpen && !state.benchmarkRunning && !state.benchmarkStarting) {
            closeBenchmarkOverlay();
          }
          switchView(event.payload);
        }
      });
      await listen("nox://window-shown", () => {
        if (state.introPending && !state.introActive) {
          tryStartPendingIntro();
        }
      });
      await listen("nox://window-focused", () => {
        if (state.introPending && !state.introActive) {
          tryStartPendingIntro();
        }
      });
      await listen("nox://benchmark-progress", (event) => {
        if (!event.payload || !event.payload.running) return;
        if (
          !state.benchmarkRunning &&
          !state.benchmarkStarting &&
          state.benchmarkOverlayOpen &&
          !els.benchmarkResultsPane.hidden
        ) {
          return;
        }
        renderBenchmarkProgress(event.payload);
      });
      await listen("nox://benchmark-finished", (event) => {
        if (event.payload) {
          renderBenchmarkReport(event.payload);
        }
      });
      await listen("nox://update-available", (event) => {
        if (event.payload) {
          state.pendingUpdate = event.payload;
          maybeShowUpdateModal();
        }
      });
    }

    try {
      const [strategies, snap, logs, lastReport, availableUpdate] = await Promise.all([
        callBackend("get_strategies"),
        callBackend("get_state"),
        callBackend("get_logs"),
        callBackend("get_last_benchmark_report").catch(() => null),
        callBackend("get_available_update").catch(() => null)
      ]);
      state.strategies = strategies || [];
      state.logs = logs || [];
      state.lastReport = lastReport || null;
      if (availableUpdate) {
        state.pendingUpdate = availableUpdate;
      }
      renderSnapshot(snap);
      renderLogs(true);

      if (snap && snap.should_show_intro) {
        armPendingIntro(snap);
      } else {
        maybeShowUpdateModal();
      }
    } catch (err) {
      showToast("Ошибка инициализации", String(err), true);
    }
  }

  init();
})();
