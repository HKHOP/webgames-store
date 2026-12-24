const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const icons = {
  install: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v12"/><path d="M7 11l5 5 5-5"/><path d="M4 19h16"/></svg>`,
  play: `<svg viewBox="0 0 24 24" fill="currentColor"><path d="M8 5.5v13a1 1 0 0 0 1.52.85l10.2-6.5a1 1 0 0 0 0-1.7L9.52 4.65A1 1 0 0 0 8 5.5z"/></svg>`,
  stop: `<svg viewBox="0 0 24 24" fill="currentColor"><rect x="6" y="6" width="12" height="12" rx="2"/></svg>`,
  trash: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7h16"/><path d="M10 11v6"/><path d="M14 11v6"/><path d="M6 7l1 13h10l1-13"/><path d="M9 7V4h6v3"/></svg>`,
  wrench: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M14.7 6.3a4 4 0 0 0-5.4 5.4L4 17v3h3l5.3-5.3a4 4 0 0 0 5.4-5.4l-2.6 2.6-2.4-2.4 2.6-2.6z"/></svg>`,
  refresh: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/></svg>`,
  clean: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M4 20l4-4"/><path d="M9 11l4 4"/><path d="M13.5 6.5l4 4"/><path d="M6 14l4-4 6 6-2 2-8 2z"/><path d="M14 6l2-2a2.8 2.8 0 0 1 4 4l-2 2"/></svg>`,
  external: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M14 4h6v6"/><path d="M20 4l-9 9"/><path d="M19 14v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h4"/></svg>`,
};

const state = {
  catalog: [],
  installed: [],
  catalogMeta: { sources: [], offline: false, fetchedAt: 0 },
  catalogSources: [],
  catalogLoading: false,
  catalogError: null,
  view: 'store',
  prevView: 'store',
  selectedId: null,
  search: '',
  installing: {},
  installProgress: {},
  uninstalling: null,
  launching: {},
  stopping: null,
  running: new Set(),
  runtimeStatus: null,
  runtimeBusy: false,
  runtimeProgress: null,
  appVersion: '',
  updateInfo: null,
  updateChecking: false,
  updateBusy: false,
  updateError: null,
  updateProgress: null,
  updateHandoff: false,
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

function showConfirm(title, message, confirmLabel = 'Confirm') {
  return new Promise((resolve) => {
    modalResolve = resolve;
    $('#modal-title').textContent = title;
    $('#modal-message').textContent = message;
    $('#modal-confirm').textContent = confirmLabel;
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

function renderBanner() {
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

function renderStore() {
  const grid = $('#game-grid');
  const empty = $('#empty-store');
  const emptyText = $('#empty-store-text');
  if (!grid || !empty) return;
  const installed = installedIds();
  const games = state.catalog.filter(matchesSearch);
  grid.innerHTML = games.map((game) => cardHtml(game, installed.has(game.id))).join('');
  const showEmpty = games.length === 0;
  empty.classList.toggle('hidden', !showEmpty);
  grid.classList.toggle('hidden', showEmpty);
  if (showEmpty && emptyText) {
    if (state.catalog.length === 0) {
      emptyText.textContent = state.catalogError
        ? `The catalog could not be loaded (${state.catalogError}). Use Refresh catalog to try again.`
        : 'The catalog is empty. Use Refresh catalog to fetch games.';
    } else {
      emptyText.textContent = `No games match “${state.search.trim()}”. Try a different search.`;
    }
  }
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
  const installed = findInstalled(game.id);
  const busyInstall = Boolean(state.installing[game.id]);
  const busyUninstall = state.uninstalling === game.id;
  const busyLaunch = Boolean(state.launching[game.id]);
  const busyStop = state.stopping === game.id;
  const gameRunning = Boolean(installed) && state.running.has(game.id);
  const busyGame = busyInstall || busyUninstall || busyLaunch || busyStop || gameRunning;
  const prog = state.installProgress[game.id] || null;
  const showProgress = busyInstall || Boolean(prog);

  let actions = '';
  if (installed) {
    const mainButton = gameRunning
      ? `<button class="btn stop" data-action="close" type="button" ${busyStop ? 'disabled' : ''}>
          ${busyStop ? '<span class="btn-spinner"></span><span>Closing…</span>' : `${icons.stop}<span>Close game</span>`}
        </button>`
      : `<button class="btn play" data-action="play" type="button" ${busyUninstall || busyLaunch || busyStop ? 'disabled' : ''}>
          ${busyLaunch ? '<span class="btn-spinner"></span><span>Launching…</span>' : `${icons.play}<span>Play</span>`}
        </button>`;
    actions = `
      ${mainButton}
      <button class="btn ghost" data-action="repair" type="button" ${busyGame ? 'disabled' : ''}>
        ${busyInstall ? '<span class="btn-spinner"></span><span>Repairing…</span>' : `${icons.wrench}<span>Repair</span>`}
      </button>
      <button class="btn danger" data-action="uninstall" type="button" ${busyGame ? 'disabled' : ''}>
        ${busyUninstall ? '<span class="btn-spinner"></span><span>Removing…</span>' : `${icons.trash}<span>Uninstall</span>`}
      </button>`;
  } else {
    actions = `
      <button class="btn primary" data-action="install" type="button" ${busyInstall ? 'disabled' : ''}>
        ${busyInstall ? '<span class="btn-spinner"></span><span>Installing…</span>' : `${icons.install}<span>Install game</span>`}
      </button>`;
  }

  const badges = [];
  if (installed) badges.push('<span class="badge success">Installed</span>');
  if (installed && installed.runtime_version) {
    badges.push(`<span class="badge">Chromium ${esc(installed.runtime_version)}</span>`);
  }
  badges.push('<span class="badge accent">WebGPU</span>');
  badges.push('<span class="badge">Discrete GPU</span>');

  const runtimeText = installed
    ? installed.runtime_version
    : state.runtimeStatus?.latest_version
      ? `Will install ${state.runtimeStatus.latest_version}`
      : 'Latest stable on install';
  const installedDate = installed ? formatDate(installed.installed_at) : '';
  const detailPreview = hasText(game.preview)
    ? `<img src="${attr(game.preview)}" alt="${attr(game.name)} preview" />`
    : '';

  container.innerHTML = `<div class="detail">
    <div class="detail-hero">
      <div class="media-fallback large" aria-hidden="true"><span>${esc(initialOf(game.name))}</span></div>
      ${detailPreview}
    </div>
    <div class="detail-overview">
      ${iconBoxHtml(game, 'detail-icon')}
      <div class="detail-title">
        <h1>${esc(game.name)}</h1>
        <div class="detail-badges">${badges.join('')}</div>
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
    <div class="facts">
      <div class="fact">
        <div class="fact-label">Source</div>
        <div class="fact-value">${esc(hostnameOf(game.url))}<small>${esc(game.url)}</small></div>
      </div>
      <div class="fact">
        <div class="fact-label">Chromium runtime</div>
        <div class="fact-value">${esc(runtimeText)}<small>${installed ? 'Stored inside the game folder' : 'Chrome for Testing stable'}</small></div>
      </div>
      <div class="fact">
        <div class="fact-label">Graphics</div>
        <div class="fact-value">WebGPU · Discrete GPU<small>High-performance adapter requested at launch</small></div>
      </div>
      <div class="fact">
        <div class="fact-label">Game profile</div>
        <div class="fact-value">${installed ? 'Private profile ready' : 'Isolated per game'}<small>${installed && installedDate ? `Installed ${installedDate}` : 'Stored under your user app data'}</small></div>
      </div>
    </div>
    <p class="detail-note">Launching opens ${esc(game.name)} in a dedicated Chromium app window. Game data and profile data stay inside the game's own folder. ${installed ? 'Shortcuts are created on your desktop and in your app menu / Start Menu.' : ''}</p>
  </div>`;

  if (showProgress) updateInstallProgressUI();
}

function updateInstallProgressUI() {
  const panel = document.getElementById('install-progress');
  if (!panel) return;
  const id = state.selectedId;
  const game = findGame(id) || findInstalled(id);
  const p = state.installProgress[id] || null;
  const show = Boolean(state.installing[id]) || Boolean(p);
  panel.classList.toggle('hidden', !show);
  if (!show || !p) return;
  const label = document.getElementById('install-progress-label');
  const detail = document.getElementById('install-progress-detail');
  const bar = document.getElementById('install-progress-bar');
  const fill = document.getElementById('install-progress-fill');
  if (!label || !detail || !bar || !fill) return;
  label.textContent = progressLabel(p, game);
  const pct = progressPercent(p);
  if (pct == null) {
    bar.classList.add('indeterminate');
    fill.style.width = '';
    detail.textContent = p.stage === 'downloading' ? formatBytes(p.downloaded) : '';
  } else {
    bar.classList.remove('indeterminate');
    fill.style.width = `${pct}%`;
    detail.textContent = `${pct}% · ${formatBytes(p.downloaded)} / ${formatBytes(p.total)}`;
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
    else if (st.latest_version) statusTags += '<span class="tag success">Up to date</span>';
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
              <button class="btn ghost small" data-remove-runtime="${attr(v.version)}" type="button" ${
                inUse || state.runtimeBusy ? 'disabled' : ''
              } title="${inUse ? 'Uninstall or update the games using this runtime first' : 'Remove this cached runtime'}">
                ${icons.trash}<span>Remove</span>
              </button>
            </div>
          </div>`;
        })
        .join('')
    : '<div class="muted">No Chromium runtimes are cached yet. The runtime is downloaded automatically the first time you install a game.</div>';

  const catalogLine = state.catalogMeta.fetchedAt
    ? `Last fetched ${timeAgo(state.catalogMeta.fetchedAt)}${state.catalogMeta.offline ? ' (cached copy)' : ''}`
    : 'Not fetched yet';

  const update = state.updateInfo;
  let updateTags = '';
  if (state.updateChecking) {
    updateTags = '<span class="tag">Checking GitHub…</span>';
  } else if (update) {
    updateTags = `<span class="tag">Installed: ${esc(update.current_version)}</span>`;
    if (update.available) {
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
    <p>Manage the game catalog, Chromium runtimes, and local storage.</p>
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

      <div class="panel">
        <h3>Storage</h3>
        <code>${esc(st?.data_dir || '')}</code>
        <div class="stats-row">
          <div class="stat-box"><div class="stat-label">Installed</div><div class="stat-value">${state.installed.length}</div></div>
          <div class="stat-box"><div class="stat-label">Cached runtimes</div><div class="stat-value">${cached.length}</div></div>
          <div class="stat-box"><div class="stat-label">Runtime cache</div><div class="stat-value">${formatBytes(totalCache)}</div></div>
        </div>
      </div>

      <div class="panel wide">
        <h3>Chromium runtime</h3>
        <div class="runtime-status-line">${statusTags}</div>
        ${runtimeError}
        <p>Chrome for Testing is downloaded once into a shared cache and hard-linked into each game folder. When a newer stable version is available, installed games are relinked automatically and old cached versions are cleaned up.</p>
        <div class="runtime-list">${rows}</div>
        <div class="row">
          <button id="check-runtime-btn" class="btn ghost small" type="button" ${state.runtimeBusy ? 'disabled' : ''}>
            ${state.runtimeBusy ? '<span class="btn-spinner"></span><span>Checking…</span>' : `${icons.refresh}<span>Check &amp; update</span>`}
          </button>
          <button id="clean-runtime-btn" class="btn ghost small" type="button" ${!removable || state.runtimeBusy ? 'disabled' : ''}>
            ${icons.clean}<span>Clean unused cache</span>
          </button>
        </div>
      </div>

      <div class="panel wide">
        <h3>Updater</h3>
        <div class="runtime-status-line">${updateTags}</div>
        ${
          state.updateError && !state.updateChecking
            ? `<p class="muted" style="margin:8px 0 0">${esc(state.updateError)}</p>`
            : ''
        }
        ${updateNotes}
        <p>Checks GitHub releases for a newer WebGames Store. On Linux the new AppImage is downloaded and started, then this window closes. On Windows the installer runs and reopens the app.</p>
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
            ${icons.install}<span>${state.updateBusy ? 'Updating…' : 'Download &amp; restart'}</span>
          </button>
        </div>
      </div>

      <div class="panel wide">
        <h3>About</h3>
        <p>WebGames Store ${esc(state.appVersion || '0.1.0')} · MIT License · Built with Rust and Tauri. Catalog entries are fetched from the repository on GitHub.</p>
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
  const checkBtn = document.getElementById('check-runtime-btn');
  if (checkBtn) checkBtn.addEventListener('click', () => runRuntimeUpdate(false));
  const cleanBtn = document.getElementById('clean-runtime-btn');
  if (cleanBtn) cleanBtn.addEventListener('click', cleanRuntimeCache);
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
  updateStatusChip();
  renderBanner();
  if (state.view === 'store') renderStore();
  else if (state.view === 'library') renderLibrary();
  else if (state.view === 'detail') renderDetail();
  else if (state.view === 'settings') renderSettings();
}

/* ----------------------------- Navigation ---------------------------- */

function scrollMainTop() {
  const main = $('#main-scroll');
  if (main) main.scrollTop = 0;
}

function navigate(view) {
  if (!['store', 'library', 'settings'].includes(view)) return;
  state.view = view;
  state.prevView = view;
  state.selectedId = null;
  render();
  scrollMainTop();
}

function openDetail(id) {
  if (state.view !== 'detail') state.prevView = state.view;
  state.view = 'detail';
  state.selectedId = id;
  render();
  scrollMainTop();
}

function goBack() {
  state.view = state.prevView || 'store';
  state.selectedId = null;
  render();
  scrollMainTop();
}

/* ------------------------------ Actions ------------------------------ */

function renderAfterBackgroundRefresh() {
  updateCounts();
  updateStatusChip();
  renderBanner();
  // Keep the Settings form (and whatever the user is typing) untouched.
  if (state.view !== 'settings') render();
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
    state.catalog = res.games || [];
    state.catalogMeta = {
      sources: res.sources || [],
      offline: Boolean(res.offline),
      fetchedAt: res.fetched_at || 0,
    };
    state.catalogSources = state.catalogMeta.sources;
    state.catalogError = null;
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
}

/// Show the cached catalog immediately; the network refresh happens later.
async function loadCachedCatalog() {
  try {
    const res = await invoke('load_cached_catalog');
    if (!res) return;
    state.catalog = res.games || [];
    state.catalogMeta = {
      sources: res.sources || state.catalogSources,
      offline: false,
      fetchedAt: res.fetched_at || 0,
    };
  } catch (error) {
    console.error(error);
  }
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

async function refreshRuntimeStatus() {
  try {
    state.runtimeStatus = await invoke('get_runtime_status');
  } catch (error) {
    console.error(error);
  }
}

async function runRuntimeUpdate(auto = false) {
  if (state.runtimeBusy) return;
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
      } else {
        toast('Chromium runtime is up to date', 'success');
      }
    }
  } catch (error) {
    if (!auto) toast(prettyError(error), 'error');
  } finally {
    state.runtimeBusy = false;
    state.runtimeProgress = null;
    render();
  }
}

async function installGame(id) {
  if (state.installing[id]) return;
  const repairing = Boolean(findInstalled(id));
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
    toast(repairing ? `${game.name} repaired` : `${game.name} installed`, 'success');
    await refreshRuntimeStatus();
  } catch (error) {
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
    await invoke('launch_game', { gameId: id });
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
    if (silent && state.updateInfo.available) {
      toast(`WebGames Store ${state.updateInfo.latest_version} is available in Settings`, 'info', 5000);
    }
  } catch (error) {
    state.updateError = prettyError(error);
    if (!silent) toast(state.updateError, 'error', 6000);
  } finally {
    state.updateChecking = false;
    if (state.view === 'settings') renderSettings();
  }
}

async function installUpdate() {
  if (state.updateBusy) return;
  const info = state.updateInfo;
  if (!info?.available) return;
  const confirmed = await showConfirm(
    `Update to WebGames Store ${info.latest_version}?`,
    'The update downloads in the background. When it is ready the store restarts on the new version.',
    'Update & restart'
  );
  if (!confirmed) return;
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
  renderSettings();
  try {
    await invoke('install_update');
    // The backend restarts the app, so this only runs if the process is
    // still alive while the new one starts.
    toast('Update ready. Restarting…', 'success', 6000);
  } catch (error) {
    // Once the new version has been handed off the backend exits, which can
    // close the IPC channel. That is success, not a failure.
    if (state.updateHandoff) {
      toast('Update ready. Restarting…', 'success', 6000);
      return;
    }
    state.updateError = prettyError(error);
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

  $('#view-detail')?.addEventListener('click', (event) => {
    const btn = event.target.closest('[data-action]');
    if (!btn || btn.disabled) return;
    const id = state.selectedId;
    if (!id) return;
    const action = btn.dataset.action;
    if (action === 'install' || action === 'repair') installGame(id);
    else if (action === 'play') launchGame(id);
    else if (action === 'close') closeGame(id);
    else if (action === 'uninstall') uninstallGame(id);
  });

  document.addEventListener('error', (event) => {
    if (event.target && event.target.tagName === 'IMG') {
      event.target.classList.add('img-failed');
    }
  }, true);

  $('#modal-cancel')?.addEventListener('click', () => closeModal(false));
  $('#modal-confirm')?.addEventListener('click', () => closeModal(true));
  $('#modal')?.addEventListener('click', (event) => {
    if (event.target.id === 'modal') closeModal(false);
  });
  document.addEventListener('keydown', (event) => {
    const modalOpen = !$('#modal').classList.contains('hidden');
    if (!modalOpen) return;
    if (event.key === 'Escape') closeModal(false);
    if (event.key === 'Enter') closeModal(true);
  });
}

async function init() {
  bindEvents();
  try {
    await listen('store-progress', (event) => {
      handleProgress(event.payload);
    });
  } catch (error) {
    console.error('Failed to listen for progress events', error);
  }
  render();
  await fetchCatalogSources();
  // Show the cached catalog instantly, then refresh it in the background.
  await Promise.all([fetchInstalled(), fetchAppVersion(), loadCachedCatalog(), refreshRunningGames()]);
  render();
  fetchCatalog(false, true);
  checkForUpdate(true);
  runRuntimeUpdate(true);
  setInterval(refreshRunningGames, 1000);
  window.addEventListener('focus', refreshRunningGames);
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) refreshRunningGames();
  });
}

window.addEventListener('DOMContentLoaded', init);
