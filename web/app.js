/* ============================================================================
   Camoufox Manager — Vanilla ES2022 Frontend Controller
   Zero external dependencies · Embedded via rust-embed · Strict XSS escaping
   ============================================================================ */

(() => {
  'use strict';

  // ==================== AUTH & API CLIENT ====================

  const authMeta = document.querySelector('meta[name="auth-token"]');
  const AUTH_TOKEN_RAW = authMeta ? (authMeta.getAttribute('content') || '').trim() : '';
  const AUTH_TOKEN = AUTH_TOKEN_RAW && AUTH_TOKEN_RAW !== '__AUTH_TOKEN__' ? AUTH_TOKEN_RAW : '';

  const DEBUG_PREFS_KEY = 'camoufox_manager_debug_prefs_v1';

  const VIEW_META = {
    profiles: {
      title: 'Quản lý Profiles',
      subtitle: 'Dual-Engine Camoucat (Firefox) & fingerprint-chromium · Local Proxy Relay',
    },
    proxies: {
      title: 'Kho Proxy & GeoIP Checker',
      subtitle: 'Hỗ trợ HTTP/HTTPS/SOCKS5 có User/Pass qua Local Proxy Relay — không bật popup đăng nhập',
    },
    sync: {
      title: 'Synchronizer & Window Tiler',
      subtitle: 'Xếp lưới cửa sổ đa nền tảng & Đồng bộ thao tác Master → Slaves kèm Random Jitter',
    },
    cores: {
      title: 'Quản lý Browser Cores',
      subtitle: 'Cập nhật tự động Camoucat (Firefox) & fingerprint-chromium · SHA-256 & Smart UA Sync',
    },
    backups: {
      title: 'Backup & Restore',
      subtitle: 'SQLite VACUUM INTO · Lọc Cache nhẹ 70–90% · AES-256-GCM & Cross-OS Cookies Bundle',
    },
    mcp: {
      title: 'MCP, API & Diagnostics',
      subtitle: 'Cấu hình Antigravity / Codex / Claude Code, Cài đặt hệ thống & Nhật ký chẩn đoán AI',
    },
  };

  const state = {
    activeView: 'profiles',
    profiles: [],
    profilesSig: '',
    pendingProfileFingerprint: null,
    proxies: [],
    cores: { camoucat: null, chromium: null },
    monitorsData: null,
    syncStatus: null,
    backups: [],
    settings: {
      auto_update_cores: false,
      auto_backup_enabled: false,
      auto_sync_geoip_on_launch: false,
      auto_backup_keep: 5,
      default_grid_cols: 2,
      default_grid_rows: 2,
      default_grid_gap: 8,
      default_jitter_min_ms: 50,
      default_jitter_max_ms: 250,
      default_click_jitter_px: 3,
      bind_port: 8765,
    },
    mcpConfig: null,
    mcpTokenRevealed: false,
    diagnostics: null,

    // UI filters & selections
    profileSearch: '',
    profileEngineFilter: 'all',
    profileGroupFilter: 'all',
    selectedProfileIds: new Set(),
    busyProfiles: new Set(),

    proxySearch: '',
    proxyStatusFilter: 'all',
    selectedProxyIds: new Set(),
    checkingProxies: new Set(),

    tilerSelectedIds: new Set(),
    tilerSelectionInitialized: false,
    syncSelectedSlaves: new Set(),
    syncLaunchIds: new Set(),
    backupSelectedIds: new Set(),
    installingCores: new Set(),
    activatingCores: new Set(),
    arrangingWindows: false,
    bulkBusy: false,
    savingSettings: false,
    savingProfile: false,
    importingCookies: false,
    restoringBackup: false,
    restoreTargetEncrypted: false,
    profProxyMode: 'direct',

    diagLogLevel: 'ALL',
    diagLogSearch: '',

    // Active timers & modal context
    pollTimer: null,
    pollingProfiles: false,
    coreTaskTimers: {},
    cookiesProfileId: null,
    confirmCallback: null,
    debugPrefs: loadDebugPrefs(),
  };

  function loadDebugPrefs() {
    try {
      const raw = localStorage.getItem(DEBUG_PREFS_KEY);
      return raw ? JSON.parse(raw) : {};
    } catch {
      return {};
    }
  }

  function saveDebugPref(profileId, enabled) {
    if (!profileId) return;
    if (enabled) {
      state.debugPrefs[profileId] = true;
    } else {
      delete state.debugPrefs[profileId];
    }
    try {
      localStorage.setItem(DEBUG_PREFS_KEY, JSON.stringify(state.debugPrefs));
    } catch {
      // Ignore storage quota errors
    }
  }

  function $(id) {
    return document.getElementById(id);
  }

  function parseNonNegInt(raw, fallback) {
    if (raw === null || raw === undefined) return fallback;
    const trimmed = String(raw).trim();
    if (trimmed === '') return fallback;
    const n = Number(trimmed);
    return Number.isFinite(n) ? Math.max(0, Math.trunc(n)) : fallback;
  }

  function escapeHtml(value) {
    if (value === null || value === undefined) return '';
    return String(value)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function formatBytes(bytes) {
    const n = Number(bytes);
    if (!Number.isFinite(n) || n <= 0) return '0 B';
    const units = ['B', 'KB', 'MB', 'GB', 'TB'];
    const idx = Math.min(Math.floor(Math.log(n) / Math.log(1024)), units.length - 1);
    const val = n / Math.pow(1024, idx);
    return `${val >= 100 || idx === 0 ? val.toFixed(0) : val.toFixed(1)} ${units[idx]}`;
  }

  function formatDateTime(iso) {
    if (!iso) return '—';
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return String(iso);
    return d.toLocaleString('vi-VN', {
      year: 'numeric',
      month: '2-digit',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
    });
  }

  function setConnectionStatus(online, note) {
    const dot = $('server-status-dot');
    const txt = $('server-status-text');
    if (!dot || !txt) return;
    if (online) {
      dot.className = 'status-dot dot-emerald pulse';
      txt.textContent = 'Local API Connected';
    } else {
      dot.className = 'status-dot dot-rose';
      txt.textContent = note || 'Mất kết nối API';
    }
  }

  function showGlobalError(msg) {
    const banner = $('global-error-banner');
    const text = $('global-error-text');
    if (!banner || !text) return;
    text.textContent = msg;
    banner.classList.remove('hidden');
  }

  function hideGlobalError() {
    const banner = $('global-error-banner');
    if (banner) banner.classList.add('hidden');
  }

  function showToast(message, type = 'info', durationMs = 3600) {
    const container = $('toast-container');
    if (!container) return;
    const el = document.createElement('div');
    el.className = `toast toast-${type}`;
    el.innerHTML = `
      <span>${escapeHtml(message)}</span>
      <button type="button" class="btn-icon-xs" aria-label="Đóng">✕</button>
    `;
    const closeBtn = el.querySelector('button');
    const remove = () => {
      if (el.parentNode) el.parentNode.removeChild(el);
    };
    closeBtn.addEventListener('click', remove);
    container.appendChild(el);
    if (durationMs > 0) {
      window.setTimeout(remove, durationMs);
    }
  }

  async function copyToClipboard(text, successMsg = 'Đã sao chép vào clipboard') {
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        await navigator.clipboard.writeText(text);
      } else {
        const ta = document.createElement('textarea');
        ta.value = text;
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        document.execCommand('copy');
        document.body.removeChild(ta);
      }
      showToast(successMsg, 'success');
    } catch (err) {
      showToast(`Không thể sao chép: ${err.message}`, 'error');
    }
  }

  async function apiFetch(path, options = {}) {
    const { method = 'GET', body, silent = false } = options;
    const headers = {
      Accept: 'application/json',
    };
    if (AUTH_TOKEN) {
      headers.Authorization = `Bearer ${AUTH_TOKEN}`;
    }
    const fetchOpts = { method, headers };
    if (body !== undefined) {
      headers['Content-Type'] = 'application/json';
      fetchOpts.body = JSON.stringify(body);
    }

    let res;
    try {
      res = await fetch(path, fetchOpts);
    } catch (networkErr) {
      setConnectionStatus(false, 'API Offline');
      if (!silent) {
        showGlobalError(`Không thể kết nối tới backend cục bộ (${path}): ${networkErr.message}`);
      }
      throw new Error(`Lỗi mạng: ${networkErr.message}`);
    }

    setConnectionStatus(true);
    if (!silent) hideGlobalError();

    const contentType = res.headers.get('content-type') || '';
    const isJson = contentType.includes('application/json');
    const payload = isJson ? await res.json().catch(() => null) : await res.text().catch(() => '');

    if (!res.ok) {
      let errMsg = `HTTP ${res.status}`;
      if (payload && typeof payload === 'object') {
        errMsg = payload.error || payload.message || payload.detail || JSON.stringify(payload);
      } else if (typeof payload === 'string' && payload.trim()) {
        errMsg = payload.trim();
      }
      throw new Error(errMsg);
    }

    return payload;
  }

  // ==================== DATA NORMALIZERS ====================
  // Flexible mappers guarantee clean rendering with exact canonical Rust snake_case fields.

  function normalizeProfile(raw) {
    const p = raw && raw.profile ? { ...raw.profile, ...raw } : { ...(raw || {}) };
    let tags = [];
    if (Array.isArray(p.tags)) {
      tags = p.tags.map(String).filter(Boolean);
    } else if (typeof p.tags_json === 'string' && p.tags_json.trim()) {
      try {
        const parsed = JSON.parse(p.tags_json);
        if (Array.isArray(parsed)) tags = parsed.map(String).filter(Boolean);
      } catch {
        tags = p.tags_json.split(',').map((s) => s.trim()).filter(Boolean);
      }
    }

    let fpObj = null;
    if (p.fingerprint && typeof p.fingerprint === 'object') {
      fpObj = p.fingerprint;
    } else if (typeof p.fingerprint_json === 'string' && p.fingerprint_json.trim()) {
      try {
        fpObj = JSON.parse(p.fingerprint_json);
      } catch {
        fpObj = null;
      }
    }

    const statusStr = String(p.status || '').toLowerCase();
    const isRunning = Boolean(p.running || p.is_running || statusStr === 'running' || (p.pid && p.pid > 0 && statusStr !== 'stopped'));

    return {
      id: String(p.id || ''),
      name: String(p.name || 'Unnamed Profile'),
      engine: String(p.engine || 'camoucat').toLowerCase() === 'chromium' ? 'chromium' : 'camoucat',
      os_target: String(p.os_target || p.os || 'windows').toLowerCase(),
      group_name: p.group_name || p.group || '',
      tags,
      proxy_id: p.proxy_id || null,
      proxy_summary: p.proxy_summary || p.proxy || null,
      core_policy: String(p.core_policy || 'auto').toLowerCase() === 'pin' ? 'pin' : 'auto',
      pinned_core_version: p.pinned_core_version || p.core_version || null,
      effective_core_version: p.effective_core_version || p.resolved_core_version || null,
      notes: String(p.notes || ''),
      fingerprint: fpObj,
      fingerprint_json: typeof p.fingerprint_json === 'string'
        ? p.fingerprint_json
        : (fpObj ? JSON.stringify(fpObj, null, 2) : ''),
      running: isRunning,
      pid: p.pid || null,
      relay_port: p.relay_port || null,
      debug_port: p.debug_port || null,
      debug_enabled: Boolean(p.debug_enabled || (p.debug_port && p.debug_port > 0)),
      enable_debug_default: p.enable_debug_default !== undefined
        ? Boolean(p.enable_debug_default)
        : Boolean(state.debugPrefs[p.id]),
      created_at: p.created_at || null,
      updated_at: p.updated_at || null,
    };
  }

  function normalizeProxy(raw) {
    const p = raw || {};
    const status = String(p.status || 'unchecked').toLowerCase();
    return {
      id: String(p.id || ''),
      protocol: String(p.protocol || 'http').toLowerCase(),
      host: String(p.host || ''),
      port: Number(p.port || 0),
      username: p.username || '',
      has_auth: Boolean(p.has_auth || (p.username && String(p.username).length > 0)),
      status: status === 'live' || status === 'dead' ? status : 'unchecked',
      exit_ip: p.exit_ip || '',
      country: p.country || '',
      region: p.region || '',
      city: p.city || '',
      timezone: p.timezone || '',
      latency_ms: p.latency_ms !== undefined && p.latency_ms !== null ? Number(p.latency_ms) : null,
      last_checked_at: p.last_checked_at || null,
    };
  }

  function normalizeCoresResponse(data) {
    const result = {
      camoucat: { engine: 'camoucat', active_version: null, latest_remote: null, latest_remote_version: null, update_available: false, installed: [] },
      chromium: { engine: 'chromium', active_version: null, latest_remote: null, latest_remote_version: null, update_available: false, installed: [] },
    };
    if (!data || typeof data !== 'object') return result;

    if (data.camoucat || data.chromium) {
      for (const eng of ['camoucat', 'chromium']) {
        if (data[eng]) {
          const item = data[eng];
          const installed = Array.isArray(item.installed) ? item.installed : (Array.isArray(item.versions) ? item.versions : []);
          const activeFromList = installed.find((v) => v.is_active)?.version || null;
          const latestRemote = item.latest_remote && typeof item.latest_remote === 'object' ? item.latest_remote : null;
          result[eng] = {
            engine: eng,
            active_version: item.active_version || activeFromList,
            latest_remote: latestRemote,
            latest_remote_version: latestRemote?.version || item.latest_remote_version || item.latest_version || null,
            latest_release_url: latestRemote?.download_url || item.latest_release_url || null,
            update_available: Boolean(item.update_available),
            installed,
          };
        }
      }
      return result;
    }

    // Fallback: flat array or { installed: [...], versions: [...] }
    const list = Array.isArray(data) ? data : (data.installed || data.versions || []);
    if (Array.isArray(list)) {
      for (const v of list) {
        const eng = String(v.engine || '').toLowerCase() === 'chromium' ? 'chromium' : 'camoucat';
        result[eng].installed.push(v);
        if (v.is_active) result[eng].active_version = v.version;
      }
    }
    if (data.latest && typeof data.latest === 'object') {
      if (data.latest.camoucat) result.camoucat.latest_remote_version = data.latest.camoucat;
      if (data.latest.chromium) result.chromium.latest_remote_version = data.latest.chromium;
    }
    return result;
  }

  function findProxyForProfile(profile) {
    if (profile.proxy_summary && profile.proxy_summary.host) return normalizeProxy(profile.proxy_summary);
    if (!profile.proxy_id) return null;
    return state.proxies.find((px) => px.id === profile.proxy_id) || null;
  }

  // ==================== MODAL HELPERS ====================

  function openModal(id) {
    const el = $(id);
    if (!el) return;
    el.classList.remove('hidden');
  }

  function isModalBusy(id) {
    if (id === 'modal-profile') return state.savingProfile;
    if (id === 'modal-cookies') return state.importingCookies;
    if (id === 'modal-restore') return state.restoringBackup;
    return false;
  }

  function closeModal(id, force = false) {
    if (!force && isModalBusy(id)) return;
    const el = $(id);
    if (!el) return;
    el.classList.add('hidden');
    if (id === 'modal-profile') {
      state.pendingProfileFingerprint = null;
    } else if (id === 'modal-cookies') {
      state.cookiesProfileId = null;
    } else if (id === 'modal-confirm') {
      state.confirmCallback = null;
    }
  }

  function openConfirm({ title, message, confirmLabel = 'Xác nhận', onConfirm }) {
    $('modal-confirm-title').textContent = title || 'Xác nhận thao tác';
    $('modal-confirm-message').textContent = message || 'Bạn có chắc chắn muốn thực hiện thao tác này?';
    const btn = $('btn-modal-confirm-ok');
    btn.textContent = confirmLabel;
    state.confirmCallback = onConfirm;
    openModal('modal-confirm');
  }

  // ==================== NAVIGATION & TOPBAR ====================

  function switchView(viewName) {
    if (!VIEW_META[viewName]) return;
    state.activeView = viewName;

    document.querySelectorAll('.nav-item').forEach((btn) => {
      btn.classList.toggle('active', btn.dataset.view === viewName);
    });
    document.querySelectorAll('.view').forEach((sec) => {
      sec.classList.toggle('active', sec.id === `view-${viewName}`);
    });

    $('page-title').textContent = VIEW_META[viewName].title;
    $('page-subtitle').textContent = VIEW_META[viewName].subtitle;

    // Close mobile sidebar
    $('sidebar').classList.remove('open');
    $('sidebar-backdrop').classList.remove('open');

    // Load data for active view
    refreshViewData(viewName);
    manageProfilesPolling();
  }

  async function refreshViewData(viewName) {
    switch (viewName) {
      case 'profiles':
        await Promise.allSettled([loadProfiles(), loadProxies(true), loadCores(true)]);
        break;
      case 'proxies':
        await loadProxies();
        break;
      case 'sync':
        await Promise.allSettled([loadProfiles(true), loadMonitors(), loadSyncStatus(), loadSettings(true)]);
        renderSyncAndTiler();
        break;
      case 'cores':
        await Promise.allSettled([loadCores(), loadSettings(true)]);
        break;
      case 'backups':
        await Promise.allSettled([loadBackups(), loadProfiles(true)]);
        renderBackupProfileList();
        break;
      case 'mcp':
        await Promise.allSettled([loadMcpConfig(), loadSettings(), loadDiagnostics()]);
        break;
      default:
        break;
    }
  }

  function manageProfilesPolling() {
    const pill = $('sidebar-poll-indicator');
    if (state.pollTimer) {
      clearInterval(state.pollTimer);
      state.pollTimer = null;
    }
    const shouldPoll =
      state.activeView === 'profiles' ||
      state.activeView === 'sync' ||
      Boolean(state.syncStatus && state.syncStatus.active);
    if (shouldPoll) {
      if (pill) pill.classList.remove('hidden');
      state.pollTimer = setInterval(() => {
        if (document.hidden) return;
        if (!state.pollingProfiles) {
          pollProfilesSilently();
        }
        if (state.activeView === 'sync' || Boolean(state.syncStatus && state.syncStatus.active)) {
          loadSyncStatus(true);
        }
      }, 3000);
    } else if (pill) {
      pill.classList.add('hidden');
    }
  }

  function updateGlobalCounters() {
    const total = state.profiles.length;
    const running = state.profiles.filter((p) => p.running).length;
    const liveProxies = state.proxies.filter((px) => px.status === 'live').length;

    $('topbar-running-count').textContent = String(running);
    $('topbar-total-count').textContent = String(total);
    $('topbar-proxy-live').textContent = String(liveProxies);
    $('nav-badge-profiles').textContent = `${running}/${total}`;
    $('nav-badge-proxies').textContent = String(state.proxies.length);

    const syncBadge = $('nav-badge-sync');
    if (state.syncStatus && state.syncStatus.active) {
      syncBadge.textContent = 'Sync';
      syncBadge.className = 'nav-badge nav-badge-active';
    } else {
      syncBadge.textContent = 'Idle';
      syncBadge.className = 'nav-badge nav-badge-idle';
    }

    const coreBadge = $('nav-badge-cores');
    const hasUpdate = Boolean(
      (state.cores.camoucat && state.cores.camoucat.update_available) ||
      (state.cores.chromium && state.cores.chromium.update_available)
    );
    coreBadge.classList.toggle('hidden', !hasUpdate);
  }

  // ==================== VIEW 1: PROFILES ====================

  async function loadProfiles(silent = false) {
    try {
      const data = await apiFetch('/api/profiles', { silent });
      const rawList = Array.isArray(data) ? data : (data?.profiles || data?.items || []);
      const normalized = rawList.map(normalizeProfile);
      const nextSig = JSON.stringify(normalized);
      state.profiles = normalized;

      // Prune stale selected IDs across all views (Profiles, Backup, Tiler, Sync)
      const validIds = new Set(normalized.map((p) => p.id));
      const runningIds = new Set(normalized.filter((p) => p.running).map((p) => p.id));
      const stoppedIds = new Set(normalized.filter((p) => !p.running).map((p) => p.id));
      for (const id of Array.from(state.selectedProfileIds)) {
        if (!validIds.has(id)) state.selectedProfileIds.delete(id);
      }
      for (const id of Array.from(state.backupSelectedIds)) {
        if (!validIds.has(id)) state.backupSelectedIds.delete(id);
      }
      for (const id of Array.from(state.tilerSelectedIds)) {
        if (!runningIds.has(id)) state.tilerSelectedIds.delete(id);
      }
      for (const id of Array.from(state.syncSelectedSlaves)) {
        if (!runningIds.has(id)) state.syncSelectedSlaves.delete(id);
      }
      for (const id of Array.from(state.syncLaunchIds)) {
        if (!stoppedIds.has(id)) state.syncLaunchIds.delete(id);
      }

      if (nextSig !== state.profilesSig || !silent) {
        state.profilesSig = nextSig;
        syncProfileGroupDropdown();
        renderProfilesTable();
      }
      updateGlobalCounters();
      if (state.activeView === 'sync') renderSyncAndTiler();
      if (state.activeView === 'backups') renderBackupProfileList();
    } catch (err) {
      if (!silent) showToast(`Không tải được profiles: ${err.message}`, 'error');
    }
  }

  async function pollProfilesSilently() {
    state.pollingProfiles = true;
    try {
      await loadProfiles(true);
    } finally {
      state.pollingProfiles = false;
    }
  }

  function syncProfileGroupDropdown() {
    const select = $('profile-group-filter');
    if (!select) return;
    const prev = state.profileGroupFilter;
    const groups = Array.from(new Set(state.profiles.map((p) => p.group_name).filter(Boolean))).sort();
    select.innerHTML = `<option value="all">Tất cả nhóm (${groups.length})</option>` +
      groups.map((g) => `<option value="${escapeHtml(g)}">${escapeHtml(g)}</option>`).join('');
    if (prev === 'all' || groups.includes(prev)) {
      select.value = prev;
    } else {
      state.profileGroupFilter = 'all';
      select.value = 'all';
    }
  }

  function getFilteredProfiles() {
    const q = state.profileSearch.trim().toLowerCase();
    return state.profiles.filter((p) => {
      if (state.profileEngineFilter !== 'all' && p.engine !== state.profileEngineFilter) return false;
      if (state.profileGroupFilter !== 'all' && p.group_name !== state.profileGroupFilter) return false;
      if (!q) return true;
      const px = findProxyForProfile(p);
      const hay = [
        p.name,
        p.notes,
        p.id,
        p.group_name,
        p.engine,
        p.os_target,
        ...(p.tags || []),
        px ? `${px.host}:${px.port} ${px.country} ${px.exit_ip}` : '',
      ].join(' ').toLowerCase();
      return hay.includes(q);
    });
  }

  function renderEngineBadge(engine) {
    if (engine === 'chromium') {
      return `<span class="badge badge-chrome" title="adryfish/fingerprint-chromium">
        <svg viewBox="0 0 16 16" fill="none" class="icon-xs"><circle cx="8" cy="8" r="6" stroke="currentColor" stroke-width="1.5"/><circle cx="8" cy="8" r="2.2" stroke="currentColor" stroke-width="1.4"/></svg>
        Chromium
      </span>`;
    }
    return `<span class="badge badge-firefox" title="Camoucat (Firefox Engine)">
      <svg viewBox="0 0 16 16" fill="none" class="icon-xs"><circle cx="8" cy="8" r="6" stroke="currentColor" stroke-width="1.5"/><path d="M5.5 6.8C6.3 5 8.8 4.8 10 5.8C11.4 7 11.4 9.5 9.8 10.6C8.3 11.6 6.2 11.1 5.4 9.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>
      Camoucat
    </span>`;
  }

  function renderOsBadge(os) {
    const map = {
      windows: { label: 'Win', cls: 'badge-indigo' },
      macos: { label: 'Mac', cls: 'badge-muted' },
      linux: { label: 'Linux', cls: 'badge-cyan' },
    };
    const info = map[os] || { label: os || 'Win', cls: 'badge-muted' };
    return `<span class="badge ${info.cls}">${escapeHtml(info.label)}</span>`;
  }

  function getVisibleSelectedProfileIds() {
    return getFilteredProfiles()
      .filter((p) => state.selectedProfileIds.has(p.id))
      .map((p) => p.id);
  }

  function syncBulkButtonsState() {
    document.querySelectorAll('[data-bulk-action]').forEach((btn) => {
      btn.disabled = state.bulkBusy;
    });
    const clearBtn = $('btn-bulk-clear');
    if (clearBtn) clearBtn.disabled = state.bulkBusy;
  }

  function renderProfilesTable() {
    const tbody = $('profiles-tbody');
    if (!tbody) return;
    const filtered = getFilteredProfiles();

    // Scope bulk bar count & visibility strictly to currently visible filtered rows
    const bulkBar = $('bulk-action-bar');
    const visibleSelectedIds = filtered
      .filter((p) => state.selectedProfileIds.has(p.id))
      .map((p) => p.id);
    const selectedCount = visibleSelectedIds.length;
    $('bulk-selected-count').textContent = String(selectedCount);
    bulkBar.classList.toggle('hidden', selectedCount === 0);
    syncBulkButtonsState();

    const selectAllCb = $('profiles-select-all');
    if (selectAllCb) {
      selectAllCb.checked = filtered.length > 0 && filtered.every((p) => state.selectedProfileIds.has(p.id));
    }

    if (filtered.length === 0) {
      const msg = state.profiles.length === 0
        ? 'Chưa có profile nào. Nhấn "+ Tạo Profile" để khởi tạo profile Camoucat hoặc Chromium đầu tiên.'
        : 'Không tìm thấy profile phù hợp với bộ lọc hiện tại.';
      tbody.innerHTML = `<tr><td colspan="9" class="empty-cell">${escapeHtml(msg)}</td></tr>`;
      return;
    }

    tbody.innerHTML = filtered.map((p) => {
      const checked = state.selectedProfileIds.has(p.id);
      const busy = state.busyProfiles.has(p.id);
      const px = findProxyForProfile(p);

      let proxyHtml = `<div class="proxy-cell"><span class="status-dot dot-muted"></span><span class="proxy-meta">Direct</span></div>`;
      if (px) {
        const dotCls = px.status === 'live' ? 'dot-emerald' : (px.status === 'dead' ? 'dot-rose' : 'dot-amber');
        const countryTag = px.country ? ` <span class="proxy-meta">(${escapeHtml(px.country)})</span>` : '';
        proxyHtml = `<div class="proxy-cell" title="${escapeHtml(`${px.protocol}://${px.host}:${px.port}`)}">
          <span class="status-dot ${dotCls}"></span>
          <span class="mono-xs">${escapeHtml(px.protocol.toUpperCase())} ${escapeHtml(px.host)}:${escapeHtml(px.port)}</span>${countryTag}
        </div>`;
      }

      const coreHtml = p.core_policy === 'pin'
        ? `<span class="badge badge-indigo mono-xs" title="Cố định phiên bản">Pin: ${escapeHtml(p.pinned_core_version || '?')}</span>`
        : `<span class="badge badge-cyan mono-xs" title="${escapeHtml(p.effective_core_version || 'Tự động dùng bản Active')}">Auto${p.effective_core_version ? ` · ${escapeHtml(p.effective_core_version)}` : ''}</span>`;

      const statusTitle = p.running
        ? `PID: ${p.pid || 'N/A'}${p.relay_port ? ` · Relay :${p.relay_port}` : ''}${p.debug_port ? ` · Debug :${p.debug_port}` : ''}`
        : 'Đã dừng';

      const statusHtml = p.running
        ? `<span class="badge badge-emerald" title="${escapeHtml(statusTitle)}"><span class="status-dot dot-emerald pulse"></span>Running</span>`
        : `<span class="badge badge-muted"><span class="status-dot dot-muted"></span>Stopped</span>`;

      const debugBadge = p.running && p.debug_enabled
        ? `<span class="badge badge-amber" title="Debug Port :${escapeHtml(p.debug_port || '')}">Debug</span>`
        : '';

      const groupTagsHtml = [
        p.group_name ? `<span class="group-pill">${escapeHtml(p.group_name)}</span>` : '',
        ...(p.tags || []).slice(0, 4).map((t) => `<span class="tag-pill">#${escapeHtml(t)}</span>`),
      ].filter(Boolean).join('') || '<span class="proxy-meta">—</span>';

      const launchStopBtn = p.running
        ? `<button type="button" class="btn btn-amber btn-xs" data-prof-action="stop" data-id="${escapeHtml(p.id)}" ${busy ? 'disabled' : ''}>${busy ? '...' : 'Dừng'}</button>`
        : `<button type="button" class="btn btn-emerald btn-xs" data-prof-action="launch" data-id="${escapeHtml(p.id)}" ${busy ? 'disabled' : ''}>${busy ? '...' : 'Mở'}</button>`;

      return `<tr class="${checked ? 'row-selected' : ''}" data-profile-id="${escapeHtml(p.id)}">
        <td class="col-check">
          <input type="checkbox" class="checkbox prof-row-check" data-id="${escapeHtml(p.id)}" ${checked ? 'checked' : ''} aria-label="Chọn ${escapeHtml(p.name)}">
        </td>
        <td>
          <div class="profile-cell">
            <div class="profile-name-row">
              <span class="profile-name">${escapeHtml(p.name)}</span>
              ${debugBadge}
            </div>
            ${p.notes ? `<span class="profile-notes" title="${escapeHtml(p.notes)}">${escapeHtml(p.notes)}</span>` : ''}
          </div>
        </td>
        <td>${renderEngineBadge(p.engine)}</td>
        <td>${renderOsBadge(p.os_target)}</td>
        <td><div class="tag-list">${groupTagsHtml}</div></td>
        <td>${proxyHtml}</td>
        <td>${coreHtml}</td>
        <td>${statusHtml}</td>
        <td class="col-actions">
          <div class="row-actions">
            ${launchStopBtn}
            <button type="button" class="btn-icon" title="Chỉnh sửa Profile" data-prof-action="edit" data-id="${escapeHtml(p.id)}">
              <svg viewBox="0 0 18 18" fill="none"><path d="M12.6 2.9L15.1 5.4L6.1 14.4H3.6V11.9L12.6 2.9Z" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/></svg>
            </button>
            <button type="button" class="btn-icon" title="Nhân bản (Clone)" data-prof-action="clone" data-id="${escapeHtml(p.id)}" ${busy ? 'disabled' : ''}>
              <svg viewBox="0 0 18 18" fill="none"><rect x="6" y="6" width="9" height="9" rx="1.6" stroke="currentColor" stroke-width="1.5"/><path d="M12 6V4.6A1.6 1.6 0 0 0 10.4 3H4.6A1.6 1.6 0 0 0 3 4.6V10.4A1.6 1.6 0 0 0 4.6 12H6" stroke="currentColor" stroke-width="1.5"/></svg>
            </button>
            <button type="button" class="btn-icon" title="Cookies Import / Export" data-prof-action="cookies" data-id="${escapeHtml(p.id)}">
              <svg viewBox="0 0 18 18" fill="none"><circle cx="9" cy="9" r="6.5" stroke="currentColor" stroke-width="1.5"/><circle cx="7" cy="7.2" r="0.9" fill="currentColor"/><circle cx="11.2" cy="8" r="0.9" fill="currentColor"/><circle cx="8.6" cy="11.4" r="0.9" fill="currentColor"/></svg>
            </button>
            <button type="button" class="btn-icon btn-icon-danger" title="Xóa Profile" data-prof-action="delete" data-id="${escapeHtml(p.id)}">
              <svg viewBox="0 0 18 18" fill="none"><path d="M3.5 5.2H14.5M7 5.2V3.5H11V5.2M5.2 5.2L5.8 14.5H12.2L12.8 5.2" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>
            </button>
          </div>
        </td>
      </tr>`;
    }).join('');
  }

  async function launchProfile(profileId, enableDebugOverride = null) {
    const prof = state.profiles.find((p) => p.id === profileId);
    const enableDebug = enableDebugOverride !== null
      ? Boolean(enableDebugOverride)
      : Boolean(prof && prof.enable_debug_default);

    state.busyProfiles.add(profileId);
    renderProfilesTable();
    try {
      const res = await apiFetch(`/api/profiles/${encodeURIComponent(profileId)}/launch`, {
        method: 'POST',
        body: { enable_debug: enableDebug },
      });
      const dbgNote = res && res.debug_port ? ` (Debug :${res.debug_port})` : '';
      showToast(`Đã khởi chạy "${prof ? prof.name : profileId}"${dbgNote}`, 'success');
      await loadProfiles();
    } catch (err) {
      showToast(`Lỗi mở profile: ${err.message}`, 'error', 5000);
    } finally {
      state.busyProfiles.delete(profileId);
      renderProfilesTable();
    }
  }

  async function stopProfile(profileId) {
    const prof = state.profiles.find((p) => p.id === profileId);
    state.busyProfiles.add(profileId);
    renderProfilesTable();
    try {
      await apiFetch(`/api/profiles/${encodeURIComponent(profileId)}/stop`, { method: 'POST' });
      showToast(`Đã dừng "${prof ? prof.name : profileId}"`, 'info');
      await loadProfiles();
    } catch (err) {
      showToast(`Lỗi dừng profile: ${err.message}`, 'error');
    } finally {
      state.busyProfiles.delete(profileId);
      renderProfilesTable();
    }
  }

  async function cloneProfile(profileId) {
    if (state.busyProfiles.has(profileId)) return;
    state.busyProfiles.add(profileId);
    renderProfilesTable();
    try {
      await apiFetch(`/api/profiles/${encodeURIComponent(profileId)}/clone`, { method: 'POST' });
      showToast('Đã nhân bản profile thành công', 'success');
      await loadProfiles();
    } catch (err) {
      showToast(`Lỗi nhân bản: ${err.message}`, 'error');
    } finally {
      state.busyProfiles.delete(profileId);
      renderProfilesTable();
    }
  }

  function confirmDeleteProfile(profileId) {
    const prof = state.profiles.find((p) => p.id === profileId);
    openConfirm({
      title: 'Xóa Profile',
      message: `Bạn có chắc muốn xóa vĩnh viễn profile "${prof ? prof.name : profileId}" cùng dữ liệu trình duyệt? Thao tác này không thể hoàn tác.`,
      confirmLabel: 'Xóa vĩnh viễn',
      onConfirm: async () => {
        try {
          await apiFetch(`/api/profiles/${encodeURIComponent(profileId)}`, { method: 'DELETE' });
          state.selectedProfileIds.delete(profileId);
          state.backupSelectedIds.delete(profileId);
          state.tilerSelectedIds.delete(profileId);
          state.syncSelectedSlaves.delete(profileId);
          state.syncLaunchIds.delete(profileId);
          if ($('prof-id').value.trim() === profileId) closeModal('modal-profile', true);
          if (state.cookiesProfileId === profileId) closeModal('modal-cookies', true);
          showToast('Đã xóa profile', 'success');
          await loadProfiles();
        } catch (err) {
          showToast(`Không thể xóa profile: ${err.message}`, 'error');
        }
      },
    });
  }

  async function executeBulkProfiles(action, extra = {}) {
    if (state.bulkBusy) return;
    const ids = getVisibleSelectedProfileIds();
    if (ids.length === 0) return;
    state.bulkBusy = true;
    syncBulkButtonsState();
    try {
      const res = await apiFetch('/api/profiles/bulk', {
        method: 'POST',
        body: {
          action,
          ids,
          proxy_id: extra.proxy_id ?? null,
          group_name: extra.group_name ?? null,
          enable_debug: Boolean(extra.enable_debug),
          confirm: action === 'delete',
        },
      });
      const actionLabels = {
        launch: 'mở hàng loạt',
        stop: 'dừng hàng loạt',
        assign_proxy: 'gán proxy',
        assign_group: 'gán nhóm',
        delete: 'xóa hàng loạt',
      };
      const errors = Array.isArray(res?.errors) ? res.errors : [];
      if (errors.length > 0) {
        const okCount = Array.isArray(res?.launched)
          ? res.launched.length
          : (res?.stopped ?? res?.updated ?? res?.deleted ?? 0);
        const detail = errors
          .slice(0, 2)
          .map((e) => (typeof e === 'string' ? e : (e.error || JSON.stringify(e))))
          .join('; ');
        if (okCount > 0) {
          showToast(
            `Đã ${actionLabels[action] || action} ${okCount}/${ids.length} profile (${errors.length} lỗi: ${detail})`,
            'warning',
            6000
          );
        } else {
          showToast(
            `Thao tác ${actionLabels[action] || action} thất bại (${errors.length} lỗi): ${detail}`,
            'error',
            6500
          );
        }
      } else {
        const count = Array.isArray(res?.launched)
          ? res.launched.length
          : (res?.stopped ?? res?.updated ?? res?.deleted ?? ids.length);
        showToast(`Đã ${actionLabels[action] || action} cho ${count} profile`, 'success');
      }
      if (action === 'delete') {
        ids.forEach((id) => {
          state.selectedProfileIds.delete(id);
          state.backupSelectedIds.delete(id);
          state.tilerSelectedIds.delete(id);
          state.syncSelectedSlaves.delete(id);
          state.syncLaunchIds.delete(id);
        });
      }
      await loadProfiles();
    } catch (err) {
      showToast(`Thao tác hàng loạt thất bại: ${err.message}`, 'error', 5000);
    } finally {
      state.bulkBusy = false;
      syncBulkButtonsState();
    }
  }

  function openBulkAssignModal(type) {
    if (state.bulkBusy) return;
    const count = getVisibleSelectedProfileIds().length;
    if (count === 0) return;
    $('bulk-assign-type').value = type;
    $('bulk-proxy-field').classList.toggle('hidden', type !== 'assign_proxy');
    $('bulk-group-field').classList.toggle('hidden', type !== 'assign_group');

    if (type === 'assign_proxy') {
      $('modal-bulk-title').textContent = 'Gán Proxy hàng loạt';
      $('bulk-assign-desc').textContent = `Chọn proxy áp dụng cho ${count} profile đã chọn.`;
      populateProxySelect($('bulk-proxy-select'), '');
    } else {
      $('modal-bulk-title').textContent = 'Gán Nhóm hàng loạt';
      $('bulk-assign-desc').textContent = `Nhập tên nhóm áp dụng cho ${count} profile đã chọn (để trống để bỏ nhóm).`;
      $('bulk-group-input').value = '';
    }
    openModal('modal-bulk-assign');
  }

  // ==================== PROFILE CREATE / EDIT MODAL ====================

  function populateProxySelect(selectEl, selectedId) {
    if (!selectEl) return;
    const opts = ['<option value="">Direct (Không dùng Proxy)</option>'];
    for (const px of state.proxies) {
      const st = px.status === 'live' ? '● Live' : (px.status === 'dead' ? '● Dead' : '○ Unchecked');
      const country = px.country ? ` [${px.country}]` : '';
      const label = `${px.protocol.toUpperCase()} ${px.host}:${px.port}${country} — ${st}`;
      opts.push(`<option value="${escapeHtml(px.id)}">${escapeHtml(label)}</option>`);
    }
    selectEl.innerHTML = opts.join('');
    selectEl.value = selectedId || '';
  }

  function detectHostOs() {
    const raw = String(
      state.diagnostics?.os ||
      state.monitorsData?.os ||
      navigator.userAgentData?.platform ||
      navigator.platform ||
      navigator.userAgent ||
      ''
    ).toLowerCase();
    if (raw.includes('mac') || raw.includes('darwin')) return 'macos';
    if (raw.includes('linux') || raw.includes('x11')) return 'linux';
    if (raw.includes('win')) return 'windows';
    return 'windows';
  }

  function hostOsDisplayName(os) {
    if (os === 'linux') return 'Linux';
    if (os === 'macos') return 'macOS';
    return 'Windows';
  }

  function setProfileProxyMode(mode) {
    const normalized = mode === 'saved' || mode === 'inline' ? mode : 'direct';
    state.profProxyMode = normalized;
    document.querySelectorAll('#prof-proxy-mode-group .segmented-btn').forEach((btn) => {
      btn.classList.toggle('active', btn.dataset.proxyMode === normalized);
    });
    $('prof-proxy-direct-hint').classList.toggle('hidden', normalized !== 'direct');
    $('prof-proxy-saved-wrap').classList.toggle('hidden', normalized !== 'saved');
    $('prof-proxy-inline-wrap').classList.toggle('hidden', normalized !== 'inline');
    $('prof-proxy-empty-hint').classList.toggle('hidden', normalized !== 'saved' || state.proxies.length > 0);
  }

  function updateCoreVersionSuggestions(engine) {
    const datalist = $('core-version-suggestions');
    if (!datalist) return;
    const info = state.cores[engine];
    const versions = (info && Array.isArray(info.installed)) ? info.installed.map((v) => v.version) : [];
    datalist.innerHTML = versions.map((v) => `<option value="${escapeHtml(v)}"></option>`).join('');
  }

  function openProfileModal(profile = null) {
    const isEdit = Boolean(profile);
    const hostOs = detectHostOs();
    $('prof-form-error').classList.add('hidden');
    $('modal-profile-title').textContent = isEdit ? `Chỉnh sửa: ${profile.name}` : 'Tạo Profile mới';
    $('prof-id').value = isEdit ? profile.id : '';
    $('prof-name').value = isEdit ? profile.name : '';
    $('prof-os').value = isEdit ? profile.os_target : hostOs;
    $('prof-os-host-hint').textContent = isEdit ? '' : `(Mặc định theo máy: ${hostOsDisplayName(hostOs)})`;
    $('prof-group').value = isEdit ? profile.group_name : '';
    $('prof-tags').value = isEdit ? (profile.tags || []).join(', ') : '';
    $('prof-notes').value = isEdit ? profile.notes : '';
    $('prof-enable-debug').checked = isEdit ? Boolean(profile.enable_debug_default) : false;

    state.pendingProfileFingerprint = null;
    const engineVal = isEdit ? profile.engine : 'camoucat';
    document.querySelectorAll('input[name="prof-engine"]').forEach((r) => {
      r.checked = r.value === engineVal;
      r.disabled = isEdit;
    });

    populateProxySelect($('prof-proxy'), isEdit ? profile.proxy_id : '');
    $('prof-proxy-saved-count').textContent = String(state.proxies.length);
    $('prof-proxy-inline').value = '';
    setProfileProxyMode(isEdit && profile.proxy_id ? 'saved' : 'direct');
    updateCoreVersionSuggestions(engineVal);

    const policy = isEdit ? profile.core_policy : 'auto';
    $('prof-core-policy').value = policy;
    $('prof-core-version').value = isEdit ? (profile.pinned_core_version || '') : '';
    $('prof-core-version').classList.toggle('hidden', policy !== 'pin');

    // Keep Fingerprint Preview JSON collapsed by default so modal stays compact
    const fpDetails = $('prof-fp-details');
    if (fpDetails) fpDetails.open = false;

    if (isEdit && profile.fingerprint) {
      $('prof-fp-json').value = JSON.stringify(profile.fingerprint, null, 2);
      $('prof-fp-hint').textContent = 'Nhấn "Random Fingerprint" để gọi Rust generator sinh bộ vân tay mới ngay lập tức.';
    } else if (isEdit && profile.fingerprint_json) {
      $('prof-fp-json').value = profile.fingerprint_json;
      $('prof-fp-hint').textContent = 'Nhấn "Random Fingerprint" để tạo bộ vân tay mới.';
    } else {
      $('prof-fp-json').value = JSON.stringify({
        note: 'Rust Fingerprint Generator sẽ tự động sinh thông số chuẩn khi lưu profile.',
        engine: engineVal,
        os_target: $('prof-os').value,
        seed_preview: Math.floor(Math.random() * 2147483647),
      }, null, 2);
      $('prof-fp-hint').textContent = 'Fingerprint thật (UA, WebGL, Screen, Fonts, Seed) được sinh thuần Rust khi lưu.';
    }

    openModal('modal-profile');
    window.setTimeout(() => $('prof-name').focus(), 60);
  }

  function invalidatePendingFingerprint() {
    const hadPending = state.pendingProfileFingerprint !== null;
    state.pendingProfileFingerprint = null;

    const id = $('prof-id').value.trim();
    const engineRadio = document.querySelector('input[name="prof-engine"]:checked');
    const engine = engineRadio ? engineRadio.value : 'camoucat';
    const os_target = $('prof-os').value;

    if (!id) {
      $('prof-fp-json').value = JSON.stringify({
        note: 'Rust Fingerprint Generator sẽ tự động sinh thông số chuẩn khi lưu profile.',
        engine,
        os_target,
        seed_preview: Math.floor(Math.random() * 2147483647),
      }, null, 2);
      $('prof-fp-hint').textContent = hadPending
        ? 'Cấu hình Engine/OS/Core/Proxy vừa đổi — bản xem trước cũ đã được hủy. Bấm "Ngẫu nhiên Fingerprint" để xem trước mới hoặc Lưu để tự sinh.'
        : 'Fingerprint thật (UA, WebGL, Screen, Fonts, Seed) được sinh thuần Rust khi lưu.';
      return;
    }

    const orig = state.profiles.find((p) => p.id === id);
    if (orig && orig.os_target === os_target && !hadPending && orig.fingerprint) {
      $('prof-fp-json').value = JSON.stringify(orig.fingerprint, null, 2);
      $('prof-fp-hint').textContent = 'Nhấn "Ngẫu nhiên Fingerprint" để gọi Rust generator sinh bộ vân tay mới ngay lập tức.';
    } else {
      $('prof-fp-json').value = JSON.stringify({
        note: 'Cấu hình OS/Core/Proxy vừa thay đổi — bấm "Ngẫu nhiên Fingerprint" để xem trước mới hoặc bấm "Lưu Profile" để Rust tự đồng bộ Fingerprint.',
        engine,
        os_target,
      }, null, 2);
      $('prof-fp-hint').textContent = 'Bản xem trước cũ đã bị hủy để tránh lệch OS/Engine. Bấm "Ngẫu nhiên Fingerprint" để xem trước mới hoặc bấm Lưu.';
    }
  }

  function isPendingFingerprintCompatible(fp, engine, osTarget) {
    if (!fp || typeof fp !== 'object') return false;
    if (String(fp.os || '').toLowerCase() !== String(osTarget || '').toLowerCase()) return false;
    if (engine === 'camoucat') return Boolean(fp.camoucat) && !fp.chromium;
    if (engine === 'chromium') return Boolean(fp.chromium) && !fp.camoucat;
    return true;
  }

  async function saveProfileForm(launchAfter = false) {
    if (state.savingProfile) return;
    const errBox = $('prof-form-error');
    errBox.classList.add('hidden');

    const id = $('prof-id').value.trim();
    const name = $('prof-name').value.trim();
    if (!name) {
      errBox.textContent = 'Vui lòng nhập tên Profile.';
      errBox.classList.remove('hidden');
      return;
    }

    const engineRadio = document.querySelector('input[name="prof-engine"]:checked');
    const engine = engineRadio ? engineRadio.value : 'camoucat';
    const os_target = $('prof-os').value;
    const group_name = $('prof-group').value.trim();
    const tags = $('prof-tags').value.split(',').map((s) => s.trim()).filter(Boolean);
    const proxyMode = state.profProxyMode;
    let proxy_id = null;
    const inlineProxyLine = $('prof-proxy-inline').value.trim();
    if (proxyMode === 'saved') {
      proxy_id = $('prof-proxy').value || null;
    } else if (proxyMode === 'inline' && !inlineProxyLine) {
      errBox.textContent = 'Vui lòng nhập chuỗi proxy (VD: host:port:user:pass hoặc socks5://user:pass@host:port) hoặc chuyển sang chế độ Direct.';
      errBox.classList.remove('hidden');
      $('prof-proxy-inline').focus();
      return;
    }
    const core_policy = $('prof-core-policy').value;
    const pinned_core_version = core_policy === 'pin' ? ($('prof-core-version').value.trim() || null) : null;
    const notes = $('prof-notes').value.trim();
    const enableDebug = $('prof-enable-debug').checked;

    if (core_policy === 'pin' && !pinned_core_version) {
      errBox.textContent = 'Khi chọn chế độ Pin Core, vui lòng nhập phiên bản Core cố định.';
      errBox.classList.remove('hidden');
      return;
    }

    const saveBtn = $('btn-save-profile');
    const launchBtn = $('btn-save-and-launch-profile');
    state.savingProfile = true;
    saveBtn.disabled = true;
    launchBtn.disabled = true;

    let createdInlineProxy = false;
    try {
      if (proxyMode === 'inline') {
        const proxyRes = await apiFetch('/api/proxies', {
          method: 'POST',
          body: { raw_lines: inlineProxyLine },
        });
        const createdList = Array.isArray(proxyRes?.proxies)
          ? proxyRes.proxies
          : (Array.isArray(proxyRes) ? proxyRes : []);
        const firstCreated = createdList[0];
        if (!firstCreated || !firstCreated.id) {
          const errDetail = Array.isArray(proxyRes?.errors) && proxyRes.errors.length > 0
            ? proxyRes.errors[0]
            : 'Chuỗi proxy không hợp lệ.';
          throw new Error(`Không thể thêm proxy mới: ${errDetail}`);
        }
        proxy_id = firstCreated.id;
        createdInlineProxy = true;
      }

      const payload = id
        ? {
            name,
            os_target,
            group_name,
            tags,
            proxy_id,
            core_policy,
            pinned_core_version,
            notes,
          }
        : {
            name,
            engine,
            os_target,
            group_name,
            tags,
            proxy_id,
            core_policy,
            pinned_core_version,
            notes,
          };

      if (state.pendingProfileFingerprint && isPendingFingerprintCompatible(state.pendingProfileFingerprint, engine, os_target)) {
        payload.fingerprint = state.pendingProfileFingerprint;
      } else {
        state.pendingProfileFingerprint = null;
      }

      const saved = id
        ? await apiFetch(`/api/profiles/${encodeURIComponent(id)}`, { method: 'PUT', body: payload })
        : await apiFetch('/api/profiles', { method: 'POST', body: payload });
      state.pendingProfileFingerprint = null;

      const savedId = (saved && (saved.id || saved.profile?.id)) || id;
      saveDebugPref(savedId, enableDebug);

      closeModal('modal-profile', true);
      showToast(id ? `Đã cập nhật profile "${name}"` : `Đã tạo profile "${name}"`, 'success');
      if (createdInlineProxy) {
        await Promise.allSettled([loadProfiles(), loadProxies(true)]);
      } else {
        await loadProfiles();
      }

      if (launchAfter && savedId) {
        await launchProfile(savedId, enableDebug);
      }
    } catch (err) {
      if (createdInlineProxy) {
        // Proxy was saved to library even if profile save failed — refresh & switch to saved mode to avoid duplicate creation on retry
        await loadProxies(true);
        populateProxySelect($('prof-proxy'), proxy_id);
        $('prof-proxy-saved-count').textContent = String(state.proxies.length);
        setProfileProxyMode('saved');
      }
      errBox.textContent = err.message;
      errBox.classList.remove('hidden');
    } finally {
      state.savingProfile = false;
      saveBtn.disabled = false;
      launchBtn.disabled = false;
    }
  }

  async function randomizeProfileFingerprint() {
    const engineRadio = document.querySelector('input[name="prof-engine"]:checked');
    const engine = engineRadio ? engineRadio.value : 'camoucat';
    const os_target = $('prof-os').value;
    const core_policy = $('prof-core-policy').value || 'auto';
    const pinned_core_version = core_policy === 'pin' ? ($('prof-core-version').value.trim() || null) : null;
    const proxy_id = state.profProxyMode === 'saved' ? ($('prof-proxy').value || null) : null;

    const btn = $('btn-randomize-fp');
    btn.disabled = true;
    try {
      // Read-only preview: never mutates SQLite until the user explicitly clicks Save.
      const fp = await apiFetch('/api/fingerprint/preview', {
        method: 'POST',
        body: { engine, os_target, core_policy, pinned_core_version, proxy_id },
      });
      state.pendingProfileFingerprint = fp;
      $('prof-fp-json').value = JSON.stringify(fp, null, 2);
      showToast('Đã tạo Fingerprint xem trước mới (chưa lưu — bấm Lưu Profile để áp dụng)', 'info');
    } catch (err) {
      showToast(`Không thể random fingerprint: ${err.message}`, 'error');
    } finally {
      btn.disabled = false;
    }
  }

  // ==================== COOKIES MODAL ====================

  async function openCookiesModal(profileId) {
    const prof = state.profiles.find((p) => p.id === profileId);
    state.cookiesProfileId = profileId;
    $('cookies-modal-error').classList.add('hidden');
    $('modal-cookies-title').textContent = `Cookies — ${prof ? prof.name : profileId}`;
    $('modal-cookies-subtitle').textContent = prof
      ? `Nhân ${prof.engine === 'chromium' ? 'Chromium' : 'Camoucat'} · Xuất / Nhập định dạng JSON`
      : 'Xuất / Nhập định dạng JSON';
    $('cookies-json-editor').value = 'Đang tải cookies...';
    $('cookies-count-badge').textContent = '...';
    openModal('modal-cookies');
    await fetchCookiesForModal(profileId);
  }

  async function fetchCookiesForModal(profileId) {
    $('cookies-modal-error').classList.add('hidden');
    try {
      const data = await apiFetch(`/api/profiles/${encodeURIComponent(profileId)}/cookies`);
      const cookies = Array.isArray(data) ? data : (Array.isArray(data?.cookies) ? data.cookies : []);
      $('cookies-count-badge').textContent = `${cookies.length} cookies`;
      $('cookies-json-editor').value = JSON.stringify(cookies, null, 2);
    } catch (err) {
      $('cookies-json-editor').value = '[]';
      $('cookies-count-badge').textContent = '0 cookies';
      $('cookies-modal-error').textContent = `Không thể xuất cookies: ${err.message}`;
      $('cookies-modal-error').classList.remove('hidden');
    }
  }

  async function importCookiesFromModal() {
    if (state.importingCookies) return;
    const profileId = state.cookiesProfileId;
    if (!profileId) return;
    const errBox = $('cookies-modal-error');
    errBox.classList.add('hidden');

    let parsed;
    try {
      parsed = JSON.parse($('cookies-json-editor').value.trim() || '[]');
    } catch (parseErr) {
      errBox.textContent = `JSON không hợp lệ: ${parseErr.message}`;
      errBox.classList.remove('hidden');
      return;
    }

    const cookies = Array.isArray(parsed) ? parsed : (Array.isArray(parsed?.cookies) ? parsed.cookies : null);
    if (!cookies) {
      errBox.textContent = 'Dữ liệu phải là mảng JSON các cookie ([...]) hoặc object { "cookies": [...] }.';
      errBox.classList.remove('hidden');
      return;
    }

    const btn = $('btn-cookies-import');
    state.importingCookies = true;
    btn.disabled = true;
    try {
      const res = await apiFetch(`/api/profiles/${encodeURIComponent(profileId)}/cookies`, {
        method: 'POST',
        body: { cookies },
      });
      const count = res?.imported ?? cookies.length;
      $('cookies-count-badge').textContent = `${count} cookies`;
      showToast(`Đã nhập ${count} cookies vào profile`, 'success');
      closeModal('modal-cookies', true);
    } catch (err) {
      errBox.textContent = `Lỗi nhập cookies: ${err.message}`;
      errBox.classList.remove('hidden');
    } finally {
      state.importingCookies = false;
      btn.disabled = false;
    }
  }

  // ==================== VIEW 2: PROXIES ====================

  async function loadProxies(silent = false) {
    try {
      const data = await apiFetch('/api/proxies', { silent });
      const rawList = Array.isArray(data) ? data : (data?.proxies || data?.items || []);
      state.proxies = rawList.map(normalizeProxy);

      const validIds = new Set(state.proxies.map((px) => px.id));
      for (const id of Array.from(state.selectedProxyIds)) {
        if (!validIds.has(id)) state.selectedProxyIds.delete(id);
      }

      renderProxiesTable();
      updateGlobalCounters();
      if (state.activeView === 'profiles') renderProfilesTable();
    } catch (err) {
      if (!silent) showToast(`Không tải được danh sách proxy: ${err.message}`, 'error');
    }
  }

  function getFilteredProxies() {
    const q = state.proxySearch.trim().toLowerCase();
    return state.proxies.filter((px) => {
      if (state.proxyStatusFilter !== 'all' && px.status !== state.proxyStatusFilter) return false;
      if (!q) return true;
      const hay = `${px.protocol} ${px.host}:${px.port} ${px.exit_ip} ${px.country} ${px.timezone}`.toLowerCase();
      return hay.includes(q);
    });
  }

  function getVisibleSelectedProxyIds() {
    return getFilteredProxies()
      .filter((px) => state.selectedProxyIds.has(px.id))
      .map((px) => px.id);
  }

  function renderProxiesTable() {
    const tbody = $('proxies-tbody');
    if (!tbody) return;
    const filtered = getFilteredProxies();

    const visibleSelectedProxyIds = filtered
      .filter((px) => state.selectedProxyIds.has(px.id))
      .map((px) => px.id);
    $('proxy-selected-count').textContent = String(visibleSelectedProxyIds.length);
    const selectAll = $('proxies-select-all');
    if (selectAll) {
      selectAll.checked = filtered.length > 0 && filtered.every((px) => state.selectedProxyIds.has(px.id));
    }

    if (filtered.length === 0) {
      tbody.innerHTML = `<tr><td colspan="10" class="empty-cell">${
        state.proxies.length === 0 ? 'Chưa có proxy nào trong kho. Dán danh sách proxy ở khung phía trên để thêm.' : 'Không có proxy khớp với bộ lọc.'
      }</td></tr>`;
      return;
    }

    tbody.innerHTML = filtered.map((px) => {
      const checked = state.selectedProxyIds.has(px.id);
      const checking = state.checkingProxies.has(px.id);
      const protoCls = px.protocol === 'socks5' ? 'badge-indigo' : 'badge-cyan';
      const statusHtml = px.status === 'live'
        ? '<span class="badge badge-emerald"><span class="status-dot dot-emerald"></span>Live</span>'
        : px.status === 'dead'
          ? '<span class="badge badge-rose"><span class="status-dot dot-rose"></span>Dead</span>'
          : '<span class="badge badge-amber"><span class="status-dot dot-amber"></span>Unchecked</span>';

      const authHtml = px.has_auth
        ? `<span class="badge badge-indigo" title="Username: ${escapeHtml(px.username || '***')}">Auth</span>`
        : '<span class="badge badge-muted">None</span>';

      let latencyHtml = '<span class="proxy-meta">—</span>';
      if (px.latency_ms !== null && Number.isFinite(px.latency_ms)) {
        const latCls = px.latency_ms < 250 ? 'badge-emerald' : (px.latency_ms < 700 ? 'badge-amber' : 'badge-rose');
        latencyHtml = `<span class="badge ${latCls} mono-xs">${escapeHtml(px.latency_ms)} ms</span>`;
      }

      return `<tr class="${checked ? 'row-selected' : ''}">
        <td class="col-check">
          <input type="checkbox" class="checkbox proxy-row-check" data-id="${escapeHtml(px.id)}" ${checked ? 'checked' : ''} aria-label="Chọn proxy ${escapeHtml(px.host)}">
        </td>
        <td><span class="badge ${protoCls} mono-xs">${escapeHtml(px.protocol.toUpperCase())}</span></td>
        <td class="mono-sm">${escapeHtml(px.host)}:${escapeHtml(px.port)}</td>
        <td>${authHtml}</td>
        <td>${statusHtml}</td>
        <td class="mono-xs">${escapeHtml(px.exit_ip || '—')}</td>
        <td title="${escapeHtml([px.city, px.region, px.country].filter(Boolean).join(', '))}">${escapeHtml(px.country || '—')}</td>
        <td class="mono-xs">${escapeHtml(px.timezone || '—')}</td>
        <td>${latencyHtml}</td>
        <td class="col-actions">
          <div class="row-actions">
            <button type="button" class="btn btn-secondary btn-xs" data-proxy-action="check" data-id="${escapeHtml(px.id)}" ${checking ? 'disabled' : ''}>${checking ? '...' : 'Check'}</button>
            <button type="button" class="btn-icon btn-icon-danger" title="Xóa Proxy" data-proxy-action="delete" data-id="${escapeHtml(px.id)}">
              <svg viewBox="0 0 18 18" fill="none"><path d="M3.5 5.2H14.5M7 5.2V3.5H11V5.2M5.2 5.2L5.8 14.5H12.2L12.8 5.2" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>
            </button>
          </div>
        </td>
      </tr>`;
    }).join('');
  }

  async function addBulkProxies() {
    const ta = $('proxy-bulk-input');
    const feedback = $('proxy-add-feedback');
    const raw_lines = ta.value.trim();
    if (!raw_lines) {
      feedback.textContent = 'Vui lòng nhập ít nhất 1 dòng proxy.';
      return;
    }

    const btn = $('btn-proxy-add');
    btn.disabled = true;
    feedback.textContent = 'Đang phân tích và thêm proxy...';
    try {
      const res = await apiFetch('/api/proxies', {
        method: 'POST',
        body: { raw_lines },
      });
      const addedCount = Array.isArray(res) ? res.length : (res?.added ?? res?.count ?? res?.proxies?.length ?? '');
      const parseErrors = Array.isArray(res?.errors) ? res.errors : [];
      if (parseErrors.length > 0) {
        const firstErr = String(parseErrors[0]);
        feedback.textContent = `Đã thêm ${addedCount || 0} proxy, nhưng có ${parseErrors.length} dòng lỗi (${firstErr}).`;
        showToast(feedback.textContent, 'warning', 5500);
      } else {
        ta.value = '';
        feedback.textContent = addedCount !== '' ? `Đã thêm ${addedCount} proxy thành công.` : 'Đã thêm proxy thành công.';
        showToast(feedback.textContent, 'success');
      }
      await loadProxies();
    } catch (err) {
      feedback.textContent = `Lỗi: ${err.message}`;
      showToast(`Thêm proxy thất bại: ${err.message}`, 'error');
    } finally {
      btn.disabled = false;
    }
  }

  async function checkProxies(ids) {
    const pendingIds = (ids || []).filter((id) => !state.checkingProxies.has(id));
    if (pendingIds.length === 0) {
      if (!ids || ids.length === 0) {
        showToast('Không có proxy nào để kiểm tra', 'warning');
      }
      return;
    }
    pendingIds.forEach((id) => state.checkingProxies.add(id));
    renderProxiesTable();
    const btnSel = $('btn-check-selected-proxies');
    const btnAll = $('btn-check-all-proxies');
    btnSel.disabled = true;
    btnAll.disabled = true;
    showToast(`Đang kiểm tra ${pendingIds.length} proxy song song...`, 'info', 2500);
    try {
      await apiFetch('/api/proxies/check', {
        method: 'POST',
        body: { ids: pendingIds },
      });
      showToast(`Hoàn tất kiểm tra ${pendingIds.length} proxy`, 'success');
      await loadProxies();
    } catch (err) {
      showToast(`Kiểm tra proxy thất bại: ${err.message}`, 'error');
    } finally {
      pendingIds.forEach((id) => state.checkingProxies.delete(id));
      btnSel.disabled = state.checkingProxies.size > 0;
      btnAll.disabled = state.checkingProxies.size > 0;
      renderProxiesTable();
    }
  }

  function confirmDeleteProxy(proxyId) {
    const px = state.proxies.find((p) => p.id === proxyId);
    openConfirm({
      title: 'Xóa Proxy',
      message: `Xóa proxy ${px ? `${px.host}:${px.port}` : proxyId} khỏi kho? Các profile đang gắn proxy này sẽ chuyển về Direct.`,
      confirmLabel: 'Xóa Proxy',
      onConfirm: async () => {
        try {
          await apiFetch(`/api/proxies/${encodeURIComponent(proxyId)}`, { method: 'DELETE' });
          state.selectedProxyIds.delete(proxyId);
          showToast('Đã xóa proxy', 'success');
          await loadProxies();
        } catch (err) {
          showToast(`Lỗi xóa proxy: ${err.message}`, 'error');
        }
      },
    });
  }

  // ==================== VIEW 3: SYNCHRONIZER & WINDOW TILER ====================

  async function loadMonitors(silent = false) {
    try {
      const data = await apiFetch('/api/windows/monitors', { silent });
      state.monitorsData = data;
      renderMonitorsInfo();
    } catch (err) {
      if (!silent) showToast(`Không thể quét màn hình: ${err.message}`, 'error');
    }
  }

  function renderMonitorsInfo() {
    const data = state.monitorsData;
    if (!data) return;

    const os = data.os || '';
    const de = data.desktop_env || data.desktop_environment || 'Unknown';
    const label = os ? `${os} · ${de}` : de;
    $('tiler-de-label').textContent = label;
    $('sidebar-os-label').textContent = label;

    const supported = data.tiling_supported !== undefined
      ? Boolean(data.tiling_supported)
      : data.supported !== false;
    const badge = $('tiler-support-badge');
    badge.textContent = supported ? 'Hỗ trợ đầy đủ' : 'Hạn chế (Wayland)';
    badge.className = `badge ${supported ? 'badge-emerald' : 'badge-amber'}`;

    const warnBanner = $('tiler-warning-banner');
    const warnText = $('tiler-warning-text');
    if (data.warning || !supported) {
      warnText.textContent = data.warning || 'Môi trường Desktop hiện tại (ví dụ GNOME Wayland) không cho phép ứng dụng bên ngoài tự định vị cửa sổ.';
      warnBanner.classList.remove('hidden');
    } else {
      warnBanner.classList.add('hidden');
    }

    const select = $('tiler-monitor-select');
    const prevVal = select.value;
    const monitors = Array.isArray(data.monitors) ? data.monitors : [];
    const opts = ['<option value="">Màn hình chính (Mặc định)</option>'];
    for (const m of monitors) {
      const primaryTag = m.is_primary ? ' · Chính' : '';
      const dims = `${m.width || m.work_width || '?'}×${m.height || m.work_height || '?'}`;
      opts.push(`<option value="${escapeHtml(m.id)}">${escapeHtml(m.name || m.id)} (${escapeHtml(dims)}${primaryTag})</option>`);
    }
    select.innerHTML = opts.join('');
    if (prevVal && monitors.some((m) => String(m.id) === prevVal)) {
      select.value = prevVal;
    }
  }

  async function loadSyncStatus(silent = false) {
    try {
      state.syncStatus = await apiFetch('/api/sync/status', { silent });
      renderSyncBanner();
      updateGlobalCounters();
    } catch (err) {
      if (!silent) showToast(`Không lấy được trạng thái Sync: ${err.message}`, 'error');
    }
  }

  function renderSyncBanner() {
    const s = state.syncStatus || {};
    const active = Boolean(s.active);
    const pill = $('sync-status-pill');
    const banner = $('sync-live-banner');
    const dot = $('sync-live-dot');
    const title = $('sync-live-title');
    const detail = $('sync-live-detail');

    pill.textContent = active ? 'Đang đồng bộ' : 'Chưa kích hoạt';
    pill.className = `badge ${active ? 'badge-emerald' : 'badge-muted'}`;

    banner.className = `sync-banner ${active ? 'sync-banner-active' : 'sync-banner-idle'}`;
    dot.className = `status-dot ${active ? 'dot-emerald pulse' : 'dot-muted'}`;

    if (active) {
      const masterProf = state.profiles.find((p) => p.id === s.master_id);
      const slaveCount = Array.isArray(s.slave_ids) ? s.slave_ids.length : 0;
      const connectedCount = Array.isArray(s.connected_slaves) ? s.connected_slaves.length : slaveCount;
      const eventsCount = s.events_forwarded ?? s.events_synced;
      const events = eventsCount !== undefined ? ` · ${eventsCount} sự kiện` : '';
      const errNote = s.last_error ? ` · Cảnh báo: ${s.last_error}` : '';
      title.textContent = `Đang đồng bộ: ${masterProf ? masterProf.name : (s.master_id || 'Master')} → ${connectedCount}/${slaveCount} Slaves`;
      detail.textContent = `Jitter ${s.jitter_min_ms ?? 50}–${s.jitter_max_ms ?? 250}ms, lệch ±${s.click_jitter_px ?? 3}px${events}${errNote}`;
    } else {
      title.textContent = 'Synchronizer đang dừng';
      detail.textContent = s.last_error
        ? `Lỗi gần nhất: ${s.last_error}`
        : 'Chọn 1 Master và ít nhất 1 Slave đang chạy với Debug Port để bắt đầu.';
    }

    $('btn-sync-start').classList.toggle('hidden', active);
    $('btn-sync-stop').classList.toggle('hidden', !active);
  }

  function renderSyncAndTiler() {
    const running = state.profiles.filter((p) => p.running);
    const stopped = state.profiles.filter((p) => !p.running);

    // 1. Tiler running profile picker
    $('tiler-running-count').textContent = String(running.length);
    const tilerBox = $('tiler-profile-list');
    const arrangeBtn = $('btn-arrange-now');
    if (arrangeBtn) arrangeBtn.disabled = running.length === 0 || state.arrangingWindows;
    if (running.length === 0) {
      state.tilerSelectedIds.clear();
      state.tilerSelectionInitialized = false;
      tilerBox.innerHTML = '<div class="empty-inline">Chưa có profile nào đang chạy để sắp xếp.</div>';
    } else {
      // Auto-select running profiles only once on initial population so user unchecks persist across polls
      const runningIds = new Set(running.map((p) => p.id));
      for (const id of Array.from(state.tilerSelectedIds)) {
        if (!runningIds.has(id)) state.tilerSelectedIds.delete(id);
      }
      if (!state.tilerSelectionInitialized) {
        running.forEach((p) => state.tilerSelectedIds.add(p.id));
        state.tilerSelectionInitialized = true;
      }

      tilerBox.innerHTML = running.map((p) => {
        const checked = state.tilerSelectedIds.has(p.id);
        return `<label class="checklist-item">
          <span class="checklist-item-left">
            <input type="checkbox" class="checkbox tiler-prof-cb" data-id="${escapeHtml(p.id)}" ${checked ? 'checked' : ''}>
            <span class="checklist-item-name">${escapeHtml(p.name)}</span>
          </span>
          <span class="btn-row">
            ${renderEngineBadge(p.engine)}
            ${p.pid ? `<span class="mono-xs">PID ${escapeHtml(p.pid)}</span>` : ''}
          </span>
        </label>`;
      }).join('');
    }

    // 2. Quick launch stopped profiles for Sync
    $('sync-stopped-count').textContent = `${stopped.length} đã dừng`;
    const launchBox = $('sync-launch-candidates');
    if (stopped.length === 0) {
      launchBox.innerHTML = '<div class="empty-inline">Tất cả profile đều đang chạy.</div>';
    } else {
      launchBox.innerHTML = stopped.map((p) => {
        const checked = state.syncLaunchIds.has(p.id);
        return `<label class="checklist-item">
          <span class="checklist-item-left">
            <input type="checkbox" class="checkbox sync-launch-cb" data-id="${escapeHtml(p.id)}" ${checked ? 'checked' : ''}>
            <span class="checklist-item-name">${escapeHtml(p.name)}</span>
          </span>
          ${renderEngineBadge(p.engine)}
        </label>`;
      }).join('');
    }

    // 3. Master dropdown
    const masterSelect = $('sync-master-select');
    const prevMaster = (state.syncStatus && state.syncStatus.active && state.syncStatus.master_id)
      ? state.syncStatus.master_id
      : masterSelect.value;

    masterSelect.innerHTML = '<option value="">-- Chọn Master (profile đang chạy) --</option>' +
      running.map((p) => {
        const dbg = p.debug_enabled ? ' [Debug OK]' : ' [Chưa bật Debug]';
        return `<option value="${escapeHtml(p.id)}">${escapeHtml(p.name)} (${escapeHtml(p.engine)})${dbg}</option>`;
      }).join('');

    if (prevMaster && running.some((p) => p.id === prevMaster)) {
      masterSelect.value = prevMaster;
    } else if (running.length > 0 && !masterSelect.value) {
      const preferred = running.find((p) => p.debug_enabled) || running[0];
      masterSelect.value = preferred.id;
    }

    renderSyncSlavesList();
    renderSyncBanner();
  }

  function renderSyncSlavesList() {
    const masterId = $('sync-master-select').value;
    const slaves = state.profiles.filter((p) => p.running && p.id !== masterId);
    const box = $('sync-slave-list');

    if (slaves.length === 0) {
      box.innerHTML = '<div class="empty-inline">Cần thêm ít nhất 1 profile khác đang chạy để làm Slave.</div>';
      return;
    }

    const activeSlaves = state.syncStatus && state.syncStatus.active && Array.isArray(state.syncStatus.slave_ids)
      ? new Set(state.syncStatus.slave_ids)
      : null;

    box.innerHTML = slaves.map((p) => {
      const checked = activeSlaves ? activeSlaves.has(p.id) : state.syncSelectedSlaves.has(p.id);
      const dbgPill = p.debug_enabled
        ? '<span class="badge badge-emerald">Debug OK</span>'
        : '<span class="badge badge-amber" title="Cần mở lại profile với Debug Port">Chưa bật Debug</span>';
      return `<label class="checklist-item">
        <span class="checklist-item-left">
          <input type="checkbox" class="checkbox sync-slave-cb" data-id="${escapeHtml(p.id)}" ${checked ? 'checked' : ''}>
          <span class="checklist-item-name">${escapeHtml(p.name)}</span>
        </span>
        <span class="btn-row">
          ${renderEngineBadge(p.engine)}
          ${dbgPill}
        </span>
      </label>`;
    }).join('');
  }

  async function arrangeWindows({ profile_ids, cols = null, rows = null, gap = 8, monitor_id = null }) {
    if (state.arrangingWindows) return;
    if (!profile_ids || profile_ids.length === 0) {
      showToast('Không có profile đang chạy nào được chọn để xếp lưới', 'warning');
      return;
    }
    state.arrangingWindows = true;
    const btnArrange = $('btn-arrange-now');
    const btnQuick = $('btn-quick-arrange-toggle');
    if (btnArrange) btnArrange.disabled = true;
    if (btnQuick) btnQuick.disabled = true;
    try {
      const res = await apiFetch('/api/windows/arrange', {
        method: 'POST',
        body: {
          profile_ids,
          cols: cols && cols > 0 ? Number(cols) : null,
          rows: rows && rows > 0 ? Number(rows) : null,
          gap: parseNonNegInt(gap, 8),
          monitor_id: monitor_id || null,
        },
      });
      const arrangedCount = Array.isArray(res?.arranged)
        ? res.arranged.length
        : (res?.arranged ?? res?.count ?? profile_ids.length);
      const failedCount = Array.isArray(res?.failed) ? res.failed.length : 0;
      if (res?.warning) {
        showToast(res.warning, 'warning', 5000);
      } else if (failedCount > 0) {
        showToast(`Đã xếp ${arrangedCount} cửa sổ (${failedCount} cửa sổ không xếp được)`, 'warning', 4500);
      } else {
        showToast(`Đã sắp xếp lưới cho ${arrangedCount} cửa sổ`, 'success');
      }
    } catch (err) {
      showToast(`Xếp lưới thất bại: ${err.message}`, 'error', 5000);
    } finally {
      state.arrangingWindows = false;
      if (btnArrange) btnArrange.disabled = !state.profiles.some((p) => p.running);
      if (btnQuick) btnQuick.disabled = false;
    }
  }

  async function startSyncSession() {
    const master_id = $('sync-master-select').value;
    const slave_ids = Array.from(document.querySelectorAll('.sync-slave-cb:checked')).map((el) => el.dataset.id);
    const jitter_min_ms = parseNonNegInt($('sync-jitter-min').value, 50);
    const jitter_max_ms = Math.max(jitter_min_ms, parseNonNegInt($('sync-jitter-max').value, 250));
    const click_jitter_px = parseNonNegInt($('sync-click-jitter').value, 3);

    if (!master_id) {
      showToast('Vui lòng chọn 1 profile Master đang chạy', 'warning');
      return;
    }
    if (slave_ids.length === 0) {
      showToast('Vui lòng chọn ít nhất 1 profile Slave', 'warning');
      return;
    }

    const btn = $('btn-sync-start');
    btn.disabled = true;
    try {
      state.syncStatus = await apiFetch('/api/sync/start', {
        method: 'POST',
        body: { master_id, slave_ids, jitter_min_ms, jitter_max_ms, click_jitter_px },
      });
      showToast(`Đã bắt đầu đồng bộ tới ${slave_ids.length} Slaves`, 'success');
      await loadSyncStatus(true);
      manageProfilesPolling();
    } catch (err) {
      showToast(`Không thể bật Synchronizer: ${err.message}`, 'error', 5500);
    } finally {
      btn.disabled = false;
    }
  }

  async function stopSyncSession() {
    const btn = $('btn-sync-stop');
    btn.disabled = true;
    try {
      await apiFetch('/api/sync/stop', { method: 'POST', body: {} });
      showToast('Đã dừng Action Synchronizer', 'info');
      await loadSyncStatus(true);
      manageProfilesPolling();
    } catch (err) {
      showToast(`Không thể dừng Synchronizer: ${err.message}`, 'error');
    } finally {
      btn.disabled = false;
    }
  }

  async function broadcastSyncUrl() {
    const input = $('sync-broadcast-url');
    let url = input.value.trim();
    if (!url) {
      showToast('Vui lòng nhập URL cần mở đồng loạt', 'warning');
      return;
    }
    if (!/^https?:\/\//i.test(url)) {
      url = `https://${url}`;
      input.value = url;
    }

    const btn = $('btn-sync-navigate');
    btn.disabled = true;
    try {
      await apiFetch('/api/sync/navigate', {
        method: 'POST',
        body: { url },
      });
      showToast(`Đã gửi lệnh mở URL: ${url}`, 'success');
    } catch (err) {
      showToast(`Broadcast URL thất bại: ${err.message}`, 'error');
    } finally {
      btn.disabled = false;
    }
  }

  async function launchSelectedForSync() {
    const ids = Array.from(state.syncLaunchIds);
    if (ids.length === 0) {
      showToast('Hãy tích chọn ít nhất 1 profile đã dừng', 'warning');
      return;
    }
    const btn = $('btn-launch-selected-sync');
    btn.disabled = true;
    let ok = 0;
    for (const id of ids) {
      try {
        await apiFetch(`/api/profiles/${encodeURIComponent(id)}/launch`, {
          method: 'POST',
          body: { enable_debug: true },
        });
        ok += 1;
        state.syncLaunchIds.delete(id);
      } catch (err) {
        showToast(`Lỗi mở profile ${id}: ${err.message}`, 'error');
      }
    }
    btn.disabled = false;
    if (ok > 0) {
      showToast(`Đã mở ${ok} profile với Debug Port sẵn sàng cho Sync`, 'success');
      await loadProfiles();
      renderSyncAndTiler();
    }
  }

  // ==================== VIEW 4: BROWSER CORES ====================

  async function loadCores(silent = false) {
    try {
      const data = await apiFetch('/api/cores', { silent });
      if (data && typeof data.auto_update_cores === 'boolean') {
        state.settings.auto_update_cores = data.auto_update_cores;
        const toggle = $('cores-auto-update-toggle');
        if (toggle) toggle.checked = data.auto_update_cores;
      }
      state.cores = normalizeCoresResponse(data);
      renderCoresView();
      updateGlobalCounters();
    } catch (err) {
      if (!silent) showToast(`Không tải được danh sách cores: ${err.message}`, 'error');
    }
  }

  function renderCoresView() {
    for (const eng of ['camoucat', 'chromium']) {
      const info = state.cores[eng] || { active_version: null, latest_remote_version: null, update_available: false, installed: [] };

      const activeBadge = $(`core-${eng}-active-badge`);
      if (info.active_version) {
        activeBadge.textContent = `Active · ${info.active_version}`;
        activeBadge.className = 'badge badge-emerald mono-xs';
      } else {
        activeBadge.textContent = 'Chưa cài đặt';
        activeBadge.className = 'badge badge-muted';
      }

      $(`core-${eng}-active-ver`).textContent = info.active_version || '—';
      const latestEl = $(`core-${eng}-latest-ver`);
      if (info.latest_remote_version) {
        latestEl.innerHTML = `${escapeHtml(info.latest_remote_version)}${
          info.update_available ? ' <span class="badge badge-amber">Có bản mới</span>' : ' <span class="badge badge-emerald">Mới nhất</span>'
        }`;
      } else {
        latestEl.textContent = 'Nhấn "Kiểm tra cập nhật"';
      }

      const installInput = $(`core-${eng}-install-ver`);
      if (installInput && !installInput.value && info.latest_remote_version) {
        installInput.placeholder = `Mặc định mới nhất (${info.latest_remote_version})`;
      }

      const listEl = $(`core-${eng}-list`);
      const installed = Array.isArray(info.installed) ? info.installed : [];
      if (installed.length === 0) {
        listEl.innerHTML = `<div class="empty-inline">Chưa có phiên bản ${escapeHtml(eng)} nào được cài.</div>`;
      } else {
        listEl.innerHTML = installed.map((v) => {
          const isActive = Boolean(v.is_active || (info.active_version && v.version === info.active_version));
          const metaParts = [];
          if (v.size_bytes) metaParts.push(formatBytes(v.size_bytes));
          if (v.installed_at) metaParts.push(formatDateTime(v.installed_at));
          if (v.rel_path || v.install_path) metaParts.push(v.rel_path || v.install_path);

          const activating = state.activatingCores.has(eng);
          return `<div class="version-row ${isActive ? 'version-row-active' : ''}">
            <div class="version-info">
              <div class="version-name">
                <span>${escapeHtml(v.version)}</span>
                ${isActive ? '<span class="badge badge-emerald">Active</span>' : ''}
              </div>
              ${metaParts.length ? `<div class="version-meta mono-xs">${escapeHtml(metaParts.join(' · '))}</div>` : ''}
            </div>
            <div class="row-actions">
              ${isActive
                ? '<button type="button" class="btn btn-ghost btn-xs" disabled>Đang dùng</button>'
                : `<button type="button" class="btn btn-emerald btn-xs" data-core-activate="${escapeHtml(eng)}" data-version="${escapeHtml(v.version)}" ${activating ? 'disabled' : ''}>${activating ? '...' : 'Kích hoạt'}</button>`
              }
              <button type="button" class="btn btn-danger btn-xs" data-core-delete="${escapeHtml(eng)}" data-version="${escapeHtml(v.version)}" ${isActive ? 'disabled title="Không thể xóa bản đang Active"' : ''}>Xóa</button>
            </div>
          </div>`;
        }).join('');
      }
      updateCoreInstallButton(eng);
    }
  }

  function updateCoreInstallButton(engine) {
    const btn = document.querySelector(`[data-core-install="${engine}"]`);
    if (!btn) return;
    const busy = state.installingCores.has(engine) || Boolean(state.coreTaskTimers[engine]);
    btn.disabled = busy;
    btn.textContent = busy ? 'Đang cài đặt...' : 'Cài đặt / Cập nhật';
  }

  async function checkCoreUpdates() {
    const btn = $('btn-cores-check-updates');
    btn.disabled = true;
    try {
      const res = await apiFetch('/api/cores/check', { method: 'POST' });
      if (res && (res.camoucat || res.chromium || Array.isArray(res))) {
        state.cores = normalizeCoresResponse(res);
        renderCoresView();
        updateGlobalCounters();
      } else {
        await loadCores();
      }
      showToast('Đã kiểm tra phiên bản phát hành mới nhất từ GitHub', 'success');
    } catch (err) {
      showToast(`Kiểm tra cập nhật thất bại: ${err.message}`, 'error');
    } finally {
      btn.disabled = false;
    }
  }

  async function installCore(engine) {
    if (state.installingCores.has(engine) || state.coreTaskTimers[engine]) return;
    state.installingCores.add(engine);
    updateCoreInstallButton(engine);

    const verInput = $(`core-${engine}-install-ver`);
    const version = verInput ? (verInput.value.trim() || null) : null;
    try {
      const res = await apiFetch('/api/cores/install', {
        method: 'POST',
        body: { engine, version },
      });
      const taskId = res?.task_id || res?.id;
      showToast(`Bắt đầu tải & cài đặt ${engine}${version ? ` ${version}` : ''}...`, 'info');
      if (taskId) {
        startCoreTaskPolling(engine, taskId);
      } else {
        state.installingCores.delete(engine);
        updateCoreInstallButton(engine);
        await loadCores();
      }
    } catch (err) {
      state.installingCores.delete(engine);
      updateCoreInstallButton(engine);
      showToast(`Không thể bắt đầu cài đặt ${engine}: ${err.message}`, 'error', 5000);
    }
  }

  function startCoreTaskPolling(engine, taskId) {
    if (state.coreTaskTimers[engine]) {
      clearInterval(state.coreTaskTimers[engine]);
    }
    const panel = $(`core-task-${engine}`);
    const phaseEl = $(`core-task-${engine}-phase`);
    const pctEl = $(`core-task-${engine}-pct`);
    const barEl = $(`core-task-${engine}-bar`);
    const metaEl = $(`core-task-${engine}-meta`);
    panel.classList.remove('hidden');

    const pollOnce = async () => {
      try {
        const task = await apiFetch(`/api/cores/tasks/${encodeURIComponent(taskId)}`, { silent: true });
        const status = String(task.state || task.status || 'downloading').toLowerCase();
        const pct = Math.max(0, Math.min(100, Number(task.progress_pct ?? task.progress ?? 0)));

        const phaseLabels = {
          pending: 'Đang chuẩn bị...',
          downloading: 'Đang tải gói cài đặt (streaming)...',
          verifying: 'Đang xác thực mã băm SHA-256...',
          extracting: 'Đang giải nén & atomic swap...',
          activating: 'Đang kích hoạt phiên bản mới...',
          completed: 'Cài đặt hoàn tất!',
          failed: 'Cài đặt thất bại',
        };
        phaseEl.textContent = task.message || phaseLabels[status] || status;
        pctEl.textContent = `${pct.toFixed(0)}%`;
        barEl.style.width = `${pct}%`;

        const dl = task.downloaded_bytes ? formatBytes(task.downloaded_bytes) : '';
        const tot = task.total_bytes ? formatBytes(task.total_bytes) : '';
        metaEl.textContent = dl && tot ? `${dl} / ${tot} · Task ${taskId}` : `Task ${taskId}`;

        if (status === 'completed') {
          clearInterval(state.coreTaskTimers[engine]);
          delete state.coreTaskTimers[engine];
          state.installingCores.delete(engine);
          updateCoreInstallButton(engine);
          showToast(`Đã cài đặt xong ${engine} ${task.version || ''}`, 'success');
          await loadCores();
          window.setTimeout(() => panel.classList.add('hidden'), 4000);
        } else if (status === 'failed') {
          clearInterval(state.coreTaskTimers[engine]);
          delete state.coreTaskTimers[engine];
          state.installingCores.delete(engine);
          updateCoreInstallButton(engine);
          const errText = task.error || task.message || 'Lỗi không xác định';
          metaEl.textContent = `Lỗi: ${errText}`;
          showToast(`Cài đặt ${engine} thất bại: ${errText}`, 'error', 6000);
        }
      } catch (err) {
        clearInterval(state.coreTaskTimers[engine]);
        delete state.coreTaskTimers[engine];
        state.installingCores.delete(engine);
        updateCoreInstallButton(engine);
        metaEl.textContent = `Mất theo dõi task: ${err.message}`;
      }
    };

    pollOnce();
    state.coreTaskTimers[engine] = setInterval(pollOnce, 600);
    updateCoreInstallButton(engine);
  }

  async function activateCore(engine, version) {
    if (state.activatingCores.has(engine)) return;
    state.activatingCores.add(engine);
    renderCoresView();
    const upgradeCb = $(`core-${engine}-upgrade-auto`);
    const upgrade_auto_profiles = upgradeCb ? upgradeCb.checked : true;
    try {
      await apiFetch('/api/cores/activate', {
        method: 'POST',
        body: { engine, version, upgrade_auto_profiles },
      });
      showToast(`Đã kích hoạt ${engine} ${version}${upgrade_auto_profiles ? ' (+ Smart UA Sync Auto Profiles)' : ''}`, 'success');
      await Promise.allSettled([loadCores(), loadProfiles(true)]);
    } catch (err) {
      showToast(`Kích hoạt thất bại: ${err.message}`, 'error');
    } finally {
      state.activatingCores.delete(engine);
      renderCoresView();
    }
  }

  function confirmDeleteCore(engine, version) {
    openConfirm({
      title: 'Xóa phiên bản Core',
      message: `Xóa tệp nhân ${engine} phiên bản "${version}" khỏi ổ đĩa?`,
      confirmLabel: 'Xóa phiên bản',
      onConfirm: async () => {
        try {
          await apiFetch(`/api/cores/${encodeURIComponent(engine)}/${encodeURIComponent(version)}`, { method: 'DELETE' });
          showToast(`Đã xóa ${engine} ${version}`, 'success');
          await loadCores();
        } catch (err) {
          showToast(`Xóa core thất bại: ${err.message}`, 'error');
        }
      },
    });
  }

  // ==================== VIEW 5: BACKUP & RESTORE ====================

  async function loadBackups(silent = false) {
    try {
      const data = await apiFetch('/api/backups', { silent });
      state.backups = Array.isArray(data) ? data : (data?.backups || data?.items || []);
      renderBackupsTable();
    } catch (err) {
      if (!silent) showToast(`Không tải được danh sách backup: ${err.message}`, 'error');
    }
  }

  function renderBackupProfileList() {
    const box = $('backup-profile-list');
    if (!box) return;
    if (state.profiles.length === 0) {
      box.innerHTML = '<div class="empty-inline">Chưa có profile nào.</div>';
      return;
    }
    box.innerHTML = state.profiles.map((p) => {
      const checked = state.backupSelectedIds.has(p.id);
      return `<label class="checklist-item">
        <span class="checklist-item-left">
          <input type="checkbox" class="checkbox backup-prof-cb" data-id="${escapeHtml(p.id)}" ${checked ? 'checked' : ''}>
          <span class="checklist-item-name">${escapeHtml(p.name)}</span>
        </span>
        ${renderEngineBadge(p.engine)}
      </label>`;
    }).join('');
  }

  function renderBackupsTable() {
    const tbody = $('backups-tbody');
    if (!tbody) return;
    if (state.backups.length === 0) {
      tbody.innerHTML = '<tr><td colspan="5" class="empty-cell">Chưa có bản sao lưu nào trong <code>data/backups/</code>.</td></tr>';
      return;
    }

    tbody.innerHTML = state.backups.map((b) => {
      const filename = b.filename || b.name || '';
      const mode = String(b.mode || 'full').toLowerCase();
      const badges = [
        `<span class="badge ${mode === 'full' ? 'badge-indigo' : 'badge-cyan'}">${mode === 'full' ? 'Full' : 'Selected'}</span>`,
        b.encrypted ? '<span class="badge badge-amber">AES-256</span>' : '<span class="badge badge-muted">Plain</span>',
        b.cross_os_cookies ? '<span class="badge badge-emerald">Cross-OS</span>' : '',
        b.source_os ? `<span class="badge badge-muted">${escapeHtml(b.source_os)}</span>` : '',
      ].filter(Boolean).join(' ');

      return `<tr>
        <td>
          <div class="mono-sm backup-filename" title="${escapeHtml(filename)}">${escapeHtml(filename)}</div>
          ${b.profile_count !== undefined ? `<div class="proxy-meta">${escapeHtml(b.profile_count)} profiles</div>` : ''}
        </td>
        <td><div class="tag-list">${badges}</div></td>
        <td class="mono-xs">${escapeHtml(formatBytes(b.size_bytes ?? b.size ?? 0))}</td>
        <td class="mono-xs">${escapeHtml(formatDateTime(b.created_at))}</td>
        <td class="col-actions">
          <div class="row-actions">
            <button type="button" class="btn btn-secondary btn-xs" data-restore-file="${escapeHtml(filename)}" data-encrypted="${b.encrypted ? '1' : '0'}">Khôi phục</button>
            <button type="button" class="btn-icon btn-icon-danger" title="Xóa bản sao lưu" data-delete-backup="${escapeHtml(filename)}">
              <svg viewBox="0 0 18 18" fill="none"><path d="M3.5 5.2H14.5M7 5.2V3.5H11V5.2M5.2 5.2L5.8 14.5H12.2L12.8 5.2" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>
            </button>
          </div>
        </td>
      </tr>`;
    }).join('');
  }

  function confirmDeleteBackup(filename) {
    openConfirm({
      title: 'Xóa bản sao lưu',
      message: `Xóa vĩnh viễn tệp sao lưu "${filename}" khỏi data/backups/? Thao tác này không thể hoàn tác.`,
      confirmLabel: 'Xóa bản sao lưu',
      onConfirm: async () => {
        try {
          await apiFetch(`/api/backups/${encodeURIComponent(filename)}`, { method: 'DELETE' });
          showToast(`Đã xóa bản sao lưu ${filename}`, 'success');
          await loadBackups();
        } catch (err) {
          showToast(`Xóa backup thất bại: ${err.message}`, 'error');
        }
      },
    });
  }

  async function createBackup() {
    const modeRadio = document.querySelector('input[name="backup-mode"]:checked');
    const mode = modeRadio ? modeRadio.value : 'full';
    const profile_ids = mode === 'selected' ? Array.from(state.backupSelectedIds) : [];
    const exclude_cache = $('backup-exclude-cache').checked;
    const cross_os_cookies = $('backup-cross-os').checked;
    const password = $('backup-password').value || null;

    if (mode === 'selected' && profile_ids.length === 0) {
      showToast('Vui lòng chọn ít nhất 1 profile cần sao lưu', 'warning');
      return;
    }

    const btn = $('btn-create-backup');
    btn.disabled = true;
    btn.textContent = 'Đang nén & đóng gói backup...';
    try {
      const res = await apiFetch('/api/backups/create', {
        method: 'POST',
        body: { mode, profile_ids, exclude_cache, cross_os_cookies, password },
      });
      $('backup-password').value = '';
      const fname = res?.filename || '';
      showToast(`Tạo backup thành công${fname ? `: ${fname}` : ''}`, 'success', 4500);
      await loadBackups();
    } catch (err) {
      showToast(`Tạo backup thất bại: ${err.message}`, 'error', 5500);
    } finally {
      btn.disabled = false;
      btn.textContent = 'Tạo bản sao lưu ngay';
    }
  }

  function openRestoreModal(filename, isEncrypted) {
    state.restoreTargetEncrypted = Boolean(isEncrypted);
    $('restore-filename').value = filename;
    $('modal-restore-filename').textContent = filename;
    document.querySelectorAll('input[name="restore-mode"]').forEach((r) => {
      r.checked = r.value === 'merge';
    });
    $('restore-password').value = '';
    $('restore-password').placeholder = isEncrypted
      ? 'Bắt buộc nhập mật khẩu AES-256 của tệp này...'
      : 'Để trống nếu tệp không mã hóa...';
    $('restore-confirm').checked = false;
    $('btn-confirm-restore').disabled = true;
    $('restore-modal-error').classList.add('hidden');
    openModal('modal-restore');
  }

  async function submitRestoreBackup(e) {
    e.preventDefault();
    if (state.restoringBackup) return;
    const errBox = $('restore-modal-error');
    errBox.classList.add('hidden');

    const filename = $('restore-filename').value;
    const modeRadio = document.querySelector('input[name="restore-mode"]:checked');
    const mode = modeRadio ? modeRadio.value : 'merge';
    const password = $('restore-password').value || null;
    const confirm = $('restore-confirm').checked;

    if (state.restoreTargetEncrypted && !password) {
      errBox.textContent = 'Bản sao lưu này được mã hóa AES-256 — vui lòng nhập mật khẩu giải mã.';
      errBox.classList.remove('hidden');
      $('restore-password').focus();
      return;
    }

    if (!confirm) {
      errBox.textContent = 'Vui lòng tích ô xác nhận trước khi khôi phục.';
      errBox.classList.remove('hidden');
      return;
    }

    const btn = $('btn-confirm-restore');
    state.restoringBackup = true;
    btn.disabled = true;
    btn.textContent = 'Đang khôi phục...';
    try {
      await apiFetch('/api/backups/restore', {
        method: 'POST',
        body: { filename, mode, password, confirm: true },
      });
      closeModal('modal-restore', true);
      showToast(`Đã khôi phục thành công từ ${filename}`, 'success', 4500);
      await Promise.allSettled([
        loadProfiles(),
        loadProxies(true),
        loadBackups(true),
        loadSettings(true),
        loadCores(true),
      ]);
    } catch (err) {
      errBox.textContent = err.message;
      errBox.classList.remove('hidden');
    } finally {
      state.restoringBackup = false;
      btn.textContent = 'Khôi phục ngay';
      btn.disabled = !$('restore-confirm').checked;
    }
  }

  // ==================== VIEW 6: MCP, SETTINGS & DIAGNOSTICS ====================

  async function loadSettings(silent = false) {
    try {
      const data = await apiFetch('/api/settings', { silent });
      if (data && typeof data === 'object') {
        state.settings = { ...state.settings, ...data };
      }
      applySettingsToUI();
    } catch (err) {
      if (!silent) showToast(`Không tải được cài đặt: ${err.message}`, 'error');
    }
  }

  function applySettingsToUI() {
    const s = state.settings;
    const coreToggle = $('cores-auto-update-toggle');
    if (coreToggle) coreToggle.checked = Boolean(s.auto_update_cores);

    $('set-auto-update-cores').checked = Boolean(s.auto_update_cores);
    $('set-auto-backup-enabled').checked = Boolean(s.auto_backup_enabled);
    $('set-auto-sync-geoip-launch').checked = Boolean(s.auto_sync_geoip_on_launch);
    $('set-auto-backup-keep').value = Number(s.auto_backup_keep ?? 5);
    $('set-grid-cols').value = Number(s.default_grid_cols ?? 0);
    $('set-grid-rows').value = Number(s.default_grid_rows ?? 0);
    $('set-grid-gap').value = Number(s.default_grid_gap ?? 8);
    $('set-jitter-min').value = Number(s.default_jitter_min_ms ?? 50);
    $('set-jitter-max').value = Number(s.default_jitter_max_ms ?? 250);
    $('set-click-jitter').value = Number(s.default_click_jitter_px ?? 3);

    // Sync non-dirty defaults into Tiler & Synchronizer controls
    if (!$('tiler-cols').dataset.dirty) {
      const c = Number(s.default_grid_cols ?? 0);
      $('tiler-cols').value = c > 0 ? String(c) : '';
    }
    if (!$('tiler-rows').dataset.dirty) {
      const r = Number(s.default_grid_rows ?? 0);
      $('tiler-rows').value = r > 0 ? String(r) : '';
    }
    if (!$('tiler-gap').dataset.dirty) $('tiler-gap').value = String(Number(s.default_grid_gap ?? 8));
    if (!$('sync-jitter-min').dataset.dirty) {
      syncJitterPair('min', Number(s.default_jitter_min_ms ?? 50));
    }
    if (!$('sync-jitter-max').dataset.dirty) {
      syncJitterPair('max', Number(s.default_jitter_max_ms ?? 250));
    }
    if (!$('sync-click-jitter').dataset.dirty) {
      syncJitterPair('click', Number(s.default_click_jitter_px ?? 3));
    }
  }

  async function saveSettings(partialOverride = null) {
    if (state.savingSettings) return;
    let payload;
    if (partialOverride) {
      payload = { ...state.settings, ...partialOverride };
    } else {
      const jitterMin = parseNonNegInt($('set-jitter-min').value, 50);
      const jitterMaxRaw = parseNonNegInt($('set-jitter-max').value, 250);
      const jitterMax = Math.max(jitterMin, jitterMaxRaw);
      payload = {
        ...state.settings,
        auto_update_cores: $('set-auto-update-cores').checked,
        auto_backup_enabled: $('set-auto-backup-enabled').checked,
        auto_sync_geoip_on_launch: Boolean($('set-auto-sync-geoip-launch').checked),
        auto_backup_keep: Math.max(1, parseNonNegInt($('set-auto-backup-keep').value, 5)),
        default_grid_cols: parseNonNegInt($('set-grid-cols').value, 0),
        default_grid_rows: parseNonNegInt($('set-grid-rows').value, 0),
        default_grid_gap: parseNonNegInt($('set-grid-gap').value, 8),
        default_jitter_min_ms: jitterMin,
        default_jitter_max_ms: jitterMax,
        default_click_jitter_px: parseNonNegInt($('set-click-jitter').value, 3),
      };
    }

    state.savingSettings = true;
    const saveBtn = $('btn-save-settings');
    const coreToggle = $('cores-auto-update-toggle');
    if (saveBtn) saveBtn.disabled = true;
    if (coreToggle) coreToggle.disabled = true;

    try {
      const updated = await apiFetch('/api/settings', {
        method: 'PUT',
        body: payload,
      });
      state.settings = { ...payload, ...(updated && typeof updated === 'object' ? updated : {}) };
      applySettingsToUI();
      showToast('Đã lưu cài đặt hệ thống', 'success');
    } catch (err) {
      applySettingsToUI();
      showToast(`Lưu cài đặt thất bại: ${err.message}`, 'error');
    } finally {
      state.savingSettings = false;
      if (saveBtn) saveBtn.disabled = false;
      if (coreToggle) coreToggle.disabled = false;
    }
  }

  async function loadMcpConfig(silent = false) {
    try {
      state.mcpConfig = await apiFetch('/api/mcp/config', { silent });
      renderMcpSnippets();
    } catch (err) {
      if (!silent) showToast(`Không tải được cấu hình MCP: ${err.message}`, 'error');
    }
  }

  function buildMcpSnippets(revealToken) {
    const cfg = state.mcpConfig || {};
    const binaryPath = cfg.binary_path || '/path/to/camoufox-manager';
    const httpUrl = cfg.http_url || `${window.location.origin}/mcp`;
    const realToken = cfg.auth_token || AUTH_TOKEN || '<YOUR_AUTH_TOKEN>';
    const shownToken = revealToken ? realToken : '••••••••••••••••••••••••';

    const stdioObj = cfg.stdio_config || {
      mcpServers: {
        'camoufox-manager': {
          command: binaryPath,
          args: ['--mcp'],
        },
      },
    };

    const httpObj = cfg.http_config
      ? JSON.parse(JSON.stringify(cfg.http_config).replaceAll(realToken, shownToken))
      : {
          mcpServers: {
            'camoufox-manager-http': {
              url: httpUrl,
              transport: 'streamable-http',
              headers: {
                Authorization: `Bearer ${shownToken}`,
              },
            },
          },
        };

    return {
      stdioText: JSON.stringify(stdioObj, null, 2),
      httpDisplayText: JSON.stringify(httpObj, null, 2),
      httpCopyText: JSON.stringify(
        cfg.http_config || {
          mcpServers: {
            'camoufox-manager-http': {
              url: httpUrl,
              transport: 'streamable-http',
              headers: {
                Authorization: `Bearer ${realToken}`,
              },
            },
          },
        },
        null,
        2
      ),
    };
  }

  function renderMcpSnippets() {
    const { stdioText, httpDisplayText } = buildMcpSnippets(state.mcpTokenRevealed);
    $('mcp-snippet-stdio').textContent = stdioText;
    $('mcp-snippet-http').textContent = httpDisplayText;
    $('btn-toggle-mcp-token').textContent = state.mcpTokenRevealed ? 'Ẩn Token' : 'Hiện Token';
  }

  async function loadDiagnostics(silent = false) {
    try {
      state.diagnostics = await apiFetch('/api/diagnostics', { silent });
      renderDiagnostics();
    } catch (err) {
      if (!silent) showToast(`Không tải được diagnostics: ${err.message}`, 'error');
    }
  }

  function renderDiagnostics() {
    const d = state.diagnostics;
    if (!d) return;

    const deName = d.desktop_env || d.desktop_environment || 'N/A';
    const osDe = `${d.os || '?'}${d.arch ? ` (${d.arch})` : ''} · ${deName}`;
    $('diag-os-de').textContent = osDe;
    $('sidebar-os-label').textContent = `${d.os || 'local'} · ${deName}`;

    const runningList = Array.isArray(d.running_profiles) ? d.running_profiles : [];
    const relaysList = Array.isArray(d.active_relays) ? d.active_relays : [];

    $('diag-running-count').textContent = String(runningList.length);
    $('diag-relays-count').textContent = String(relaysList.length);
    $('diag-app-version').textContent = d.app_version || '0.1.0';

    const relaysEl = $('diag-relays-list');
    if (relaysList.length === 0) {
      relaysEl.innerHTML = '<div class="empty-inline">Không có Local Proxy Relay nào đang chạy.</div>';
    } else {
      relaysEl.innerHTML = relaysList.map((r) => {
        const listen = r.listen_addr || (r.listen_port ? `127.0.0.1:${r.listen_port}` : (r.local_port ? `127.0.0.1:${r.local_port}` : '127.0.0.1'));
        const proto = r.upstream_protocol ? `${r.upstream_protocol}://` : '';
        const up = r.upstream || (r.upstream_host ? `${proto}${r.upstream_host}${r.upstream_port ? `:${r.upstream_port}` : ''}` : 'direct');
        const conns = r.active_connections !== undefined ? ` (${r.active_connections} conn)` : '';
        return `<div class="mini-list-row">
          <span class="mono-xs">${escapeHtml(r.profile_name || r.profile_id || 'Profile')}</span>
          <span class="mono-xs">${escapeHtml(listen)} → ${escapeHtml(up)}${escapeHtml(conns)}</span>
        </div>`;
      }).join('');
    }

    const runningEl = $('diag-running-list');
    if (runningList.length === 0) {
      runningEl.innerHTML = '<div class="empty-inline">Không có profile nào đang chạy.</div>';
    } else {
      runningEl.innerHTML = runningList.map((p) => {
        const ports = [
          p.pid ? `PID ${p.pid}` : '',
          p.relay_port ? `Relay :${p.relay_port}` : '',
          p.debug_port ? `Debug :${p.debug_port}` : '',
        ].filter(Boolean).join(' · ');
        return `<div class="mini-list-row">
          <span><strong>${escapeHtml(p.name || p.profile_id || p.id || 'Profile')}</strong> <span class="mono-xs">(${escapeHtml(p.engine || '')})</span></span>
          <span class="mono-xs">${escapeHtml(ports || 'running')}</span>
        </div>`;
      }).join('');
    }

    renderDiagnosticsLogs();
  }

  function parseLogEntry(entry) {
    if (typeof entry === 'string') {
      try {
        return parseLogEntry(JSON.parse(entry));
      } catch {
        return { timestamp: '', level: 'INFO', target: '', message: entry };
      }
    }
    if (!entry || typeof entry !== 'object') {
      return { timestamp: '', level: 'INFO', target: '', message: String(entry ?? '') };
    }
    const fields = entry.fields && typeof entry.fields === 'object' ? entry.fields : {};
    const msg = entry.message || fields.message || JSON.stringify(fields);
    const extra = { ...fields };
    delete extra.message;
    const extraStr = Object.keys(extra).length > 0 ? ` ${JSON.stringify(extra)}` : '';
    return {
      timestamp: entry.timestamp || entry.ts || entry.time || '',
      level: String(entry.level || 'INFO').toUpperCase(),
      target: entry.target || entry.module || '',
      message: `${msg || ''}${extraStr}`.trim(),
    };
  }

  function renderDiagnosticsLogs() {
    const box = $('diag-logs-box');
    if (!box) return;
    const rawLogs = (state.diagnostics && Array.isArray(state.diagnostics.recent_logs))
      ? state.diagnostics.recent_logs
      : [];

    const lvlFilter = state.diagLogLevel;
    const q = state.diagLogSearch.trim().toLowerCase();

    const filtered = rawLogs.map(parseLogEntry).filter((l) => {
      if (lvlFilter !== 'ALL' && l.level !== lvlFilter) return false;
      if (!q) return true;
      return `${l.timestamp} ${l.level} ${l.target} ${l.message}`.toLowerCase().includes(q);
    });

    if (filtered.length === 0) {
      box.innerHTML = '<div class="empty-inline">Không có dòng log nào phù hợp.</div>';
      return;
    }

    box.innerHTML = filtered.map((l) => {
      const lvlClass = ['ERROR', 'WARN', 'INFO', 'DEBUG'].includes(l.level) ? l.level : 'INFO';
      const tsShort = l.timestamp ? l.timestamp.replace('T', ' ').slice(0, 19) : '';
      return `<div class="log-line">
        ${tsShort ? `<span class="log-ts">${escapeHtml(tsShort)}</span>` : ''}
        <span class="log-lvl log-lvl-${lvlClass}">${escapeHtml(l.level)}</span>
        ${l.target ? `<span class="log-target">${escapeHtml(l.target)}</span>` : ''}
        <span class="log-msg">${escapeHtml(l.message)}</span>
      </div>`;
    }).join('');
  }

  // ==================== JITTER & PRESET SYNC HELPERS ====================

  function syncJitterPair(kind, value) {
    const map = {
      min: { num: $('sync-jitter-min'), range: $('sync-jitter-min-range') },
      max: { num: $('sync-jitter-max'), range: $('sync-jitter-max-range') },
      click: { num: $('sync-click-jitter'), range: $('sync-click-jitter-range') },
    };
    const pair = map[kind];
    if (!pair) return;
    pair.num.value = String(value);
    pair.range.value = String(Math.min(Number(pair.range.max), Math.max(Number(pair.range.min), Number(value) || 0)));
  }

  // ==================== EVENT BINDINGS ====================

  function bindEvents() {
    // Sidebar navigation
    document.querySelectorAll('.nav-item').forEach((btn) => {
      btn.addEventListener('click', () => switchView(btn.dataset.view));
    });

    // Mobile sidebar toggle
    $('btn-toggle-sidebar').addEventListener('click', () => {
      $('sidebar').classList.toggle('open');
      $('sidebar-backdrop').classList.toggle('open');
    });
    $('sidebar-backdrop').addEventListener('click', () => {
      $('sidebar').classList.remove('open');
      $('sidebar-backdrop').classList.remove('open');
    });

    // Topbar refresh & global error dismiss
    $('btn-refresh-current').addEventListener('click', () => refreshViewData(state.activeView));
    $('btn-dismiss-global-error').addEventListener('click', hideGlobalError);

    // Generic modal close triggers
    document.querySelectorAll('[data-close-modal]').forEach((btn) => {
      btn.addEventListener('click', () => closeModal(btn.dataset.closeModal));
    });
    document.querySelectorAll('.modal-overlay').forEach((overlay) => {
      overlay.addEventListener('click', (e) => {
        if (e.target === overlay) closeModal(overlay.id);
      });
    });
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') {
        document.querySelectorAll('.modal-overlay:not(.hidden)').forEach((m) => closeModal(m.id));
        $('quick-arrange-menu').classList.add('hidden');
      }
    });

    // Confirm modal OK
    $('btn-modal-confirm-ok').addEventListener('click', async () => {
      const cb = state.confirmCallback;
      state.confirmCallback = null;
      closeModal('modal-confirm');
      if (typeof cb === 'function') await cb();
    });

    // --- VIEW 1: PROFILES ---
    $('profile-search').addEventListener('input', (e) => {
      state.profileSearch = e.target.value;
      renderProfilesTable();
    });

    $('engine-filter-group').addEventListener('click', (e) => {
      const btn = e.target.closest('.segmented-btn');
      if (!btn) return;
      state.profileEngineFilter = btn.dataset.engine;
      document.querySelectorAll('#engine-filter-group .segmented-btn').forEach((b) => {
        b.classList.toggle('active', b === btn);
      });
      renderProfilesTable();
    });

    $('profile-group-filter').addEventListener('change', (e) => {
      state.profileGroupFilter = e.target.value;
      renderProfilesTable();
    });

    // Quick Arrange dropdown
    $('btn-quick-arrange-toggle').addEventListener('click', (e) => {
      e.stopPropagation();
      $('quick-arrange-menu').classList.toggle('hidden');
    });
    document.addEventListener('click', (e) => {
      if (!e.target.closest('#quick-arrange-wrap')) {
        $('quick-arrange-menu').classList.add('hidden');
      }
    });
    $('quick-arrange-menu').addEventListener('click', async (e) => {
      const item = e.target.closest('[data-quick-grid]');
      if (!item) return;
      $('quick-arrange-menu').classList.add('hidden');
      const visibleSelectedSet = new Set(getVisibleSelectedProfileIds());
      const selectedRunning = state.profiles.filter((p) => p.running && visibleSelectedSet.has(p.id));
      const targetProfiles = selectedRunning.length > 0 ? selectedRunning : state.profiles.filter((p) => p.running);
      const grid = item.dataset.quickGrid;
      const presets = {
        auto: { cols: null, rows: null },
        '2x2': { cols: 2, rows: 2 },
        '3x2': { cols: 3, rows: 2 },
        '4x2': { cols: 4, rows: 2 },
      };
      const chosen = presets[grid] || presets.auto;
      await arrangeWindows({
        profile_ids: targetProfiles.map((p) => p.id),
        cols: chosen.cols,
        rows: chosen.rows,
        gap: Number(state.settings.default_grid_gap ?? 8),
        monitor_id: null,
      });
    });
    $('btn-open-full-tiler').addEventListener('click', () => {
      $('quick-arrange-menu').classList.add('hidden');
      switchView('sync');
    });

    $('btn-create-profile').addEventListener('click', () => openProfileModal(null));

    // Profiles Select All & Row checkboxes + row action delegation
    $('profiles-select-all').addEventListener('change', (e) => {
      const filtered = getFilteredProfiles();
      if (e.target.checked) {
        filtered.forEach((p) => state.selectedProfileIds.add(p.id));
      } else {
        filtered.forEach((p) => state.selectedProfileIds.delete(p.id));
      }
      renderProfilesTable();
    });

    $('profiles-tbody').addEventListener('change', (e) => {
      const cb = e.target.closest('.prof-row-check');
      if (!cb) return;
      if (cb.checked) state.selectedProfileIds.add(cb.dataset.id);
      else state.selectedProfileIds.delete(cb.dataset.id);
      renderProfilesTable();
    });

    $('profiles-tbody').addEventListener('click', (e) => {
      const btn = e.target.closest('[data-prof-action]');
      if (!btn) return;
      const id = btn.dataset.id;
      const action = btn.dataset.profAction;
      if (action === 'launch') launchProfile(id);
      else if (action === 'stop') stopProfile(id);
      else if (action === 'edit') {
        const prof = state.profiles.find((p) => p.id === id);
        if (prof) openProfileModal(prof);
      } else if (action === 'clone') cloneProfile(id);
      else if (action === 'cookies') openCookiesModal(id);
      else if (action === 'delete') confirmDeleteProfile(id);
    });

    // Bulk actions bar
    $('btn-bulk-clear').addEventListener('click', () => {
      getVisibleSelectedProfileIds().forEach((id) => state.selectedProfileIds.delete(id));
      renderProfilesTable();
    });
    document.querySelectorAll('[data-bulk-action]').forEach((btn) => {
      btn.addEventListener('click', () => {
        if (state.bulkBusy) return;
        const action = btn.dataset.bulkAction;
        if (action === 'assign_proxy' || action === 'assign_group') {
          openBulkAssignModal(action);
        } else if (action === 'delete') {
          const visibleCount = getVisibleSelectedProfileIds().length;
          if (visibleCount === 0) return;
          openConfirm({
            title: 'Xóa hàng loạt Profile',
            message: `Bạn có chắc muốn xóa vĩnh viễn ${visibleCount} profile đã chọn?`,
            confirmLabel: 'Xóa tất cả đã chọn',
            onConfirm: () => executeBulkProfiles('delete'),
          });
        } else {
          executeBulkProfiles(action);
        }
      });
    });

    $('form-bulk-assign').addEventListener('submit', async (e) => {
      e.preventDefault();
      const type = $('bulk-assign-type').value;
      closeModal('modal-bulk-assign');
      if (type === 'assign_proxy') {
        await executeBulkProfiles('assign_proxy', { proxy_id: $('bulk-proxy-select').value || null });
      } else if (type === 'assign_group') {
        await executeBulkProfiles('assign_group', { group_name: $('bulk-group-input').value.trim() || null });
      }
    });

    // Profile modal form
    $('form-profile').addEventListener('submit', (e) => {
      e.preventDefault();
      saveProfileForm(false);
    });
    $('btn-save-and-launch-profile').addEventListener('click', () => saveProfileForm(true));
    $('btn-randomize-fp').addEventListener('click', (e) => {
      e.preventDefault();
      e.stopPropagation();
      randomizeProfileFingerprint();
    });
    $('prof-os').addEventListener('change', invalidatePendingFingerprint);
    $('prof-proxy').addEventListener('change', invalidatePendingFingerprint);
    $('prof-proxy-inline').addEventListener('input', invalidatePendingFingerprint);
    $('prof-proxy-mode-group').addEventListener('click', (e) => {
      const btn = e.target.closest('[data-proxy-mode]');
      if (!btn) return;
      setProfileProxyMode(btn.dataset.proxyMode);
      if (btn.dataset.proxyMode === 'inline') {
        window.setTimeout(() => $('prof-proxy-inline').focus(), 20);
      }
      invalidatePendingFingerprint();
    });
    $('btn-switch-inline-proxy').addEventListener('click', () => {
      setProfileProxyMode('inline');
      window.setTimeout(() => $('prof-proxy-inline').focus(), 20);
      invalidatePendingFingerprint();
    });
    $('prof-core-policy').addEventListener('change', (e) => {
      $('prof-core-version').classList.toggle('hidden', e.target.value !== 'pin');
      invalidatePendingFingerprint();
    });
    $('prof-core-version').addEventListener('input', invalidatePendingFingerprint);
    $('prof-core-version').addEventListener('change', invalidatePendingFingerprint);
    document.querySelectorAll('input[name="prof-engine"]').forEach((r) => {
      r.addEventListener('change', () => {
        updateCoreVersionSuggestions(r.value);
        invalidatePendingFingerprint();
      });
    });

    // Cookies modal
    $('btn-cookies-reload').addEventListener('click', () => {
      if (state.cookiesProfileId) fetchCookiesForModal(state.cookiesProfileId);
    });
    $('btn-cookies-copy').addEventListener('click', () => {
      copyToClipboard($('cookies-json-editor').value, 'Đã sao chép JSON Cookies');
    });
    $('btn-cookies-download').addEventListener('click', () => {
      const content = $('cookies-json-editor').value || '[]';
      const blob = new Blob([content], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `cookies-${state.cookiesProfileId || 'profile'}.json`;
      a.click();
      URL.revokeObjectURL(url);
    });
    $('cookies-file-input').addEventListener('change', (e) => {
      const file = e.target.files && e.target.files[0];
      if (!file) return;
      const reader = new FileReader();
      reader.onload = () => {
        $('cookies-json-editor').value = String(reader.result || '');
        showToast(`Đã nạp tệp ${file.name} vào trình soạn thảo`, 'info');
      };
      reader.readAsText(file);
      e.target.value = '';
    });
    $('btn-cookies-import').addEventListener('click', importCookiesFromModal);

    // --- VIEW 2: PROXIES ---
    $('btn-proxy-add').addEventListener('click', addBulkProxies);
    $('btn-proxy-clear-input').addEventListener('click', () => {
      $('proxy-bulk-input').value = '';
      $('proxy-add-feedback').textContent = '';
    });
    $('proxy-search').addEventListener('input', (e) => {
      state.proxySearch = e.target.value;
      renderProxiesTable();
    });
    $('proxy-status-filter').addEventListener('change', (e) => {
      state.proxyStatusFilter = e.target.value;
      renderProxiesTable();
    });
    $('proxies-select-all').addEventListener('change', (e) => {
      const filtered = getFilteredProxies();
      if (e.target.checked) filtered.forEach((px) => state.selectedProxyIds.add(px.id));
      else filtered.forEach((px) => state.selectedProxyIds.delete(px.id));
      renderProxiesTable();
    });
    $('proxies-tbody').addEventListener('change', (e) => {
      const cb = e.target.closest('.proxy-row-check');
      if (!cb) return;
      if (cb.checked) state.selectedProxyIds.add(cb.dataset.id);
      else state.selectedProxyIds.delete(cb.dataset.id);
      renderProxiesTable();
    });
    $('proxies-tbody').addEventListener('click', (e) => {
      const btn = e.target.closest('[data-proxy-action]');
      if (!btn) return;
      if (btn.dataset.proxyAction === 'check') checkProxies([btn.dataset.id]);
      else if (btn.dataset.proxyAction === 'delete') confirmDeleteProxy(btn.dataset.id);
    });
    $('btn-check-selected-proxies').addEventListener('click', () => {
      checkProxies(getVisibleSelectedProxyIds());
    });
    $('btn-check-all-proxies').addEventListener('click', () => {
      checkProxies(state.proxies.map((px) => px.id));
    });

    // --- VIEW 3: SYNCHRONIZER & TILER ---
    $('btn-refresh-monitors').addEventListener('click', () => loadMonitors());
    $('tiler-presets').addEventListener('click', (e) => {
      const btn = e.target.closest('.preset-btn');
      if (!btn) return;
      document.querySelectorAll('#tiler-presets .preset-btn').forEach((b) => b.classList.toggle('active', b === btn));
      if (btn.dataset.preset === 'auto') {
        $('tiler-cols').value = '';
        $('tiler-rows').value = '';
      } else {
        $('tiler-cols').value = btn.dataset.cols;
        $('tiler-rows').value = btn.dataset.rows;
      }
      $('tiler-cols').dataset.dirty = '1';
      $('tiler-rows').dataset.dirty = '1';
    });
    ['tiler-cols', 'tiler-rows'].forEach((id) => {
      $(id).addEventListener('input', (e) => {
        e.target.dataset.dirty = '1';
        document.querySelectorAll('#tiler-presets .preset-btn').forEach((b) => b.classList.remove('active'));
      });
    });
    $('tiler-gap').addEventListener('input', (e) => {
      e.target.dataset.dirty = '1';
    });
    $('btn-tiler-select-all').addEventListener('click', () => {
      state.profiles.filter((p) => p.running).forEach((p) => state.tilerSelectedIds.add(p.id));
      state.tilerSelectionInitialized = true;
      renderSyncAndTiler();
    });
    $('tiler-profile-list').addEventListener('change', (e) => {
      const cb = e.target.closest('.tiler-prof-cb');
      if (!cb) return;
      state.tilerSelectionInitialized = true;
      if (cb.checked) state.tilerSelectedIds.add(cb.dataset.id);
      else state.tilerSelectedIds.delete(cb.dataset.id);
    });
    $('btn-arrange-now').addEventListener('click', () => {
      const colsVal = Number($('tiler-cols').value);
      const rowsVal = Number($('tiler-rows').value);
      const gapVal = Number($('tiler-gap').value);
      arrangeWindows({
        profile_ids: Array.from(state.tilerSelectedIds),
        cols: colsVal > 0 ? colsVal : null,
        rows: rowsVal > 0 ? rowsVal : null,
        gap: Number.isFinite(gapVal) ? gapVal : 8,
        monitor_id: $('tiler-monitor-select').value || null,
      });
    });

    $('sync-launch-candidates').addEventListener('change', (e) => {
      const cb = e.target.closest('.sync-launch-cb');
      if (!cb) return;
      if (cb.checked) state.syncLaunchIds.add(cb.dataset.id);
      else state.syncLaunchIds.delete(cb.dataset.id);
    });
    $('btn-launch-selected-sync').addEventListener('click', launchSelectedForSync);

    $('sync-master-select').addEventListener('change', () => {
      state.syncSelectedSlaves.delete($('sync-master-select').value);
      renderSyncSlavesList();
    });
    $('btn-sync-select-all-slaves').addEventListener('click', () => {
      const masterId = $('sync-master-select').value;
      state.profiles.filter((p) => p.running && p.id !== masterId).forEach((p) => state.syncSelectedSlaves.add(p.id));
      renderSyncSlavesList();
    });
    $('sync-slave-list').addEventListener('change', (e) => {
      const cb = e.target.closest('.sync-slave-cb');
      if (!cb) return;
      if (cb.checked) state.syncSelectedSlaves.add(cb.dataset.id);
      else state.syncSelectedSlaves.delete(cb.dataset.id);
    });

    // Jitter sliders <-> numbers
    $('sync-jitter-min-range').addEventListener('input', (e) => {
      $('sync-jitter-min').dataset.dirty = '1';
      syncJitterPair('min', e.target.value);
    });
    $('sync-jitter-min').addEventListener('input', (e) => {
      e.target.dataset.dirty = '1';
      syncJitterPair('min', e.target.value);
    });
    $('sync-jitter-max-range').addEventListener('input', (e) => {
      $('sync-jitter-max').dataset.dirty = '1';
      syncJitterPair('max', e.target.value);
    });
    $('sync-jitter-max').addEventListener('input', (e) => {
      e.target.dataset.dirty = '1';
      syncJitterPair('max', e.target.value);
    });
    $('sync-click-jitter-range').addEventListener('input', (e) => {
      $('sync-click-jitter').dataset.dirty = '1';
      syncJitterPair('click', e.target.value);
    });
    $('sync-click-jitter').addEventListener('input', (e) => {
      e.target.dataset.dirty = '1';
      syncJitterPair('click', e.target.value);
    });

    $('btn-sync-start').addEventListener('click', startSyncSession);
    $('btn-sync-stop').addEventListener('click', stopSyncSession);
    $('btn-sync-navigate').addEventListener('click', broadcastSyncUrl);
    $('sync-broadcast-url').addEventListener('keydown', (e) => {
      if (e.key === 'Enter') {
        e.preventDefault();
        broadcastSyncUrl();
      }
    });

    // --- VIEW 4: BROWSER CORES ---
    $('cores-auto-update-toggle').addEventListener('change', (e) => {
      saveSettings({ auto_update_cores: e.target.checked });
    });
    $('btn-cores-check-updates').addEventListener('click', checkCoreUpdates);
    document.querySelectorAll('[data-core-install]').forEach((btn) => {
      btn.addEventListener('click', () => installCore(btn.dataset.coreInstall));
    });
    $('view-cores').addEventListener('click', (e) => {
      const actBtn = e.target.closest('[data-core-activate]');
      if (actBtn) {
        activateCore(actBtn.dataset.coreActivate, actBtn.dataset.version);
        return;
      }
      const delBtn = e.target.closest('[data-core-delete]');
      if (delBtn) {
        confirmDeleteCore(delBtn.dataset.coreDelete, delBtn.dataset.version);
      }
    });

    // --- VIEW 5: BACKUP & RESTORE ---
    document.querySelectorAll('input[name="backup-mode"]').forEach((r) => {
      r.addEventListener('change', () => {
        $('backup-profile-picker-wrap').classList.toggle('hidden', r.value !== 'selected');
      });
    });
    $('btn-backup-select-all').addEventListener('click', () => {
      state.profiles.forEach((p) => state.backupSelectedIds.add(p.id));
      renderBackupProfileList();
    });
    $('backup-profile-list').addEventListener('change', (e) => {
      const cb = e.target.closest('.backup-prof-cb');
      if (!cb) return;
      if (cb.checked) state.backupSelectedIds.add(cb.dataset.id);
      else state.backupSelectedIds.delete(cb.dataset.id);
    });
    $('btn-create-backup').addEventListener('click', createBackup);
    $('btn-refresh-backups').addEventListener('click', () => loadBackups());
    $('backups-tbody').addEventListener('click', (e) => {
      const restoreBtn = e.target.closest('[data-restore-file]');
      if (restoreBtn) {
        openRestoreModal(restoreBtn.dataset.restoreFile, restoreBtn.dataset.encrypted === '1');
        return;
      }
      const delBtn = e.target.closest('[data-delete-backup]');
      if (delBtn) {
        confirmDeleteBackup(delBtn.dataset.deleteBackup);
      }
    });
    $('restore-confirm').addEventListener('change', (e) => {
      $('btn-confirm-restore').disabled = !e.target.checked;
    });
    $('form-restore').addEventListener('submit', submitRestoreBackup);

    // --- VIEW 6: MCP, SETTINGS & DIAGNOSTICS ---
    $('btn-toggle-mcp-token').addEventListener('click', () => {
      state.mcpTokenRevealed = !state.mcpTokenRevealed;
      renderMcpSnippets();
    });
    $('btn-refresh-mcp').addEventListener('click', () => loadMcpConfig());
    document.querySelectorAll('[data-copy-target]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const el = $(btn.dataset.copyTarget);
        if (el) copyToClipboard(el.textContent, 'Đã sao chép cấu hình MCP JSON');
      });
    });
    $('btn-copy-mcp-http').addEventListener('click', () => {
      const { httpCopyText } = buildMcpSnippets(true);
      copyToClipboard(httpCopyText, 'Đã sao chép cấu hình Streamable HTTP kèm Bearer Token');
    });

    $('btn-save-settings').addEventListener('click', () => saveSettings(null));
    $('btn-refresh-diagnostics').addEventListener('click', () => loadDiagnostics());
    $('btn-copy-diagnostics').addEventListener('click', () => {
      const text = JSON.stringify(state.diagnostics || {}, null, 2);
      copyToClipboard(text, 'Đã sao chép Diagnostics JSON (đã ẩn thông tin nhạy cảm) để gửi AI');
    });
    $('diag-log-level').addEventListener('change', (e) => {
      state.diagLogLevel = e.target.value;
      renderDiagnosticsLogs();
    });
    $('diag-log-search').addEventListener('input', (e) => {
      state.diagLogSearch = e.target.value;
      renderDiagnosticsLogs();
    });
  }

  // ==================== BOOTSTRAP ====================

  async function init() {
    bindEvents();
    manageProfilesPolling();
    await Promise.allSettled([
      loadProfiles(),
      loadProxies(true),
      loadCores(true),
      loadSyncStatus(true),
      loadSettings(true),
      loadMonitors(true),
      loadDiagnostics(true),
    ]);
  }

  document.addEventListener('DOMContentLoaded', init);
})();
