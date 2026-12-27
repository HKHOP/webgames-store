const { invoke, listen } = window.WGS;

const icons = {
  install: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v12"/><path d="M7 11l5 5 5-5"/><path d="M4 19h16"/></svg>`,
  play: `<svg viewBox="0 0 24 24" fill="currentColor"><path d="M8 5.5v13a1 1 0 0 0 1.52.85l10.2-6.5a1 1 0 0 0 0-1.7L9.52 4.65A1 1 0 0 0 8 5.5z"/></svg>`,
  stop: `<svg viewBox="0 0 24 24" fill="currentColor"><rect x="6" y="6" width="12" height="12" rx="2"/></svg>`,
  trash: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7h16"/><path d="M10 11v6"/><path d="M14 11v6"/><path d="M6 7l1 13h10l1-13"/><path d="M9 7V4h6v3"/></svg>`,
  wrench: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M14.7 6.3a4 4 0 0 0-5.4 5.4L4 17v3h3l5.3-5.3a4 4 0 0 0 5.4-5.4l-2.6 2.6-2.4-2.4 2.6-2.6z"/></svg>`,
  refresh: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/></svg>`,
  clean: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M4 20l4-4"/><path d="M9 11l4 4"/><path d="M13.5 6.5l4 4"/><path d="M6 14l4-4 6 6-2 2-8 2z"/><path d="M14 6l2-2a2.8 2.8 0 0 1 4 4l-2 2"/></svg>`,
  external: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M14 4h6v6"/><path d="M20 4l-9 9"/><path d="M19 14v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h4"/></svg>`,
  check: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.5l4.3 4.3L19 7"/></svg>`,
  cross: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M6 6l12 12"/><path d="M18 6L6 18"/></svg>`,
};

const DOWNLOAD_HISTORY_KEY = 'webgames-store.download-history.v1';
const DOWNLOAD_GRAPH_POINTS = 60;

const state = {
  catalog: [],
  installed: [],
  catalogMeta: { sources: [], offline: false, fetchedAt: 0 },
  catalogSources: [],
  catalogLoading: false,
  catalogError: null,
  view: 'store',
  prevView: 'store',
  detailReturnScroll: 0,
  selectedId: null,
  metadataRequested: new Set(),
  search: '',
  installing: {},
  installProgress: {},
  assetProgress: {},
  skippingAssets: {},
  storeLoadedCount: 0,
  storeSearchKey: null,
  storeCatalogSignature: '',
  downloads: {},
  downloadHistory: [],
  uninstalling: null,
  launching: {},
  stopping: null,
  running: new Set(),
  runtimeStatus: null,
  platform: 'desktop',
  appSettings: { dedicatedGraphics: true, hybridGraphics: false, playWithoutAssetDownload: false },
  runtimeBusy: false,
  runtimeProgress: null,
  appVersion: '',
  updateInfo: null,
  updateChecking: false,
  updateBusy: false,
  updateError: null,
  updateProgress: null,
  updateHandoff: false,
  forcedDismissedVersion: '',
  forcedPromptOpen: false,
};

const $ = (sel) => document.querySelector(sel);

function esc(value) {
  return String(value ?? '')
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;');
}

function attr(value) {
  return esc(value);
}

function prettyError(error) {
  if (typeof error === 'string') return error;
  if (error && typeof error.message === 'string') return error.message;
  try {
    return JSON.stringify(error);
  } catch (_) {
    return String(error);
  }
}

function formatBytes(bytes) {
  const n = Number(bytes) || 0;
  if (n < 1024) return `${n} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let value = n;
  let unit = -1;
  do {
    value /= 1024;
    unit += 1;
  } while (value >= 1024 && unit < units.length - 1);
  return `${value >= 100 ? value.toFixed(0) : value >= 10 ? value.toFixed(1) : value.toFixed(2)} ${units[unit]}`;
}

function formatSpeed(bytesPerSecond) {
  const value = Number(bytesPerSecond) || 0;
  if (value <= 0) return '0 B/s';
  return `${formatBytes(value)}/s`;
}

function formatDuration(seconds) {
  const total = Math.max(0, Math.round(Number(seconds) || 0));
  if (total < 60) return `${total}s`;
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  if (hours > 0) return `${hours}h ${String(minutes).padStart(2, '0')}m`;
  return `${minutes}m ${String(secs).padStart(2, '0')}s`;
}

function formatDate(unixSeconds) {
  if (!unixSeconds) return '';
  try {
    return new Date(unixSeconds * 1000).toLocaleDateString(undefined, {
      year: 'numeric',
      month: 'short',
      day: 'numeric',
    });
  } catch (_) {
    return '';
  }
}

function timeAgo(unixSeconds) {
  if (!unixSeconds) return 'unknown';
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - unixSeconds);
  if (diff < 45) return 'just now';
  if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  return `${Math.floor(diff / 86400)}d ago`;
}

function hostnameOf(url) {
  try {
    return new URL(url).hostname.replace(/^www\./, '');
  } catch (_) {
    return url;
  }
}

// iOS/iPadOS opens games in a native full-screen WKWebView. Android runs
// each installed game as its own app task (plus a home-screen shortcut) in
// the system Chromium WebView, with catalog extensions injected. Only
// desktop uses the downloadable Chromium runtime.
function isMobilePlatform() {
  return state.platform === 'ios' || state.platform === 'android';
}

// Extensions and the runtime status/update check work everywhere except
// iOS, whose WebKit has no extension support at all.
function supportsExtensions() {
  return state.platform !== 'ios';
}

function mobileOpenModeLabel() {
  if (state.platform === 'ios') return 'WKWebView full-screen view';
  if (state.platform === 'android') return 'Own Android app (bundled Chromium)';
  return null;
}

function findGame(id) {
  return state.catalog.find((g) => g.id === id) || null;
}

function findInstalled(id) {
  return state.installed.find((g) => g.id === id) || null;
}

function installedIds() {
  return new Set(state.installed.map((g) => g.id));
}

function matchesSearch(game) {
  const q = state.search.trim().toLowerCase();
  if (!q) return true;
  return [game.name, game.description, game.id]
    .filter(Boolean)
    .some((text) => String(text).toLowerCase().includes(q));
}

function progressPercent(p) {
  if (!p || p.stage !== 'downloading' || !p.total) return null;
  return Math.min(100, Math.round((p.downloaded / p.total) * 100));
}

function progressLabel(p, game) {
  if (!p) return 'Working…';
  if (p.kind === 'assets') {
    return `Downloading ${game ? game.name : 'game'} assets…`;
  }
  const version = p.version ? ` ${p.version}` : '';
  switch (p.stage) {
    case 'starting':
      return 'Preparing installation…';
    case 'downloading':
      return `Downloading Chromium${version}`;
    case 'extracting':
      return `Extracting Chromium${version}`;
    case 'linking':
      return p.kind === 'runtime'
        ? p.message || 'Applying runtime update…'
        : p.message || `Installing ${game ? game.name : 'game'} files…`;
    case 'warning':
      return p.message || 'Warning';
    case 'error':
      return p.message || 'Something went wrong';
    default:
      return p.message || 'Working…';
  }
}

function gameIconUrl(game) {
  if (!game) return '';
  return hasText(game.app_icon) ? game.app_icon : hasText(game.icon) ? game.icon : '';
}

function loadDownloadHistory() {
  try {
    const raw = localStorage.getItem(DOWNLOAD_HISTORY_KEY);
    const parsed = raw ? JSON.parse(raw) : [];
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((entry) => entry && typeof entry.title === 'string')
      .slice(0, 30)
      .map((entry, index) =>
        entry.id ? entry : { ...entry, id: `legacy:${index}:${entry.completedAt || 0}` }
      );
  } catch (_) {
    return [];
  }
}

function dismissDownloadHistory(id) {
  if (!id) return;
  const next = state.downloadHistory.filter((entry) => entry.id !== id);
  if (next.length === state.downloadHistory.length) return;
  const main = $('#main-scroll');
  const scrollTop = main ? main.scrollTop : 0;
  state.downloadHistory = next;
  saveDownloadHistory();
  renderDownloads();
  if (main) main.scrollTop = scrollTop;
}

function clearDownloadHistory() {
  if (!state.downloadHistory.length) return;
  const main = $('#main-scroll');
  const scrollTop = main ? main.scrollTop : 0;
  state.downloadHistory = [];
  saveDownloadHistory();
  renderDownloads();
  if (main) main.scrollTop = scrollTop;
}

function saveDownloadHistory() {
  state.downloadHistory = state.downloadHistory.slice(0, 30);
  try {
    localStorage.setItem(DOWNLOAD_HISTORY_KEY, JSON.stringify(state.downloadHistory));
  } catch (_) {}
}

function downloadKindLabel(kind) {
  if (kind === 'runtime') return 'Chromium runtime';
  if (kind === 'update') return 'Store update';
  if (kind === 'extension') return 'Extension';
  if (kind === 'assets') return 'Asset download';
  return 'Game install';
}

function newDownloadTask(init) {
  return {
    id: init.id,
    kind: init.kind || 'install',
    gameId: init.gameId || null,
    version: init.version || null,
    title: init.title || 'Download',
    subtitle: init.subtitle || '',
    icon: init.icon || '',
    stage: init.stage || 'starting',
    message: init.message || '',
    downloaded: Number(init.downloaded) || 0,
    total: init.total || null,
    speed: 0,
    startedAt: init.startedAt || Date.now(),
    updatedAt: Date.now(),
    lastProgressAt: 0,
    lastDownloaded: 0,
    byteSamples: [],
    graphSamples: new Array(DOWNLOAD_GRAPH_POINTS).fill(0),
  };
}

function updateDownloadBadge() {
  const count = Object.keys(state.downloads).length;
  const badge = $('#downloads-count');
  if (badge) {
    badge.textContent = String(count);
    badge.classList.toggle('active-download', count > 0);
  }
  const button = document.querySelector('.nav-item[data-view="downloads"]');
  if (button) button.classList.toggle('has-downloads', count > 0);
}

function beginDownloadTask(init) {
  const task = newDownloadTask(init);
  state.downloads[task.id] = task;
  updateDownloadBadge();
  if (state.view === 'downloads') renderDownloads();
  return task;
}

function taskIdForProgress(p) {
  if (p.kind === 'install' && p.game_id) return `install:${p.game_id}`;
  if (p.kind === 'runtime') return `runtime:${p.version || 'latest'}`;
  if (p.kind === 'update') return `update:${p.version || 'store'}`;
  // version is the extension slug/id; include the game so per-game
  // extensions with the same id on different games (or several extensions
  // on one game) track as separate downloads.
  if (p.kind === 'assets' && p.game_id) return `assets:${p.game_id}`;
  if (p.kind === 'extension') return `extension:${p.game_id || ''}:${p.version || 'extension'}`;
  return `${p.kind || 'task'}:${p.game_id || p.version || 'current'}`;
}

function ensureDownloadTask(p, taskId) {
  if (state.downloads[taskId]) return state.downloads[taskId];
  if (p.kind === 'install' && p.game_id) {
    const game = findGame(p.game_id) || findInstalled(p.game_id);
    const installed = Boolean(findInstalled(p.game_id));
    return beginDownloadTask({
      id: taskId,
      kind: 'install',
      gameId: p.game_id,
      version: p.version || null,
      title: game?.name || p.game_id,
      subtitle: installed ? 'Repairing game' : 'Installing game',
      icon: gameIconUrl(game),
      stage: p.stage || 'starting',
      message: p.message || '',
      downloaded: p.downloaded || 0,
      total: p.total || null,
    });
  }
  if (p.kind === 'runtime') {
    const version = p.version || '';
    return beginDownloadTask({
      id: taskId,
      kind: 'runtime',
      version: version || null,
      title: version ? `Chromium runtime ${version}` : 'Chromium runtime',
      subtitle: 'Runtime update',
      stage: p.stage || 'starting',
      message: p.message || '',
      downloaded: p.downloaded || 0,
      total: p.total || null,
    });
  }
  if (p.kind === 'update') {
    const version = p.version || '';
    return beginDownloadTask({
      id: taskId,
      kind: 'update',
      version: version || null,
      title: version ? `WebGames Store ${version}` : 'WebGames Store',
      subtitle: 'Store update',
      stage: p.stage || 'starting',
      message: p.message || '',
      downloaded: p.downloaded || 0,
      total: p.total || null,
    });
  }
  if (p.kind === 'assets' && p.game_id) {
    const game = findGame(p.game_id) || findInstalled(p.game_id);
    return beginDownloadTask({
      id: taskId,
      kind: 'assets',
      gameId: p.game_id,
      title: game?.name || p.game_id,
      subtitle: 'Background asset download',
      icon: gameIconUrl(game),
      stage: p.stage || 'starting',
      message: p.message || '',
      downloaded: p.downloaded || 0,
      total: p.total || null,
    });
  }
  if (p.kind === 'extension') {
    const titles = {
      'ublock-origin-lite': 'uBlock Origin Lite',
      'ignore-x-frame-options': 'Ignore X-Frame-Options',
    };
    // Per-game extensions have no fixed title map; the backend's first
    // message ("Downloading <name>") carries the display name.
    const derivedTitle = (p.message || '')
      .replace(/^Downloading /, '')
      .replace(/^Extracting /, '')
      .replace(/…$/, '')
      .replace(/ ready$/, '')
      .trim();
    return beginDownloadTask({
      id: taskId,
      kind: 'extension',
      gameId: p.game_id || null,
      version: p.version || null,
      title: titles[p.version] || derivedTitle || 'Extension',
      subtitle: 'Extension download',
      stage: p.stage || 'starting',
      message: p.message || '',
      downloaded: p.downloaded || 0,
      total: p.total || null,
    });
  }
  return beginDownloadTask({
    id: taskId,
    kind: p.kind || 'install',
    title: p.kind === 'runtime' ? 'Chromium runtime' : 'Download',
    stage: p.stage || 'starting',
    message: p.message || '',
  });
}

function updateTaskSpeed(task, now) {
  const samples = task.byteSamples;
  while (samples.length > 1 && now - samples[0].t > 4000) samples.shift();
  if (samples.length < 2) {
    task.speed = 0;
    return;
  }
  const first = samples[0];
  const last = samples[samples.length - 1];
  const dt = (last.t - first.t) / 1000;
  if (dt < 0.15) {
    task.speed = 0;
    return;
  }
  const instantaneous = Math.max(0, (last.bytes - first.bytes) / dt);
  task.speed = task.speed > 0 ? task.speed * 0.45 + instantaneous * 0.55 : instantaneous;
}

function setDownloadingProgress(task, p, now) {
  const downloaded = Math.max(0, Number(p.downloaded) || 0);
  if (task.kind === 'assets') {
    // Assets progress is either a 0-100 percentage from the game's own
    // loading screen (total = 100) or indeterminate. It is not a byte
    // download measured by the store, so don't derive a byte speed from it.
    task.stage = 'downloading';
    task.downloaded = downloaded;
    task.total = p.total || null;
    task.message = p.message || task.message;
    task.version = p.version || task.version;
    task.updatedAt = now;
    task.lastProgressAt = now;
    task.lastDownloaded = downloaded;
    task.speed = 0;
    task.byteSamples = [];
    return;
  }
  const total = p.total || task.total || null;
  if (
    task.stage !== 'downloading' ||
    downloaded < task.lastDownloaded ||
    task.byteSamples.length === 0
  ) {
    task.byteSamples = [];
    task.speed = 0;
  }
  task.stage = 'downloading';
  task.downloaded = downloaded;
  task.total = total;
  task.message = p.message || task.message;
  task.version = p.version || task.version;
  task.updatedAt = now;
  task.lastProgressAt = now;
  task.lastDownloaded = downloaded;
  task.byteSamples.push({ t: now, bytes: downloaded });
  updateTaskSpeed(task, now);
}

function downloadPercent(task) {
  if (!task) return null;
  if (task.stage === 'downloading') {
    if (!task.total) return null;
    return Math.min(100, Math.round((task.downloaded / task.total) * 100));
  }
  if (['extracting', 'linking', 'installing'].includes(task.stage)) {
    return task.total ? 100 : null;
  }
  return null;
}

function downloadBytesText(task) {
  if (task.kind === 'assets') {
    const pct = downloadPercent(task);
    return pct == null ? 'In progress' : `${pct}%`;
  }
  if (task.total) return `${formatBytes(task.downloaded)} / ${formatBytes(task.total)}`;
  if (task.downloaded) return formatBytes(task.downloaded);
  return '—';
}

function downloadStatusText(task) {
  switch (task.stage) {
    case 'starting':
      return task.message || 'Preparing download…';
    case 'downloading':
      return task.message || 'Downloading…';
    case 'extracting':
      return task.message || 'Extracting files…';
    case 'linking':
      return task.message || (task.kind === 'install' ? 'Installing game files…' : 'Applying update…');
    case 'installing':
      return task.message || 'Installing update…';
    default:
      return task.message || 'Working…';
  }
}

function downloadEtaSeconds(task) {
  if (task.stage !== 'downloading' || !task.total || !task.speed || task.speed <= 0) return null;
  const remaining = task.total - task.downloaded;
  if (remaining <= 0) return 0;
  return remaining / task.speed;
}

function completeDownloadTask(taskId, finalMessage) {
  const task = state.downloads[taskId];
  if (!task) return;
  const now = Date.now();
  state.downloadHistory.unshift({
    id: `${task.id}:${now}`,
    kind: task.kind,
    title: task.title,
    subtitle: task.subtitle || downloadKindLabel(task.kind),
    version: task.version,
    status: 'completed',
    size: task.kind === 'assets' ? 0 : task.total || task.downloaded || 0,
    completedAt: now,
    message: finalMessage || task.message || 'Completed',
    icon: task.icon || '',
  });
  saveDownloadHistory();
  delete state.downloads[taskId];
  updateDownloadBadge();
  if (state.view === 'downloads') renderDownloads();
}

function failDownloadTask(taskId, message) {
  const task = state.downloads[taskId];
  if (!task) return;
  const now = Date.now();
  state.downloadHistory.unshift({
    id: `${task.id}:${now}:error`,
    kind: task.kind,
    title: task.title,
    subtitle: task.subtitle || downloadKindLabel(task.kind),
    version: task.version,
    status: 'error',
    size: task.kind === 'assets' ? 0 : task.total || task.downloaded || 0,
    completedAt: now,
    message: message || 'Download failed',
    icon: task.icon || '',
  });
  saveDownloadHistory();
  delete state.downloads[taskId];
  updateDownloadBadge();
  if (state.view === 'downloads') renderDownloads();
}

function trackDownloadProgress(p) {
  if (!p || !p.kind) return;
  const now = Date.now();
  const taskId = taskIdForProgress(p);
  if (p.stage === 'error') {
    if (!state.downloads[taskId]) ensureDownloadTask(p, taskId);
    const task = state.downloads[taskId];
    if (task) {
      task.message = p.message || task.message;
      task.stage = 'error';
    }
    failDownloadTask(taskId, p.message || 'Download failed');
    return;
  }
  const task = ensureDownloadTask(p, taskId);
  task.updatedAt = now;
  if (p.version) task.version = p.version;
  if ((p.kind === 'install' || p.kind === 'assets') && task.gameId) {
    const game = findGame(task.gameId) || findInstalled(task.gameId);
    if (game) {
      if (task.title === task.gameId) task.title = game.name;
      if (!hasText(task.icon)) task.icon = gameIconUrl(game);
    }
  }
  if (p.stage === 'starting') {
    task.stage = 'starting';
    task.message = p.message || '';
  } else if (p.stage === 'downloading') {
    setDownloadingProgress(task, p, now);
  } else if (p.stage === 'extracting') {
    task.stage = 'extracting';
    task.speed = 0;
    task.message = p.message || '';
  } else if (p.stage === 'linking') {
    task.stage = 'linking';
    task.speed = 0;
    task.message = p.message || '';
  } else if (p.stage === 'installing') {
    task.stage = 'installing';
    task.speed = 0;
    task.message = p.message || '';
    if (p.kind === 'update') {
      completeDownloadTask(taskId, p.message || 'Update ready to install');
      return;
    }
  } else if (p.stage === 'done') {
    completeDownloadTask(taskId, p.message || '');
    return;
  } else if (p.stage === 'warning') {
    task.message = p.message || task.message;
  }
  if (state.view === 'downloads') updateDownloadsLiveUI();
}

function sampleDownloadSpeeds() {
  const now = Date.now();
  const active = Object.values(state.downloads);
  if (!active.length) return;
  for (const task of active) {
    if (task.stage === 'downloading') {
      if (now - (task.lastProgressAt || 0) > 2000) task.speed = 0;
      else updateTaskSpeed(task, now);
    } else {
      task.speed = 0;
    }
    task.graphSamples.push(Math.max(0, task.speed || 0));
    if (task.graphSamples.length > DOWNLOAD_GRAPH_POINTS) task.graphSamples.shift();
  }
  if (state.view === 'downloads') updateDownloadsLiveUI();
}

function taskIconHtml(task, className) {
  const icon = hasText(task.icon) ? task.icon : '';
  const fallback =
    task.kind === 'game' || task.kind === 'install'
      ? `<span class="icon-letter">${esc(initialOf(task.title))}</span>`
      : `<span class="task-kind-icon">${task.kind === 'update' ? icons.refresh : icons.install}</span>`;
  const img = icon
    ? `<img class="icon-img" src="${attr(icon)}" alt="" loading="lazy" decoding="async" />`
    : '';
  return `<div class="${className}" aria-hidden="true">${fallback}${img}</div>`;
}

function drawDownloadGraph(svg, task) {
  const values =
    task.graphSamples && task.graphSamples.length
      ? task.graphSamples.slice()
      : new Array(DOWNLOAD_GRAPH_POINTS).fill(0);
  values[values.length - 1] = task.stage === 'downloading' ? Math.max(0, task.speed || 0) : 0;
  const max = Math.max(1, ...values);
  const width = 240;
  const height = 76;
  const padY = 5;
  const points = values.map((value, index) => {
    const x = values.length === 1 ? width : (index / (values.length - 1)) * width;
    const y = height - padY - (Math.max(0, value) / max) * (height - padY * 2);
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  });
  const line = `M ${points.join(' L ')}`;
  const area = `${line} L ${width},${height} L 0,${height} Z`;
  const lineEl = svg.querySelector('.download-graph-line');
  const areaEl = svg.querySelector('.download-graph-area');
  if (lineEl) lineEl.setAttribute('d', line);
  if (areaEl) areaEl.setAttribute('d', area);
}

function renderDownloads() {
  const container = $('#view-downloads');
  if (!container) return;
  const active = Object.values(state.downloads).sort((a, b) => a.startedAt - b.startedAt);
  const primary = active[0] || null;
  const queued = active.slice(1);
  const history = state.downloadHistory || [];
  const totalSpeed = active.reduce(
    (sum, task) => sum + (task.stage === 'downloading' ? Number(task.speed) || 0 : 0),
    0
  );
  const hasSpeedTask = active.some((task) => task.kind !== 'assets');
  const totalSpeedText = active.length && !hasSpeedTask ? '—' : formatSpeed(totalSpeed);

  const primaryHtml = primary
    ? `<div class="downloads-current" data-dl-id="${attr(primary.id)}">
        <div class="downloads-current-main">
          ${taskIconHtml(primary, 'downloads-current-icon')}
          <div class="downloads-current-info">
            <div class="downloads-current-head">
              <div class="downloads-current-title">
                <span class="downloads-kind">${esc(downloadKindLabel(primary.kind))}</span>
                <h3>${esc(primary.title)}</h3>
                <p data-dl-status></p>
              </div>
              <div class="downloads-current-side">
                <div class="downloads-current-pct" data-dl-pct></div>
                ${
                  primary.kind === 'assets' && primary.gameId
                    ? `<button type="button" class="download-skip" data-skip-assets="${attr(primary.gameId)}" ${
                        state.skippingAssets[primary.gameId] ? 'disabled' : ''
                      }>${state.skippingAssets[primary.gameId] ? 'Skipping…' : 'Skip'}</button>`
                    : ''
                }
              </div>
            </div>
            <div class="download-progress" data-dl-bar><div class="download-progress-fill" data-dl-fill></div></div>
            <div class="downloads-metrics">
              <div class="download-metric"><span>Downloaded</span><strong data-dl-bytes></strong></div>
              <div class="download-metric"><span>Download speed</span><strong data-dl-speed></strong></div>
              <div class="download-metric"><span>Time remaining</span><strong data-dl-eta></strong></div>
            </div>
          </div>
        </div>
        <div class="downloads-graph-panel">
          <div class="downloads-graph-head"><span>Download speed</span><strong data-dl-graph-speed></strong></div>
          <svg class="download-graph" data-graph-for="${attr(primary.id)}" viewBox="0 0 240 76" preserveAspectRatio="none" aria-hidden="true">
            <defs>
              <linearGradient id="download-graph-gradient" x1="0" y1="0" x2="0" y2="1">
                <stop offset="0" stop-color="#1a9fff" stop-opacity="0.45" />
                <stop offset="1" stop-color="#1a9fff" stop-opacity="0" />
              </linearGradient>
            </defs>
            <g class="download-graph-grid">
              <line x1="0" y1="19" x2="240" y2="19" />
              <line x1="0" y1="38" x2="240" y2="38" />
              <line x1="0" y1="57" x2="240" y2="57" />
            </g>
            <path class="download-graph-area" fill="url(#download-graph-gradient)" d="" />
            <path class="download-graph-line" d="" />
          </svg>
          <div class="downloads-graph-foot"><span>Last 30 seconds</span><span>Peak <b data-dl-peak></b></span></div>
        </div>
      </div>`
    : `<div class="downloads-idle">
        <div class="downloads-idle-icon">${icons.install}</div>
        <div>
          <h3>No downloads in progress</h3>
          <p>Game installs, background asset downloads, Chromium runtime updates, and store updates will show up here.</p>
        </div>
      </div>`;

  const queuedHtml = queued.length
    ? `<div class="downloads-section-head"><h3>Queue</h3><span>${queued.length} waiting</span></div>
      <div class="downloads-list">
        ${queued
          .map((task) => {
            const skip =
              task.kind === 'assets' && task.gameId
                ? `<button type="button" class="download-skip" data-skip-assets="${attr(task.gameId)}" ${
                    state.skippingAssets[task.gameId] ? 'disabled' : ''
                  }>${state.skippingAssets[task.gameId] ? 'Skipping…' : 'Skip'}</button>`
                : '';
            return `<div class="download-row" data-dl-id="${attr(task.id)}">
              ${taskIconHtml(task, 'download-row-icon')}
              <div class="download-row-main">
                <div class="download-row-head">
                  <div>
                    <span class="downloads-kind">${esc(downloadKindLabel(task.kind))}</span>
                    <strong>${esc(task.title)}</strong>
                  </div>
                  <div class="download-row-side">
                    <span class="download-row-pct" data-dl-pct></span>
                    ${skip}
                  </div>
                </div>
                <div class="download-row-status" data-dl-status></div>
                <div class="download-progress small" data-dl-bar><div class="download-progress-fill" data-dl-fill></div></div>
              </div>
              <div class="download-row-meta">
                <strong data-dl-speed></strong>
                <span data-dl-bytes></span>
              </div>
            </div>`;
          })
          .join('')}
      </div>`
    : '';

  const historyHtml = history.length
    ? `<div class="downloads-section-head"><h3>Completed</h3><span>${history.length} item${history.length === 1 ? '' : 's'}</span><button type="button" class="downloads-clear-history" data-clear-download-history title="Clear all history">Clear all</button></div>
      <div class="downloads-list">
        ${history
          .map((entry) => {
            const failed = entry.status === 'error';
            const completed = entry.completedAt ? timeAgo(Math.floor(entry.completedAt / 1000)) : '';
            const subtitle = entry.subtitle || downloadKindLabel(entry.kind);
            const extra = failed && entry.message ? ` · ${entry.message}` : '';
            return `<div class="download-history-row ${failed ? 'failed' : ''}">
              <div class="download-history-status">${failed ? icons.cross : icons.check}</div>
              ${taskIconHtml(entry, 'download-history-icon')}
              <div class="download-history-main">
                <strong>${esc(entry.title)}</strong>
                <span>${esc(subtitle + extra)}</span>
              </div>
              <div class="download-history-meta">
                <span>${entry.size ? formatBytes(entry.size) : ''}</span>
                <span>${esc(completed)}</span>
              </div>
              <button type="button" class="download-dismiss" data-dismiss-download="${attr(entry.id)}" title="Dismiss" aria-label="Dismiss ${attr(entry.title)}">${icons.cross}</button>
            </div>`;
          })
          .join('')}
      </div>`
    : '';

  container.innerHTML = `<div class="downloads-page">
    <div class="downloads-header">
      <div>
        <h2>Downloads</h2>
        <p>Game installs, background asset downloads, Chromium runtimes, and store updates.</p>
      </div>
      <div class="downloads-summary">
        <div class="downloads-summary-item"><span>Active</span><strong id="downloads-active-count">${active.length}</strong></div>
        <div class="downloads-summary-item"><span>Total speed</span><strong id="downloads-total-speed">${totalSpeedText}</strong></div>
      </div>
    </div>
    ${primaryHtml}
    ${queuedHtml}
    ${historyHtml}
  </div>`;
  updateDownloadsLiveUI();
}

function updateDownloadsLiveUI() {
  const active = Object.values(state.downloads);
  const totalSpeed = active.reduce(
    (sum, task) => sum + (task.stage === 'downloading' ? Number(task.speed) || 0 : 0),
    0
  );
  const totalSpeedEl = document.getElementById('downloads-total-speed');
  if (totalSpeedEl) {
    const hasSpeedTask = active.some((task) => task.kind !== 'assets');
    totalSpeedEl.textContent = active.length && !hasSpeedTask ? '—' : formatSpeed(totalSpeed);
  }
  const activeCountEl = document.getElementById('downloads-active-count');
  if (activeCountEl) activeCountEl.textContent = String(active.length);
  document.querySelectorAll('[data-dl-id]').forEach((row) => {
    const task = state.downloads[row.dataset.dlId];
    if (!task) return;
    const isAssets = task.kind === 'assets';
    const pct = downloadPercent(task);
    const indeterminate = pct == null;
    const pctEl = row.querySelector('[data-dl-pct]');
    if (pctEl) {
      pctEl.textContent = indeterminate ? (task.stage === 'downloading' ? '—' : '…') : `${pct}%`;
    }
    const statusEl = row.querySelector('[data-dl-status]');
    if (statusEl) statusEl.textContent = downloadStatusText(task);
    const bar = row.querySelector('[data-dl-bar]');
    if (bar) bar.classList.toggle('indeterminate', indeterminate);
    const fill = row.querySelector('[data-dl-fill]');
    if (fill) fill.style.width = indeterminate ? '' : `${pct}%`;
    const bytesEl = row.querySelector('[data-dl-bytes]');
    if (bytesEl) bytesEl.textContent = downloadBytesText(task);
    const speedEl = row.querySelector('[data-dl-speed]');
    if (speedEl) {
      speedEl.textContent = isAssets ? '—' : task.stage === 'downloading' ? formatSpeed(task.speed) : '—';
    }
    const etaEl = row.querySelector('[data-dl-eta]');
    if (etaEl) {
      const eta = downloadEtaSeconds(task);
      etaEl.textContent = isAssets ? '—' : eta == null ? '—' : eta <= 0 ? 'Finishing…' : formatDuration(eta);
    }
    const graphSpeedEl = row.querySelector('[data-dl-graph-speed]');
    if (graphSpeedEl) {
      graphSpeedEl.textContent = isAssets ? '—' : task.stage === 'downloading' ? formatSpeed(task.speed) : '—';
    }
    const peakEl = row.querySelector('[data-dl-peak]');
    if (peakEl) {
      const peak = Math.max(...(task.graphSamples || [0]), task.speed || 0);
      peakEl.textContent = isAssets ? '—' : formatSpeed(peak);
    }
    const graph = row.querySelector('.download-graph');
    if (graph && !isAssets) drawDownloadGraph(graph, task);
  });
}

function toast(message, type = 'info', timeout = 3800) {
  const container = $('#toasts');
  if (!container) return;
  const el = document.createElement('div');
  el.className = `toast ${type}`;
  el.innerHTML = `<span class="toast-dot"></span><span>${esc(message)}</span>`;
  container.appendChild(el);
  const remove = () => {
    el.classList.add('leaving');
    setTimeout(() => el.remove(), 220);
  };
  setTimeout(remove, timeout);
}

let modalResolve = null;

function showConfirm(title, message, confirmLabel = 'Confirm', danger = true) {
  return new Promise((resolve) => {
    modalResolve = resolve;
    $('#modal-title').textContent = title;
    $('#modal-message').textContent = message;
    const confirmBtn = $('#modal-confirm');
    confirmBtn.textContent = confirmLabel;
    confirmBtn.className = danger ? 'btn danger' : 'btn primary';
    $('#modal-cancel').classList.remove('hidden');
    $('#modal').classList.remove('hidden');
  });
}

function showInfo(title, message, confirmLabel = 'OK') {
  return new Promise((resolve) => {
    modalResolve = resolve;
    $('#modal-title').textContent = title;
    $('#modal-message').textContent = message;
    const confirmBtn = $('#modal-confirm');
    confirmBtn.textContent = confirmLabel;
    confirmBtn.className = 'btn primary';
    $('#modal-cancel').classList.add('hidden');
    $('#modal').classList.remove('hidden');
  });
}

function closeModal(result) {
  const modal = $('#modal');
  if (modal.classList.contains('hidden')) return;
  modal.classList.add('hidden');
  const resolve = modalResolve;
  modalResolve = null;
  if (resolve) resolve(result);
}

/* ----------------------------- Rendering ----------------------------- */

function updateStatusChip() {
  const chip = $('#catalog-status');
  const text = $('#catalog-status-text');
  if (!chip || !text) return;
  chip.classList.remove('loading', 'offline', 'error');
  if (state.catalogLoading) {
    chip.classList.add('loading');
    text.textContent = state.catalog.length > 0 ? 'Refreshing catalog…' : 'Loading catalog…';
    chip.title = state.catalogMeta.sources.join('\n');
    return;
  }
  if (state.catalogError && state.catalog.length === 0) {
    chip.classList.add('error');
    text.textContent = 'Catalog unavailable';
    chip.title = state.catalogError;
    return;
  }
  if (state.catalogMeta.offline) {
    chip.classList.add('offline');
    text.textContent = `Offline copy · ${timeAgo(state.catalogMeta.fetchedAt)}`;
    chip.title = `Showing cached catalog. ${state.catalogError || ''}`.trim();
    return;
  }
  if (state.catalogMeta.fetchedAt) {
    text.textContent = `Catalog updated ${timeAgo(state.catalogMeta.fetchedAt)}`;
    chip.title = state.catalogMeta.sources.join('\n');
    return;
  }
  text.textContent = 'Catalog ready';
}

function updateCounts() {
  const total = $('#store-count');
  const installed = $('#store-installed-count');
  const navCount = $('#library-count');
  if (total) total.textContent = String(state.catalog.length);
  if (installed) installed.textContent = String(state.installed.length);
  if (navCount) navCount.textContent = String(state.installed.length);
}

function isForcedUpdateLocked() {
  const u = state.updateInfo;
  return Boolean(u?.available && u?.forced && u?.asset_url);
}

function forcedLockMessage() {
  const version = state.updateInfo?.latest_version ? ` ${state.updateInfo.latest_version}` : '';
  return `Update WebGames Store${version} to install or repair games. You can still play and uninstall installed games.`;
}

function renderForcedBanner() {
  const banner = $('#forced-banner');
  if (!banner) return;
  const locked = isForcedUpdateLocked();
  banner.classList.toggle('hidden', !locked);
  if (locked) {
    const text = $('#forced-banner-text');
    if (text) {
      const version = state.updateInfo.latest_version ? ` ${state.updateInfo.latest_version}` : '';
      text.textContent = `WebGames Store${version} is required to install or repair games. You can still play and uninstall.`;
    }
  }
}

function maybeShowForcedPrompt() {
  if (!isForcedUpdateLocked() || state.forcedPromptOpen) return;
  const version = state.updateInfo.latest_version || '';
  if (state.forcedDismissedVersion === version) return;
  const modal = $('#forced-modal');
  if (!modal) return;
  const message = $('#forced-modal-message');
  if (message) {
    message.textContent = `WebGames Store ${version} is ready. Update to keep installing and repairing games — you can still play and uninstall in the meantime.`;
  }
  state.forcedPromptOpen = true;
  modal.classList.remove('hidden');
}

function hideForcedPrompt(dismiss = true) {
  const modal = $('#forced-modal');
  if (modal) modal.classList.add('hidden');
  state.forcedPromptOpen = false;
  if (dismiss) {
    state.forcedDismissedVersion = state.updateInfo?.latest_version || state.forcedDismissedVersion;
  }
}

function renderBanner() {
  renderForcedBanner();
  const banner = $('#runtime-banner');
  if (!banner) return;
  const p = state.runtimeProgress;
  const visible = p && ['downloading', 'extracting', 'linking'].includes(p.stage);
  banner.classList.toggle('hidden', !visible);
  if (!visible) return;
  const text = $('#runtime-banner-text');
  const pctEl = $('#runtime-banner-pct');
  const barWrap = $('#runtime-banner-bar-wrap');
  const bar = $('#runtime-banner-bar');
  const version = p.version ? ` ${p.version}` : '';
  const pct = progressPercent(p);
  if (p.stage === 'downloading') {
    text.textContent = `Updating Chromium${version}`;
    pctEl.textContent =
      pct != null
        ? `${pct}% · ${formatBytes(p.downloaded)} / ${formatBytes(p.total)}`
        : formatBytes(p.downloaded);
  } else if (p.stage === 'extracting') {
    text.textContent = `Extracting Chromium${version}`;
    pctEl.textContent = '';
  } else {
    text.textContent = p.message || 'Updating installed games…';
    pctEl.textContent = '';
  }
  const indeterminate = pct == null;
  barWrap.classList.toggle('indeterminate', indeterminate);
  bar.style.width = indeterminate ? '' : `${pct}%`;
}

function hasText(value) {
  return typeof value === 'string' && value.trim().length > 0;
}

function initialOf(name) {
  const chars = Array.from(String(name || '').trim());
  const first = chars.find((c) => /[\p{L}\p{N}]/u.test(c)) || '?';
  return first.toUpperCase();
}

function iconBoxHtml(game, className, lazy = false) {
  const icon = hasText(game.app_icon) ? game.app_icon : game.icon;
  const img = hasText(icon)
    ? `<img class="icon-img" src="${attr(icon)}" alt="" ${
        lazy ? 'loading="lazy" decoding="async"' : ''
      } />`
    : '';
  return `<div class="${className}" aria-hidden="true"><span class="icon-letter">${esc(initialOf(game.name))}</span>${img}</div>`;
}

function cardHtml(game, installed) {
  const preview = hasText(game.preview)
    ? `<img src="${attr(game.preview)}" alt="${attr(game.name)} preview" loading="lazy" decoding="async" />`
    : '';
  return `<article class="game-card" data-id="${attr(game.id)}" tabindex="0" role="button" aria-label="Open ${attr(game.name)}">
    <div class="card-media">
      <div class="media-fallback" aria-hidden="true"><span>${esc(initialOf(game.name))}</span></div>
      ${preview}
      ${installed ? '<span class="installed-badge">Installed</span>' : ''}
      <span class="card-play-hint">${installed ? 'Installed · View page' : 'View game'}</span>
    </div>
    <div class="card-body">
      ${iconBoxHtml(game, 'card-icon', true)}
      <div class="card-text">
        <h3>${esc(game.name)}</h3>
        <p>${esc(game.description || 'No description provided.')}</p>
      </div>
    </div>
  </article>`;
}

const STORE_PAGE_SIZE = 24;
const STORE_LOAD_AHEAD_PX = 700;
let storeObserver = null;
let storeLoadFrame = 0;

function storeSearchKey() {
  return state.search.trim().toLowerCase();
}

function storeCatalogSignature(total) {
  // Include the artwork/description fields themselves: background link
  // enrichment fills them in under the same fetched_at, and without this
  // the already-rendered cards would never repaint (e.g. after Clear
  // cache empties the preview cache and enrichment later refills it).
  const artwork = state.catalog
    .map((g) =>
      JSON.stringify([g.id, g.preview || '', g.app_icon || '', g.icon || '', g.description || ''])
    )
    .join('\n');
  return `${state.catalogMeta.fetchedAt || 0}|${total}|${storeSearchKey()}|${state.catalogError || ''}|${artwork}`;
}

function sameIdList(a, b) {
  return a.length === b.length && a.every((id, i) => id === b[i]);
}

function updateStoreInstalledBadges(grid, installed) {
  grid.querySelectorAll('.game-card').forEach((card) => {
    const media = card.querySelector('.card-media');
    if (!media) return;
    const isInstalled = installed.has(card.dataset.id);
    let badge = media.querySelector('.installed-badge');
    if (isInstalled && !badge) {
      badge = document.createElement('span');
      badge.className = 'installed-badge';
      badge.textContent = 'Installed';
      media.appendChild(badge);
    } else if (!isInstalled && badge) {
      badge.remove();
    }
    const hint = media.querySelector('.card-play-hint');
    if (hint) hint.textContent = isInstalled ? 'Installed · View page' : 'View game';
  });
}

function updateStoreSentinel(total) {
  const sentinel = $('#store-sentinel');
  const text = $('#store-sentinel-text');
  if (!sentinel || !text) return;
  if (state.view !== 'store' || !total) {
    sentinel.classList.add('hidden');
    return;
  }
  sentinel.classList.remove('hidden');
  const loaded = Math.min(state.storeLoadedCount, total);
  text.textContent =
    loaded >= total
      ? `All ${total} games loaded`
      : `${loaded} of ${total} games loaded · scroll for more`;
}

function loadMoreStoreGames() {
  if (state.view !== 'store') return false;
  const grid = $('#game-grid');
  if (!grid) return false;
  if (state.storeSearchKey !== storeSearchKey()) {
    renderStore();
    return true;
  }
  const games = state.catalog.filter(matchesSearch);
  if (state.storeLoadedCount >= games.length) {
    updateStoreSentinel(games.length);
    return false;
  }
  const installed = installedIds();
  const end = Math.min(games.length, state.storeLoadedCount + STORE_PAGE_SIZE);
  const batch = games.slice(state.storeLoadedCount, end);
  if (!batch.length) return false;
  // Append only: existing cards (and their images/state) are never rebuilt,
  // so scrolling down or back up cannot collapse the page or bounce.
  const main = $('#main-scroll');
  const scrollTop = main ? main.scrollTop : 0;
  const template = document.createElement('template');
  template.innerHTML = batch.map((game) => cardHtml(game, installed.has(game.id))).join('');
  grid.appendChild(template.content);
  state.storeLoadedCount = end;
  if (main) main.scrollTop = scrollTop;
  updateStoreSentinel(games.length);
  scheduleStoreImageSync();
  return true;
}

function scheduleStoreLoadCheck() {
  if (storeLoadFrame || state.view !== 'store') return;
  storeLoadFrame = requestAnimationFrame(() => {
    storeLoadFrame = 0;
    if (state.view !== 'store') return;
    const main = $('#main-scroll');
    if (!main) return;
    const distance = main.scrollHeight - main.scrollTop - main.clientHeight;
    if (distance < STORE_LOAD_AHEAD_PX) loadMoreStoreGames();
  });
}

// Cards are never removed from the DOM (that would collapse scroll), but
// their images are: previews far outside the viewport drop their src so
// decoded bitmaps don't pile up while scrolling deep into the catalog.
// Card media has a fixed 16/9 box, so unloading cannot shift layout, and
// images restore as they approach the viewport again.
const STORE_IMAGE_UNLOAD_PX = 2400;
let storeImageSyncFrame = 0;

function syncStoreImageLoading() {
  storeImageSyncFrame = 0;
  if (state.view !== 'store') return;
  const grid = $('#game-grid');
  const scroller = $('#main-scroll');
  if (!grid || !scroller) return;
  const box = scroller.getBoundingClientRect();
  const topLimit = box.top - STORE_IMAGE_UNLOAD_PX;
  const bottomLimit = box.bottom + STORE_IMAGE_UNLOAD_PX;
  grid.querySelectorAll('.game-card').forEach((card) => {
    const rect = card.getBoundingClientRect();
    const far = rect.bottom < topLimit || rect.top > bottomLimit;
    card.querySelectorAll('img').forEach((img) => {
      if (far) {
        if (img.dataset.fullSrc === undefined && img.hasAttribute('src')) {
          img.dataset.fullSrc = img.getAttribute('src');
        }
        if (img.hasAttribute('src')) img.removeAttribute('src');
      } else if (img.dataset.fullSrc && !img.hasAttribute('src')) {
        img.src = img.dataset.fullSrc;
      }
    });
  });
}

function scheduleStoreImageSync() {
  if (storeImageSyncFrame) return;
  storeImageSyncFrame = requestAnimationFrame(syncStoreImageLoading);
}

function ensureStoreObserver() {
  if (storeObserver) return;
  const sentinel = $('#store-sentinel');
  const root = $('#main-scroll');
  if (!sentinel || !root || !('IntersectionObserver' in window)) return;
  storeObserver = new IntersectionObserver(
    (entries) => {
      if (entries.some((entry) => entry.isIntersecting)) loadMoreStoreGames();
    },
    {
      root,
      rootMargin: `${STORE_LOAD_AHEAD_PX}px 0px ${STORE_LOAD_AHEAD_PX}px 0px`,
      threshold: 0,
    }
  );
  storeObserver.observe(sentinel);
}

function renderStore() {
  const grid = $('#game-grid');
  const empty = $('#empty-store');
  const emptyText = $('#empty-store-text');
  if (!grid || !empty) return;
  const installed = installedIds();
  const games = state.catalog.filter(matchesSearch);
  const key = storeSearchKey();
  const searchChanged = state.storeSearchKey !== key;
  if (searchChanged) {
    state.storeSearchKey = key;
    state.storeLoadedCount = 0;
  }
  if (games.length === 0) {
    state.storeLoadedCount = 0;
  } else {
    state.storeLoadedCount = Math.min(
      games.length,
      Math.max(state.storeLoadedCount || 0, Math.min(STORE_PAGE_SIZE, games.length))
    );
  }
  const signature = storeCatalogSignature(games.length);
  const desiredIds = games.slice(0, state.storeLoadedCount).map((game) => game.id);
  const currentIds = Array.from(grid.children)
    .filter((el) => el.classList && el.classList.contains('game-card'))
    .map((el) => el.dataset.id);

  if (!searchChanged && state.storeCatalogSignature === signature && sameIdList(currentIds, desiredIds)) {
    // Already showing exactly this window of the catalog: update badges in
    // place instead of rebuilding, which would reset images and scroll.
    updateStoreInstalledBadges(grid, installed);
    updateStoreSentinel(games.length);
    const showEmptyExisting = games.length === 0;
    empty.classList.toggle('hidden', !showEmptyExisting);
    grid.classList.toggle('hidden', showEmptyExisting);
    return;
  }

  // Rebuild only the already-loaded window (never the whole catalog), and
  // restore scrollTop synchronously so the page does not jump/rubber-band.
  const main = $('#main-scroll');
  const scrollTop = main ? main.scrollTop : 0;
  grid.innerHTML = games
    .slice(0, state.storeLoadedCount)
    .map((game) => cardHtml(game, installed.has(game.id)))
    .join('');
  state.storeCatalogSignature = signature;
  if (main) main.scrollTop = searchChanged ? 0 : scrollTop;
  const showEmpty = games.length === 0;
  empty.classList.toggle('hidden', !showEmpty);
  grid.classList.toggle('hidden', showEmpty);
  updateStoreSentinel(games.length);
  if (showEmpty && emptyText) {
    if (state.catalog.length === 0) {
      emptyText.textContent = state.catalogError
        ? `The catalog could not be loaded (${state.catalogError}). Use Refresh catalog to try again.`
        : 'The catalog is empty. Use Refresh catalog to fetch games.';
    } else {
      emptyText.textContent = `No games match “${state.search.trim()}”. Try a different search.`;
    }
  }
  // If the first batch does not fill the viewport, the sentinel/observer
  // (or the scroll fallback) will immediately pull in the next batch.
  scheduleStoreLoadCheck();
  scheduleStoreImageSync();
}

function renderLibrary() {
  const grid = $('#library-grid');
  const empty = $('#empty-library');
  if (!grid || !empty) return;
  const filtered = state.installed.filter(matchesSearch);
  grid.innerHTML = filtered.map((game) => cardHtml(game, true)).join('');
  const showEmpty = filtered.length === 0;
  empty.classList.toggle('hidden', !showEmpty);
  grid.classList.toggle('hidden', showEmpty);
  const sub = $('#library-sub');
  if (sub) {
    const count = state.installed.length;
    sub.textContent =
      count === 0
        ? 'Games installed on this device.'
        : `${count} installed game${count === 1 ? '' : 's'} in your user data folder.`;
  }
  if (showEmpty) {
    const title = empty.querySelector('h3');
    const text = empty.querySelector('p');
    const button = $('#empty-library-btn');
    if (state.installed.length === 0) {
      if (title) title.textContent = 'Your library is empty';
      if (text) text.textContent = 'Install a game from the store and it will show up here.';
      if (button) button.classList.remove('hidden');
    } else {
      if (title) title.textContent = 'No matching games';
      if (text) text.textContent = `No installed games match “${state.search.trim()}”.`;
      if (button) button.classList.add('hidden');
    }
  }
}

function renderDetail() {
  const container = $('#view-detail');
  if (!container) return;
  const game = findGame(state.selectedId) || findInstalled(state.selectedId);
  if (!game) {
    container.innerHTML = `<div class="empty">
      <div class="empty-icon">🔍</div>
      <h3>Game not found</h3>
      <p>This game is no longer in the catalog.</p>
    </div>`;
    return;
  }
  maybeRefreshGameMetadata(game);
  const assetProg = state.assetProgress[game.id] || null;
  const assetDownloading = Boolean(assetProg);
  const installed = findInstalled(game.id);
  const showInstalled = Boolean(installed) && !assetDownloading;
  const busyInstall = Boolean(state.installing[game.id]);
  const busyUninstall = state.uninstalling === game.id;
  const busyLaunch = Boolean(state.launching[game.id]);
  const busyStop = state.stopping === game.id;
  const busySkipAssets = Boolean(state.skippingAssets[game.id]);
  const gameRunning = showInstalled && state.running.has(game.id);
  const forcedLocked = isForcedUpdateLocked();
  const busyGame = busyInstall || busyUninstall || busyLaunch || busyStop || gameRunning;
  const prog = state.installProgress[game.id] || assetProg || null;
  const showProgress = busyInstall || Boolean(prog);
  const needsExtensions =
    state.platform === 'ios' && Array.isArray(game.extensions) && game.extensions.length > 0;

  let actions = '';
  if (showInstalled) {
    const mainButton = gameRunning
      ? `<button class="btn stop" data-action="close" type="button" ${busyStop ? 'disabled' : ''}>
          ${busyStop ? '<span class="btn-spinner"></span><span>Closing…</span>' : `${icons.stop}<span>Close game</span>`}
        </button>`
      : `<button class="btn play" data-action="play" type="button" ${busyUninstall || busyLaunch || busyStop ? 'disabled' : ''}>
          ${busyLaunch ? '<span class="btn-spinner"></span><span>Launching…</span>' : `${icons.play}<span>Play</span>`}
        </button>`;
    actions = `
      ${mainButton}
      <button class="btn ghost" data-action="repair" type="button" ${busyGame || forcedLocked ? 'disabled' : ''}>
        ${busyInstall ? '<span class="btn-spinner"></span><span>Repairing…</span>' : `${icons.wrench}<span>Repair</span>`}
      </button>
      <button class="btn danger" data-action="uninstall" type="button" ${busyGame ? 'disabled' : ''}>
        ${busyUninstall ? '<span class="btn-spinner"></span><span>Removing…</span>' : `${icons.trash}<span>Uninstall</span>`}
      </button>`;
  } else if (assetDownloading) {
    actions = `
      <button class="btn primary" type="button" disabled>
        <span class="btn-spinner"></span><span>Downloading assets…</span>
      </button>
      <button class="btn ghost" data-action="skip-assets" type="button" ${busySkipAssets ? 'disabled' : ''}>
        ${busySkipAssets ? '<span class="btn-spinner"></span><span>Skipping…</span>' : 'Skip'}
      </button>`;
  } else {
    actions = `
      <button class="btn primary" data-action="install" type="button" ${busyInstall || forcedLocked ? 'disabled' : ''}>
        ${busyInstall ? '<span class="btn-spinner"></span><span>Installing…</span>' : `${icons.install}<span>Install game</span>`}
      </button>`;
  }

  const detailPreview = hasText(game.preview)
    ? `<img src="${attr(game.preview)}" alt="${attr(game.name)} preview" />`
    : '';

  const madeBy = Array.isArray(game.authors)
    ? game.authors.map((a) => String(a).trim()).filter(Boolean).join(', ')
    : '';
  const detailRows = madeBy ? [['Made by', madeBy]] : [];
  if (showInstalled) {
    detailRows.push(['Installed', formatDate(installed.installed_at)]);
    detailRows.push([
      'Last played',
      installed.last_launched_at ? formatDate(installed.last_launched_at) : 'Never',
    ]);
    if (state.platform !== 'ios') detailRows.push(['Chromium', installed.runtime_version || '—']);
    if (installed.folder) detailRows.push(['Folder', installed.folder]);
  } else if (state.platform !== 'ios' && state.runtimeStatus?.latest_version) {
    detailRows.push(['Chromium', state.runtimeStatus.latest_version]);
  }
  if (!isMobilePlatform()) detailRows.push(['Ad blocking', game.block_ads ? 'On' : 'Off']);
  detailRows.push(['Open mode', mobileOpenModeLabel() || (game.embed ? 'Embedded page' : 'Direct page')]);
  if (!isMobilePlatform() && game.embed_ignore_x_frame) detailRows.push(['Ignore X-Frame-Options', 'On']);
  if (!isMobilePlatform() && game.focus_iframe) detailRows.push(['Focus game frame', 'On']);
  if (supportsExtensions() && Array.isArray(game.extensions) && game.extensions.length) {
    detailRows.push([
      'Extensions',
      game.extensions.map((ext) => ext.name || ext.id).join(', '),
    ]);
  }
  if (needsExtensions) detailRows.push(['Extensions', 'Required — not supported on mobile']);
  const detailRowsHtml = detailRows
    .filter(([, value]) => hasText(String(value ?? '')))
    .map(
      ([label, value]) => `<div class="game-detail-row">
        <span class="game-detail-label">${esc(label)}</span>
        <span class="game-detail-value">${esc(value)}</span>
      </div>`
    )
    .join('');

  container.innerHTML = `<div class="detail">
    <div class="detail-hero">
      <div class="media-fallback large" aria-hidden="true"><span>${esc(initialOf(game.name))}</span></div>
      ${detailPreview}
    </div>
    <div class="detail-overview">
      ${iconBoxHtml(game, 'detail-icon')}
      <div class="detail-title">
        <h1>${esc(game.name)}</h1>
      </div>
    </div>
    <p class="detail-desc">${esc(game.description || 'No description provided.')}</p>
    <div class="detail-actions">${actions}</div>
    <div id="install-progress" class="install-progress ${showProgress ? '' : 'hidden'}">
      <div class="progress-head">
        <span id="install-progress-label" class="progress-label"></span>
        <span id="install-progress-detail" class="progress-detail"></span>
      </div>
      <div id="install-progress-bar" class="bar">
        <div id="install-progress-fill" class="bar-fill"></div>
      </div>
    </div>
    <div class="game-details">
      <h3>Game Details</h3>
      ${detailRowsHtml}
    </div>
  </div>`;

  if (showProgress) updateInstallProgressUI();
}

function updateInstallProgressUI() {
  const panel = document.getElementById('install-progress');
  if (!panel) return;
  const id = state.selectedId;
  const game = findGame(id) || findInstalled(id);
  const p = state.installProgress[id] || state.assetProgress[id] || null;
  const show = Boolean(state.installing[id]) || Boolean(p);
  panel.classList.toggle('hidden', !show);
  if (!show || !p) return;
  const label = document.getElementById('install-progress-label');
  const detail = document.getElementById('install-progress-detail');
  const bar = document.getElementById('install-progress-bar');
  const fill = document.getElementById('install-progress-fill');
  if (!label || !detail || !bar || !fill) return;
  const isAssets = p.kind === 'assets';
  label.textContent = progressLabel(p, game);
  const pct = progressPercent(p);
  if (pct == null) {
    bar.classList.add('indeterminate');
    fill.style.width = '';
    detail.textContent = isAssets ? '' : p.stage === 'downloading' ? formatBytes(p.downloaded) : '';
  } else {
    bar.classList.remove('indeterminate');
    fill.style.width = `${pct}%`;
    detail.textContent = isAssets
      ? `${pct}%`
      : `${pct}% · ${formatBytes(p.downloaded)} / ${formatBytes(p.total)}`;
  }
}

function renderSettings() {
  const container = $('#view-settings');
  if (!container) return;
  const st = state.runtimeStatus;
  const cached = st?.cached_versions || [];
  const totalCache = cached.reduce((sum, v) => sum + (Number(v.size_bytes) || 0), 0);
  const removable = cached.some((v) => !v.in_use_by || v.in_use_by.length === 0);

  let statusTags = '';
  if (!st) {
    statusTags = '<span class="tag">Checking…</span>';
  } else {
    if (st.latest_version) statusTags += `<span class="tag accent">Latest stable: ${esc(st.latest_version)}</span>`;
    if (st.offline) statusTags += '<span class="tag warning">Offline</span>';
    else if (st.update_available) statusTags += '<span class="tag warning">Update available</span>';
    else if (st.latest_version && !st.extension_update_available) statusTags += '<span class="tag success">Up to date</span>';
    if (!st.offline && st.extension_update_available) {
      const names = (st.extension_updates || []).map((u) => u.title).filter(Boolean).join(', ');
      statusTags += `<span class="tag warning">Extension update available${names ? `: ${esc(names)}` : ''}</span>`;
    }
  }
  const runtimeError =
    st && st.offline && st.error
      ? `<p class="muted" style="margin:8px 0 0">${esc(st.error)}</p>`
      : '';

  const rows = cached.length
    ? cached
        .map((v) => {
          const inUse = (v.in_use_by || []).length > 0;
          const tags = [];
          if (st?.latest_version === v.version) tags.push('<span class="tag accent">Latest</span>');
          if (inUse) {
            tags.push(
              `<span class="tag success" title="${attr(v.in_use_by.join(', '))}">In use · ${v.in_use_by.length}</span>`
            );
          } else {
            tags.push('<span class="tag">Unused</span>');
          }
          return `<div class="runtime-row">
            <div class="runtime-row-info">
              <div class="runtime-row-title">Chromium ${esc(v.version)} ${tags.join('')}</div>
              <div class="runtime-row-sub">${inUse ? `Used by: ${esc(v.in_use_by.join(', '))}` : 'Not referenced by any installed game'}</div>
            </div>
            <div class="runtime-row-actions">
              <span class="runtime-row-size">${formatBytes(v.size_bytes)}</span>
              ${state.platform === 'android' ? '' : `<button class="btn ghost small" data-remove-runtime="${attr(v.version)}" type="button" ${
                inUse || state.runtimeBusy ? 'disabled' : ''
              } title="${inUse ? 'Uninstall or update the games using this runtime first' : 'Remove this cached runtime'}">
                ${icons.trash}<span>Remove</span>
              </button>`}
            </div>
          </div>`;
        })
        .join('')
    : '<div class="muted">No runtimes cached yet.</div>';

  const catalogLine = state.catalogMeta.fetchedAt
    ? `Last fetched ${timeAgo(state.catalogMeta.fetchedAt)}${state.catalogMeta.offline ? ' (cached copy)' : ''}`
    : 'Not fetched yet';

  const update = state.updateInfo;
  let updateTags = '';
  if (state.updateChecking) {
    updateTags = '<span class="tag">Checking GitHub…</span>';
  } else if (update) {
    updateTags = `<span class="tag">Installed: ${esc(update.current_version)}</span>`;
    if (update.available && update.forced) {
      updateTags += `<span class="tag warning">Update required: ${esc(update.latest_version)}</span>`;
    } else if (update.available) {
      updateTags += `<span class="tag warning">Update available: ${esc(update.latest_version)}</span>`;
    } else if (update.latest_version) {
      updateTags += '<span class="tag success">Up to date</span>';
    }
  } else {
    updateTags = `<span class="tag">Installed: ${esc(state.appVersion || '0.1.0')}</span>`;
  }
  if (state.updateError && !state.updateChecking) {
    updateTags += '<span class="tag warning">Check failed</span>';
  }
  const updateNotes =
    update?.available && update.notes
      ? `<details class="update-notes"><summary>Release notes for ${esc(update.latest_version)}</summary><pre>${esc(update.notes)}</pre></details>`
      : '';
  const canInstallUpdate = Boolean(update?.available && update?.asset_url && !state.updateBusy);
  const catalogSources = state.catalogSources.length
    ? state.catalogSources
        .map(
          (source) => `<div class="runtime-row catalog-row">
            <div class="runtime-row-info">
              <div class="runtime-row-title">${esc(hostnameOf(source))}</div>
              <div class="runtime-row-sub">${esc(source)}</div>
            </div>
            <div class="runtime-row-actions">
              <button class="btn ghost small" data-remove-catalog="${attr(source)}" type="button" title="Remove this catalog link">
                ${icons.trash}<span>Remove</span>
              </button>
            </div>
          </div>`
        )
        .join('')
    : '<div class="muted">No catalog links yet. Add one below.</div>';

  container.innerHTML = `<div class="settings">
    <h2>Settings</h2>
    <div class="settings-grid">
      <div class="panel">
        <h3>Catalog</h3>
        <div class="runtime-list catalog-list">${catalogSources}</div>
        <form id="catalog-add-form" class="catalog-add">
          <input id="catalog-url-input" type="url" placeholder="https://example.com/catalog.json" autocomplete="off" spellcheck="false" />
          <button class="btn ghost small" type="submit">${icons.install}<span>Add</span></button>
        </form>
        <div class="row">
          <button id="settings-refresh-btn" class="btn ghost small" type="button" ${state.catalogLoading ? 'disabled' : ''}>
            ${icons.refresh}<span>${state.catalogLoading ? 'Refreshing…' : 'Refresh catalog'}</span>
          </button>
          <span class="muted">${esc(catalogLine)}</span>
        </div>
      </div>

      <div class="panel storage-panel">
        <h3>Storage</h3>
        <code>${esc(st?.data_dir || '')}</code>
        <div class="stats-row">
          <div class="stat-box"><div class="stat-label">Installed</div><div class="stat-value">${state.installed.length}</div></div>
          <div class="stat-box"><div class="stat-label">Cached runtimes</div><div class="stat-value">${cached.length}</div></div>
          <div class="stat-box"><div class="stat-label">Runtime cache</div><div class="stat-value">${formatBytes(totalCache)}</div></div>
        </div>
        <div class="row">
          <button id="clear-cache-btn" class="btn ghost small" type="button">
            ${icons.clean}<span>Clear cache</span>
          </button>
          <span class="muted">Catalog, link previews, extension archives &amp; update downloads. Installed games are not touched.</span>
        </div>
      </div>

      ${!isMobilePlatform() && state.appSettings.hybridGraphics ? `<div class="panel">
        <h3>Graphics</h3>
        <label class="setting-toggle">
          <input id="dedicated-graphics-toggle" type="checkbox" ${state.appSettings.dedicatedGraphics ? 'checked' : ''} />
          <span>Use Dedicated Graphics for Rendering</span>
        </label>
      </div>` : ''}

      ${!isMobilePlatform() ? `<div class="panel">
        <h3>Downloads</h3>
        <label class="setting-toggle">
          <input id="open-without-download-toggle" type="checkbox" ${state.appSettings.playWithoutAssetDownload ? 'checked' : ''} />
          <span>Play game anyway without background asset download</span>
        </label>
        <p class="muted" style="margin:8px 0 0">Games with a loading-screen asset download normally pre-download once after install. Turn this on to open them immediately instead.</p>
      </div>` : ''}

      <div class="panel wide runtime-panel">
        <h3>Chromium runtime</h3>
        <div class="runtime-status-line">${statusTags}</div>
        ${runtimeError}
        <div class="runtime-list">${rows}</div>
        <div class="row">
          <button id="check-runtime-btn" class="btn ghost small" type="button" ${state.runtimeBusy ? 'disabled' : ''}>
            ${state.runtimeBusy ? '<span class="btn-spinner"></span><span>Checking…</span>' : `${icons.refresh}<span>Check &amp; update</span>`}
          </button>
          <button id="clean-runtime-btn" class="btn ghost small" type="button" ${!removable || state.runtimeBusy || state.platform === 'android' ? 'disabled' : ''} title="${state.platform === 'android' ? 'The bundled Chromium cannot be removed; only the store updates it' : ''}">
            ${icons.clean}<span>Clean unused cache</span>
          </button>
        </div>
      </div>

      <div class="panel wide updater-panel">
        <h3>Updater</h3>
        <div class="runtime-status-line">${updateTags}</div>
        ${
          state.updateError && !state.updateChecking
            ? `<p class="muted" style="margin:8px 0 0">${esc(state.updateError)}</p>`
            : ''
        }
        ${updateNotes}
        <div id="update-progress" class="install-progress ${state.updateBusy || state.updateProgress ? '' : 'hidden'}">
          <div class="progress-head">
            <span id="update-progress-label" class="progress-label"></span>
            <span id="update-progress-detail" class="progress-detail"></span>
          </div>
          <div id="update-progress-bar" class="bar">
            <div id="update-progress-fill" class="bar-fill"></div>
          </div>
        </div>
        <div class="row">
          <button id="check-update-btn" class="btn ghost small" type="button" ${state.updateChecking ? 'disabled' : ''}>
            ${icons.refresh}<span>${state.updateChecking ? 'Checking…' : 'Check for updates'}</span>
          </button>
          <button id="install-update-btn" class="btn primary small" type="button" ${canInstallUpdate ? '' : 'disabled'}>
            ${icons.install}<span>${state.updateBusy ? 'Updating…' : state.platform === 'android' ? 'Download &amp; install' : 'Download &amp; restart'}</span>
          </button>
        </div>
      </div>

      <div class="panel wide">
        <h3>About</h3>
        <p>WebGames Store ${esc(state.appVersion || '0.1.0')} · MIT License</p>
      </div>
    </div>
  </div>`;

  const refreshBtn = document.getElementById('settings-refresh-btn');
  if (refreshBtn) refreshBtn.addEventListener('click', () => fetchCatalog(true));
  const addCatalogForm = document.getElementById('catalog-add-form');
  if (addCatalogForm) {
    addCatalogForm.addEventListener('submit', (event) => {
      event.preventDefault();
      const input = document.getElementById('catalog-url-input');
      const value = input ? input.value.trim() : '';
      if (!value) return;
      saveCatalogSources([...state.catalogSources, value]);
    });
  }
  container.querySelectorAll('[data-remove-catalog]').forEach((btn) => {
    btn.addEventListener('click', () => {
      saveCatalogSources(state.catalogSources.filter((source) => source !== btn.dataset.removeCatalog));
    });
  });
  const dedicatedToggle = document.getElementById('dedicated-graphics-toggle');
  if (dedicatedToggle) {
    dedicatedToggle.addEventListener('change', async () => {
      const enabled = dedicatedToggle.checked;
      try {
        applyAppSettings(await invoke('set_dedicated_graphics', { enabled }));
        toast(enabled ? 'Dedicated graphics on' : 'Dedicated graphics off', 'success', 2500);
      } catch (error) {
        dedicatedToggle.checked = !enabled;
        toast(prettyError(error), 'error');
      }
    });
  }
  const assetDownloadToggle = document.getElementById('open-without-download-toggle');
  if (assetDownloadToggle) {
    assetDownloadToggle.addEventListener('change', async () => {
      const enabled = assetDownloadToggle.checked;
      try {
        applyAppSettings(await invoke('set_play_without_asset_download', { enabled }));
        toast(
          enabled ? 'Games will open without waiting for asset downloads' : 'Background asset downloads on',
          'success',
          2500
        );
      } catch (error) {
        assetDownloadToggle.checked = !enabled;
        toast(prettyError(error), 'error');
      }
    });
  }
  const checkBtn = document.getElementById('check-runtime-btn');
  if (checkBtn) checkBtn.addEventListener('click', () => runRuntimeUpdate(false));
  const cleanBtn = document.getElementById('clean-runtime-btn');
  if (cleanBtn) cleanBtn.addEventListener('click', cleanRuntimeCache);
  const clearCacheBtn = document.getElementById('clear-cache-btn');
  if (clearCacheBtn) clearCacheBtn.addEventListener('click', clearCaches);
  const checkUpdateBtn = document.getElementById('check-update-btn');
  if (checkUpdateBtn) checkUpdateBtn.addEventListener('click', () => checkForUpdate(false));
  const installUpdateBtn = document.getElementById('install-update-btn');
  if (installUpdateBtn) installUpdateBtn.addEventListener('click', installUpdate);
  container.querySelectorAll('[data-remove-runtime]').forEach((btn) => {
    btn.addEventListener('click', () => removeRuntimeVersion(btn.dataset.removeRuntime));
  });
  updateUpdateProgressUI();
}

function render() {
  const navView = state.view === 'detail' ? state.prevView || 'store' : state.view;
  document.querySelectorAll('.nav-item').forEach((btn) => {
    btn.classList.toggle('active', btn.dataset.view === navView);
  });
  document.querySelectorAll('.view').forEach((view) => {
    view.classList.toggle('active', view.id === `view-${state.view}`);
  });
  const backBtn = $('#back-btn');
  const searchWrap = $('#search-wrap');
  const searchInput = $('#search-input');
  if (backBtn) backBtn.classList.toggle('hidden', state.view !== 'detail');
  const showSearch = state.view === 'store' || state.view === 'library';
  if (searchWrap) searchWrap.classList.toggle('hidden', !showSearch);
  if (searchInput) {
    searchInput.placeholder = state.view === 'library' ? 'Search your library...' : 'Search games...';
  }
  updateCounts();
  updateDownloadBadge();
  updateStatusChip();
  renderBanner();
  if (state.view === 'store') renderStore();
  else if (state.view === 'library') renderLibrary();
  else if (state.view === 'detail') renderDetail();
  else if (state.view === 'downloads') renderDownloads();
  else if (state.view === 'settings') renderSettings();
}

/* ----------------------------- Navigation ---------------------------- */

function scrollMainTop() {
  const main = $('#main-scroll');
  if (main) main.scrollTop = 0;
}

function navigate(view) {
  if (!['store', 'library', 'downloads', 'settings'].includes(view)) return;
  state.view = view;
  state.prevView = view;
  state.selectedId = null;
  render();
  scrollMainTop();
}

function openDetail(id) {
  if (state.view !== 'detail') {
    state.prevView = state.view;
    const main = $('#main-scroll');
    state.detailReturnScroll = main ? main.scrollTop : 0;
  }
  state.view = 'detail';
  state.selectedId = id;
  render();
  scrollMainTop();
}

function goBack() {
  state.view = state.prevView || 'store';
  state.selectedId = null;
  render();
  const main = $('#main-scroll');
  if (main) main.scrollTop = state.detailReturnScroll || 0;
}

/* ------------------------------ Actions ------------------------------ */

function renderAfterBackgroundRefresh() {
  updateCounts();
  updateStatusChip();
  renderBanner();
  // Keep the Settings form (and whatever the user is typing) untouched.
  if (state.view !== 'settings') render();
}

/// A fresh catalog load carries only manual fields plus whatever link
/// metadata is already cached on disk. Right after Clear cache (or before
/// background enrichment has run) that means bare entries — keep the
/// artwork/description already on screen for those games instead of
/// stripping every card until enrichment catches up. The backend catalog
/// cache is unaffected; this is display state only, and the enriched
/// entries replace these when the `catalog-enriched` event lands.
function mergeCatalogArtwork(fresh) {
  if (!state.catalog.length) return fresh;
  const previous = new Map(state.catalog.map((g) => [g.id, g]));
  return fresh.map((game) => {
    const old = previous.get(game.id);
    if (!old) return game;
    const merged = { ...game };
    for (const field of ['preview', 'app_icon', 'icon', 'description']) {
      if (!hasText(merged[field]) && hasText(old[field])) merged[field] = old[field];
    }
    return merged;
  });
}

async function fetchCatalog(manual = false, background = false) {
  if (state.catalogLoading) {
    if (manual) toast('The catalog is already refreshing', 'info');
    return;
  }
  state.catalogLoading = true;
  if (manual) $('#refresh-btn')?.classList.add('spinning');
  updateStatusChip();
  if (manual && state.view === 'settings') renderSettings();
  try {
    const res = await invoke('load_catalog', { force: manual });
    state.catalog = mergeCatalogArtwork(res.games || []);
    state.catalogMeta = {
      sources: res.sources || [],
      offline: Boolean(res.offline),
      fetchedAt: res.fetched_at || 0,
    };
    state.catalogSources = state.catalogMeta.sources;
    state.catalogError = null;
    // load_catalog synced installed games' metadata to disk before
    // returning; re-read so the Library reflects it (it previously kept
    // the objects captured at startup, bare of artwork/descriptions).
    await fetchInstalled();
    if (manual) {
      toast(
        res.offline ? 'Catalog server unreachable — loaded the cached copy' : 'Catalog updated',
        res.offline ? 'info' : 'success'
      );
    }
  } catch (error) {
    state.catalogError = prettyError(error);
    // Keep showing the already loaded list instead of replacing it with an error.
    if (state.catalog.length > 0) state.catalogMeta.offline = true;
    if (manual) toast(state.catalogError, 'error');
  } finally {
    state.catalogLoading = false;
    $('#refresh-btn')?.classList.remove('spinning');
    updateStatusChip();
    if (state.view === 'detail') {
      if (!findGame(state.selectedId) && !findInstalled(state.selectedId)) {
        state.view = state.prevView || 'store';
        state.selectedId = null;
      }
    }
    if (manual) render();
    else if (background) renderAfterBackgroundRefresh();
    else renderBanner();
  }
  // The startup runtime/extension check runs against the cached catalog;
  // once the background refresh lands, re-check so per-game extension
  // pins changed in catalog.json are picked up without a relaunch.
  if (background) void runRuntimeUpdate(true);
}

/// Link metadata (preview/icon/description) is fetched on demand, not during
/// catalog load: when a detail page opens a game whose entry is missing any
/// of it, fetch just that game's page once per session and patch the entry.
function maybeRefreshGameMetadata(game) {
  if (!game?.id || state.metadataRequested.has(game.id)) return;
  const missing =
    !hasText(game.preview) || !hasText(game.app_icon) || !hasText(game.description);
  if (!missing) return;
  state.metadataRequested.add(game.id);
  invoke('refresh_game_metadata', { gameId: game.id })
    .then((updated) => {
      if (!updated?.id) return;
      const patch = (list) => {
        const index = list.findIndex((g) => g.id === updated.id);
        if (index >= 0) list[index] = { ...list[index], ...updated };
      };
      patch(state.catalog);
      patch(state.installed);
      if (state.view === 'detail' && state.selectedId === updated.id) renderDetail();
    })
    .catch(() => {});
}

/// Show the cached catalog immediately; the network refresh happens later.
async function loadCachedCatalog() {
  try {
    const res = await invoke('load_cached_catalog');
    if (res) {
      state.catalog = res.games || [];
      state.catalogMeta = {
        sources: res.sources || state.catalogSources,
        offline: false,
        fetchedAt: res.fetched_at || 0,
      };
    }
  } catch (error) {
    console.error(error);
  }
  // The backend syncs installed games' catalog fields (artwork,
  // description, ...) to disk before load_cached_catalog returns, so read
  // the installed list back only now — reading it in parallel races the
  // sync and leaves the Library showing stale, bare entries.
  await fetchInstalled();
}

async function fetchCatalogSources() {
  try {
    state.catalogSources = (await invoke('get_catalog_sources')) || [];
  } catch (error) {
    console.error(error);
  }
}

async function saveCatalogSources(next) {
  try {
    state.catalogSources = (await invoke('save_catalog_sources', { sources: next })) || [];
    await fetchCatalog(true);
  } catch (error) {
    toast(prettyError(error), 'error', 6000);
  }
  render();
}

async function fetchInstalled() {
  try {
    state.installed = (await invoke('list_installed')) || [];
  } catch (error) {
    console.error(error);
  }
}

function applyAppSettings(res) {
  if (!res) return;
  state.appSettings = {
    dedicatedGraphics: res.dedicated_graphics !== false,
    hybridGraphics: Boolean(res.hybrid_graphics),
    playWithoutAssetDownload: Boolean(res.play_without_asset_download),
  };
}

async function fetchAppSettings() {
  try {
    applyAppSettings(await invoke('get_app_settings'));
  } catch (error) {
    console.error(error);
  }
}

async function refreshRuntimeStatus() {
  // iOS has no Chromium runtime to report (its stub returns an empty
  // status); desktop and Android (bundled engine version) both report one.
  if (state.platform === 'ios') return;
  try {
    state.runtimeStatus = await invoke('get_runtime_status');
  } catch (error) {
    console.error(error);
  }
}

async function runRuntimeUpdate(auto = false) {
  if (isForcedUpdateLocked()) {
    if (!auto) toast(forcedLockMessage(), 'error', 6000);
    return;
  }
  if (state.runtimeBusy) {
    // A background re-check (after the catalog refresh) must not be lost
    // just because the startup check is still running.
    if (auto) setTimeout(() => runRuntimeUpdate(true), 3000);
    return;
  }
  state.runtimeBusy = true;
  if (state.view === 'settings') renderSettings();
  try {
    const before = new Map(state.installed.map((g) => [g.id, g.runtime_version]));
    const status = await invoke('update_runtimes');
    state.runtimeStatus = status;
    state.installed = (await invoke('list_installed')) || [];
    const changed =
      state.installed.some((g) => before.has(g.id) && before.get(g.id) !== g.runtime_version) ||
      state.installed.some((g) => !before.has(g.id));
    if (changed) {
      toast(`Chromium runtime updated to ${status.latest_version || 'the latest version'}`, 'success', 4500);
    } else if (!auto) {
      if (status.offline) {
        toast('Could not check for runtime updates (offline?)', 'error');
      } else if (status.update_available) {
        toast('A runtime update is still available. Try again.', 'info');
      } else if (status.extension_update_available) {
        toast('An extension update is still available. Try again.', 'info');
      } else {
        toast('Chromium runtime is up to date', 'success');
      }
    }
  } catch (error) {
    const message = prettyError(error);
    Object.values(state.downloads)
      .filter((task) => task.kind === 'runtime')
      .forEach((task) => failDownloadTask(task.id, message));
    if (!auto) toast(message, 'error');
  } finally {
    state.runtimeBusy = false;
    state.runtimeProgress = null;
    render();
  }
}

async function installGame(id) {
  if (isForcedUpdateLocked()) {
    toast(forcedLockMessage(), 'error', 6000);
    maybeShowForcedPrompt();
    return;
  }
  if (state.installing[id]) return;
  const repairing = Boolean(findInstalled(id));
  const gameForTask = findGame(id) || findInstalled(id);
  // iOS/iPadOS uses WebKit and has no extension support, so a game that needs
  // browser extensions cannot be installed there. Android runs catalog
  // extensions in its bundled Chromium WebView, so they install normally.
  if (state.platform === 'ios' && Array.isArray(gameForTask?.extensions) && gameForTask.extensions.length) {
    await showInfo(
      'Not available on iOS/iPadOS',
      `${gameForTask.name} needs browser extensions, which iOS/iPadOS does not support, so it cannot be installed on this device.`
    );
    return;
  }
  const downloadTaskId = `install:${id}`;
  beginDownloadTask({
    id: downloadTaskId,
    kind: 'install',
    gameId: id,
    title: gameForTask?.name || id,
    subtitle: repairing ? 'Repairing game' : 'Installing game',
    icon: gameIconUrl(gameForTask),
    stage: 'starting',
    message: repairing ? 'Preparing repair…' : 'Preparing installation…',
  });
  state.installing[id] = true;
  state.installProgress[id] = {
    kind: 'install',
    game_id: id,
    stage: 'starting',
    downloaded: 0,
    total: null,
    version: null,
    message: 'Preparing installation…',
  };
  render();
  try {
    const game = await invoke('install_game', { gameId: id });
    state.installed = (await invoke('list_installed')) || [];
    if (state.downloads[downloadTaskId]) {
      completeDownloadTask(downloadTaskId, `${game.name} installed`);
    }
    toast(repairing ? `${game.name} repaired` : `${game.name} installed`, 'success');
    await refreshRuntimeStatus();
  } catch (error) {
    if (state.downloads[downloadTaskId]) {
      failDownloadTask(downloadTaskId, prettyError(error));
    }
    toast(prettyError(error), 'error', 6000);
  } finally {
    delete state.installing[id];
    delete state.installProgress[id];
    render();
  }
}

async function refreshRunningGames() {
  try {
    const ids = (await invoke('running_games')) || [];
    const next = new Set(ids);
    const changed =
      next.size !== state.running.size || [...next].some((id) => !state.running.has(id));
    if (!changed) return;
    state.running = next;
    render();
  } catch (error) {
    console.error(error);
  }
}

async function waitForRunning(id, expected, timeout = 5000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    await refreshRunningGames();
    if (state.running.has(id) === expected) return true;
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  return state.running.has(id) === expected;
}

async function launchGame(id) {
  if (state.launching[id] || state.running.has(id)) return;
  const game = findGame(id) || findInstalled(id);
  const name = game ? game.name : 'game';
  state.launching[id] = true;
  render();
  try {
    const gameUrl = await invoke('launch_game', { gameId: id });
    if (state.platform === 'ios') {
      // The game opens in its own full-screen WKWebView over the store, so
      // sites that block framing still work and there is no store chrome.
      if (gameUrl) await invoke('open_game_view', { url: gameUrl });
      return;
    }
    if (state.platform === 'android') {
      // launch_game already started the game as its own app task
      // (GameActivity, with its extensions); the store stays behind it.
      return;
    }
    toast(`Launching ${name}…`, 'success');
    const started = await waitForRunning(id, true);
    if (!started) toast(`Could not detect ${name} starting. Check the launcher log.`, 'error', 6000);
  } catch (error) {
    toast(prettyError(error), 'error', 6000);
    await refreshRunningGames();
  } finally {
    delete state.launching[id];
    render();
  }
}

async function closeGame(id) {
  if (state.stopping === id) return;
  const game = findGame(id) || findInstalled(id);
  const name = game ? game.name : 'game';
  state.stopping = id;
  render();
  try {
    await invoke('close_game', { gameId: id });
    const stopped = await waitForRunning(id, false, 4000);
    if (stopped) toast(`${name} closed`, 'success');
    else toast(`Could not close ${name}.`, 'error', 6000);
  } catch (error) {
    toast(prettyError(error), 'error', 6000);
    await refreshRunningGames();
  } finally {
    state.stopping = null;
    render();
  }
}

async function skipAssetDownload(gameId) {
  if (!gameId || state.skippingAssets[gameId]) return;
  state.skippingAssets[gameId] = true;
  render();
  try {
    const skipped = await invoke('skip_asset_download', { gameId });
    if (!skipped) {
      // The prefetch had already stopped or finished: clear any stale UI.
      delete state.assetProgress[gameId];
      delete state.skippingAssets[gameId];
      const taskId = `assets:${gameId}`;
      if (state.downloads[taskId]) failDownloadTask(taskId, 'Asset download skipped');
      render();
      return;
    }
    // The backend's `assets` error event clears the task; clear the button
    // state anyway if that event never arrives.
    setTimeout(() => {
      if (state.skippingAssets[gameId]) {
        delete state.skippingAssets[gameId];
        render();
      }
    }, 8000);
  } catch (error) {
    delete state.skippingAssets[gameId];
    toast(prettyError(error), 'error', 6000);
    render();
  }
}

async function uninstallGame(id) {
  const game = findGame(id) || findInstalled(id);
  const name = game ? game.name : 'this game';
  const confirmed = await showConfirm(
    `Uninstall ${name}?`,
    'This removes the game folder, its profile data, and its shortcuts. The shared Chromium runtime cache stays available for other games.',
    'Uninstall'
  );
  if (!confirmed) return;
  state.uninstalling = id;
  render();
  try {
    await invoke('uninstall_game', { gameId: id });
    state.installed = (await invoke('list_installed')) || [];
    toast(`${name} uninstalled`, 'success');
    await refreshRuntimeStatus();
  } catch (error) {
    toast(prettyError(error), 'error', 6000);
  } finally {
    state.uninstalling = null;
    render();
  }
}

async function removeRuntimeVersion(version) {
  try {
    await invoke('remove_runtime_version', { version });
    toast(`Removed cached Chromium ${version}`, 'success');
  } catch (error) {
    toast(prettyError(error), 'error');
  }
  await refreshRuntimeStatus();
  render();
}

async function clearCaches(event) {
  const btn = event?.currentTarget;
  if (btn) btn.disabled = true;
  try {
    const res = await invoke('clear_caches');
    const freed = Number(res?.bytes_freed) || 0;
    toast(
      freed > 0 ? `Cleared ${formatBytes(freed)} of caches` : 'Caches are already clear',
      freed > 0 ? 'success' : 'info'
    );
    // Games keep their folders/icons/runtimes; only the catalog and link
    // previews need re-fetching, which happens in the background now.
    state.metadataRequested.clear();
    void fetchCatalog(false, true);
  } catch (error) {
    toast(prettyError(error), 'error');
  } finally {
    if (btn) btn.disabled = false;
  }
}

async function cleanRuntimeCache() {
  try {
    const removed = await invoke('clean_runtime_cache');
    toast(
      removed > 0 ? `Removed ${removed} unused runtime${removed === 1 ? '' : 's'}` : 'No unused runtimes to clean',
      removed > 0 ? 'success' : 'info'
    );
  } catch (error) {
    toast(prettyError(error), 'error');
  }
  await refreshRuntimeStatus();
  render();
}

/* ------------------------------ Updater ------------------------------ */

async function fetchAppVersion() {
  try {
    state.appVersion = await invoke('get_app_version');
  } catch (error) {
    console.error(error);
  }
}

async function checkForUpdate(silent = false) {
  if (state.updateChecking) return;
  state.updateChecking = true;
  state.updateError = null;
  if (!silent && state.view === 'settings') renderSettings();
  try {
    state.updateInfo = await invoke('check_for_update');
    if (isForcedUpdateLocked()) {
      maybeShowForcedPrompt();
    } else if (silent && state.updateInfo.available) {
      toast(`WebGames Store ${state.updateInfo.latest_version} is available in Settings`, 'info', 5000);
    }
  } catch (error) {
    state.updateError = prettyError(error);
    if (!silent) toast(state.updateError, 'error', 6000);
  } finally {
    state.updateChecking = false;
    if (state.view === 'settings') renderSettings();
    renderBanner();
    if (isForcedUpdateLocked()) maybeShowForcedPrompt();
  }
}

async function installUpdate(skipConfirm = false) {
  if (state.updateBusy) return;
  const info = state.updateInfo;
  if (!info?.available) return;
  if (!skipConfirm) {
    const confirmed = await showConfirm(
      `Update to WebGames Store ${info.latest_version}?`,
      state.platform === 'android'
        ? 'The APK downloads, then Android opens its installer. Installed games and their extensions carry over.'
        : 'The update downloads in the background. When it is ready the store restarts on the new version.',
      state.platform === 'android' ? 'Download & install' : 'Update & restart'
    );
    if (!confirmed) return;
  }
  state.updateBusy = true;
  state.updateHandoff = false;
  state.updateError = null;
  state.updateProgress = {
    stage: 'starting',
    version: info.latest_version,
    downloaded: 0,
    total: null,
    message: 'Preparing update…',
  };
  const downloadTaskId = `update:${info.latest_version}`;
  beginDownloadTask({
    id: downloadTaskId,
    kind: 'update',
    version: info.latest_version,
    title: `WebGames Store ${info.latest_version}`,
    subtitle: 'Store update',
    stage: 'starting',
    message: 'Preparing update…',
  });
  renderSettings();
  try {
    await invoke('install_update');
    if (state.downloads[downloadTaskId]) {
      completeDownloadTask(downloadTaskId, 'Update ready to install');
    }
    // Desktop: the backend restarts the app, so this only runs if the
    // process is still alive while the new one starts. Android: the system
    // installer has been opened over the store.
    toast(
      state.platform === 'android' ? 'Update ready. Confirm the install to finish.' : 'Update ready. Restarting…',
      'success',
      6000
    );
  } catch (error) {
    // Once the new version has been handed off the backend exits, which can
    // close the IPC channel. That is success, not a failure.
    if (state.updateHandoff) {
      if (state.downloads[downloadTaskId]) {
        completeDownloadTask(downloadTaskId, 'Update ready to install');
      }
      toast('Update ready. Restarting…', 'success', 6000);
      return;
    }
    state.updateError = prettyError(error);
    if (state.downloads[downloadTaskId]) {
      failDownloadTask(downloadTaskId, state.updateError);
    }
    toast(state.updateError, 'error', 7000);
    state.updateBusy = false;
    state.updateProgress = null;
    if (state.view === 'settings') renderSettings();
  }
}

function updateUpdateProgressUI() {
  const panel = document.getElementById('update-progress');
  if (!panel) return;
  const p = state.updateProgress;
  const show = Boolean(p) || state.updateBusy;
  panel.classList.toggle('hidden', !show);
  if (!show || !p) return;
  const label = document.getElementById('update-progress-label');
  const detail = document.getElementById('update-progress-detail');
  const bar = document.getElementById('update-progress-bar');
  const fill = document.getElementById('update-progress-fill');
  if (!label || !detail || !bar || !fill) return;
  if (p.stage === 'downloading') {
    const version = p.version ? ` ${p.version}` : '';
    label.textContent = `Downloading WebGames Store${version}`;
    const pct = progressPercent(p);
    if (pct == null) {
      bar.classList.add('indeterminate');
      fill.style.width = '';
      detail.textContent = formatBytes(p.downloaded);
    } else {
      bar.classList.remove('indeterminate');
      fill.style.width = `${pct}%`;
      detail.textContent = `${pct}% · ${formatBytes(p.downloaded)} / ${formatBytes(p.total)}`;
    }
  } else {
    label.textContent = p.message || 'Preparing update…';
    detail.textContent = '';
    bar.classList.add('indeterminate');
    fill.style.width = '';
  }
}

/* ------------------------------ Events ------------------------------- */

async function handleProgress(p) {
  if (!p) return;
  trackDownloadProgress(p);
  if (p.kind === 'assets' && p.game_id) {
    const wasActive = Boolean(state.assetProgress[p.game_id]);
    if (p.stage === 'done' || p.stage === 'error') {
      delete state.assetProgress[p.game_id];
      delete state.skippingAssets[p.game_id];
    } else if (p.stage === 'starting' || p.stage === 'downloading') {
      state.assetProgress[p.game_id] = p;
    }
    const active = Boolean(state.assetProgress[p.game_id]);
    if (state.view === 'detail' && state.selectedId === p.game_id) {
      if (wasActive !== active || p.stage === 'starting') renderDetail();
      else updateInstallProgressUI();
    }
    return;
  }
  if (p.kind === 'install' && p.game_id) {
    if (p.stage === 'warning') {
      if (p.message) toast(p.message, 'info', 5000);
      return;
    }
    if (p.stage === 'error' || p.stage === 'done') return;
    state.installProgress[p.game_id] = p;
    if (state.view === 'detail' && state.selectedId === p.game_id) {
      updateInstallProgressUI();
    }
  } else if (p.kind === 'runtime') {
    if (p.stage === 'error') {
      state.runtimeProgress = null;
      renderBanner();
      return;
    }
    if (p.stage === 'done') {
      state.runtimeProgress = null;
      renderBanner();
      return;
    }
    state.runtimeProgress = p;
    renderBanner();
  } else if (p.kind === 'update') {
    if (p.stage === 'error') {
      state.updateProgress = null;
      state.updateBusy = false;
      updateUpdateProgressUI();
      return;
    }
    state.updateProgress = p;
    if (p.stage === 'installing') state.updateHandoff = true;
    updateUpdateProgressUI();
  }
}

function bindEvents() {
  document.querySelectorAll('.nav-item').forEach((btn) => {
    btn.addEventListener('click', () => navigate(btn.dataset.view));
  });
  $('#back-btn')?.addEventListener('click', goBack);
  $('#refresh-btn')?.addEventListener('click', () => fetchCatalog(true));
  $('#empty-library-btn')?.addEventListener('click', () => navigate('store'));
  $('#search-input')?.addEventListener('input', (event) => {
    state.search = event.target.value || '';
    if (state.view === 'store') renderStore();
    else if (state.view === 'library') renderLibrary();
  });

  const attachGrid = (selector) => {
    const grid = document.querySelector(selector);
    if (!grid) return;
    grid.addEventListener('click', (event) => {
      const card = event.target.closest('.game-card');
      if (card?.dataset.id) openDetail(card.dataset.id);
    });
    grid.addEventListener('keydown', (event) => {
      if (event.key !== 'Enter' && event.key !== ' ') return;
      const card = event.target.closest('.game-card');
      if (!card?.dataset.id) return;
      event.preventDefault();
      openDetail(card.dataset.id);
    });
  };
  attachGrid('#game-grid');
  attachGrid('#library-grid');
  ensureStoreObserver();
  $('#main-scroll')?.addEventListener(
    'scroll',
    () => {
      scheduleStoreLoadCheck();
      scheduleStoreImageSync();
    },
    { passive: true }
  );

  $('#view-downloads')?.addEventListener('click', (event) => {
    const clearBtn = event.target.closest('[data-clear-download-history]');
    if (clearBtn) {
      clearDownloadHistory();
      return;
    }
    const skipBtn = event.target.closest('[data-skip-assets]');
    if (skipBtn) {
      if (!skipBtn.disabled) skipAssetDownload(skipBtn.dataset.skipAssets);
      return;
    }
    const dismissBtn = event.target.closest('[data-dismiss-download]');
    if (dismissBtn) dismissDownloadHistory(dismissBtn.dataset.dismissDownload);
  });

  $('#view-detail')?.addEventListener('click', (event) => {
    const btn = event.target.closest('[data-action]');
    if (!btn || btn.disabled) return;
    const id = state.selectedId;
    if (!id) return;
    const action = btn.dataset.action;
    if (action === 'install' || action === 'repair') installGame(id);
    else if (action === 'play') launchGame(id);
    else if (action === 'close') closeGame(id);
    else if (action === 'skip-assets') skipAssetDownload(id);
    else if (action === 'uninstall') uninstallGame(id);
  });

  document.addEventListener('error', (event) => {
    if (event.target && event.target.tagName === 'IMG') {
      event.target.classList.add('img-failed');
    }
  }, true);

  $('#forced-later-btn')?.addEventListener('click', () => hideForcedPrompt(true));
  $('#forced-update-btn')?.addEventListener('click', () => {
    hideForcedPrompt(false);
    installUpdate(true);
  });
  $('#forced-banner-update-btn')?.addEventListener('click', () => installUpdate(true));

  $('#modal-cancel')?.addEventListener('click', () => closeModal(false));
  $('#modal-confirm')?.addEventListener('click', () => closeModal(true));
  $('#modal')?.addEventListener('click', (event) => {
    if (event.target.id === 'modal') closeModal(false);
  });
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && state.forcedPromptOpen) {
      hideForcedPrompt(true);
      return;
    }
    const modalOpen = !$('#modal').classList.contains('hidden');
    if (!modalOpen) return;
    if (event.key === 'Escape') closeModal(false);
    if (event.key === 'Enter') closeModal(true);
  });
}

async function init() {
  state.downloadHistory = loadDownloadHistory();
  try {
    state.platform = await invoke('get_platform');
    document.body.classList.toggle('mobile-platform', isMobilePlatform());
    document.body.classList.toggle('android-platform', state.platform === 'android');
  } catch (error) {
    console.error(error);
  }
  bindEvents();
  try {
    await listen('store-progress', (event) => {
      handleProgress(event.payload);
    });
  } catch (error) {
    console.error('Failed to listen for progress events', error);
  }
  try {
    // Background link-metadata enrichment finished; the refreshed entries
    // are in the catalog cache now, so swap them in without a reload.
    await listen('catalog-enriched', async () => {
      await loadCachedCatalog();
      renderAfterBackgroundRefresh();
    });
  } catch (error) {
    console.error('Failed to listen for catalog events', error);
  }
  render();
  await fetchCatalogSources();
  // Show the cached catalog instantly, then refresh it in the background.
  // loadCachedCatalog also fetches the installed list after its backend
  // sync (see there) — fetching it here in parallel would race that sync.
  await Promise.all([fetchAppVersion(), fetchAppSettings(), loadCachedCatalog(), ...(isMobilePlatform() ? [] : [refreshRunningGames()])]);
  render();
  fetchCatalog(false, true);
  if (!isMobilePlatform()) {
    checkForUpdate(true);
    runRuntimeUpdate(true);
    setInterval(refreshRunningGames, 1000);
  } else if (state.platform === 'android') {
    // Android self-updates via its APK updater, and its runtime check
    // refreshes installed games' extensions. iOS sideloads have neither.
    checkForUpdate(true);
    runRuntimeUpdate(true);
  }
  setInterval(sampleDownloadSpeeds, 500);
  window.addEventListener('focus', refreshRunningGames);
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) refreshRunningGames();
  });
}

window.addEventListener('DOMContentLoaded', init);
