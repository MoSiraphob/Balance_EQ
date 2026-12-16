<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import {
    type EqBand,
    type FilterType,
    MAX_BANDS,
    filterUsesGain,
    computeChannelHeadroom,
    evaluateBandMagnitudeDb,
  } from "$lib/biquad";

  interface HotkeyConfig {
    enabled: boolean;
    nudge_left: string;
    nudge_right: string;
    reset_center: string;
  }

  interface AppState {
    balance_db: number;
    bypass: boolean;
    device_line: string;
    setup_dismissed: boolean;
    link_channels: boolean;
    auto_headroom: boolean;
    bands_l: EqBand[];
    bands_r: EqBand[];
    hotkeys: HotkeyConfig;
    start_minimized: boolean;
    close_to_tray: boolean;
  }

  interface HotkeyTriggeredPayload {
    action: string;
    state: AppState;
    apo_text: string;
  }

  interface ApoStatus {
    apo_installed: boolean;
    apo_config_path: string;
    include_configured: boolean;
    config_dir_writable: boolean;
    generated_file_path: string;
    apo_live_file_path: string;
    include_line_to_copy: string;
  }

  const FILTER_TYPES: { value: FilterType; label: string; short: string }[] = [
    { value: "Peak", label: "Bell (Peak)", short: "PK" },
    { value: "LowShelf", label: "Low Shelf", short: "LSC" },
    { value: "HighShelf", label: "High Shelf", short: "HSC" },
    { value: "HighPass", label: "Low Cut (HP)", short: "HP" },
    { value: "LowPass", label: "High Cut (LP)", short: "LP" },
    { value: "Notch", label: "Notch", short: "NO" },
  ];

  const BAND_COLORS = [
    "#38bdf8", "#a855f7", "#34d399", "#fbbf24",
    "#f472b6", "#60a5fa", "#fb923c", "#2dd4bf"
  ];

  let balance_db = $state(0.0);
  let bypass = $state(false);
  let device_line = $state("");
  let setup_dismissed = $state(false);
  let link_channels = $state(true);
  let auto_headroom = $state(false);
  let bands_l = $state<EqBand[]>([]);
  let bands_r = $state<EqBand[]>([]);
  let editingChannel = $state<"L" | "R">("L");

  // Milestone 4 state
  let hotkeys = $state<HotkeyConfig>({
    enabled: true,
    nudge_left: "Ctrl+Alt+Left",
    nudge_right: "Ctrl+Alt+Right",
    reset_center: "Ctrl+Alt+Down",
  });
  let start_minimized = $state(false);
  let close_to_tray = $state(true);
  let autostartEnabled = $state(false);
  let compactMode = $state(false);
  let showSystemPanel = $state(true);
  let toastMessage = $state<string | null>(null);
  let toastTimer: ReturnType<typeof setTimeout> | null = null;

  let selectedBandId = $state<number | null>(null);
  let draggingBandId = $state<number | null>(null);
  let hoveredBandId = $state<number | null>(null);
  let hoverFreq = $state<number | null>(null);
  let hoverDb = $state<number | null>(null);
  let contextMenu = $state<{ x: number; y: number; bandId: number } | null>(null);

  let canvasEl = $state<HTMLCanvasElement | null>(null);
  let canvasWidth = $state(780);
  let canvasHeight = $state(340);

  let apoStatus = $state<ApoStatus | null>(null);
  let showSetupModal = $state(false);
  let copySuccess = $state(false);
  let generatedPreview = $state("");
  let errorMessage = $state("");
  let debounceTimer: ReturnType<typeof setTimeout> | null = null;
  let nextBandId = 1;

  let attL = $derived(balance_db > 0 ? -balance_db : 0.0);
  let attR = $derived(balance_db < 0 ? balance_db : 0.0);
  let headroomL = $derived(auto_headroom ? computeChannelHeadroom(bands_l) : 0.0);
  let headroomR = $derived(
    auto_headroom ? computeChannelHeadroom(link_channels ? bands_l : bands_r) : 0.0
  );
  let totalPreampL = $derived(attL + headroomL);
  let totalPreampR = $derived(attR + headroomR);

  let activeBands = $derived(link_channels || editingChannel === "L" ? bands_l : bands_r);
  let selectedBand = $derived(activeBands.find((b) => b.id === selectedBandId) ?? null);

  let balanceLabel = $derived(
    balance_db === 0
      ? "CENTER (0.00 dB)"
      : balance_db > 0
        ? `R +${balance_db.toFixed(2)} dB (L ${attL.toFixed(2)} dB)`
        : `L +${Math.abs(balance_db).toFixed(2)} dB (R ${attR.toFixed(2)} dB)`
  );

  const MIN_FREQ = 20;
  const MAX_FREQ = 20000;
  const LOG_MIN = Math.log10(MIN_FREQ);
  const LOG_MAX = Math.log10(MAX_FREQ);
  const MAX_DB = 18;
  const PAD_LEFT = 42;
  const PAD_RIGHT = 18;
  const PAD_TOP = 18;
  const PAD_BOTTOM = 28;

  function showToast(msg: string) {
    toastMessage = msg;
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      toastMessage = null;
    }, 2200);
  }

  function freqToX(freq: number, width: number): number {
    const plotW = width - PAD_LEFT - PAD_RIGHT;
    const clamped = Math.max(MIN_FREQ, Math.min(MAX_FREQ, freq));
    const norm = (Math.log10(clamped) - LOG_MIN) / (LOG_MAX - LOG_MIN);
    return PAD_LEFT + norm * plotW;
  }

  function xToFreq(x: number, width: number): number {
    const plotW = width - PAD_LEFT - PAD_RIGHT;
    const norm = Math.max(0, Math.min(1, (x - PAD_LEFT) / plotW));
    return Math.pow(10, LOG_MIN + norm * (LOG_MAX - LOG_MIN));
  }

  function dbToY(db: number, height: number): number {
    const plotH = height - PAD_TOP - PAD_BOTTOM;
    const clamped = Math.max(-MAX_DB, Math.min(MAX_DB, db));
    const norm = (MAX_DB - clamped) / (2 * MAX_DB);
    return PAD_TOP + norm * plotH;
  }

  function yToDb(y: number, height: number): number {
    const plotH = height - PAD_TOP - PAD_BOTTOM;
    const norm = Math.max(0, Math.min(1, (y - PAD_TOP) / plotH));
    return MAX_DB - norm * (2 * MAX_DB);
  }

  function getSnapshot(): AppState {
    return {
      balance_db,
      bypass,
      device_line,
      setup_dismissed,
      link_channels,
      auto_headroom,
      bands_l,
      bands_r,
      hotkeys,
      start_minimized,
      close_to_tray,
    };
  }

  function applyLoadedState(loaded: AppState) {
    balance_db = loaded.balance_db;
    bypass = loaded.bypass;
    device_line = loaded.device_line;
    setup_dismissed = loaded.setup_dismissed;
    link_channels = loaded.link_channels ?? true;
    auto_headroom = loaded.auto_headroom ?? false;
    bands_l = loaded.bands_l ?? [];
    bands_r = loaded.bands_r ?? [];
    hotkeys = loaded.hotkeys ?? {
      enabled: true,
      nudge_left: "Ctrl+Alt+Left",
      nudge_right: "Ctrl+Alt+Right",
      reset_center: "Ctrl+Alt+Down",
    };
    start_minimized = loaded.start_minimized ?? false;
    close_to_tray = loaded.close_to_tray ?? true;
    syncNextBandId();
  }

  function syncNextBandId() {
    let maxId = 0;
    for (const b of [...bands_l, ...bands_r]) {
      if (b.id > maxId) maxId = b.id;
    }
    nextBandId = maxId + 1;
  }

  onMount(() => {
    let unlistenFn: (() => void) | null = null;

    (async () => {
      try {
        const loaded = await invoke<AppState>("load_initial_state");
        applyLoadedState(loaded);

        autostartEnabled = await invoke<boolean>("get_autostart_enabled").catch(() => false);
        apoStatus = await invoke<ApoStatus>("check_apo_status");
        generatedPreview = await invoke<string>("update_state", {
          state: getSnapshot(),
        });

        if (!apoStatus.include_configured || !apoStatus.config_dir_writable) {
          showSetupModal = true;
        }

        unlistenFn = await listen<HotkeyTriggeredPayload>("state-updated", (event) => {
          applyLoadedState(event.payload.state);
          generatedPreview = event.payload.apo_text;
          showToast(`⚡ ${event.payload.action} → ${balanceLabel}`);
        });
      } catch (err) {
        errorMessage = String(err);
      }
    })();

    const handleResize = () => {
      if (canvasEl && canvasEl.parentElement) {
        canvasWidth = canvasEl.parentElement.clientWidth;
        drawEqGraph();
      }
    };
    handleResize();
    window.addEventListener("resize", handleResize);
    return () => {
      window.removeEventListener("resize", handleResize);
      if (unlistenFn) unlistenFn();
    };
  });

  $effect(() => {
    void bands_l;
    void bands_r;
    void link_channels;
    void editingChannel;
    void selectedBandId;
    void hoveredBandId;
    void hoverFreq;
    void hoverDb;
    void bypass;
    void compactMode;
    drawEqGraph();
  });

  function drawEqGraph() {
    if (!canvasEl) return;
    const ctx = canvasEl.getContext("2d");
    if (!ctx) return;

    const dpr = window.devicePixelRatio || 1;
    const w = canvasWidth;
    const h = canvasHeight;

    if (canvasEl.width !== w * dpr || canvasEl.height !== h * dpr) {
      canvasEl.width = w * dpr;
      canvasEl.height = h * dpr;
    }
    ctx.save();
    ctx.scale(dpr, dpr);

    const bgGrad = ctx.createLinearGradient(0, 0, 0, h);
    bgGrad.addColorStop(0, "#0b0e14");
    bgGrad.addColorStop(1, "#111621");
    ctx.fillStyle = bgGrad;
    ctx.fillRect(0, 0, w, h);

    const gridFreqs = [
      20, 30, 40, 50, 60, 80, 100, 200, 300, 400, 500, 600, 800, 1000,
      2000, 3000, 4000, 5000, 6000, 8000, 10000, 20000,
    ];
    const labeledFreqs = new Set([20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000]);

    ctx.lineWidth = 1;
    ctx.font = "11px 'Segoe UI', sans-serif";
    ctx.textAlign = "center";

    for (const f of gridFreqs) {
      const x = Math.round(freqToX(f, w)) + 0.5;
      const isMajor = labeledFreqs.has(f);
      ctx.strokeStyle = isMajor ? "#1e2636" : "#151b26";
      ctx.beginPath();
      ctx.moveTo(x, PAD_TOP);
      ctx.lineTo(x, h - PAD_BOTTOM);
      ctx.stroke();

      if (isMajor) {
        ctx.fillStyle = "#64748b";
        const label = f >= 1000 ? `${f / 1000}k` : `${f}`;
        ctx.fillText(label, x, h - 8);
      }
    }

    const dbSteps = [-18, -12, -6, 0, 6, 12, 18];
    ctx.textAlign = "right";
    for (const db of dbSteps) {
      const y = Math.round(dbToY(db, h)) + 0.5;
      ctx.strokeStyle = db === 0 ? "#334155" : "#1b2230";
      ctx.lineWidth = db === 0 ? 1.5 : 1;
      ctx.beginPath();
      ctx.moveTo(PAD_LEFT, y);
      ctx.lineTo(w - PAD_RIGHT, y);
      ctx.stroke();

      ctx.fillStyle = db === 0 ? "#94a3b8" : "#64748b";
      const label = db > 0 ? `+${db}` : `${db}`;
      ctx.fillText(label, PAD_LEFT - 6, y + 4);
    }

    const plotLeft = PAD_LEFT;
    const plotRight = w - PAD_RIGHT;
    const numPixels = Math.max(100, Math.floor(plotRight - plotLeft));
    const zeroY = dbToY(0, h);

    const currentBands = activeBands;
    currentBands.forEach((band, idx) => {
      if (!band.enabled) return;
      const color = BAND_COLORS[idx % BAND_COLORS.length];
      const isSelected = band.id === selectedBandId || band.id === hoveredBandId;

      ctx.beginPath();
      for (let i = 0; i <= numPixels; i++) {
        const px = plotLeft + i;
        const freq = xToFreq(px, w);
        const magDb = evaluateBandMagnitudeDb(band, freq);
        const py = dbToY(magDb, h);
        if (i === 0) ctx.moveTo(px, py);
        else ctx.lineTo(px, py);
      }

      ctx.strokeStyle = color;
      ctx.globalAlpha = isSelected ? 0.75 : 0.35;
      ctx.lineWidth = isSelected ? 1.8 : 1.2;
      ctx.stroke();

      ctx.lineTo(plotRight, zeroY);
      ctx.lineTo(plotLeft, zeroY);
      ctx.closePath();
      ctx.fillStyle = color;
      ctx.globalAlpha = isSelected ? 0.16 : 0.06;
      ctx.fill();
      ctx.globalAlpha = 1.0;
    });

    const drawMasterCurve = (
      bandList: EqBand[],
      strokeColor: string,
      fillColor: string,
      dashed = false
    ) => {
      ctx.beginPath();
      if (dashed) ctx.setLineDash([5, 4]);
      else ctx.setLineDash([]);

      for (let i = 0; i <= numPixels; i++) {
        const px = plotLeft + i;
        const freq = xToFreq(px, w);
        let sumDb = 0;
        for (const b of bandList) {
          if (b.enabled) sumDb += evaluateBandMagnitudeDb(b, freq);
        }
        const py = dbToY(sumDb, h);
        if (i === 0) ctx.moveTo(px, py);
        else ctx.lineTo(px, py);
      }

      ctx.strokeStyle = strokeColor;
      ctx.lineWidth = 2.6;
      ctx.shadowColor = strokeColor;
      ctx.shadowBlur = dashed ? 0 : 8;
      ctx.stroke();
      ctx.shadowBlur = 0;
      ctx.setLineDash([]);

      if (!dashed) {
        ctx.lineTo(plotRight, zeroY);
        ctx.lineTo(plotLeft, zeroY);
        ctx.closePath();
        ctx.fillStyle = fillColor;
        ctx.fill();
      }
    };

    if (!link_channels) {
      if (editingChannel === "L") {
        drawMasterCurve(bands_r, "#f59e0b", "rgba(245, 158, 11, 0.06)", true);
        drawMasterCurve(bands_l, "#38bdf8", "rgba(56, 189, 248, 0.09)", false);
      } else {
        drawMasterCurve(bands_l, "#38bdf8", "rgba(56, 189, 248, 0.06)", true);
        drawMasterCurve(bands_r, "#f59e0b", "rgba(245, 158, 11, 0.09)", false);
      }
    } else {
      drawMasterCurve(bands_l, "#f8fafc", "rgba(56, 189, 248, 0.08)", false);
    }

    currentBands.forEach((band, idx) => {
      const color = BAND_COLORS[idx % BAND_COLORS.length];
      const nx = freqToX(band.freq_hz, w);
      const nodeDb = filterUsesGain(band.filter_type) ? band.gain_db : 0.0;
      const ny = dbToY(nodeDb, h);
      const isSelected = band.id === selectedBandId;
      const isHovered = band.id === hoveredBandId;

      if (isSelected || isHovered) {
        ctx.beginPath();
        ctx.arc(nx, ny, isSelected ? 14 : 11, 0, Math.PI * 2);
        ctx.fillStyle = color;
        ctx.globalAlpha = 0.22;
        ctx.fill();
        ctx.globalAlpha = 1.0;
      }

      ctx.beginPath();
      ctx.arc(nx, ny, 7.5, 0, Math.PI * 2);
      ctx.fillStyle = band.enabled ? color : "#334155";
      ctx.fill();
      ctx.lineWidth = isSelected ? 2.2 : 1.5;
      ctx.strokeStyle = isSelected ? "#ffffff" : "#0b0e14";
      ctx.stroke();

      ctx.fillStyle = band.enabled ? "#090d14" : "#94a3b8";
      ctx.font = "bold 9.5px 'Segoe UI', sans-serif";
      ctx.textAlign = "center";
      ctx.fillText(String(idx + 1), nx, ny + 3.2);
    });

    if (hoverFreq !== null && hoverDb !== null) {
      const fText =
        hoverFreq >= 1000
          ? `${(hoverFreq / 1000).toFixed(2)} kHz`
          : `${Math.round(hoverFreq)} Hz`;
      const gText = `${hoverDb >= 0 ? "+" : ""}${hoverDb.toFixed(1)} dB`;
      ctx.font = "11px Consolas, monospace";
      ctx.textAlign = "right";
      ctx.fillStyle = "#94a3b8";
      ctx.fillText(`${fText}  |  ${gText}`, w - PAD_RIGHT - 6, PAD_TOP + 14);
    }

    ctx.restore();
  }

  function getCanvasCoords(e: MouseEvent): { x: number; y: number } {
    if (!canvasEl) return { x: 0, y: 0 };
    const rect = canvasEl.getBoundingClientRect();
    return {
      x: e.clientX - rect.left,
      y: e.clientY - rect.top,
    };
  }

  function findBandNearPoint(x: number, y: number): EqBand | null {
    const HIT_RADIUS = 13;
    for (let i = activeBands.length - 1; i >= 0; i--) {
      const b = activeBands[i];
      const bx = freqToX(b.freq_hz, canvasWidth);
      const by = dbToY(filterUsesGain(b.filter_type) ? b.gain_db : 0, canvasHeight);
      const dist = Math.hypot(x - bx, y - by);
      if (dist <= HIT_RADIUS) return b;
    }
    return null;
  }

  function onCanvasMouseDown(e: MouseEvent) {
    contextMenu = null;
    if (e.button !== 0) return;
    const { x, y } = getCanvasCoords(e);
    const hit = findBandNearPoint(x, y);

    if (hit) {
      selectedBandId = hit.id;
      draggingBandId = hit.id;
      return;
    }

    if (activeBands.length >= MAX_BANDS) return;
    const clickFreq = Math.round(xToFreq(x, canvasWidth));
    const clickGain = Math.round(yToDb(y, canvasHeight) * 4) / 4;

    let autoType: FilterType = "Peak";
    if (clickFreq < 60) autoType = "LowShelf";
    else if (clickFreq > 12000) autoType = "HighShelf";

    const newBand: EqBand = {
      id: nextBandId++,
      enabled: true,
      filter_type: autoType,
      freq_hz: Math.max(20, Math.min(20000, clickFreq)),
      gain_db: Math.max(-18, Math.min(18, clickGain)),
      q: autoType === "Peak" ? 1.41 : 0.71,
    };

    if (link_channels || editingChannel === "L") {
      bands_l = [...bands_l, newBand];
    } else {
      bands_r = [...bands_r, newBand];
    }

    selectedBandId = newBand.id;
    draggingBandId = newBand.id;
    scheduleSave(false);
  }

  function onCanvasMouseMove(e: MouseEvent) {
    const { x, y } = getCanvasCoords(e);
    hoverFreq = xToFreq(x, canvasWidth);
    hoverDb = yToDb(y, canvasHeight);

    if (draggingBandId !== null) {
      const target = activeBands.find((b) => b.id === draggingBandId);
      if (target) {
        const newFreq = xToFreq(x, canvasWidth);
        target.freq_hz =
          newFreq >= 1000 ? Math.round(newFreq) : Math.round(newFreq * 10) / 10;

        if (filterUsesGain(target.filter_type)) {
          const rawDb = yToDb(y, canvasHeight);
          target.gain_db = Math.max(-18, Math.min(18, Math.round(rawDb * 4) / 4));
        }
        if (link_channels || editingChannel === "L") bands_l = [...bands_l];
        else bands_r = [...bands_r];
        scheduleSave(false);
      }
      return;
    }

    const hit = findBandNearPoint(x, y);
    hoveredBandId = hit ? hit.id : null;
  }

  function onCanvasMouseUp() {
    if (draggingBandId !== null) {
      draggingBandId = null;
      scheduleSave(true);
    }
  }

  function onCanvasMouseLeave() {
    hoverFreq = null;
    hoverDb = null;
    hoveredBandId = null;
    if (draggingBandId !== null) {
      draggingBandId = null;
      scheduleSave(true);
    }
  }

  function onCanvasDblClick(e: MouseEvent) {
    const { x, y } = getCanvasCoords(e);
    const hit = findBandNearPoint(x, y);
    if (hit) {
      removeBand(hit.id);
    }
  }

  function onCanvasContextMenu(e: MouseEvent) {
    e.preventDefault();
    const { x, y } = getCanvasCoords(e);
    const hit = findBandNearPoint(x, y);
    if (hit) {
      selectedBandId = hit.id;
      contextMenu = {
        x: Math.min(x, canvasWidth - 170),
        y: Math.min(y, canvasHeight - 210),
        bandId: hit.id,
      };
    } else {
      contextMenu = null;
    }
  }

  function onCanvasWheel(e: WheelEvent) {
    const { x, y } = getCanvasCoords(e);
    const hit = findBandNearPoint(x, y) ?? selectedBand;
    if (!hit) return;

    e.preventDefault();
    const factor = e.deltaY < 0 ? 1.12 : 0.89;
    hit.q = Math.max(0.1, Math.min(10.0, Math.round(hit.q * factor * 100) / 100));

    if (link_channels || editingChannel === "L") bands_l = [...bands_l];
    else bands_r = [...bands_r];
    scheduleSave(false);
  }

  function setBandTypeFromMenu(bandId: number, ft: FilterType) {
    const b = activeBands.find((item) => item.id === bandId);
    if (b) {
      b.filter_type = ft;
      if (link_channels || editingChannel === "L") bands_l = [...bands_l];
      else bands_r = [...bands_r];
      scheduleSave(true);
    }
    contextMenu = null;
  }

  function scheduleSave(immediate = false) {
    if (debounceTimer) clearTimeout(debounceTimer);
    if (immediate) {
      commitState();
    } else {
      debounceTimer = setTimeout(commitState, 35);
    }
  }

  async function commitState() {
    try {
      errorMessage = "";
      generatedPreview = await invoke<string>("update_state", {
        state: getSnapshot(),
      });
    } catch (err) {
      errorMessage = String(err);
    }
  }

  function onSliderInput() {
    if (Math.abs(balance_db) < 0.15) {
      balance_db = 0.0;
    } else {
      balance_db = Math.round(balance_db * 4) / 4;
    }
    scheduleSave(false);
  }

  function nudgeBalance(delta: number) {
    const next = Math.max(-12.0, Math.min(12.0, balance_db + delta));
    balance_db = Math.round(next * 4) / 4;
    scheduleSave(true);
  }

  function resetBalance() {
    balance_db = 0.0;
    scheduleSave(true);
  }

  function toggleBypass() {
    bypass = !bypass;
    scheduleSave(true);
  }

  function toggleLinkChannels() {
    if (link_channels && bands_r.length === 0) {
      bands_r = bands_l.map((b) => ({ ...b, id: nextBandId++ }));
    }
    link_channels = !link_channels;
    selectedBandId = null;
    scheduleSave(true);
  }

  function addBandButton() {
    const list = link_channels || editingChannel === "L" ? bands_l : bands_r;
    if (list.length >= MAX_BANDS) return;
    const defaultFreqs = [105, 300, 1000, 3000, 6000, 8200, 12000];
    const freq = defaultFreqs[list.length % defaultFreqs.length];
    const newBand: EqBand = {
      id: nextBandId++,
      enabled: true,
      filter_type: list.length === 0 ? "LowShelf" : "Peak",
      freq_hz: freq,
      gain_db: 0.0,
      q: list.length === 0 ? 0.71 : 1.41,
    };

    if (link_channels || editingChannel === "L") {
      bands_l = [...bands_l, newBand];
    } else {
      bands_r = [...bands_r, newBand];
    }
    selectedBandId = newBand.id;
    scheduleSave(true);
  }

  function removeBand(id: number) {
    if (link_channels || editingChannel === "L") {
      bands_l = bands_l.filter((b) => b.id !== id);
    } else {
      bands_r = bands_r.filter((b) => b.id !== id);
    }
    if (selectedBandId === id) selectedBandId = null;
    contextMenu = null;
    scheduleSave(true);
  }

  function clearAllBands() {
    if (link_channels || editingChannel === "L") bands_l = [];
    else bands_r = [];
    selectedBandId = null;
    scheduleSave(true);
  }

  function onBandFieldInput(band: EqBand) {
    band.freq_hz = Math.max(20, Math.min(20000, Number(band.freq_hz) || 1000));
    band.gain_db = Math.max(-18, Math.min(18, Number(band.gain_db) || 0));
    band.q = Math.max(0.1, Math.min(10, Number(band.q) || 1.0));
    if (link_channels || editingChannel === "L") bands_l = [...bands_l];
    else bands_r = [...bands_r];
    scheduleSave(false);
  }

  async function toggleWindowsAutostart() {
    try {
      errorMessage = "";
      autostartEnabled = await invoke<boolean>("set_autostart_enabled", {
        enabled: !autostartEnabled,
      });
      showToast(
        autostartEnabled
          ? "Windows Autostart Enabled"
          : "Windows Autostart Disabled"
      );
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function resetDefaultHotkeys() {
    hotkeys = {
      enabled: true,
      nudge_left: "Ctrl+Alt+Left",
      nudge_right: "Ctrl+Alt+Right",
      reset_center: "Ctrl+Alt+Down",
    };
    await commitState();
    showToast("Global Hotkeys reset to defaults");
  }

  async function minimizeToTrayNow() {
    await invoke("hide_to_tray");
  }

  async function quitApplication() {
    await invoke("quit_app");
  }

  async function copyIncludeLine() {
    if (!apoStatus) return;
    await navigator.clipboard.writeText(apoStatus.include_line_to_copy);
    copySuccess = true;
    setTimeout(() => (copySuccess = false), 2000);
  }

  async function autoConfigureApo() {
    try {
      errorMessage = "";
      apoStatus = await invoke<ApoStatus>("auto_configure_apo");
      await commitState();
    } catch (err) {
      errorMessage = String(err);
    }
  }

  async function recheckApoStatus() {
    apoStatus = await invoke<ApoStatus>("check_apo_status");
  }

  function dismissSetup() {
    setup_dismissed = true;
    showSetupModal = false;
    scheduleSave(true);
  }
</script>

<svelte:window
  onkeydown={(event) => {
    if (event.key === "Escape") contextMenu = null;
  }}
/>

<main class="app-shell">
  <header class="topbar">
    <div class="brand">
      <span class="logo-dot"></span>
      <h1>BalanceEQ</h1>
    </div>
    <div class="top-actions">
      <button
        class="btn-secondary {compactMode ? 'linked-active' : ''}"
        onclick={() => (compactMode = !compactMode)}
        title="Switch between Compact Flyout View and Full Parametric EQ View"
      >
        {compactMode ? "📐 Expand Full EQ" : "🗗 Compact Flyout"}
      </button>
      <button class="btn-secondary" onclick={minimizeToTrayNow} title="Hide window to Windows system tray">
        ⬇ To Tray
      </button>
      <button class="btn-secondary" onclick={() => (showSetupModal = true)}>
        {#if apoStatus?.include_configured && apoStatus?.config_dir_writable}
          <span class="status-ok">●</span> APO Ready
        {:else}
          <span class="status-warn">▲</span> APO Setup
        {/if}
      </button>
      <button class="btn-bypass {bypass ? 'active' : ''}" onclick={toggleBypass}>
        {bypass ? "BYPASSED" : "ACTIVE"}
      </button>
      <button class="btn-secondary danger-btn" onclick={quitApplication} title="Quit BalanceEQ completely">
        Quit
      </button>
    </div>
  </header>

  {#if toastMessage}
    <div class="hotkey-toast">{toastMessage}</div>
  {/if}

  {#if errorMessage}
    <div class="error-banner">{errorMessage}</div>
  {/if}

  <section class="card balance-card {bypass ? 'dimmed' : ''}">
    <div class="card-header compact-header">
      <div>
        <h2>Headphone L/R Balance</h2>
        <p class="subtitle">
          Pure attenuation • Global Hotkeys:
          <code>{hotkeys.nudge_left}</code> / <code>{hotkeys.nudge_right}</code> / <code>{hotkeys.reset_center}</code>
        </p>
      </div>
      <div class="readout-pill">{balanceLabel}</div>
    </div>

    <div class="slider-container">
      <span class="ch-label">L</span>
      <div class="slider-track-wrap">
        <div class="center-tick"></div>
        <input
          type="range"
          min="-12"
          max="12"
          step="0.25"
          bind:value={balance_db}
          oninput={onSliderInput}
        />
      </div>
      <span class="ch-label">R</span>
    </div>

    <div class="controls-row">
      <div class="nudge-group">
        <button class="btn-control" onclick={() => nudgeBalance(-0.25)}>◀ L (-0.25 dB)</button>
        <button class="btn-control" disabled={balance_db === 0} onclick={resetBalance}>
          Reset Center
        </button>
        <button class="btn-control" onclick={() => nudgeBalance(0.25)}>R (+0.25 dB) ▶</button>
      </div>
      <div class="channel-meters">
        <div class="meter-chip">
          <span>Net Preamp L:</span>
          <strong>{totalPreampL.toFixed(2)} dB</strong>
        </div>
        <div class="meter-chip">
          <span>Net Preamp R:</span>
          <strong>{totalPreampR.toFixed(2)} dB</strong>
        </div>
      </div>
    </div>
  </section>

  {#if !compactMode}
    <section class="card eq-card {bypass ? 'dimmed' : ''}">
      <div class="card-header compact-header">
        <div>
          <h2>Interactive Parametric EQ ({activeBands.length}/{MAX_BANDS} Bands)</h2>
          <p class="subtitle">
            <strong>Click empty space</strong> to add node • <strong>Drag</strong> Freq/Gain • <strong>Wheel</strong> Q • <strong>Right-click</strong> filter shape • <strong>Double-click</strong> delete
          </p>
        </div>

        <div class="eq-header-controls">
          <button
            class="btn-secondary {auto_headroom ? 'linked-active' : ''}"
            onclick={() => { auto_headroom = !auto_headroom; scheduleSave(true); }}
            title="When ON, lowers Preamp by the highest positive EQ boost to prevent digital clipping"
          >
            {auto_headroom ? "🛡️ Auto-Headroom: ON" : "⚡ Auto-Headroom: OFF"}
          </button>

          <button
            class="btn-secondary {link_channels ? 'linked-active' : ''}"
            onclick={toggleLinkChannels}
          >
            {link_channels ? "🔗 Linked L+R" : "🔓 Unlinked L/R"}
          </button>

          {#if !link_channels}
            <div class="ch-tabs">
              <button
                class="ch-tab ch-l {editingChannel === 'L' ? 'active' : ''}"
                onclick={() => { editingChannel = "L"; selectedBandId = null; }}
              >
                ● Left ({bands_l.length})
              </button>
              <button
                class="ch-tab ch-r {editingChannel === 'R' ? 'active' : ''}"
                onclick={() => { editingChannel = "R"; selectedBandId = null; }}
              >
                ● Right ({bands_r.length})
              </button>
            </div>
          {/if}

          <button class="btn-secondary" disabled={activeBands.length === 0} onclick={clearAllBands}>
            Flat / Clear
          </button>
          <button class="btn-primary" disabled={activeBands.length >= MAX_BANDS} onclick={addBandButton}>
            + Add Band
          </button>
        </div>
      </div>

      <div class="canvas-wrapper">
        <canvas
          bind:this={canvasEl}
          style="width: 100%; height: {canvasHeight}px;"
          onmousedown={onCanvasMouseDown}
          onmousemove={onCanvasMouseMove}
          onmouseup={onCanvasMouseUp}
          onmouseleave={onCanvasMouseLeave}
          ondblclick={onCanvasDblClick}
          oncontextmenu={onCanvasContextMenu}
          onwheel={onCanvasWheel}
        ></canvas>

        {#if contextMenu}
          {@const menuBandId = contextMenu.bandId}
          <div
            class="node-context-menu"
            style="left: {contextMenu.x}px; top: {contextMenu.y}px;"
            role="menu"
            tabindex="-1"
            aria-label="Filter shape options"
            onclick={(e) => e.stopPropagation()}
            onkeydown={(e) => e.stopPropagation()}
          >
            <div class="menu-title">Filter Shape</div>
            {#each FILTER_TYPES as ft}
              <button
                class="menu-item"
                type="button"
                role="menuitem"
                onclick={() => setBandTypeFromMenu(menuBandId, ft.value)}
              >
                <span>{ft.label}</span>
                <code>{ft.short}</code>
              </button>
            {/each}
            <hr />
            <button
              class="menu-item danger"
              type="button"
              role="menuitem"
              onclick={() => removeBand(menuBandId)}
            >
              <span>Delete Band</span>
              <code>Del</code>
            </button>
          </div>
        {/if}
      </div>

      {#if selectedBand}
        {@const current = selectedBand}
        <div class="proq-inspector">
          <div class="inspector-title">
            <input
              type="checkbox"
              bind:checked={selectedBand.enabled}
              onchange={() => {
                if (link_channels || editingChannel === "L") bands_l = [...bands_l];
                else bands_r = [...bands_r];
                scheduleSave(true);
              }}
            />
            <strong>Band #{activeBands.findIndex((b) => b.id === selectedBand?.id) + 1}</strong>
          </div>

          <label class="inspector-field">
            <span>Shape</span>
            <select
              bind:value={selectedBand.filter_type}
              onchange={() => {
                if (link_channels || editingChannel === "L") bands_l = [...bands_l];
                else bands_r = [...bands_r];
                scheduleSave(true);
              }}
            >
              {#each FILTER_TYPES as ft}
                <option value={ft.value}>{ft.label}</option>
              {/each}
            </select>
          </label>

          <label class="inspector-field">
            <span>Frequency (Hz)</span>
            <input
              type="number"
              min="20"
              max="20000"
              step="1"
              bind:value={selectedBand.freq_hz}
              oninput={() => onBandFieldInput(current)}
            />
          </label>

          {#if filterUsesGain(selectedBand.filter_type)}
            <label class="inspector-field">
              <span>Gain (dB)</span>
              <input
                type="number"
                min="-18"
                max="18"
                step="0.25"
                bind:value={selectedBand.gain_db}
                oninput={() => onBandFieldInput(current)}
              />
            </label>
          {/if}

          <label class="inspector-field">
            <span>Q (Bandwidth)</span>
            <input
              type="number"
              min="0.1"
              max="10"
              step="0.05"
              bind:value={selectedBand.q}
              oninput={() => onBandFieldInput(current)}
            />
          </label>

          <button class="btn-delete" onclick={() => removeBand(current.id)} title="Delete Band">
            🗑 Delete
          </button>
        </div>
      {/if}

      {#if activeBands.length > 0}
        <div class="table-wrap">
          <table class="band-table">
            <thead>
              <tr>
                <th>#</th>
                <th>On</th>
                <th>Shape</th>
                <th>Freq (Hz)</th>
                <th>Gain (dB)</th>
                <th>Q</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              {#each activeBands as band, idx (band.id)}
                <tr
                  class="{!band.enabled ? 'row-disabled' : ''} {band.id === selectedBandId ? 'row-selected' : ''}"
                  onclick={() => (selectedBandId = band.id)}
                >
                  <td class="col-idx">
                    <span class="color-dot" style="background: {BAND_COLORS[idx % BAND_COLORS.length]}"></span>
                    {idx + 1}
                  </td>
                  <td>
                    <input
                      type="checkbox"
                      bind:checked={band.enabled}
                      onchange={() => {
                        if (link_channels || editingChannel === "L") bands_l = [...bands_l];
                        else bands_r = [...bands_r];
                        scheduleSave(true);
                      }}
                    />
                  </td>
                  <td>
                    <select
                      bind:value={band.filter_type}
                      onchange={() => {
                        if (link_channels || editingChannel === "L") bands_l = [...bands_l];
                        else bands_r = [...bands_r];
                        scheduleSave(true);
                      }}
                    >
                      {#each FILTER_TYPES as ft}
                        <option value={ft.value}>{ft.short} • {ft.label}</option>
                      {/each}
                    </select>
                  </td>
                  <td>
                    <input
                      type="number"
                      min="20"
                      max="20000"
                      step="1"
                      bind:value={band.freq_hz}
                      oninput={() => onBandFieldInput(band)}
                    />
                  </td>
                  <td>
                    {#if filterUsesGain(band.filter_type)}
                      <input
                        type="number"
                        min="-18"
                        max="18"
                        step="0.25"
                        bind:value={band.gain_db}
                        oninput={() => onBandFieldInput(band)}
                      />
                    {:else}
                      <span class="na-cell">—</span>
                    {/if}
                  </td>
                  <td>
                    <input
                      type="number"
                      min="0.1"
                      max="10"
                      step="0.05"
                      bind:value={band.q}
                      oninput={() => onBandFieldInput(band)}
                    />
                  </td>
                  <td>
                    <button class="btn-delete" onclick={() => removeBand(band.id)}>✕</button>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </section>

    <section class="card">
      <div class="compact-header" style="margin-bottom: 8px;">
        <div>
          <h2>System Integration, Global Hotkeys & Autostart</h2>
          <p class="subtitle">
            Nudge L/R balance from anywhere in Windows (even when hidden to the system tray)
          </p>
        </div>
        <button class="btn-secondary" onclick={() => (showSystemPanel = !showSystemPanel)}>
          {showSystemPanel ? "Hide Settings" : "Show Settings"}
        </button>
      </div>

      {#if showSystemPanel}
        <div class="sys-grid">
          <div class="sys-toggles">
            <label class="toggle-row">
              <input
                type="checkbox"
                bind:checked={hotkeys.enabled}
                onchange={() => scheduleSave(true)}
              />
              <span>Enable Global Hotkeys (system-wide)</span>
            </label>

            <label class="toggle-row">
              <input
                type="checkbox"
                checked={autostartEnabled}
                onchange={toggleWindowsAutostart}
              />
              <span>Start BalanceEQ automatically with Windows</span>
            </label>

            <label class="toggle-row">
              <input
                type="checkbox"
                bind:checked={start_minimized}
                onchange={() => scheduleSave(true)}
              />
              <span>Start minimized to System Tray on launch</span>
            </label>

            <label class="toggle-row">
              <input
                type="checkbox"
                bind:checked={close_to_tray}
                onchange={() => scheduleSave(true)}
              />
              <span>Closing window (X) hides to System Tray instead of quitting</span>
            </label>
          </div>

          <div class="hotkey-inputs">
            <div class="hk-row">
              <span>Nudge Left (-0.25 dB):</span>
              <input
                type="text"
                bind:value={hotkeys.nudge_left}
                onchange={() => scheduleSave(true)}
              />
            </div>
            <div class="hk-row">
              <span>Nudge Right (+0.25 dB):</span>
              <input
                type="text"
                bind:value={hotkeys.nudge_right}
                onchange={() => scheduleSave(true)}
              />
            </div>
            <div class="hk-row">
              <span>Reset Center (0 dB):</span>
              <input
                type="text"
                bind:value={hotkeys.reset_center}
                onchange={() => scheduleSave(true)}
              />
            </div>
            <div class="hk-actions">
              <button class="btn-secondary" onclick={resetDefaultHotkeys}>
                Reset Default Hotkeys
              </button>
            </div>
          </div>
        </div>
      {/if}
    </section>

    <section class="card">
      <div class="device-row">
        <label for="device-input">Optional <code>Device:</code> filter (leave blank for all APO devices):</label>
        <input
          id="device-input"
          type="text"
          placeholder="e.g. Outputs (Focusrite Usb Audio)"
          bind:value={device_line}
          onchange={() => scheduleSave(true)}
        />
      </div>
      <div class="preview-box">
        <div class="preview-header">
          Live Output: <code>{apoStatus?.generated_file_path ?? "%APPDATA%\\BalanceEQ\\generated.txt"}</code>
        </div>
        <pre>{generatedPreview}</pre>
      </div>
    </section>
  {/if}

  {#if showSetupModal && apoStatus}
    <div class="modal-backdrop">
      <div class="modal">
        <h2>Equalizer APO One-Time Setup</h2>
        <div class="status-list">
          <div class="status-item">
            <span>1. Equalizer APO Installed:</span>
            {#if apoStatus.apo_installed}
              <strong class="ok">Detected</strong>
            {:else}
              <strong class="warn">Not found at C:\Program Files\EqualizerAPO</strong>
            {/if}
          </div>
          <div class="status-item">
            <span>2. Hot-Reload Permission (config folder):</span>
            {#if apoStatus.config_dir_writable}
              <strong class="ok">Writable (Instant Hot-Reload Active)</strong>
            {:else}
              <strong class="warn">Needs 1-time Admin icacls command</strong>
            {/if}
          </div>
          <div class="status-item">
            <span>3. Include Line in config.txt:</span>
            {#if apoStatus.include_configured}
              <strong class="ok">Configured! (Include: balance_eq.txt)</strong>
            {:else}
              <strong class="warn">Click "Auto-Fix config.txt" below</strong>
            {/if}
          </div>
        </div>
        <div class="copy-box">
          <code>{apoStatus.include_line_to_copy}</code>
          <button class="btn-secondary" onclick={copyIncludeLine}>
            {copySuccess ? "Copied!" : "Copy"}
          </button>
        </div>
        <div class="modal-footer">
          <button class="btn-secondary" onclick={recheckApoStatus}>Re-check Status</button>
          <button class="btn-primary" onclick={autoConfigureApo}>Auto-Fix config.txt</button>
          <button class="btn-primary" onclick={dismissSetup}>Done / Continue</button>
        </div>
      </div>
    </div>
  {/if}
</main>

<style>
  :global(body) { margin: 0; background: #0b0d13; color: #e4e7ef; font-family: "Segoe UI", sans-serif; user-select: none; }
  .app-shell { max-width: 900px; margin: 0 auto; padding: 16px 20px; display: flex; flex-direction: column; gap: 14px; }
  .topbar { display: flex; justify-content: space-between; align-items: center; padding-bottom: 8px; border-bottom: 1px solid #1e2330; flex-wrap: wrap; gap: 8px; }
  .brand { display: flex; align-items: center; gap: 10px; }
  .logo-dot { width: 10px; height: 10px; border-radius: 50%; background: #38bdf8; box-shadow: 0 0 10px #38bdf8; }
  h1 { font-size: 1.15rem; font-weight: 700; margin: 0; }
  .top-actions, .eq-header-controls, .ch-tabs { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .card { background: #141822; border: 1px solid #222938; border-radius: 12px; padding: 16px 18px; box-shadow: 0 8px 24px rgba(0,0,0,0.4); }
  .card.dimmed { opacity: 0.45; }
  .compact-header { display: flex; justify-content: space-between; align-items: flex-start; gap: 12px; margin-bottom: 12px; flex-wrap: wrap; }
  h2 { margin: 0; font-size: 1rem; }
  .subtitle { margin: 3px 0 0; font-size: 0.78rem; color: #8b95a7; }
  .subtitle code { color: #38bdf8; background: #0b0e14; padding: 1px 5px; border-radius: 4px; border: 1px solid #222938; }
  .readout-pill { background: #0b0e14; border: 1px solid #2b3548; padding: 5px 11px; border-radius: 8px; font-family: Consolas, monospace; font-size: 0.85rem; color: #38bdf8; font-weight: 600; }
  .slider-container { display: flex; align-items: center; gap: 14px; margin: 12px 0; }
  .ch-label { font-weight: 700; color: #94a3b8; width: 20px; text-align: center; }
  .slider-track-wrap { position: relative; flex: 1; display: flex; align-items: center; }
  .center-tick { position: absolute; left: 50%; top: -6px; bottom: -6px; width: 2px; background: #475569; transform: translateX(-50%); pointer-events: none; }
  input[type="range"] { width: 100%; accent-color: #38bdf8; cursor: pointer; }
  .controls-row { display: flex; justify-content: space-between; align-items: center; flex-wrap: wrap; gap: 10px; }
  .nudge-group, .channel-meters { display: flex; gap: 8px; flex-wrap: wrap; }
  .meter-chip { background: #0b0e14; border: 1px solid #222938; padding: 5px 10px; border-radius: 6px; font-size: 0.78rem; color: #94a3b8; }
  .meter-chip strong { color: #f8fafc; font-family: Consolas, monospace; margin-left: 4px; }
  button { cursor: pointer; font-family: inherit; border-radius: 8px; font-size: 0.8rem; font-weight: 600; }
  .btn-control { background: #1e2534; color: #e2e8f0; border: 1px solid #2e384d; padding: 6px 10px; }
  .btn-control:disabled { opacity: 0.4; cursor: default; }
  .btn-primary { background: #0284c7; color: white; border: 1px solid #38bdf8; padding: 6px 12px; }
  .btn-primary:disabled { opacity: 0.4; cursor: default; }
  .btn-secondary { background: #1a202c; color: #cbd5e1; border: 1px solid #2d3748; padding: 6px 11px; }
  .btn-secondary.linked-active { border-color: #38bdf8; color: #38bdf8; }
  .danger-btn:hover { background: #7f1d1d; color: #fecaca; border-color: #dc2626; }
  .ch-tab { background: #0b0e14; color: #94a3b8; border: 1px solid #283145; padding: 5px 10px; }
  .ch-tab.ch-l.active { background: #122436; color: #38bdf8; border-color: #38bdf8; }
  .ch-tab.ch-r.active { background: #2b1f11; color: #f59e0b; border-color: #f59e0b; }
  .btn-bypass { background: #064e3b; color: #6ee7b7; border: 1px solid #059669; padding: 6px 14px; }
  .btn-bypass.active { background: #7f1d1d; color: #fca5a5; border-color: #dc2626; }
  .status-ok, .ok { color: #34d399; }
  .status-warn, .warn { color: #fbbf24; }
  .hotkey-toast { background: #0c2538; border: 1px solid #38bdf8; color: #e0f2fe; padding: 8px 14px; border-radius: 8px; font-size: 0.83rem; font-family: Consolas, monospace; box-shadow: 0 4px 14px rgba(56, 189, 248, 0.25); }
  .sys-grid { display: grid; grid-template-columns: 1.15fr 1fr; gap: 16px; padding-top: 8px; border-top: 1px solid #1e2534; }
  .sys-toggles { display: flex; flex-direction: column; gap: 10px; font-size: 0.83rem; color: #cbd5e1; }
  .toggle-row { display: flex; align-items: center; gap: 8px; cursor: pointer; }
  .hotkey-inputs { display: flex; flex-direction: column; gap: 8px; font-size: 0.8rem; color: #94a3b8; }
  .hk-row { display: flex; justify-content: space-between; align-items: center; gap: 10px; }
  .hk-row input { background: #0b0e14; border: 1px solid #283145; color: #38bdf8; padding: 5px 8px; border-radius: 6px; font-family: Consolas, monospace; font-size: 0.8rem; width: 155px; }
  .hk-actions { display: flex; justify-content: flex-end; margin-top: 4px; }
  .canvas-wrapper { position: relative; border-radius: 10px; overflow: hidden; border: 1px solid #263042; background: #0b0e14; box-shadow: inset 0 0 24px rgba(0,0,0,0.65); }
  canvas { display: block; cursor: crosshair; }
  .node-context-menu { position: absolute; background: #161c28; border: 1px solid #334155; border-radius: 8px; padding: 6px; width: 165px; box-shadow: 0 10px 25px rgba(0,0,0,0.65); z-index: 30; display: flex; flex-direction: column; gap: 2px; }
  .menu-title { font-size: 0.7rem; color: #64748b; text-transform: uppercase; letter-spacing: 0.5px; padding: 4px 8px; font-weight: 700; }
  .menu-item { display: flex; justify-content: space-between; align-items: center; background: transparent; border: none; color: #e2e8f0; padding: 6px 8px; border-radius: 5px; font-size: 0.8rem; text-align: left; }
  .menu-item:hover { background: #253045; color: #38bdf8; }
  .menu-item.danger:hover { background: #3b181e; color: #f87171; }
  .menu-item code { font-size: 0.72rem; color: #64748b; }
  .node-context-menu hr { border: none; border-top: 1px solid #263042; margin: 4px 0; }
  .proq-inspector { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; margin-top: 12px; padding: 10px 14px; background: #0d1119; border: 1px solid #2b364b; border-radius: 10px; }
  .inspector-title { display: flex; align-items: center; gap: 8px; font-size: 0.88rem; color: #38bdf8; }
  .inspector-field { display: flex; align-items: center; gap: 6px; font-size: 0.78rem; color: #94a3b8; }
  .inspector-field select, .inspector-field input { background: #151b26; border: 1px solid #2e3a52; color: #f8fafc; padding: 5px 8px; border-radius: 6px; font-family: Consolas, monospace; font-size: 0.82rem; width: 92px; }
  .inspector-field select { width: 135px; font-family: inherit; }
  .table-wrap { overflow-x: auto; margin-top: 12px; max-height: 190px; overflow-y: auto; }
  .band-table { width: 100%; border-collapse: collapse; font-size: 0.8rem; }
  .band-table th { text-align: left; padding: 6px 8px; color: #94a3b8; border-bottom: 1px solid #222938; font-weight: 600; position: sticky; top: 0; background: #141822; }
  .band-table td { padding: 5px 8px; border-bottom: 1px solid #1a202c; }
  .row-disabled { opacity: 0.45; }
  .row-selected { background: rgba(56, 189, 248, 0.08); }
  .col-idx { color: #94a3b8; font-family: Consolas, monospace; width: 44px; display: flex; align-items: center; gap: 6px; }
  .color-dot { width: 8px; height: 8px; border-radius: 50%; display: inline-block; }
  .band-table select, .band-table input[type="number"] { background: #0b0e14; border: 1px solid #283145; color: #e2e8f0; padding: 4px 7px; border-radius: 5px; font-family: Consolas, monospace; font-size: 0.8rem; width: 100%; box-sizing: border-box; }
  .na-cell { color: #475569; padding-left: 12px; }
  .btn-delete { background: transparent; border: 1px solid transparent; color: #64748b; padding: 4px 8px; }
  .btn-delete:hover { color: #f87171; border-color: #7f1d1d; background: #1f1215; }
  .device-row { display: flex; flex-direction: column; gap: 6px; margin-bottom: 10px; font-size: 0.8rem; color: #94a3b8; }
  .device-row input { background: #0b0e14; border: 1px solid #283145; color: #e2e8f0; padding: 6px 10px; border-radius: 6px; font-family: Consolas, monospace; }
  .preview-box { background: #0b0d12; border: 1px solid #1e2433; border-radius: 8px; padding: 8px 12px; }
  .preview-header { font-size: 0.74rem; color: #64748b; margin-bottom: 4px; }
  pre { margin: 0; font-family: Consolas, monospace; font-size: 0.78rem; color: #a5f3fc; white-space: pre-wrap; max-height: 140px; overflow-y: auto; }
  .modal-backdrop { position: fixed; inset: 0; background: rgba(0,0,0,0.75); display: flex; align-items: center; justify-content: center; padding: 20px; z-index: 50; }
  .modal { background: #151922; border: 1px solid #2e384d; border-radius: 12px; max-width: 580px; width: 100%; padding: 24px; }
  .status-list { background: #0e1015; border: 1px solid #222938; border-radius: 8px; padding: 12px; margin: 14px 0; display: flex; flex-direction: column; gap: 8px; font-size: 0.86rem; }
  .status-item { display: flex; justify-content: space-between; }
  .copy-box { display: flex; align-items: center; justify-content: space-between; gap: 10px; background: #0b0d12; border: 1px solid #283145; padding: 10px 12px; border-radius: 8px; margin-bottom: 12px; }
  .copy-box code { color: #38bdf8; font-size: 0.8rem; }
  .modal-footer { display: flex; justify-content: flex-end; gap: 10px; margin-top: 16px; }
  .error-banner { background: #7f1d1d; color: #fecaca; padding: 10px 14px; border-radius: 8px; font-size: 0.85rem; }
</style>