import { initSheetSync } from './sheet_sync.js';

const tauriCore = window.__TAURI__?.core;
const tauriEvent = window.__TAURI__?.event;

async function invoke(cmd, args = {}) {
  if (!tauriCore?.invoke) {
    throw new Error('未检测到 Tauri 运行环境。');
  }
  return tauriCore.invoke(cmd, args);
}

const CANONICAL_PROBLEM_TYPES = [
  '【描述不清】',
  '【不做处理】',
  '【操作问题】',
  '【信号问题】',
  '【绑定问题】',
  '【配置问题】',
  '【现场测绘】',
  '【地图问题】',
  '【硬件故障】',
  '【基站问题】',
  '【软件问题】',
  '【定位问题】',
  '【过保修期】',
];

// ===== 主题切换 =====
function initThemeSync() {
  const picker = document.getElementById('theme');
  const themes = window.HIS_THEMES || {};
  if (!picker || !Object.keys(themes).length) return;
  for (const name of Object.keys(themes)) picker.add(new Option(name, name));

  function savedTheme() {
    try {
      return localStorage.getItem('wre-theme') || localStorage.getItem('his-theme');
    } catch {
      return null;
    }
  }
  function applyTheme(name) {
    if (!themes[name]) name = '云岚浅色';
    for (const [key, value] of Object.entries(themes[name])) {
      document.documentElement.style.setProperty(`--${key}`, value);
    }
    picker.value = name;
  }
  applyTheme(savedTheme());
  picker.addEventListener('change', () => {
    applyTheme(picker.value);
    try {
      localStorage.setItem('wre-theme', picker.value);
    } catch { /* ignore */ }
  });
}

const AI_PRESETS = {
  openai: {
    baseUrl: 'https://api.openai.com/v1',
    model: 'gpt-4.1-mini',
  },
  deepseek: {
    baseUrl: 'https://api.deepseek.com',
    model: 'deepseek-flash',
  },
  qwen: {
    baseUrl: 'https://dashscope.aliyuncs.com/compatible-mode/v1',
    model: 'qwen-vl-max-latest',
  },
  zhipu: {
    baseUrl: 'https://open.bigmodel.cn/api/paas/v4',
    model: 'glm-4v-plus',
  },
  doubao: {
    baseUrl: 'https://ark.cn-beijing.volces.com/api/v3',
    model: 'doubao-1-5-vision-pro-32k-250115',
  },
  ollama: {
    baseUrl: 'http://127.0.0.1:11434/v1',
    model: 'qwen2.5vl:7b',
  },
};

const presetApiKeys = new Map();
let aiKeyOrigin = null;

const LEDGER_SORT_MODES = new Set(['acquired_occurred', 'occurred']);

function loadSavedSortMode() {
  try {
    const saved = localStorage.getItem('wre-ledger-sort');
    if (saved && LEDGER_SORT_MODES.has(saved)) return saved;
  } catch { /* ignore */ }
  return 'acquired_occurred';
}

const state = {
  records: [],
  settings: null,
  selectedIds: new Set(),
  filter: 'all',
  sortMode: loadSavedSortMode(),
  search: '',
  imageQueue: [],
  wechatRead: null,
  wechatReadMode: 'manual',
  busy: false,
  analysisStage: '',
  watchEnabled: false,
  saveTimer: null,
  onlineTargets: [],
  pendingPushRecords: [],
  lastExtractedIds: [],
  draftOnlineTargets: [],
  draftEndpoints: [],
  selectedEndpointUid: null,
  endpointSearch: '',
  endpointTestStatus: new Map(),
  verifyTargetRecordId: null,
};

let endpointDraftSeq = 0;
function hasEndpointCredentials(ep) {
  return Boolean(ep && (ep.user || '').trim() && (ep.password || '').trim());
}
function shortEndpointHost(raw) {
  try { return new URL(raw).host; }
  catch { return (raw || '').trim() || '未填地址'; }
}
function makeDraftEndpoint(ep) {
  return {
    _uid: ep._uid || `ep-${++endpointDraftSeq}`,
    name: ep.name || '',
    label: ep.label || '',
    url: ep.url || '',
    user: ep.user || '',
    password: ep.password || '',
    preset: Boolean(ep.preset),
  };
}

const el = {
  btnToggleWatch: document.getElementById('btnToggleWatch'),
  watchLabel: document.getElementById('watchLabel'),
  btnOpenTencentDoc: document.getElementById('btnOpenTencentDoc'),
  btnOpenCollector: document.getElementById('btnOpenCollector'),
  btnOpenSettings: document.getElementById('btnOpenSettings'),
  btnCheckUpdate: document.getElementById('btnCheckUpdate'),

  wechatImageReadHint: document.getElementById('wechatImageReadHint'),

  dropZone: document.getElementById('dropZone'),
  fileInput: document.getElementById('fileInput'),
  btnReadClipboardImg: document.getElementById('btnReadClipboardImg'),
  btnSelectFiles: document.getElementById('btnSelectFiles'),
  queueSummary: document.getElementById('queueSummary'),
  btnClearQueue: document.getElementById('btnClearQueue'),
  imageQueue: document.getElementById('imageQueue'),
  aiStatusHint: document.getElementById('aiStatusHint'),

  rawTextInput: document.getElementById('rawTextInput'),
  wechatReader: document.getElementById('wechatReader'),
  wechatReaderTitle: document.getElementById('wechatReaderTitle'),
  wechatClipboardHint: document.getElementById('wechatClipboardHint'),
  textTargetChatInput: document.getElementById('textTargetChatInput'),
  wechatReadSender: document.getElementById('wechatReadSender'),
  wechatReadStart: document.getElementById('wechatReadStart'),
  wechatReadEnd: document.getElementById('wechatReadEnd'),
  btnReadWechatChat: document.getElementById('btnReadWechatChat'),
  btnReadWechatSelection: document.getElementById('btnReadWechatSelection'),
  btnAnalyzeWechatBatch: document.getElementById('btnAnalyzeWechatBatch'),
  btnReadClipboardText: document.getElementById('btnReadClipboardText'),
  btnClearText: document.getElementById('btnClearText'),
  btnExtractTextLocal: document.getElementById('btnExtractTextLocal'),

  extractResultBox: document.getElementById('extractResultBox'),
  extractResultTitle: document.getElementById('extractResultTitle'),
  extractResultBody: document.getElementById('extractResultBody'),
  btnToggleRawOutput: document.getElementById('btnToggleRawOutput'),
  extractRawPre: document.getElementById('extractRawPre'),

  searchInput: document.getElementById('searchInput'),
  filterBtns: Array.from(document.querySelectorAll('.filter-btn')),
  sortModeSelect: document.getElementById('sortModeSelect'),
  activeEndpointSelect: document.getElementById('activeEndpointSelect'),
  btnVerifyLocos: document.getElementById('btnVerifyLocos'),
  btnAddRow: document.getElementById('btnAddRow'),
  locoLookupLink: document.getElementById('locoLookupLink'),
  btnMarkSynced: document.getElementById('btnMarkSynced'),
  btnMarkUnsynced: document.getElementById('btnMarkUnsynced'),
  btnDeleteSelected: document.getElementById('btnDeleteSelected'),
  btnPushOnlineSheet: document.getElementById('btnPushOnlineSheet'),
  btnCopyTencent: document.getElementById('btnCopyTencent'),
  btnPushApi: document.getElementById('btnPushApi'),
  btnExportCsv: document.getElementById('btnExportCsv'),

  selectAllCheckbox: document.getElementById('selectAllCheckbox'),
  ledgerBody: document.getElementById('ledgerBody'),
  emptyLedger: document.getElementById('emptyLedger'),
  statusCounts: document.getElementById('statusCounts'),
  statusSelection: document.getElementById('statusSelection'),
  statusModel: document.getElementById('statusModel'),

  pushOnlineDialog: document.getElementById('pushOnlineDialog'),
  btnClosePushOnline: document.getElementById('btnClosePushOnline'),
  btnCancelPushOnline: document.getElementById('btnCancelPushOnline'),
  btnDryRunPushOnline: document.getElementById('btnDryRunPushOnline'),
  btnConfirmPushOnline: document.getElementById('btnConfirmPushOnline'),
  btnLoginOnlineFromPush: document.getElementById('btnLoginOnlineFromPush'),
  btnManageTargetsFromPush: document.getElementById('btnManageTargetsFromPush'),
  btnImportTargetsFromPush: document.getElementById('btnImportTargetsFromPush'),
  btnSaveCurrentAsTarget: document.getElementById('btnSaveCurrentAsTarget'),
  btnGoCollectorAuth: document.getElementById('btnGoCollectorAuth'),
  pushAuthBadge: document.getElementById('pushAuthBadge'),
  pushOnlineTargetSelect: document.getElementById('pushOnlineTargetSelect'),
  pushOnlineUrl: document.getElementById('pushOnlineUrl'),
  pushOnlineSheetName: document.getElementById('pushOnlineSheetName'),
  pushOnlinePreview: document.getElementById('pushOnlinePreview'),
  pushOnlineStatus: document.getElementById('pushOnlineStatus'),

  verifyLocoDialog: document.getElementById('verifyLocoDialog'),
  btnCloseVerifyLoco: document.getElementById('btnCloseVerifyLoco'),
  btnCancelVerifyLoco: document.getElementById('btnCancelVerifyLoco'),
  verifyEndpointSummary: document.getElementById('verifyEndpointSummary'),
  btnImportEndpointsFromVerify: document.getElementById('btnImportEndpointsFromVerify'),
  btnManageEndpointsFromVerify: document.getElementById('btnManageEndpointsFromVerify'),
  verifyBatchTitle: document.getElementById('verifyBatchTitle'),
  btnCleanLocosOffline: document.getElementById('btnCleanLocosOffline'),
  verifyEndpointSelect: document.getElementById('verifyEndpointSelect'),
  verifyIncludeEvidence: document.getElementById('verifyIncludeEvidence'),
  verifyAutoApply: document.getElementById('verifyAutoApply'),
  verifyLocoStatus: document.getElementById('verifyLocoStatus'),
  btnRunVerifyBatch: document.getElementById('btnRunVerifyBatch'),
  verifyManualTitle: document.getElementById('verifyManualTitle'),
  verifyManualQuery: document.getElementById('verifyManualQuery'),
  btnVerifyManualSearch: document.getElementById('btnVerifyManualSearch'),
  verifyManualResults: document.getElementById('verifyManualResults'),

  collectorDialog: document.getElementById('collectorDialog'),
  collectorForm: document.getElementById('collectorForm'),
  collectorTabs: Array.from(document.querySelectorAll('.collector-tab')),
  collectorTabBasic: document.getElementById('collectorTabBasic'),
  collectorTabAdvanced: document.getElementById('collectorTabAdvanced'),
  btnCloseCollector: document.getElementById('btnCloseCollector'),
  btnCancelCollector: document.getElementById('btnCancelCollector'),
  btnSaveCollector: document.getElementById('btnSaveCollector'),
  btnCollectorDryRun: document.getElementById('btnCollectorDryRun'),
  btnCollectorRunNow: document.getElementById('btnCollectorRunNow'),
  btnLoginOnlineFromCollector: document.getElementById('btnLoginOnlineFromCollector'),
  btnCopyCliCmd: document.getElementById('btnCopyCliCmd'),
  collectorConfigPathHint: document.getElementById('collectorConfigPathHint'),
  colChat: document.getElementById('colChat'),
  colSender: document.getElementById('colSender'),
  colSheetUrl: document.getElementById('colSheetUrl'),
  colSheetName: document.getElementById('colSheetName'),
  colLookback: document.getElementById('colLookback'),
  colPythonExe: document.getElementById('colPythonExe'),
  colAuthState: document.getElementById('colAuthState'),
  colClientId: document.getElementById('colClientId'),
  colOpenId: document.getElementById('colOpenId'),
  colClientSecret: document.getElementById('colClientSecret'),
  colRefreshToken: document.getElementById('colRefreshToken'),
  colAccessToken: document.getElementById('colAccessToken'),
  collectorCliExample: document.getElementById('collectorCliExample'),
  collectorRunResult: document.getElementById('collectorRunResult'),

  settingsDialog: document.getElementById('settingsDialog'),
  settingsForm: document.getElementById('settingsForm'),
  btnCloseSettings: document.getElementById('btnCloseSettings'),
  btnCancelSettings: document.getElementById('btnCancelSettings'),
  modalTabs: Array.from(document.querySelectorAll('#settingsDialog .modal-tab')),
  settingsTabAi: document.getElementById('settingsTabAi'),
  settingsTabTencent: document.getElementById('settingsTabTencent'),
  settingsTabEndpoints: document.getElementById('settingsTabEndpoints'),
  settingsTabRules: document.getElementById('settingsTabRules'),
  btnImportHisTargets: document.getElementById('btnImportHisTargets'),
  btnAddOnlineTarget: document.getElementById('btnAddOnlineTarget'),
  onlineTargetsList: document.getElementById('onlineTargetsList'),
  qqdocsOauthStatus: document.getElementById('qqdocsOauthStatus'),
  qqdocsOauthStatusText: document.getElementById('qqdocsOauthStatusText'),
  qqOauthClientId: document.getElementById('qqOauthClientId'),
  qqOauthClientSecret: document.getElementById('qqOauthClientSecret'),
  qqOauthRedirectUri: document.getElementById('qqOauthRedirectUri'),
  qqOauthOpenId: document.getElementById('qqOauthOpenId'),
  btnSaveQqOauthCfg: document.getElementById('btnSaveQqOauthCfg'),
  btnStartQqOauth: document.getElementById('btnStartQqOauth'),
  btnRefreshQqToken: document.getElementById('btnRefreshQqToken'),
  qqOauthManualCode: document.getElementById('qqOauthManualCode'),
  btnExchangeQqCode: document.getElementById('btnExchangeQqCode'),
  btnImportHisEndpoints: document.getElementById('btnImportHisEndpoints'),
  btnAddEndpoint: document.getElementById('btnAddEndpoint'),
  endpointsConfigList: document.getElementById('endpointsConfigList'),
  cfgAutoVerifyAfterExtract: document.getElementById('cfgAutoVerifyAfterExtract'),
  wreEpNarrowSelect: document.getElementById('wreEpNarrowSelect'),
  wreEpNarrowAdd: document.getElementById('wreEpNarrowAdd'),
  wreEpCount: document.getElementById('wreEpCount'),
  wreEpSearchWrap: document.getElementById('wreEpSearchWrap'),
  wreEpSearch: document.getElementById('wreEpSearch'),
  wreEpSearchClear: document.getElementById('wreEpSearchClear'),
  wreEpTitle: document.getElementById('wreEpTitle'),
  wreEpModeBadge: document.getElementById('wreEpModeBadge'),
  wreEpPresetBanner: document.getElementById('wreEpPresetBanner'),
  wreEpLabel: document.getElementById('wreEpLabel'),
  wreEpName: document.getElementById('wreEpName'),
  wreEpKeyLockHint: document.getElementById('wreEpKeyLockHint'),
  wreEpUrl: document.getElementById('wreEpUrl'),
  wreEpUser: document.getElementById('wreEpUser'),
  wreEpPassword: document.getElementById('wreEpPassword'),
  btnWreEpTest: document.getElementById('btnWreEpTest'),
  wreEpTestStatus: document.getElementById('wreEpTestStatus'),
  btnWreEpDelete: document.getElementById('btnWreEpDelete'),
  wreEpPresetFootHint: document.getElementById('wreEpPresetFootHint'),
  presetChips: Array.from(document.querySelectorAll('.preset-chip')),
  cfgProviderApi: document.getElementById('cfgProviderApi'),
  cfgProviderCodex: document.getElementById('cfgProviderCodex'),
  cfgProviderAgy: document.getElementById('cfgProviderAgy'),
  aiApiFields: document.getElementById('aiApiFields'),
  aiCodexFields: document.getElementById('aiCodexFields'),
  aiAgyFields: document.getElementById('aiAgyFields'),
  cfgAgyBin: document.getElementById('cfgAgyBin'),
  cfgAgyModel: document.getElementById('cfgAgyModel'),
  btnCheckAgyUsage: document.getElementById('btnCheckAgyUsage'),
  agyUsageResult: document.getElementById('agyUsageResult'),
  cfgAiBaseUrl: document.getElementById('cfgAiBaseUrl'),
  cfgAiApiKey: document.getElementById('cfgAiApiKey'),
  cfgAiModel: document.getElementById('cfgAiModel'),
  cfgCodexBin: document.getElementById('cfgCodexBin'),
  cfgCodexModel: document.getElementById('cfgCodexModel'),
  codexStatusBox: document.getElementById('codexStatusBox'),
  codexStatusText: document.getElementById('codexStatusText'),
  btnCheckCodexStatus: document.getElementById('btnCheckCodexStatus'),
  btnLaunchCodexLogin: document.getElementById('btnLaunchCodexLogin'),
  cfgSliceHeight: document.getElementById('cfgSliceHeight'),
  cfgSliceOverlap: document.getElementById('cfgSliceOverlap'),
  cfgAiTimeout: document.getElementById('cfgAiTimeout'),
  cfgExtraPrompt: document.getElementById('cfgExtraPrompt'),
  btnTestAi: document.getElementById('btnTestAi'),
  testAiResult: document.getElementById('testAiResult'),

  cfgDocUrl: document.getElementById('cfgDocUrl'),
  cfgIncludeHeader: document.getElementById('cfgIncludeHeader'),
  cfgPrependSeq: document.getElementById('cfgPrependSeq'),
  cfgAutoSynced: document.getElementById('cfgAutoSynced'),
  cfgWebhookEnabled: document.getElementById('cfgWebhookEnabled'),
  cfgWebhookUrl: document.getElementById('cfgWebhookUrl'),
  cfgWebhookToken: document.getElementById('cfgWebhookToken'),

  cfgDefVer: document.getElementById('cfgDefVer'),
  cfgDefOwner: document.getElementById('cfgDefOwner'),
  cfgDefStatus: document.getElementById('cfgDefStatus'),
  cfgCustomLocoRegex: document.getElementById('cfgCustomLocoRegex'),

  previewDialog: document.getElementById('previewDialog'),
  previewTitle: document.getElementById('previewTitle'),
  previewImg: document.getElementById('previewImg'),
  btnClosePreview: document.getElementById('btnClosePreview'),

  toastStack: document.getElementById('toastStack'),
};

function showToast(message, level = 'info', duration = 3600) {
  const node = document.createElement('div');
  node.className = `toast ${level}`;
  node.textContent = message;
  el.toastStack.appendChild(node);
  window.setTimeout(() => {
    node.remove();
  }, duration);
}

function formatErr(err) {
  if (!err) return '未知错误';
  if (typeof err === 'string') return err;
  if (err.message) return err.message;
  try {
    return JSON.stringify(err);
  } catch {
    return String(err);
  }
}

function fileToDataUrl(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ''));
    reader.onerror = () => reject(new Error(`读取文件失败：${file.name}`));
    reader.readAsDataURL(file);
  });
}

const MAX_IMAGE_QUEUE_ITEMS = 40;
const MAX_IMAGE_QUEUE_BYTES = 48 * 1024 * 1024;
const QUEUE_THUMB_MAX_DIM = 160;

function imageQueueBytes() {
  return state.imageQueue.reduce((acc, item) => acc + (item.dataUrl ? item.dataUrl.length : 0), 0);
}

function canEnqueueImage(inspected) {
  if (state.imageQueue.length >= MAX_IMAGE_QUEUE_ITEMS) {
    showToast(`待识别图片队列已达上限（${MAX_IMAGE_QUEUE_ITEMS} 张），请先识别或清空部分图片。`, 'warn', 4200);
    return false;
  }
  const nextBytes = imageQueueBytes() + (inspected.dataUrl ? inspected.dataUrl.length : 0);
  if (nextBytes > MAX_IMAGE_QUEUE_BYTES) {
    showToast('待识别图片队列总占用已达上限（48 MB），请先识别或清空部分图片。', 'warn', 4200);
    return false;
  }
  return true;
}

function buildQueueThumbnail(dataUrl) {
  return new Promise((resolve) => {
    const probe = new Image();
    probe.onload = () => {
      try {
        const w = probe.naturalWidth || 1;
        const h = probe.naturalHeight || 1;
        const scale = Math.min(1, QUEUE_THUMB_MAX_DIM / Math.max(w, h));
        const tw = Math.max(1, Math.round(w * scale));
        const th = Math.max(1, Math.round(h * scale));
        const canvas = document.createElement('canvas');
        canvas.width = tw;
        canvas.height = th;
        const ctx = canvas.getContext('2d');
        if (!ctx) {
          resolve('');
          return;
        }
        ctx.drawImage(probe, 0, 0, tw, th);
        const thumb = canvas.toDataURL('image/jpeg', 0.72);
        canvas.width = 0;
        canvas.height = 0;
        resolve(thumb);
      } catch {
        resolve('');
      } finally {
        probe.onload = null;
        probe.onerror = null;
        probe.src = '';
      }
    };
    probe.onerror = () => {
      probe.onload = null;
      probe.onerror = null;
      probe.src = '';
      resolve('');
    };
    probe.src = dataUrl;
  });
}

function attachQueueThumb(item, imgEl) {
  if (item.thumbUrl) {
    imgEl.src = item.thumbUrl;
    return;
  }
  if (!item._thumbPromise) {
    item._thumbPromise = buildQueueThumbnail(item.dataUrl).then((thumb) => {
      item.thumbUrl = thumb || item.dataUrl;
      return item.thumbUrl;
    });
  }
  item._thumbPromise.then((url) => {
    if (imgEl.isConnected && state.imageQueue.includes(item)) {
      imgEl.src = url;
    }
  });
}

async function enqueueImageDataUrl(name, dataUrl) {
  try {
    const inspected = await invoke('wre_inspect_image', { name, dataUrl });
    if (state.imageQueue.some((item) => item.hash === inspected.hash)) {
      showToast(`截图「${name}」已在队列中，已自动去重。`, 'warn');
      return;
    }
    if (!canEnqueueImage(inspected)) {
      return;
    }
    state.imageQueue.push(inspected);
    renderImageQueue();
  } catch (err) {
    showToast(formatErr(err), 'err');
  }
}

async function enqueueImageFiles(files) {
  for (const file of files) {
    try {
      await enqueueImageDataUrl(file.name || '粘贴图片', await fileToDataUrl(file));
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  }
}

function enqueueInspectedImage(inspected, fromWatch = false) {
  if (state.imageQueue.some((item) => item.hash === inspected.hash)) {
    if (!fromWatch) {
      showToast('该截图已在待识别队列中。', 'warn');
    }
    return;
  }
  if (!canEnqueueImage(inspected)) {
    return;
  }
  state.imageQueue.push(inspected);
  renderImageQueue();
  if (fromWatch) {
    showToast(
      `已接收剪贴板图片（${inspected.width}×${inspected.height}，将切 ${inspected.sliceCount} 片）`,
      'ok',
    );
  }
}

function renderImageQueue() {
  const totalSlices = state.imageQueue.reduce((acc, item) => acc + (item.sliceCount || 1), 0);
  el.queueSummary.textContent =
    state.imageQueue.length > 0
      ? `图片（${state.imageQueue.length} 张 · 共 ${totalSlices} 片）`
      : '图片（0 张）';
  el.btnClearQueue.disabled = state.imageQueue.length === 0 || state.busy;
  syncAnalysisActions();

  el.imageQueue.innerHTML = '';
  el.imageQueue.classList.toggle('hidden', state.imageQueue.length === 0);

  for (let i = 0; i < state.imageQueue.length; i += 1) {
    const item = state.imageQueue[i];
    const row = document.createElement('div');
    row.className = 'queue-item';

    const img = document.createElement('img');
    img.className = 'queue-thumb';
    img.alt = item.name;
    img.loading = 'lazy';
    attachQueueThumb(item, img);
    img.addEventListener('click', () => {
      el.previewTitle.textContent = `${item.name}（${item.width}×${item.height}）`;
      el.previewImg.src = item.dataUrl;
      el.previewDialog.showModal();
    });

    const meta = document.createElement('div');
    meta.className = 'queue-meta';
    const nameEl = document.createElement('div');
    nameEl.className = 'queue-name';
    nameEl.textContent = item.name;
    nameEl.title = item.name;

    const dimsEl = document.createElement('div');
    dimsEl.className = 'queue-dims';
    const sizeText = document.createElement('span');
    sizeText.textContent = `${item.width}×${item.height}`;
    dimsEl.appendChild(sizeText);
    if (item.sliceCount > 1) {
      const badge = document.createElement('span');
      badge.className = 'slice-badge';
      badge.textContent = `自动切 ${item.sliceCount} 片`;
      dimsEl.appendChild(badge);
    }

    meta.appendChild(nameEl);
    meta.appendChild(dimsEl);

    const removeBtn = document.createElement('button');
    removeBtn.type = 'button';
    removeBtn.className = 'queue-remove';
    removeBtn.textContent = '×';
    removeBtn.title = '移出队列';
    removeBtn.addEventListener('click', () => {
      state.imageQueue.splice(i, 1);
      renderImageQueue();
    });

    row.appendChild(img);
    row.appendChild(meta);
    row.appendChild(removeBtn);
    el.imageQueue.appendChild(row);
  }
}

// 仅用于比较。台账车号和登记表原文始终保留来源写法。
function df4MatchKey(value) {
  const match = /^df4b?(?:[\s_—–－―−-]*(\d{1,6})([a-z]?))?$/i.exec(String(value || '').trim());
  if (!match) return '';
  return match[1] ? 'DF4-' + match[1].padStart(4, '0') + match[2].toUpperCase() : 'DF4';
}

function parseRecordTimestamp(raw) {
  const s = String(raw || '').trim();
  if (!s) return null;
  const m = /^(\d{4})[-/](\d{1,2})[-/](\d{1,2})(?:[ T](\d{1,2}):(\d{2})(?::(\d{2}))?)?$/.exec(s);
  if (m) {
    const y = Number(m[1]);
    const mo = Number(m[2]);
    const d = Number(m[3]);
    const h = m[4] ? Number(m[4]) : 0;
    const mi = m[5] ? Number(m[5]) : 0;
    const sec = m[6] ? Number(m[6]) : 0;
    if (mo < 1 || mo > 12 || d < 1 || d > 31 || h > 23 || mi > 59 || sec > 59) return null;
    const dt = new Date(y, mo - 1, d, h, mi, sec);
    if (dt.getFullYear() !== y || dt.getMonth() !== mo - 1 || dt.getDate() !== d) return null;
    return dt.getTime();
  }
  if (/(?:Z|[+-]\d{2}:?\d{2})$/i.test(s)) {
    const parsed = Date.parse(s);
    return Number.isNaN(parsed) ? null : parsed;
  }
  return null;
}

function compareTimestampDesc(a, b) {
  if (a === b) return 0;
  if (a === null) return 1;
  if (b === null) return -1;
  return b - a;
}

function sortLedgerRecords(records, mode = state.sortMode) {
  const decorated = records.map((rec, index) => ({
    rec,
    index,
    acquiredTs: parseRecordTimestamp(rec.createdAt),
    occurredTs: parseRecordTimestamp(rec.occurredAt),
  }));
  decorated.sort((a, b) => {
    if (mode === 'occurred') {
      const byOccurred = compareTimestampDesc(a.occurredTs, b.occurredTs);
      if (byOccurred !== 0) return byOccurred;
      const byAcquired = compareTimestampDesc(a.acquiredTs, b.acquiredTs);
      if (byAcquired !== 0) return byAcquired;
      return a.index - b.index;
    }
    const byAcquired = compareTimestampDesc(a.acquiredTs, b.acquiredTs);
    if (byAcquired !== 0) return byAcquired;
    const byOccurred = compareTimestampDesc(a.occurredTs, b.occurredTs);
    if (byOccurred !== 0) return byOccurred;
    return a.index - b.index;
  });
  return decorated.map((item) => item.rec);
}

function getFilteredRecords() {
  const q = state.search.trim().toLowerCase();
  const df4 = df4MatchKey(q);
  const filtered = state.records.filter((rec) => {
    if (state.filter === 'synced' && !rec.synced) return false;
    if (state.filter === 'unsynced' && rec.synced) return false;
    if (!q) return true;
    const hay = [
      rec.locomotiveNo,
      rec.deviceVersion,
      rec.trainNo,
      rec.occurredAt,
      rec.createdAt,
      rec.location,
      rec.problemDescription,
      rec.problemType,
      rec.vendorAnalysis,
      rec.owner,
      rec.handlingStatus,
    ]
      .join(' ')
      .toLowerCase();
    return hay.includes(q) || (df4 !== '' && df4MatchKey(rec.locomotiveNo).startsWith(df4));
  });
  return sortLedgerRecords(filtered);
}

function scheduleSaveRecords() {
  if (state.saveTimer) {
    window.clearTimeout(state.saveTimer);
  }
  state.saveTimer = window.setTimeout(async () => {
    try {
      await invoke('wre_save_records', { records: state.records });
    } catch (err) {
      showToast(`自动保存失败：${formatErr(err)}`, 'err');
    } finally {
      if (state.saveTimer === timer) state.saveTimer = null;
    }
  }, 300);
  const timer = state.saveTimer;
}

// A CLI run can update the shared ledger while the window is in the background.
async function refreshSharedLedger() {
  if (!state.settings || state.saveTimer || document.querySelector('dialog[open]') ||
      document.activeElement?.closest('input, textarea, [contenteditable="true"]')) return;
  const before = state.records;
  try {
    const records = await invoke('wre_list_records');
    if (before !== state.records || state.saveTimer || !Array.isArray(records)) return;
    if (JSON.stringify(records) === JSON.stringify(before)) return;
    state.records = records;
    const present = new Set(records.map(r => r.id));
    for (const id of state.selectedIds) if (!present.has(id)) state.selectedIds.delete(id);
    renderLedger();
  } catch (err) {
    showToast(`刷新台账失败：${formatErr(err)}`, 'err');
  }
}

function renderStatusBar() {
  const total = state.records.length;
  const unsynced = state.records.filter((r) => !r.synced).length;
  el.statusCounts.textContent = `共 ${total} 条 · 未填入 ${unsynced} 条`;
  el.statusSelection.textContent = `已勾选 ${state.selectedIds.size} 条`;

  const hasSelection = state.selectedIds.size > 0;
  el.btnMarkSynced.disabled = !hasSelection;
  el.btnMarkUnsynced.disabled = !hasSelection;
  el.btnDeleteSelected.disabled = !hasSelection;

  let aiHint;
  if (state.settings?.ai?.provider === 'codex_cli') {
    const model = state.settings.ai.codexModel?.trim() || '订阅默认模型';
    el.statusModel.textContent = `当前模式：Codex CLI（${model}）`;
    aiHint = `已启用本地 Codex CLI（复用 ChatGPT 订阅 · ${model}）`;
  } else if (state.settings?.ai?.provider === 'agy_cli') {
    const model = state.settings.ai.agyModel?.trim() || 'gemini-4-neon-low';
    el.statusModel.textContent = `当前模式：Antigravity CLI（${model}）`;
    aiHint = '已启用 Antigravity CLI，使用 Google 账号的 Gemini 额度。';
  } else if (state.settings?.ai?.model) {
    const hasKey = Boolean(state.settings.ai.apiKey?.trim());
    const isLocal = state.settings.ai.baseUrl?.includes('127.0.0.1') || state.settings.ai.baseUrl?.includes('localhost');
    el.statusModel.textContent = `当前模型：${state.settings.ai.model}${hasKey || isLocal ? '' : '（未填 Key）'}`;
    aiHint = hasKey || isLocal
      ? `当前视觉模型：${state.settings.ai.model}`
      : '尚未填写 API Key，请点击右上角「模型与表格设置」完成配置，或切换为本地 Codex / Antigravity CLI 模式。';
  } else {
    el.statusModel.textContent = '当前模型：未配置';
    aiHint = '请先在右上角「模型与表格设置」中配置视觉模型或切换为本地 CLI。';
  }
  const hint = state.analysisStage || aiHint;
  if (el.aiStatusHint.textContent !== hint) {
    el.aiStatusHint.textContent = hint;
  }

  const webhookEnabled = Boolean(state.settings?.tencentDocs?.webhookEnabled);
  el.btnPushApi.classList.toggle('hidden', !webhookEnabled);
}

// ===== 定时采集配置与机器人 CLI =====
let lastCollectorSetup = null;

function formatOnlineWriteMode(setup) {
  if (setup?.hasCredentials) {
    return {
      ok: true,
      banner: '腾讯文档 OpenAPI 已授权（纯 HTTP 写入，失败时自动降级内置网页）',
      pill: 'OpenAPI 已授权',
    };
  }
  if (setup?.hasWebviewProfile) {
    return {
      ok: true,
      banner: '内置网页模式（免 OpenAPI，已记住在线表登录态）',
      pill: '内置网页已登录',
    };
  }
  return {
    ok: false,
    banner: '内置网页模式（免 OpenAPI，首次使用请点右侧「登录在线表」）',
    pill: '请先登录在线表',
  };
}

async function openOnlineSheetLoginWindow(urlHint = '') {
  const url = (urlHint || '').trim()
    || state.settings?.tencentDocs?.targetOnlineUrl?.trim()
    || state.settings?.tencentDocs?.docUrl?.trim()
    || 'https://docs.qq.com/';
  try {
    await invoke('wre_open_online_sheet_window', { url });
    showToast('已打开内置在线表窗口，请在窗口内登录并确认可见表格后直接点击写入。', 'info', 5200);
  } catch (err) {
    showToast(`打开在线表登录窗口失败：${formatErr(err)}`, 'err', 5000);
  }
}

function buildBotCliExample(setup) {
  const exe = setup?.exePath || 'wechat-report-extractor.exe';
  const cfg = setup?.path || 'collector.local.json';
  const sheetUrl = setup?.fields?.sheetUrl || state.settings?.tencentDocs?.targetOnlineUrl || 'https://docs.qq.com/sheet/...';
  return [
    `# 0) 无 OpenAPI 权限首次登录在线表（登录一次即可持久化登录态）`,
    `& "${exe}" login --url "${sheetUrl}"`,
    ``,
    `# 1) 增量采集（按 SQLite 游标去重写入在线表，自动免 OpenAPI，适合定时任务 / 机器人轮询）`,
    `& "${exe}" run --config "${cfg}"`,
    ``,
    `# 2) 机器人直接提取文本 / 截图（stdout 单行 JSON）`,
    `& "${exe}" extract --text "HXD3C-0123 10:30 株洲北站 调防黑屏" --save`,
    ``,
    `# 3) 按时间窗读取微信并 AI 图文提取后直接写入在线表`,
    `& "${exe}" wechat-read --chat "${setup?.fields?.chat || '调防报活群'}" --lookback-hours 4 --mode ai --save --push-sheet`,
  ].join('\n');
}

async function openCollectorDialog() {
  el.collectorRunResult.classList.add('hidden');
  el.collectorRunResult.textContent = '';
  try {
    const setup = await invoke('wre_load_collector_setup');
    lastCollectorSetup = setup;
    const f = setup?.fields || {};
    const auth = setup?.authorization || {};
    el.collectorConfigPathHint.textContent = setup?.path ? `配置文件：${setup.path}` : '';
    el.colChat.value = f.chat || state.settings?.rules?.targetChatName || '';
    el.colSender.value = f.sender || state.settings?.rules?.targetSenderIds || '';
    el.colSheetUrl.value = f.sheetUrl || state.settings?.tencentDocs?.targetOnlineUrl || state.settings?.tencentDocs?.docUrl || '';
    el.colSheetName.value = f.sheetName || state.settings?.tencentDocs?.targetOnlineSheet || '';
    el.colLookback.value = f.initialLookbackHours || 24;
    el.colPythonExe.value = f.pythonExe || '';
    el.colClientId.value = auth.clientId || '';
    el.colOpenId.value = auth.openId || '';
    el.colClientSecret.value = '';
    el.colRefreshToken.value = '';
    el.colAccessToken.value = '';
    const mode = formatOnlineWriteMode(setup);
    el.colAuthState.textContent = mode.pill;
    el.colAuthState.className = `collector-auth-pill ${mode.ok ? 'ok' : 'warn'}`;
    el.collectorCliExample.textContent = buildBotCliExample(setup);
    el.collectorTabs.forEach((b) => b.classList.toggle('active', b.dataset.colTab === 'basic'));
    el.collectorTabBasic.classList.remove('hidden');
    el.collectorTabAdvanced.classList.add('hidden');
    el.collectorDialog.showModal();
  } catch (err) {
    showToast(`加载定时采集配置失败：${formatErr(err)}`, 'err', 5000);
  }
}

async function saveCollectorSetupFromForm() {
  const fields = {
    chat: el.colChat.value.trim(),
    sender: el.colSender.value.trim(),
    sheetUrl: el.colSheetUrl.value.trim(),
    sheetName: el.colSheetName.value.trim(),
    initialLookbackHours: Number(el.colLookback.value) || 24,
    pythonExe: el.colPythonExe.value.trim() || null,
  };
  const authorization = {
    clientId: el.colClientId.value.trim(),
    openId: el.colOpenId.value.trim(),
    clientSecret: el.colClientSecret.value.trim(),
    accessToken: el.colAccessToken.value.trim(),
    refreshToken: el.colRefreshToken.value.trim(),
  };
  await invoke('wre_save_collector_setup', { fields, authorization });
  if (state.settings?.tencentDocs) {
    state.settings.tencentDocs.targetOnlineUrl = fields.sheetUrl;
    state.settings.tencentDocs.targetOnlineSheet = fields.sheetName;
  }
  const setup = await invoke('wre_load_collector_setup');
  lastCollectorSetup = setup;
  const mode = formatOnlineWriteMode(setup);
  el.colAuthState.textContent = mode.pill;
  el.colAuthState.className = `collector-auth-pill ${mode.ok ? 'ok' : 'warn'}`;
  el.collectorCliExample.textContent = buildBotCliExample(setup);
  el.colClientSecret.value = '';
  el.colRefreshToken.value = '';
  el.colAccessToken.value = '';
}

async function runCollectorFromDialog(dryRun) {
  el.btnCollectorDryRun.disabled = true;
  el.btnCollectorRunNow.disabled = true;
  el.btnSaveCollector.disabled = true;
  el.collectorRunResult.classList.remove('hidden', 'ok', 'err');
  el.collectorRunResult.textContent = dryRun ? '正在保存配置并执行试运行（不写入在线表）…' : '正在保存配置并执行增量采集写入…';
  try {
    await saveCollectorSetupFromForm();
    const res = await invoke(dryRun ? 'wre_dry_run_collector' : 'wre_run_collector_now');
    if (res?.ok) {
      const r = res.result || {};
      el.collectorRunResult.classList.add('ok');
      el.collectorRunResult.textContent = dryRun
        ? `试运行成功：读取文字 ${r.textMessages ?? 0} 条、图片 ${r.imageMessages ?? 0} 张，识别报活 ${r.matchedReports ?? 0} 条，去重 ${r.deduplicated ?? 0} 条，预计新增 ${r.wouldAppend ?? 0} 条。`
        : `采集完成：读取文字 ${r.textMessages ?? 0} 条，识别报活 ${r.matchedReports ?? 0} 条，去重 ${r.deduplicated ?? 0} 条，已写入在线表 ${r.written ?? 0} 条。`;
      showToast(el.collectorRunResult.textContent, 'ok', 5000);
    } else {
      el.collectorRunResult.classList.add('err');
      el.collectorRunResult.textContent = `执行失败：${res?.error || '未知错误'}`;
    }
  } catch (err) {
    el.collectorRunResult.classList.add('err');
    el.collectorRunResult.textContent = formatErr(err);
  } finally {
    el.btnCollectorDryRun.disabled = false;
    el.btnCollectorRunNow.disabled = false;
    el.btnSaveCollector.disabled = false;
  }
}

// ===== 服务节点与已配置在线表源管理 =====
function getSavedOnlineTargets(setup = null) {
  const list = [];
  const seen = new Set();
  const pushUnique = (item) => {
    const url = String(item?.url || '').trim();
    if (!/^https?:\/\//i.test(url)) return;
    const sheetName = String(item?.sheetName || item?.sheet_name || '').trim();
    const key = `${url}|${sheetName}`;
    if (seen.has(key)) return;
    seen.add(key);
    list.push({
      id: item?.id || `tgt-${list.length + 1}`,
      name: String(item?.name || '').trim() || sheetName || url,
      url,
      sheetName,
      endpoint: String(item?.endpoint || '').trim(),
    });
  };
  for (const t of state.settings?.tencentDocs?.onlineTargets || []) {
    pushUnique(t);
  }
  if (setup?.fields?.sheetUrl) {
    pushUnique({
      id: 'collector-sheet',
      name: `定时采集目标表${setup.fields.sheetName ? `（${setup.fields.sheetName}）` : ''}`,
      url: setup.fields.sheetUrl,
      sheetName: setup.fields.sheetName || '',
    });
  }
  const docUrl = state.settings?.tencentDocs?.docUrl?.trim();
  if (docUrl) {
    pushUnique({
      id: 'default-doc-url',
      name: '默认腾讯文档链接',
      url: docUrl,
      sheetName: '',
    });
  }
  state.onlineTargets = list;
  return list;
}

function syncEndpointSelectors() {
  const eps = state.settings?.endpoints || [];
  const configuredCount = eps.filter(hasEndpointCredentials).length;
  const savedActive = state.settings?.activeEndpoint || '__auto__';
  const validActive = savedActive === '__auto__' || eps.some((e) => e.name === savedActive)
    ? savedActive
    : '__auto__';

  for (const sel of [el.activeEndpointSelect, el.verifyEndpointSelect]) {
    if (!sel) continue;
    sel.innerHTML = '';
    const autoLabel = configuredCount > 0
      ? `自动遍历已填账号节点 (${configuredCount}/${eps.length})`
      : (eps.length ? `自动遍历节点（0/${eps.length} 已填账号）` : '自动遍历节点（未配置）');
    sel.add(new Option(autoLabel, '__auto__'));
    for (const ep of eps) {
      const baseLabel = (ep.label || ep.name || '').trim() || ep.url;
      const suffix = hasEndpointCredentials(ep) ? '' : '（待填账号）';
      sel.add(new Option(`${baseLabel}${suffix}`, ep.name));
    }
    sel.value = validActive;
  }

  const activeObj = eps.find((e) => e.name === validActive);
  if (el.locoLookupLink) {
    const base = activeObj?.url?.trim()?.replace(/\/+$/, '');
    el.locoLookupLink.href = base ? `${base}/#/` : 'http://lsp.teeechina.com:19113/#/';
    el.locoLookupLink.title = base
      ? `在系统浏览器打开「${activeObj.label || activeObj.name}」平台网页`
      : '在系统浏览器打开外部平台网页人工核实机车号';
  }
}

async function importFromHisSimTools({ includeEndpoints = true, includeTargets = true, includeQqdocs = true } = {}) {
  try {
    const res = await invoke('wre_import_his_sim_config', {
      includeEndpoints,
      includeTargets,
      includeQqdocs,
    });
    if (res?.settings) {
      state.settings = res.settings;
      syncEndpointSelectors();
      if (el.settingsDialog.open) {
        const prevSelectedName = getSelectedDraftEndpoint()?.name || '';
        state.draftOnlineTargets = (state.settings.tencentDocs?.onlineTargets || []).map((t) => ({ ...t }));
        state.draftEndpoints = (state.settings.endpoints || []).map(makeDraftEndpoint);
        const match = state.draftEndpoints.find((e) => e.name === prevSelectedName);
        state.selectedEndpointUid = match?._uid || state.draftEndpoints[0]?._uid || null;
        renderOnlineTargetsEditor();
        renderEndpointsEditor();
        void refreshQqDocsOauthView();
      }
      if (el.pushOnlineDialog.open) {
        populatePushOnlineTargetSelect();
      }
      if (el.verifyLocoDialog.open) {
        updateVerifyDialogHeader();
      }
    }
    const parts = [];
    if (res.endpointsImported > 0) parts.push(`更新/导入服务节点账号 ${res.endpointsImported} 个`);
    if (res.targetsImported > 0) parts.push(`在线表源 ${res.targetsImported} 张`);
    if (res.qqdocsImported) parts.push('腾讯文档 OpenAPI 授权');
    if (parts.length) {
      showToast(`已从本机 his-sim-tools 同步：${parts.join('、')}！`, 'ok', 5000);
    } else {
      showToast('已检测本机 his-sim-tools 配置，所有节点账号与在线表源均已存在，无需覆盖。', 'info', 4200);
    }
    return res;
  } catch (err) {
    showToast(formatErr(err), 'warn', 5200);
    return null;
  }
}

function populatePushOnlineTargetSelect(setup = null) {
  const targets = getSavedOnlineTargets(setup);
  el.pushOnlineTargetSelect.innerHTML = '';
  for (const t of targets) {
    const label = t.sheetName ? `${t.name}（${t.sheetName}）` : t.name;
    el.pushOnlineTargetSelect.add(new Option(label, t.id));
  }
  el.pushOnlineTargetSelect.add(new Option('自定义在线表格链接…', '__custom__'));

  const savedUrl = state.settings?.tencentDocs?.targetOnlineUrl?.trim()
    || setup?.fields?.sheetUrl?.trim()
    || state.settings?.tencentDocs?.docUrl?.trim()
    || '';
  const savedSheet = state.settings?.tencentDocs?.targetOnlineSheet?.trim()
    || setup?.fields?.sheetName?.trim()
    || '';

  const matched = targets.find((t) => t.url === savedUrl && (!savedSheet || !t.sheetName || t.sheetName === savedSheet))
    || targets.find((t) => t.url === savedUrl)
    || targets[0]
    || null;

  if (matched && (!savedUrl || matched.url === savedUrl)) {
    el.pushOnlineTargetSelect.value = matched.id;
    el.pushOnlineUrl.value = matched.url;
    el.pushOnlineSheetName.value = (matched.url === savedUrl && savedSheet) ? savedSheet : (matched.sheetName || '');
  } else {
    el.pushOnlineTargetSelect.value = '__custom__';
    el.pushOnlineUrl.value = savedUrl;
    el.pushOnlineSheetName.value = savedSheet;
  }
}

// ===== 填入在线表格（已配置多表 / 内置网页免 OpenAPI / OpenAPI） =====
async function openPushOnlineSheetDialog() {
  const ordered = sortLedgerRecords(state.records);
  const selected = state.selectedIds.size > 0
    ? ordered.filter((r) => state.selectedIds.has(r.id))
    : ordered.filter((r) => !r.synced);
  if (!selected.length) {
    showToast('没有可填入的报活记录（请勾选记录或保留未填入记录）。', 'warn');
    return;
  }
  state.pendingPushRecords = selected;

  let setup = null;
  try {
    setup = await invoke('wre_load_collector_setup');
  } catch { /* ignore */ }
  const mode = formatOnlineWriteMode(setup);
  el.pushAuthBadge.textContent = mode.banner;
  el.pushAuthBadge.className = mode.ok ? 'ok' : 'warn';

  populatePushOnlineTargetSelect(setup);

  el.pushOnlinePreview.innerHTML = '';
  for (const rec of selected.slice(0, 8)) {
    const item = document.createElement('div');
    item.className = 'push-online-preview-item';
    item.textContent = `${rec.locomotiveNo || '未填车号'}${rec.trainNo ? `/${rec.trainNo}` : ''} · ${rec.occurredAt || '未填时间'} · ${rec.location ? `[${rec.location}] ` : ''}${rec.problemDescription || ''}`;
    el.pushOnlinePreview.appendChild(item);
  }
  if (selected.length > 8) {
    const more = document.createElement('div');
    more.className = 'push-online-preview-item';
    more.textContent = `…等共 ${selected.length} 条记录`;
    el.pushOnlinePreview.appendChild(more);
  }

  el.pushOnlineStatus.className = 'push-online-status';
  el.pushOnlineStatus.textContent = `待填入 ${selected.length} 条记录，将按目标表格表头自动模糊匹配列名并追加写入（失败时自动复制 TSV 兜底）。`;
  el.btnConfirmPushOnline.textContent = `确认填入 (${selected.length} 条)`;
  el.btnConfirmPushOnline.disabled = false;
  el.btnDryRunPushOnline.disabled = false;
  el.pushOnlineDialog.showModal();
}

async function saveCurrentPushAsTarget() {
  const url = el.pushOnlineUrl.value.trim();
  const sheetName = el.pushOnlineSheetName.value.trim();
  if (!/^https?:\/\//i.test(url)) {
    showToast('请先输入有效的在线表格链接。', 'warn');
    return;
  }
  const defaultName = sheetName || (() => {
    try { return new URL(url).hostname; } catch { return '常用在线表'; }
  })();
  const name = window.prompt('请输入该在线表格的简称（方便下次下拉选择）：', defaultName);
  if (name === null) return;
  const cleanName = name.trim() || defaultName;
  if (!state.settings?.tencentDocs) return;
  const list = Array.isArray(state.settings.tencentDocs.onlineTargets)
    ? state.settings.tencentDocs.onlineTargets
    : (state.settings.tencentDocs.onlineTargets = []);
  const existing = list.find((t) => t.url === url && (t.sheetName || '') === sheetName);
  if (existing) {
    existing.name = cleanName;
  } else {
    list.push({
      id: `tgt-${Date.now()}`,
      name: cleanName,
      url,
      sheetName,
      endpoint: '',
    });
  }
  state.settings.tencentDocs.targetOnlineUrl = url;
  state.settings.tencentDocs.targetOnlineSheet = sheetName;
  await invoke('wre_save_settings', { settings: state.settings });
  populatePushOnlineTargetSelect();
  showToast(`已将「${cleanName}」保存为常用在线表格。`, 'ok');
}

async function confirmPushOnlineSheet(dryRun = false) {
  const recordsToPush = state.pendingPushRecords;
  const url = el.pushOnlineUrl.value.trim();
  const sheetName = el.pushOnlineSheetName.value.trim();
  if (!/^https?:\/\//i.test(url)) {
    el.pushOnlineStatus.className = 'push-online-status err';
    el.pushOnlineStatus.textContent = '请输入有效的在线表格链接（https://docs.qq.com/sheet/... 或金山文档链接）。';
    return;
  }
  el.btnConfirmPushOnline.disabled = true;
  el.btnDryRunPushOnline.disabled = true;
  el.pushOnlineStatus.className = 'push-online-status';
  el.pushOnlineStatus.textContent = dryRun
    ? '正在校验目标工作表与字段映射（首次未登录会自动弹出登录窗口）…'
    : '正在写入在线表格（免 OpenAPI 网页模式 / OpenAPI）…';
  try {
    if (state.settings?.tencentDocs) {
      state.settings.tencentDocs.targetOnlineUrl = url;
      state.settings.tencentDocs.targetOnlineSheet = sheetName;
      invoke('wre_save_settings', { settings: state.settings }).catch(() => {});
    }
    const res = await invoke('wre_push_to_qqdocs', {
      recordIds: recordsToPush.map((r) => r.id),
      sheetUrl: url,
      sheetName: sheetName || null,
      dryRun,
    });
    if (dryRun) {
      el.pushOnlineStatus.className = 'push-online-status ok';
      el.pushOnlineStatus.textContent = res.message || `试运行完成：预计写入 ${res.wouldAppend ?? 0} 条。`;
      return;
    }
    if (Array.isArray(res.records)) {
      state.records = res.records;
      renderLedger();
    }
    el.pushOnlineDialog.close();
    showToast(res.message || `已成功填入 ${res.written ?? recordsToPush.length} 条报活记录！`, 'ok', 4800);
  } catch (err) {
    let msg = formatErr(err);
    if (!dryRun) {
      try {
        await invoke('wre_copy_for_tencent_docs', {
          recordIds: recordsToPush.map((r) => r.id),
          skipMarkSynced: true,
        });
        msg += '（已自动复制 TSV 到剪贴板，可在文档窗口直接 Ctrl+V 粘贴）';
      } catch { /* ignore fallback error */ }
    }
    el.pushOnlineStatus.className = 'push-online-status err';
    el.pushOnlineStatus.textContent = msg;
  } finally {
    el.btnConfirmPushOnline.disabled = false;
    el.btnDryRunPushOnline.disabled = false;
  }
}

// ===== 核对机车号（对接平台服务节点 + 报活设备版本/脉冲时间核实） =====
function getVerifyTargetIds() {
  if (state.selectedIds.size > 0) {
    return state.records.filter((r) => state.selectedIds.has(r.id)).map((r) => r.id);
  }
  return getFilteredRecords().map((r) => r.id);
}

function updateVerifyDialogHeader() {
  const eps = state.settings?.endpoints || [];
  const configured = eps.filter(hasEndpointCredentials);
  if (configured.length) {
    el.verifyEndpointSummary.textContent = `已配置账号 ${configured.length}/${eps.length} 个服务节点（${configured.slice(0, 4).map((e) => e.label || e.name).join('、')}${configured.length > 4 ? '…' : ''}）`;
    el.verifyEndpointSummary.className = 'ok';
  } else if (eps.length) {
    el.verifyEndpointSummary.textContent = `已内置 ${eps.length} 个节点，但尚未填写账号密码：可点右侧「从 his-sim-tools 导入」或「节点配置」补充`;
    el.verifyEndpointSummary.className = 'warn';
  } else {
    el.verifyEndpointSummary.textContent = '尚未配置服务节点：可点右侧「从 his-sim-tools 导入」或「节点配置」添加';
    el.verifyEndpointSummary.className = 'warn';
  }
  syncEndpointSelectors();
  const ids = getVerifyTargetIds();
  const scopeLabel = state.selectedIds.size > 0 ? `已勾选 ${ids.length} 条` : `当前列表 ${ids.length} 条`;
  el.verifyBatchTitle.textContent = `批量核对台账机车号（${scopeLabel}）`;
  el.btnRunVerifyBatch.textContent = `开始核对 (${ids.length} 条)`;
  el.btnRunVerifyBatch.disabled = ids.length === 0;
}

function openVerifyLocoDialog({ targetRecordId = null, prefillQuery = '' } = {}) {
  state.verifyTargetRecordId = targetRecordId;
  updateVerifyDialogHeader();
  el.verifyLocoStatus.className = 'push-online-status';
  el.verifyLocoStatus.textContent = '';
  el.verifyManualResults.innerHTML = '';
  el.verifyManualQuery.value = prefillQuery || '';
  if (targetRecordId) {
    const rec = state.records.find((r) => r.id === targetRecordId);
    el.verifyManualTitle.textContent = `手动模糊查询机车库（选中后直接填入：${rec?.locomotiveNo || '当前行'}）`;
  } else {
    el.verifyManualTitle.textContent = '手动模糊查询机车库（支持输入 3–4 位尾号，如 0123）';
  }
  el.verifyLocoDialog.showModal();
  if (prefillQuery) {
    void runManualLocoSearch();
  }
}

function buildVerifyHintText(records = []) {
  const parts = [];
  const chat = el.textTargetChatInput?.value?.trim() || state.settings?.rules?.targetChatName || '';
  if (chat) parts.push(chat);
  for (const r of records) {
    if (r?.location?.trim()) parts.push(r.location.trim());
  }
  return parts.join(' ');
}

async function runVerifyLocomotives({
  recordIds,
  endpointName,
  includeEvidence = true,
  autoApply = true,
  statusTarget = null,
  hintText = null,
  onProgress = null,
  silent = false,
} = {}) {
  if (!recordIds?.length) {
    if (!silent) showToast('当前没有可核对的记录。', 'warn');
    return null;
  }
  const eps = state.settings?.endpoints || [];
  if (!eps.length) {
    const msg = '尚未配置任何服务节点。请先在「服务节点」中添加，或一键从本机 his-sim-tools 导入。';
    if (statusTarget) {
      statusTarget.className = 'push-online-status err';
      statusTarget.textContent = msg;
    } else if (!silent) {
      showToast(msg, 'warn', 5000);
    }
    return null;
  }

  const progress = new tauriCore.Channel();
  progress.onmessage = (payload) => {
    if (onProgress) onProgress(payload);
    const text = `正在核对机车号 (${payload.current}/${payload.total})：${payload.loco || ''}…`;
    if (statusTarget) {
      statusTarget.className = 'push-online-status';
      statusTarget.textContent = text;
    }
  };
  if (statusTarget) {
    statusTarget.className = 'push-online-status';
    statusTarget.textContent = `正在连接服务节点核对 ${recordIds.length} 条记录…`;
  }
  const resolvedHint = hintText !== null
    ? hintText
    : buildVerifyHintText(state.records.filter((r) => recordIds.includes(r.id)));
  try {
    const res = await invoke('wre_verify_locomotives', {
      recordIds,
      endpointName: endpointName || el.activeEndpointSelect?.value || '__auto__',
      includeEvidence,
      autoApply,
      hintText: resolvedHint || null,
      progress,
    });
    if (Array.isArray(res.records)) {
      state.records = res.records;
      renderLedger();
    }
    const s = res.summary || {};
    const parts = [];
    if (s.verified) parts.push(`已核实 ${s.verified} 条`);
    if (s.fuzzy) parts.push(`候选待选 ${s.fuzzy} 条`);
    if (s.notFound) parts.push(`未查到 ${s.notFound} 条`);
    if (s.errors) parts.push(`连接失败 ${s.errors} 条`);
    if (s.versionFilled) parts.push(`补全设备版本 ${s.versionFilled} 条`);
    if (s.pulseMatched) parts.push(`命中脉冲 ${s.pulseMatched} 条`);
    const detailText = parts.join('，') || '无结果';
    const summaryText = `核对完成（共 ${s.total ?? recordIds.length} 条）：${detailText}。`;
    if (statusTarget) {
      statusTarget.className = `push-online-status ${s.errors && !s.verified ? 'err' : 'ok'}`;
      statusTarget.textContent = summaryText;
    }
    if (!silent) {
      showToast(summaryText, s.errors && !s.verified ? 'warn' : 'ok', 5200);
    }
    return { ...res, summaryText, detailText };
  } catch (err) {
    const msg = formatErr(err);
    if (statusTarget) {
      statusTarget.className = 'push-online-status err';
      statusTarget.textContent = msg;
    }
    if (!silent) {
      showToast(`核对机车号失败：${msg}`, 'err', 5200);
    }
    return { error: msg };
  }
}

async function runManualLocoSearch() {
  const query = el.verifyManualQuery.value.trim();
  if (!query) {
    showToast('请输入机车号或数字尾号（如 0123）进行查询。', 'warn');
    el.verifyManualQuery.focus();
    return;
  }
  el.btnVerifyManualSearch.disabled = true;
  el.verifyManualResults.innerHTML = '<div class="config-empty">正在查询服务节点机车库…</div>';
  try {
    const endpointName = el.verifyEndpointSelect.value || '__auto__';
    const list = await invoke('wre_search_loco_candidates', { endpointName, query });
    el.verifyManualResults.innerHTML = '';
    if (!list?.length) {
      el.verifyManualResults.innerHTML = `<div class="config-empty">未查到包含「${query}」的机车号。</div>`;
      return;
    }
    for (const item of list) {
      const row = document.createElement('div');
      row.className = 'verify-cand-row';
      const main = document.createElement('div');
      main.className = 'verify-cand-main';
      const code = document.createElement('span');
      code.className = 'verify-cand-loco';
      code.textContent = item.locoNumber;
      const meta = document.createElement('span');
      meta.className = 'verify-cand-meta';
      const metaParts = [item.deptName, item.model, item.deviceVersion, item.endpointLabel].filter(Boolean);
      meta.textContent = metaParts.join(' · ');
      main.append(code, meta);

      const act = document.createElement('button');
      act.type = 'button';
      act.className = 'btn btn-secondary btn-sm';
      if (state.verifyTargetRecordId) {
        act.textContent = '填入该行';
        act.addEventListener('click', () => {
          const rec = state.records.find((r) => r.id === state.verifyTargetRecordId);
          if (rec) {
            applyCandidateToRecord(rec, item);
            el.verifyLocoDialog.close();
          }
        });
      } else {
        act.textContent = '复制车号';
        act.addEventListener('click', async () => {
          try {
            await navigator.clipboard.writeText(item.locoNumber);
            showToast(`已复制标准机车号：${item.locoNumber}`, 'ok');
          } catch {
            showToast(item.locoNumber, 'info');
          }
        });
      }
      row.append(main, act);
      el.verifyManualResults.appendChild(row);
    }
  } catch (err) {
    el.verifyManualResults.innerHTML = `<div class="config-empty">${formatErr(err)}</div>`;
  } finally {
    el.btnVerifyManualSearch.disabled = false;
  }
}

function applyCandidateToRecord(rec, cand) {
  rec.locomotiveNo = cand.locoNumber;
  if (cand.deviceVersion && !rec.deviceVersion?.trim()) {
    rec.deviceVersion = cand.deviceVersion;
  }
  rec.locoVerification = {
    status: 'verified',
    matchedLoco: cand.locoNumber,
    deptName: cand.deptName || '',
    model: cand.model || '',
    deviceVersion: cand.deviceVersion || rec.deviceVersion || null,
    endpoint: cand.endpoint || '',
    endpointLabel: cand.endpointLabel || '',
    checkedAt: new Date().toLocaleString('zh-CN', { hour12: false }),
  };
  scheduleSaveRecords();
  renderLedger();
  showToast(`已采用标准机车号「${cand.locoNumber}」${cand.deptName ? `（${cand.deptName}）` : ''}。`, 'ok');
}

function buildLocoVerificationBox(rec) {
  const v = rec.locoVerification;
  if (!v || !v.status) return null;
  const box = document.createElement('div');
  box.className = 'loco-verify-box';

  const line = document.createElement('div');
  line.className = 'loco-verify-line';

  const badge = document.createElement('span');
  badge.className = `loco-badge ${v.status}`;
  if (v.status === 'verified') {
    badge.textContent = '✓ 已核实';
    const metaBits = [];
    if (v.deptName) metaBits.push(v.deptName);
    else if (v.endpointLabel) metaBits.push(v.endpointLabel);
    if (v.deviceVersion) metaBits.push(v.deviceVersion);
    if (v.pulseTime) {
      const hm = String(v.pulseTime).slice(11, 19) || v.pulseTime;
      metaBits.push(`脉冲 ${hm}`);
    }
    badge.title = [
      v.matchedLoco ? `标准车号：${v.matchedLoco}` : '',
      v.deptName ? `所属局段：${v.deptName}` : '',
      v.endpointLabel ? `核对节点：${v.endpointLabel}` : '',
      v.deviceVersion ? `核实版本：${v.deviceVersion}` : '',
      v.pulseTime ? `发送脉冲命令时间：${v.pulseTime}` : '',
    ].filter(Boolean).join('\n');
    line.appendChild(badge);
    if (metaBits.length) {
      const meta = document.createElement('span');
      meta.className = 'loco-badge-meta';
      meta.textContent = metaBits.join(' · ');
      line.appendChild(meta);
    }
  } else if (v.status === 'fuzzy') {
    badge.textContent = '⚡ 候选匹配';
    badge.title = v.message || '请点击下方候选车号选用';
    line.appendChild(badge);
  } else if (v.status === 'not_found') {
    badge.textContent = '✗ 未查到';
    badge.title = v.message || '未在所选服务节点查到该车号';
    line.appendChild(badge);
    const lookupBtn = document.createElement('button');
    lookupBtn.type = 'button';
    lookupBtn.className = 'loco-cand-chip';
    lookupBtn.textContent = '查尾号';
    lookupBtn.title = '打开模糊查询按尾号查找该机车';
    lookupBtn.addEventListener('click', () => {
      const digits = String(rec.locomotiveNo || '').match(/\d{2,5}/)?.[0] || rec.locomotiveNo || '';
      openVerifyLocoDialog({ targetRecordId: rec.id, prefillQuery: digits });
    });
    line.appendChild(lookupBtn);
  } else {
    badge.textContent = '⚠ 核对失败';
    badge.title = v.message || '连接服务节点失败';
    line.appendChild(badge);
  }
  box.appendChild(line);

  if (v.status === 'fuzzy' && Array.isArray(v.candidates) && v.candidates.length) {
    const chips = document.createElement('div');
    chips.className = 'loco-cand-chips';
    for (const cand of v.candidates.slice(0, 6)) {
      const chip = document.createElement('button');
      chip.type = 'button';
      chip.className = 'loco-cand-chip';
      chip.textContent = cand.locoNumber;
      chip.title = [cand.locoNumber, cand.deptName, cand.deviceVersion, cand.endpointLabel].filter(Boolean).join(' · ') + '（点击采用）';
      chip.addEventListener('click', () => applyCandidateToRecord(rec, cand));
      chips.appendChild(chip);
    }
    box.appendChild(chips);
  }
  return box;
}

// ===== 设置弹窗：在线表格源列表 & 服务节点列表 & 腾讯文档 OAuth 2.0 =====
function renderOnlineTargetsEditor() {
  if (!el.onlineTargetsList) return;
  el.onlineTargetsList.innerHTML = '';
  if (!state.draftOnlineTargets.length) {
    el.onlineTargetsList.innerHTML = '<div class="config-empty">暂无已配置在线表格源。点击右上角「+ 新增在线表」或「从 his-sim-tools 导入」。</div>';
    return;
  }
  state.draftOnlineTargets.forEach((tgt, idx) => {
    const card = document.createElement('div');
    card.className = 'config-card';

    const row1 = document.createElement('div');
    row1.className = 'config-card-row';
    const nameIn = document.createElement('input');
    nameIn.type = 'text';
    nameIn.className = 'w-name';
    nameIn.placeholder = '表格简称（如：广铁台账）';
    nameIn.value = tgt.name || '';
    nameIn.addEventListener('input', () => { tgt.name = nameIn.value; });

    const urlIn = document.createElement('input');
    urlIn.type = 'url';
    urlIn.className = 'grow';
    urlIn.placeholder = 'https://docs.qq.com/sheet/... 或金山文档链接';
    urlIn.value = tgt.url || '';
    urlIn.addEventListener('input', () => { tgt.url = urlIn.value; });

    const sheetIn = document.createElement('input');
    sheetIn.type = 'text';
    sheetIn.className = 'w-sheet';
    sheetIn.placeholder = '工作表名（可选）';
    sheetIn.value = tgt.sheetName || '';
    sheetIn.addEventListener('input', () => { tgt.sheetName = sheetIn.value; });

    const loginBtn = document.createElement('button');
    loginBtn.type = 'button';
    loginBtn.className = 'btn btn-secondary btn-sm';
    loginBtn.textContent = '登录';
    loginBtn.title = '在内置窗口打开该在线表格完成登录';
    loginBtn.addEventListener('click', () => openOnlineSheetLoginWindow(tgt.url));

    const delBtn = document.createElement('button');
    delBtn.type = 'button';
    delBtn.className = 'btn btn-danger-ghost btn-sm';
    delBtn.textContent = '删';
    delBtn.addEventListener('click', () => {
      state.draftOnlineTargets.splice(idx, 1);
      renderOnlineTargetsEditor();
    });

    row1.append(nameIn, urlIn, sheetIn, loginBtn, delBtn);
    card.appendChild(row1);
    el.onlineTargetsList.appendChild(card);
  });
}

function getSelectedDraftEndpoint() {
  if (!state.draftEndpoints.length) return null;
  const found = state.draftEndpoints.find((ep) => ep._uid === state.selectedEndpointUid);
  if (found) return found;
  state.selectedEndpointUid = state.draftEndpoints[0]._uid;
  return state.draftEndpoints[0];
}

function updateSelectedEndpointChrome(ep) {
  if (!ep) return;
  const ready = hasEndpointCredentials(ep);
  const displayName = (ep.label || '').trim() || (ep.name || '').trim() || '未命名节点';
  if (el.wreEpTitle) el.wreEpTitle.textContent = displayName;
  if (el.wreEpModeBadge) {
    if (ep.preset) {
      el.wreEpModeBadge.textContent = ready ? '内置预设 · 已填账号' : '内置预设 · 待填账号';
      el.wreEpModeBadge.className = `wre-ep-mode-badge${ready ? ' is-ready' : ''}`;
    } else {
      el.wreEpModeBadge.textContent = ready ? '自定义 · 已填账号' : '自定义';
      el.wreEpModeBadge.className = `wre-ep-mode-badge${ready ? ' is-ready' : ''}`;
    }
  }
  if (el.wreEpPresetBanner) {
    el.wreEpPresetBanner.classList.toggle('hidden', !(ep.preset && !ready));
  }
  if (el.endpointsConfigList) {
    const item = el.endpointsConfigList.querySelector(`.wre-ep-node-item[data-uid="${ep._uid}"]`);
    if (item) {
      const nameEl = item.querySelector('.wre-ep-node-name');
      const subEl = item.querySelector('.wre-ep-node-sub');
      const dotEl = item.querySelector('.wre-ep-status-dot');
      if (nameEl) nameEl.textContent = displayName;
      if (subEl) subEl.textContent = `${(ep.name || '').trim() || '未填标识'} · ${shortEndpointHost(ep.url)}`;
      if (dotEl) {
        dotEl.className = `wre-ep-status-dot ${ready ? 'is-ready' : 'is-empty'}`;
        dotEl.setAttribute('aria-label', ready ? '已填账号' : '待填账号');
      }
    }
  }
}

function renderEndpointsEditor({ autoFocus = false } = {}) {
  if (!el.endpointsConfigList) return;
  const list = state.draftEndpoints;
  const current = getSelectedDraftEndpoint();
  if (el.wreEpCount) el.wreEpCount.textContent = String(list.length);
  if (el.wreEpSearchWrap) el.wreEpSearchWrap.classList.toggle('hidden', list.length <= 6);
  if (el.wreEpSearchClear) el.wreEpSearchClear.classList.toggle('hidden', !state.endpointSearch);

  const q = state.endpointSearch.trim().toLowerCase();
  const filtered = q
    ? list.filter((ep) =>
        (ep.label || '').toLowerCase().includes(q)
        || (ep.name || '').toLowerCase().includes(q)
        || (ep.url || '').toLowerCase().includes(q))
    : list;

  el.endpointsConfigList.replaceChildren();
  if (!filtered.length) {
    const empty = document.createElement('div');
    empty.className = 'wre-ep-rail-empty';
    empty.textContent = list.length ? '无匹配节点，可清空搜索或新增节点' : '暂无服务节点，请点击上方新增或导入';
    el.endpointsConfigList.appendChild(empty);
  } else {
    for (const ep of filtered) {
      const selected = current && ep._uid === current._uid;
      const ready = hasEndpointCredentials(ep);
      const displayName = (ep.label || '').trim() || (ep.name || '').trim() || '未命名节点';
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = `wre-ep-node-item${selected ? ' is-selected' : ''}`;
      btn.dataset.uid = ep._uid;
      btn.title = `${displayName} (${ep.name || '未填标识'}) · ${ep.url || '未填地址'} · ${ready ? '已填账号' : '待填账号'}`;

      const meta = document.createElement('div');
      meta.className = 'wre-ep-node-meta';
      const row = document.createElement('div');
      row.className = 'wre-ep-node-name-row';
      const nameSpan = document.createElement('span');
      nameSpan.className = 'wre-ep-node-name';
      nameSpan.textContent = displayName;
      row.appendChild(nameSpan);
      if (ep.preset) {
        const tag = document.createElement('span');
        tag.className = 'wre-ep-tag';
        tag.textContent = '内置';
        row.appendChild(tag);
      }

      const sub = document.createElement('div');
      sub.className = 'wre-ep-node-sub';
      sub.textContent = `${(ep.name || '').trim() || '未填标识'} · ${shortEndpointHost(ep.url)}`;
      meta.append(row, sub);

      const dot = document.createElement('span');
      dot.className = `wre-ep-status-dot ${ready ? 'is-ready' : 'is-empty'}`;
      dot.setAttribute('aria-label', ready ? '已填账号' : '待填账号');

      btn.append(meta, dot);
      btn.addEventListener('click', () => {
        if (state.selectedEndpointUid === ep._uid) return;
        state.selectedEndpointUid = ep._uid;
        renderEndpointsEditor({ autoFocus: true });
      });
      el.endpointsConfigList.appendChild(btn);
    }
  }

  if (el.wreEpNarrowSelect) {
    el.wreEpNarrowSelect.replaceChildren();
    for (const ep of list) {
      const prefix = (hasEndpointCredentials(ep) ? '● ' : '○ ') + (ep.preset ? '[内置] ' : '');
      const displayName = (ep.label || '').trim() || (ep.name || '').trim() || '未命名节点';
      const opt = new Option(`${prefix}${displayName} · ${ep.name || '未填标识'}`, ep._uid);
      if (current && ep._uid === current._uid) opt.selected = true;
      el.wreEpNarrowSelect.appendChild(opt);
    }
  }

  const hasCurrent = Boolean(current);
  for (const inp of [el.wreEpLabel, el.wreEpName, el.wreEpUrl, el.wreEpUser, el.wreEpPassword]) {
    if (inp) inp.disabled = !hasCurrent;
  }
  if (el.btnWreEpTest) el.btnWreEpTest.disabled = !hasCurrent;

  if (!current) {
    if (el.wreEpTitle) el.wreEpTitle.textContent = '暂无服务节点';
    if (el.wreEpModeBadge) { el.wreEpModeBadge.textContent = ''; el.wreEpModeBadge.className = 'wre-ep-mode-badge'; }
    if (el.wreEpPresetBanner) el.wreEpPresetBanner.classList.add('hidden');
    if (el.wreEpLabel) el.wreEpLabel.value = '';
    if (el.wreEpName) { el.wreEpName.value = ''; el.wreEpName.readOnly = false; }
    if (el.wreEpKeyLockHint) el.wreEpKeyLockHint.classList.add('hidden');
    if (el.wreEpUrl) el.wreEpUrl.value = '';
    if (el.wreEpUser) el.wreEpUser.value = '';
    if (el.wreEpPassword) el.wreEpPassword.value = '';
    if (el.wreEpTestStatus) el.wreEpTestStatus.classList.add('hidden');
    if (el.btnWreEpDelete) el.btnWreEpDelete.classList.add('hidden');
    if (el.wreEpPresetFootHint) el.wreEpPresetFootHint.classList.add('hidden');
    return;
  }

  el.wreEpLabel.value = current.label || '';
  el.wreEpName.value = current.name || '';
  el.wreEpName.readOnly = Boolean(current.preset);
  el.wreEpKeyLockHint.classList.toggle('hidden', !current.preset);
  el.wreEpUrl.value = current.url || '';
  el.wreEpUser.value = current.user || '';
  el.wreEpPassword.value = current.password || '';
  el.btnWreEpDelete.classList.toggle('hidden', Boolean(current.preset));
  el.wreEpPresetFootHint.classList.toggle('hidden', !current.preset);

  const testInfo = state.endpointTestStatus.get(current._uid);
  if (testInfo) {
    el.wreEpTestStatus.className = `wre-ep-test-status ${testInfo.kind}`;
    el.wreEpTestStatus.textContent = testInfo.text;
  } else {
    el.wreEpTestStatus.className = 'wre-ep-test-status hidden';
    el.wreEpTestStatus.textContent = '';
  }

  updateSelectedEndpointChrome(current);

  if (autoFocus) {
    if (!current.preset && !current.label && !current.name) el.wreEpLabel.focus();
    else if (current.preset && !hasEndpointCredentials(current)) el.wreEpUser.focus();
  }
}

async function refreshQqDocsOauthView() {
  if (!el.qqdocsOauthStatusText) return;
  try {
    const cfg = await invoke('wre_qqdocs_config_get');
    el.qqOauthClientId.value = cfg.clientId || '';
    el.qqOauthClientSecret.value = '';
    el.qqOauthClientSecret.placeholder = cfg.hasClientSecret ? `已保存 (${cfg.clientSecretMask})，留空保留` : '腾讯文档开放平台 Client Secret';
    el.qqOauthRedirectUri.value = cfg.redirectUri || 'http://127.0.0.1:18765/qqdocs/callback';
    el.qqOauthOpenId.value = cfg.openId || '';
    if (cfg.hasCredentials) {
      el.qqdocsOauthStatus.className = 'codex-status-box ok';
      el.qqdocsOauthStatusText.textContent = `腾讯文档 OpenAPI 已就绪（OpenID: ${cfg.openId || '自动'}${cfg.expiresAtText ? ` · 令牌有效期至 ${cfg.expiresAtText}` : ''}）`;
    } else {
      el.qqdocsOauthStatus.className = 'codex-status-box';
      el.qqdocsOauthStatusText.textContent = '未配置腾讯文档 OpenAPI 授权（日常使用可直接走免 OpenAPI 内置网页模式）';
    }
  } catch (err) {
    el.qqdocsOauthStatus.className = 'codex-status-box warn';
    el.qqdocsOauthStatusText.textContent = `读取 OpenAPI 状态失败：${formatErr(err)}`;
  }
}

async function saveQqOauthConfigFromForm() {
  const params = {
    clientId: el.qqOauthClientId.value.trim(),
    redirectUri: el.qqOauthRedirectUri.value.trim() || 'http://127.0.0.1:18765/qqdocs/callback',
    openId: el.qqOauthOpenId.value.trim(),
  };
  if (el.qqOauthClientSecret.value.trim()) {
    params.clientSecret = el.qqOauthClientSecret.value.trim();
  }
  await invoke('wre_qqdocs_config_save', { params });
  await refreshQqDocsOauthView();
}

function createEditableCell(rec, field, { multiline = false, mono = false, placeholder = '' } = {}) {
  const td = document.createElement('td');
  if (field === 'problemType') {
    const sel = document.createElement('select');
    sel.className = 'cell-input';
    sel.add(new Option('选择问题类型(13类)', ''));
    for (const t of CANONICAL_PROBLEM_TYPES) sel.add(new Option(t, t));
    const cur = (rec[field] || '').trim();
    if (cur && !CANONICAL_PROBLEM_TYPES.includes(cur)) {
      sel.add(new Option(cur, cur));
    }
    sel.value = cur;
    sel.addEventListener('change', () => {
      rec[field] = sel.value;
      scheduleSaveRecords();
    });
    td.appendChild(sel);
    return td;
  }
  const input = document.createElement(multiline ? 'textarea' : 'input');
  if (!multiline) input.type = 'text';
  input.className = `${multiline ? 'cell-textarea' : 'cell-input'}${mono ? ' cell-mono' : ''}`;
  input.value = rec[field] || '';
  input.placeholder = placeholder;
  input.addEventListener('input', () => {
    rec[field] = input.value;
    scheduleSaveRecords();
  });
  td.appendChild(input);
  return td;
}

function buildAcquiredTimeMeta(rec) {
  const acquired = (rec.createdAt || '').trim();
  if (!acquired) return null;
  const div = document.createElement('div');
  div.className = 'cell-submeta cell-mono';
  div.textContent = `获取 ${acquired}`;
  div.title = `记录获取时刻：${acquired}`;
  return div;
}

function renderLedger() {
  const rows = getFilteredRecords();
  el.ledgerBody.innerHTML = '';
  el.emptyLedger.classList.toggle('hidden', rows.length > 0);

  const visibleIds = rows.map((r) => r.id);
  const allChecked = visibleIds.length > 0 && visibleIds.every((id) => state.selectedIds.has(id));
  el.selectAllCheckbox.checked = allChecked;
  el.selectAllCheckbox.indeterminate =
    !allChecked && visibleIds.some((id) => state.selectedIds.has(id));

  for (const rec of rows) {
    const tr = document.createElement('tr');
    if (rec.synced) tr.className = 'row-synced';

    // Checkbox
    const tdCheck = document.createElement('td');
    tdCheck.className = 'col-check';
    const cb = document.createElement('input');
    cb.type = 'checkbox';
    cb.checked = state.selectedIds.has(rec.id);
    cb.addEventListener('change', () => {
      if (cb.checked) state.selectedIds.add(rec.id);
      else state.selectedIds.delete(rec.id);
      renderStatusBar();
      const vis = getFilteredRecords().map((r) => r.id);
      el.selectAllCheckbox.checked = vis.length > 0 && vis.every((id) => state.selectedIds.has(id));
    });
    tdCheck.appendChild(cb);
    tr.appendChild(tdCheck);

    // Sync status toggle
    const tdStatus = document.createElement('td');
    const badge = document.createElement('button');
    badge.type = 'button';
    badge.className = `status-badge ${rec.synced ? 'synced' : 'unsynced'}`;
    badge.textContent = rec.synced ? '已填入' : '未填入';
    badge.title = '点击切换是否已填入在线表格';
    badge.addEventListener('click', () => {
      rec.synced = !rec.synced;
      scheduleSaveRecords();
      renderLedger();
    });
    tdStatus.appendChild(badge);
    tr.appendChild(tdStatus);

    const locoTd = createEditableCell(rec, 'locomotiveNo', { mono: true, placeholder: '如 HXD3C-0123' });
    const verifyBox = buildLocoVerificationBox(rec);
    if (verifyBox) locoTd.appendChild(verifyBox);
    tr.appendChild(locoTd);
    tr.appendChild(createEditableCell(rec, 'deviceVersion', { mono: true, placeholder: '版本' }));
    tr.appendChild(createEditableCell(rec, 'trainNo', { mono: true, placeholder: '车次' }));
    const timeTd = createEditableCell(rec, 'occurredAt', { mono: true, placeholder: 'YYYY-MM-DD HH:MM:SS' });
    const acquiredMeta = buildAcquiredTimeMeta(rec);
    if (acquiredMeta) timeTd.appendChild(acquiredMeta);
    tr.appendChild(timeTd);
    tr.appendChild(createEditableCell(rec, 'location', { placeholder: '站场/股道' }));
    tr.appendChild(createEditableCell(rec, 'problemDescription', { multiline: true, placeholder: '故障现象详细描述' }));
    tr.appendChild(createEditableCell(rec, 'problemType', { placeholder: '问题类型' }));
    tr.appendChild(createEditableCell(rec, 'vendorAnalysis', { multiline: true, placeholder: '厂家原因分析及处理意见' }));
    tr.appendChild(createEditableCell(rec, 'owner', { placeholder: '责任人' }));
    tr.appendChild(createEditableCell(rec, 'handlingStatus', { placeholder: '处理情况' }));

    // Row actions
    const tdOps = document.createElement('td');
    const ops = document.createElement('div');
    ops.className = 'row-ops';

    const verifyBtn = document.createElement('button');
    verifyBtn.type = 'button';
    verifyBtn.className = 'op-btn verify-btn';
    verifyBtn.textContent = '核对';
    verifyBtn.title = '连接所选服务节点核对该行机车号、设备版本与发送脉冲时间';
    verifyBtn.addEventListener('click', async () => {
      verifyBtn.disabled = true;
      const oldText = verifyBtn.textContent;
      verifyBtn.textContent = '…';
      try {
        await runVerifyLocomotives({
          recordIds: [rec.id],
          endpointName: el.activeEndpointSelect?.value || '__auto__',
          includeEvidence: true,
          autoApply: true,
        });
      } finally {
        verifyBtn.disabled = false;
        verifyBtn.textContent = oldText;
      }
    });

    const copyBtn = document.createElement('button');
    copyBtn.type = 'button';
    copyBtn.className = 'op-btn';
    copyBtn.textContent = '复制';
    copyBtn.title = '复制该行为腾讯文档 TSV';
    copyBtn.addEventListener('click', () => copyRecordsToTencent([rec.id]));

    const delBtn = document.createElement('button');
    delBtn.type = 'button';
    delBtn.className = 'op-btn del';
    delBtn.textContent = '删';
    delBtn.title = '删除此条记录';
    delBtn.addEventListener('click', async () => {
      state.records = state.records.filter((r) => r.id !== rec.id);
      state.selectedIds.delete(rec.id);
      await invoke('wre_save_records', { records: state.records });
      renderLedger();
    });

    ops.appendChild(verifyBtn);
    ops.appendChild(copyBtn);
    ops.appendChild(delBtn);
    tdOps.appendChild(ops);
    tr.appendChild(tdOps);

    el.ledgerBody.appendChild(tr);
  }

  renderStatusBar();
}

function syncAnalysisActions() {
  const hasText = Boolean(el.rawTextInput.value.trim());
  el.btnExtractTextLocal.disabled = state.busy || !hasText;
  el.btnAnalyzeWechatBatch.disabled = state.busy;
}

function setBusy(busy) {
  state.busy = busy;
  el.btnClearQueue.disabled = busy || state.imageQueue.length === 0;
  el.btnReadWechatChat.disabled = busy;
  el.btnReadWechatSelection.disabled = busy;
  syncAnalysisActions();
}

function setAnalysisStage(stage) {
  state.analysisStage = stage;
  el.aiStatusHint.textContent = stage;
}

function showExtractSummary(result, verifyNote = '') {
  el.extractResultBox.classList.remove('hidden');
  el.extractResultTitle.textContent = `${result.mode} · 提取 ${result.records.length} 条`;
  const parts = [];
  if (result.sliceCount > 0) {
    parts.push(`共处理 ${result.sliceCount} 张图像切片`);
  }
  if (!result.records.length) {
    parts.push('未识别到有效报活记录');
  }
  if (verifyNote) {
    parts.push(verifyNote);
  }
  if (result.warnings?.length) {
    parts.push(`告警：${result.warnings.join('；')}`);
  }
  el.extractResultBody.textContent =
    parts.length > 0 ? parts.join(' · ') : '已写入右侧故障台账，可直接校对、填入在线表或复制 TSV。';

  if (result.rawModelOutput?.trim()) {
    el.btnToggleRawOutput.classList.remove('hidden');
    el.extractRawPre.textContent = result.rawModelOutput;
    el.extractRawPre.classList.add('hidden');
    el.btnToggleRawOutput.textContent = '查看原始返回';
  } else {
    el.btnToggleRawOutput.classList.add('hidden');
    el.extractRawPre.classList.add('hidden');
  }
}

function buildAnalysisItems(text, images, wechatRead) {
  const items = [];
  const consumed = new Set();
  if (wechatRead && text === wechatRead.textBlocks.join('\n\n')) {
    const imagesByHash = new Map(images.map((image) => [image.hash, image]));
    let nextText = 0;
    for (const { hash, afterText } of wechatRead.images) {
      const image = imagesByHash.get(hash);
      if (!image || consumed.has(hash)) continue;
      while (nextText < afterText && nextText < wechatRead.textBlocks.length) {
        items.push({ kind: 'text', text: wechatRead.textBlocks[nextText++] });
      }
      items.push(analysisImage(image));
      consumed.add(hash);
    }
    for (const block of wechatRead.textBlocks.slice(nextText)) {
      items.push({ kind: 'text', text: block });
    }
  } else if (text) {
    items.push({ kind: 'text', text });
  }
  for (const image of images) {
    if (!consumed.has(image.hash)) items.push(analysisImage(image));
  }
  return items;
}

function analysisImage({ name, dataUrl }) {
  return { kind: 'image', image: { name, dataUrl } };
}

function persistWechatFilters(
  chat = el.textTargetChatInput.value.trim(),
  senderIds = el.wechatReadSender.value.trim(),
) {
  return invoke('wre_save_wechat_filters', { chat, senderIds });
}

function usesWechatClipboard() {
  return state.wechatReadMode.startsWith('clipboard');
}

function renderWechatReadMode() {
  el.wechatReader.classList.toggle('hidden', state.wechatReadMode === 'manual');
  if (!usesWechatClipboard()) return;
  el.wechatReaderTitle.textContent = '导入微信聊天记录';
  el.wechatClipboardHint.classList.remove('hidden');
  if (state.wechatReadMode === 'clipboard-x11') {
    el.wechatClipboardHint.textContent = '在微信中多选目标消息，点击「读取微信已选消息」。工具会短暂切换到微信复制，并按下方条件筛选。';
    el.btnReadWechatSelection.classList.remove('hidden');
  }
  el.textTargetChatInput.classList.add('hidden');
  el.wechatReadSender.placeholder = '复制记录中的昵称，多个用逗号分隔';
  el.wechatReadSender.title = '按复制记录里显示的昵称准确匹配';
  el.btnReadWechatChat.textContent = '从剪贴板导入';
}

async function readWechatMessages(copyFromWechat = false) {
  const fromClipboard = usesWechatClipboard();
  const chat = el.textTargetChatInput.value.trim();
  if (!fromClipboard && !chat) {
    el.textTargetChatInput.closest('details').open = true;
    el.textTargetChatInput.focus();
    showToast('请输入目标群聊或联系人名称。', 'warn');
    return false;
  }
  const rawStart = el.wechatReadStart.value.trim();
  const rawEnd = el.wechatReadEnd.value.trim();
  const start = rawStart.replace(' ', 'T');
  const end = rawEnd ? rawEnd.replace(' ', 'T') : null;
  const sender = el.wechatReadSender.value.trim() || null;
  if (!start) {
    el.wechatReadStart.closest('details').open = true;
    el.wechatReadStart.focus();
    showToast('请选择开始时间。', 'warn');
    return false;
  }
  const parseTs = (v) => window.ToolboxDateTimePicker?.parseTimestamp?.('datetime-local', v) ?? Date.parse(v.replace(' ', 'T'));
  const startTs = parseTs(rawStart);
  const endTs = rawEnd ? parseTs(rawEnd) : NaN;
  if (Number.isNaN(startTs)) {
    el.wechatReadStart.closest('details').open = true;
    el.wechatReadStart.focus();
    showToast('开始时间格式无效，请重新选择（YYYY-MM-DD HH:mm:ss）。', 'warn');
    return false;
  }
  if (rawEnd && Number.isNaN(endTs)) {
    el.wechatReadEnd.closest('details').open = true;
    el.wechatReadEnd.focus();
    showToast('截止时间格式无效，请重新选择（YYYY-MM-DD HH:mm:ss）。', 'warn');
    return false;
  }
  if (end && endTs < startTs) {
    el.wechatReadEnd.closest('details').open = true;
    el.wechatReadEnd.focus();
    showToast('截止时间不能早于开始时间。', 'warn');
    return false;
  }

  const button = copyFromWechat ? el.btnReadWechatSelection : el.btnReadWechatChat;
  const label = button.textContent;
  button.textContent = fromClipboard && !copyFromWechat ? '导入中…' : '读取中…';
  try {
    await persistWechatFilters(chat, sender || '');
    const images = [];
    const imageEvents = new tauriCore.Channel();
    const imagesReady = new Promise((resolve) => {
      imageEvents.onmessage = ({ kind, image, afterText }) => {
        if (kind === 'image') images.push({ image, afterText });
        else if (kind === 'complete') resolve();
      };
    });
    const { count, textBlocks, unavailableImages } =
      await invoke('wre_read_wechat_chat', { chat, start, end, sender, imageEvents, copyFromWechat });
    await imagesReady;

    let added = 0;
    const hashes = new Set(state.imageQueue.map((item) => item.hash));
    for (const { image } of images) {
      if (hashes.has(image.hash)) continue;
      hashes.add(image.hash);
      state.imageQueue.push(image);
      added += 1;
    }
    renderImageQueue();

    const notes = [];
    if (unavailableImages) {
      const imageHint = fromClipboard ? '请单独粘贴或拖入图片' : '可先在微信里打开图片后重试';
      notes.push(`${unavailableImages} 张图片未加入队列，${imageHint}`);
    }
    el.wechatImageReadHint.textContent = notes.join('。');
    el.wechatImageReadHint.classList.toggle('hidden', notes.length === 0);

    const replaceText = count > 0
      && (!el.rawTextInput.value.trim() || window.confirm('用本次读取的微信消息替换现有文本？'));
    if (replaceText) el.rawTextInput.value = textBlocks.join('\n\n');
    if (replaceText || !el.rawTextInput.value.trim()) {
      state.wechatRead = { textBlocks, images: images.map(({ image, afterText }) => ({ hash: image.hash, afterText })) };
    }

    const summary = [];
    if (replaceText) summary.push(`已载入 ${count} 条文本`);
    else if (count) summary.push('已保留现有文本');
    if (added) summary.push(`${added} 张图片已加入当前素材`);
    if (images.length > added) summary.push(`${images.length - added} 张重复图片已跳过`);
    if (notes.length) summary.push(`有 ${unavailableImages} 张图片未加入队列`);
    showToast(
      summary.length
        ? summary.join('，') + '。'
        : fromClipboard
          ? '复制的聊天记录中没有符合筛选条件的消息。'
          : (sender ? '指定发送者在所选时间范围内没有可读取的文本或图片。' : '所选时间范围内没有可读取的文本或图片。'),
      replaceText || added ? 'ok' : 'warn',
      5000,
    );
    return replaceText || added > 0;
  } finally {
    button.textContent = label;
  }
}

async function runAnalysis(useAi) {
  if (state.busy) return;
  const text = el.rawTextInput.value.trim();
  if (!useAi && !text) return;

  setBusy(true);
  el.extractResultBox.classList.add('hidden');
  if (useAi) el.btnAnalyzeWechatBatch.textContent = '分析中…';
  let acceptProgress = useAi;
  try {
    let items = useAi ? buildAnalysisItems(text, state.imageQueue, state.wechatRead) : [];
    if (useAi && !items.length) {
      if (state.wechatReadMode !== 'direct') {
        if (usesWechatClipboard()) el.wechatReader.open = true;
        showToast('请先导入微信聊天记录、粘贴报活文本或添加图片。', 'warn');
        return;
      }
      setAnalysisStage('正在按时间读取微信消息…');
      if (!await readWechatMessages()) return;
      items = buildAnalysisItems(el.rawTextInput.value.trim(), state.imageQueue, state.wechatRead);
      if (!items.length) return;
    }
    let result;
    if (useAi) {
      setAnalysisStage(state.settings?.ai?.provider === 'agy_cli'
        ? '正在准备素材并检查 Gemini 额度…'
        : '正在准备分析素材…');
      const progress = new tauriCore.Channel();
      progress.onmessage = ([current, total]) => {
        if (acceptProgress) setAnalysisStage(`正在分析第 ${current}/${total} 批图文…`);
      };
      result = await invoke('wre_extract_from_wechat', { items, progress });
      acceptProgress = false;
    } else {
      result = await invoke('wre_extract_from_text', { text });
    }
    let verifyNote = '';
    if (result.records.length > 0) {
      if (useAi) setAnalysisStage('正在写入台账…');
      const prevIds = new Set(state.records.map((r) => r.id));
      state.records = await invoke('wre_append_records', { newRecords: result.records });
      state.lastExtractedIds = state.records.filter((r) => !prevIds.has(r.id)).map((r) => r.id);
      renderLedger();

      const canAutoVerify = state.lastExtractedIds.length > 0
        && state.settings?.rules?.autoVerifyAfterExtract !== false
        && (state.settings?.endpoints || []).some(hasEndpointCredentials);
      if (canAutoVerify) {
        const total = state.lastExtractedIds.length;
        if (useAi) el.btnAnalyzeWechatBatch.textContent = '核实中…';
        else el.btnExtractTextLocal.textContent = '核实中…';
        setAnalysisStage(`正在自动核实机车号 (0/${total})…`);
        const hintText = buildVerifyHintText(result.records);
        const autoEp = '__active__';
        const verifyRes = await runVerifyLocomotives({
          recordIds: state.lastExtractedIds,
          endpointName: autoEp,
          includeEvidence: true,
          autoApply: true,
          hintText,
          onProgress: (p) => {
            setAnalysisStage(`正在自动核实机车号 (${p.current}/${p.total})：${p.loco || ''}…`);
          },
          silent: true,
        });
        if (verifyRes?.error) {
          verifyNote = `自动核实失败：${verifyRes.error}`;
          showToast(`已提取 ${result.records.length} 条报活记录，但自动核实机车号失败：${verifyRes.error}`, 'warn', 5500);
        } else if (verifyRes?.detailText) {
          const s = verifyRes.summary || {};
          verifyNote = `自动核实：${verifyRes.detailText}`;
          showToast(
            `已提取 ${result.records.length} 条报活记录并自动核实：${verifyRes.detailText}。`,
            s.errors && !s.verified ? 'warn' : 'ok',
            5200,
          );
        } else {
          showToast('已提取 ' + result.records.length + ' 条报活记录并写入台账，可直接核对后「填入在线表」或复制 TSV。', 'ok', 4200);
        }
      } else {
        showToast('已提取 ' + result.records.length + ' 条报活记录并写入台账，可直接核对后「填入在线表」或复制 TSV。', 'ok', 4200);
      }
    } else {
      state.lastExtractedIds = [];
      showToast('未识别到有效报活记录。', 'warn');
    }
    showExtractSummary(result, verifyNote);
  } catch (err) {
    showToast(formatErr(err), 'err', 5000);
  } finally {
    acceptProgress = false;
    state.analysisStage = '';
    el.btnAnalyzeWechatBatch.textContent = '一键 AI 分析';
    el.btnExtractTextLocal.textContent = '离线提取文字';
    setBusy(false);
    renderStatusBar();
  }
}

async function copyRecordsToTencent(explicitIds = null) {
  const ids = explicitIds ?? Array.from(state.selectedIds);
  try {
    const res = await invoke('wre_copy_for_tencent_docs', { recordIds: ids });
    if (Array.isArray(res.records)) {
      state.records = res.records;
      renderLedger();
    }
    const hint = state.settings?.tencentDocs?.prependEmptySeqCol
      ? '请在腾讯文档目标行「序号」列选中单元格按 Ctrl+V 粘贴'
      : '请在腾讯文档目标行「机车号」列选中单元格按 Ctrl+V 粘贴';
    showToast(`已复制 ${res.count} 行到剪贴板！${hint}`, 'ok', 4800);
  } catch (err) {
    showToast(formatErr(err), 'err');
  }
}

function syncProviderFieldsVisibility() {
  const isCodex = el.cfgProviderCodex.checked;
  el.aiApiFields.classList.toggle('hidden', !el.cfgProviderApi.checked);
  el.aiCodexFields.classList.toggle('hidden', !isCodex);
  el.aiAgyFields.classList.toggle('hidden', !el.cfgProviderAgy.checked);
  if (isCodex) {
    void refreshCodexStatus(true);
  }
}

async function refreshCodexStatus(silent = false) {
  el.codexStatusBox.className = 'codex-status-box';
  el.codexStatusText.textContent = '正在检测本机 Codex CLI 与 ChatGPT 订阅登录状态...';
  try {
    const status = await invoke('wre_check_codex_status', {
      codexBin: el.cfgCodexBin.value.trim() || 'codex',
    });
    if (status.installed && status.loggedIn) {
      el.codexStatusBox.className = 'codex-status-box ok';
      el.codexStatusText.textContent = `已就绪（${status.version}）：${status.detail}`;
    } else if (status.installed) {
      el.codexStatusBox.className = 'codex-status-box warn';
      el.codexStatusText.textContent = `已安装 ${status.version}，但未登录：${status.detail}`;
    } else {
      el.codexStatusBox.className = 'codex-status-box warn';
      el.codexStatusText.textContent = status.detail;
    }
  } catch (err) {
    el.codexStatusBox.className = 'codex-status-box warn';
    el.codexStatusText.textContent = formatErr(err);
    if (!silent) showToast(formatErr(err), 'err');
  }
}

function apiOrigin(value) {
  try {
    return new URL(value.trim()).origin;
  } catch {
    return null;
  }
}

function syncAiPreset() {
  const baseUrl = el.cfgAiBaseUrl.value.trim().replace(/\/+$/, '');
  const model = el.cfgAiModel.value.trim();
  for (const chip of el.presetChips) {
    const preset = AI_PRESETS[chip.dataset.preset];
    chip.setAttribute('aria-pressed', String(baseUrl === preset.baseUrl && model === preset.model));
  }
  el.cfgAiApiKey.placeholder = apiOrigin(baseUrl) === AI_PRESETS.deepseek.baseUrl
    ? '请输入 DeepSeek API Key'
    : 'sk-...';
}

function syncAiKeyOrigin() {
  const origin = apiOrigin(el.cfgAiBaseUrl.value);
  if (origin === aiKeyOrigin) return;
  if (aiKeyOrigin) presetApiKeys.set(aiKeyOrigin, el.cfgAiApiKey.value);
  el.cfgAiApiKey.value = presetApiKeys.get(origin) || '';
  aiKeyOrigin = origin;
}

function populateSettingsForm() {
  const s = state.settings;
  if (!s) return;
  el.cfgProviderCodex.checked = s.ai.provider === 'codex_cli';
  el.cfgProviderAgy.checked = s.ai.provider === 'agy_cli';
  el.cfgProviderApi.checked = !el.cfgProviderCodex.checked && !el.cfgProviderAgy.checked;

  el.cfgAiBaseUrl.value = s.ai.baseUrl || '';
  el.cfgAiApiKey.value = s.ai.apiKey || '';
  el.cfgAiModel.value = s.ai.model || '';
  presetApiKeys.clear();
  aiKeyOrigin = apiOrigin(el.cfgAiBaseUrl.value);
  syncAiPreset();
  el.cfgCodexBin.value = s.ai.codexBin || 'codex';
  el.cfgCodexModel.value = s.ai.codexModel || '';
  el.cfgAgyBin.value = s.ai.agyBin || '';
  el.cfgAgyModel.value = s.ai.agyModel || '';
  el.agyUsageResult.textContent = '';
  el.agyUsageResult.className = 'test-result';
  syncProviderFieldsVisibility();
  el.cfgSliceHeight.value = s.ai.maxSliceHeight || 1600;
  el.cfgSliceOverlap.value = s.ai.sliceOverlap ?? 180;
  el.cfgAiTimeout.value = s.ai.timeoutSecs || 90;
  el.cfgExtraPrompt.value = s.ai.extraPrompt || '';

  el.cfgDocUrl.value = s.tencentDocs.docUrl || '';
  el.cfgIncludeHeader.checked = Boolean(s.tencentDocs.includeHeaderOnCopy);
  el.cfgPrependSeq.checked = Boolean(s.tencentDocs.prependEmptySeqCol);
  el.cfgAutoSynced.checked = Boolean(s.tencentDocs.autoMarkSyncedOnCopy);
  el.cfgWebhookEnabled.checked = Boolean(s.tencentDocs.webhookEnabled);
  el.cfgWebhookUrl.value = s.tencentDocs.webhookUrl || '';
  el.cfgWebhookToken.value = s.tencentDocs.webhookToken || '';

  state.draftOnlineTargets = (s.tencentDocs.onlineTargets || []).map((t) => ({ ...t }));
  state.draftEndpoints = (s.endpoints || []).map(makeDraftEndpoint);
  state.endpointSearch = '';
  state.endpointTestStatus.clear();
  if (el.wreEpSearch) el.wreEpSearch.value = '';
  const preferredEp = state.draftEndpoints.find((e) => e.name === s.activeEndpoint) || state.draftEndpoints[0];
  state.selectedEndpointUid = preferredEp?._uid || null;
  const activeTabBtn = el.modalTabs.find((b) => b.classList.contains('active'));
  el.settingsDialog.classList.toggle('is-endpoints-tab', activeTabBtn?.dataset.tab === 'endpoints');
  renderOnlineTargetsEditor();
  renderEndpointsEditor();
  void refreshQqDocsOauthView();

  el.cfgDefVer.value = s.rules.defaultDeviceVersion || '';
  el.cfgDefOwner.value = s.rules.defaultOwner || '';
  el.cfgDefStatus.value = s.rules.defaultHandlingStatus || '';
  el.cfgCustomLocoRegex.value = s.rules.customLocomotiveRegex || '';
  if (el.cfgAutoVerifyAfterExtract) {
    el.cfgAutoVerifyAfterExtract.checked = s.rules.autoVerifyAfterExtract !== false;
  }
  el.testAiResult.textContent = '';
  el.testAiResult.className = 'test-result';
}

function collectSettingsFromForm() {
  return {
    ai: {
      provider: el.cfgProviderAgy.checked ? 'agy_cli' : (el.cfgProviderCodex.checked ? 'codex_cli' : 'openai_api'),
      baseUrl: el.cfgAiBaseUrl.value.trim(),
      apiKey: el.cfgAiApiKey.value.trim(),
      model: el.cfgAiModel.value.trim(),
      codexBin: el.cfgCodexBin.value.trim() || 'codex',
      codexModel: el.cfgCodexModel.value.trim(),
      agyBin: el.cfgAgyBin.value.trim(),
      agyModel: el.cfgAgyModel.value.trim(),
      maxSliceHeight: Number(el.cfgSliceHeight.value) || 1600,
      sliceOverlap: Number(el.cfgSliceOverlap.value) || 180,
      temperature: state.settings?.ai?.temperature ?? 0.1,
      extraPrompt: el.cfgExtraPrompt.value.trim(),
      timeoutSecs: Number(el.cfgAiTimeout.value) || 90,
    },
    tencentDocs: {
      docUrl: el.cfgDocUrl.value.trim(),
      includeHeaderOnCopy: el.cfgIncludeHeader.checked,
      prependEmptySeqCol: el.cfgPrependSeq.checked,
      autoMarkSyncedOnCopy: el.cfgAutoSynced.checked,
      webhookEnabled: el.cfgWebhookEnabled.checked,
      webhookUrl: el.cfgWebhookUrl.value.trim(),
      webhookToken: el.cfgWebhookToken.value.trim(),
      targetOnlineUrl: state.settings?.tencentDocs?.targetOnlineUrl || '',
      targetOnlineSheet: state.settings?.tencentDocs?.targetOnlineSheet || '',
      onlineTargets: state.draftOnlineTargets
        .filter((t) => (t.url || '').trim())
        .map((t, idx) => ({
          id: (t.id || '').trim() || `tgt-${idx + 1}`,
          name: (t.name || '').trim() || (t.sheetName || '').trim() || (t.url || '').trim(),
          url: (t.url || '').trim(),
          sheetName: (t.sheetName || '').trim(),
          endpoint: (t.endpoint || '').trim(),
        })),
    },
    rules: {
      defaultDeviceVersion: el.cfgDefVer.value.trim(),
      defaultOwner: el.cfgDefOwner.value.trim(),
      defaultHandlingStatus: el.cfgDefStatus.value.trim(),
      customLocomotiveRegex: el.cfgCustomLocoRegex.value.trim(),
      targetChatName: el.textTargetChatInput.value.trim(),
      targetSenderIds: el.wechatReadSender.value.trim(),
      autoVerifyAfterExtract: el.cfgAutoVerifyAfterExtract ? el.cfgAutoVerifyAfterExtract.checked : true,
    },
    endpoints: state.draftEndpoints
      .filter((e) => e.preset || (e.url || '').trim())
      .map((e, idx) => ({
        name: (e.name || '').trim() || `ep_${idx + 1}`,
        label: (e.label || '').trim() || (e.name || '').trim() || `节点 ${idx + 1}`,
        url: (e.url || '').trim(),
        user: (e.user || '').trim(),
        password: e.password || '',
        preset: Boolean(e.preset),
      })),
    activeEndpoint: el.activeEndpointSelect?.value || state.settings?.activeEndpoint || '__auto__',
  };
}

function renderWatchState() {
  el.btnToggleWatch.classList.toggle('active', state.watchEnabled);
  el.watchLabel.textContent = state.watchEnabled ? '自动接收剪贴板图片：开' : '自动接收剪贴板图片：关';
}

async function importDroppedFiles(files) {
  if (state.busy) return showToast('当前任务运行中，请稍后再拖入文件。', 'warn');
  setBusy(true);
  try {
    for (const file of files) {
      try {
        if (/\.(xlsx?|xlsm|xlsb|ods|csv|tsv)$/i.test(file.name)) {
          await importRegisterFile(file);
        } else if (file.type.startsWith('image/') || /\.(png|jpe?g|webp|bmp)$/i.test(file.name)) {
          await enqueueImageFiles([file]);
        } else {
          showToast(`无法导入「${file.name}」，请选择截图或登记表。`, 'warn');
        }
      } catch (err) {
        showToast(`${file.name}：${formatErr(err)}`, 'err');
      }
    }
  } finally {
    setBusy(false);
  }
}

async function chooseRegisterRows(name, total, pending) {
  const dialog = document.getElementById('registerImportDialog');
  const list = document.getElementById('registerTypes');
  const confirm = document.getElementById('registerConfirm');
  document.getElementById('registerImportSummary').textContent =
    `${name} · 共 ${total} 条，跳过重复 ${total - pending.length} 条，待选 ${pending.length} 条`;
  const counts = new Map();
  for (const row of pending) counts.set(row.problemType, (counts.get(row.problemType) || 0) + 1);
  list.replaceChildren();
  const inputs = new Map();
  for (const [type, count] of counts) {
    const label = document.createElement('label');
    label.className = 'check-item';
    const input = document.createElement('input');
    input.type = 'checkbox';
    input.checked = true;
    inputs.set(type, input);
    label.append(input, `${type || '（空白）'}（${count} 条）`);
    list.append(label);
  }
  function refresh() {
    let selected = 0;
    for (const [type, input] of inputs) {
      if (input.checked) selected += counts.get(type);
    }
    confirm.disabled = selected === 0;
    confirm.textContent = `确认导入（${selected} 条）`;
  }
  function checkAll(checked) {
    for (const input of inputs.values()) input.checked = checked;
    refresh();
  }
  list.onchange = refresh;
  document.getElementById('registerSelectAll').onclick = () => checkAll(true);
  document.getElementById('registerClear').onclick = () => checkAll(false);
  refresh();
  dialog.returnValue = '';
  dialog.showModal();
  await new Promise(resolve => dialog.addEventListener('close', resolve, { once: true }));
  return dialog.returnValue === 'import' ? pending.filter(row => inputs.get(row.problemType).checked) : [];
}

function registerMatchKey(row) {
  if (row.sourceType !== 'register' || !row.rawExcerpt) return row.id;
  // 不改变原始行哈希，兼容已导入的记录。只合并车号写法不同的同一行。
  try {
    const fields = JSON.parse(row.rawExcerpt);
    const model = df4MatchKey(fields['机车型号']);
    const code = df4MatchKey(fields['机车号']);
    if (!model && !code) return row.id;
    if (model) fields['机车型号'] = model;
    if (code) fields['机车号'] = code;
    return JSON.stringify(fields);
  } catch {
    return row.id;
  }
}

async function importRegisterFile(file) {
  if (file.size > 32 * 1024 * 1024) throw new Error('单份登记表不能超过 32 MB');
  const dataUrl = await fileToDataUrl(file);
  const records = await invoke('wre_parse_register', { name: file.name, content: dataUrl.slice(dataUrl.indexOf(',') + 1) });
  const known = new Set(state.records.map(row => row.id));
  for (const row of state.records) known.add(registerMatchKey(row));
  const pending = records.filter(row => {
    const key = registerMatchKey(row);
    if (known.has(row.id) || known.has(key)) return false;
    known.add(row.id);
    known.add(key);
    return true;
  });
  if (!pending.length) return showToast('登记表没有可新增的记录。', 'warn');
  const selected = await chooseRegisterRows(file.name, records.length, pending);
  if (!selected.length) return;
  state.records = await invoke('wre_append_records', { newRecords: selected });
  state.lastExtractedIds = selected.map(row => row.id);
  renderLedger();
  showToast(`已导入 ${selected.length} 条调防使用登记。`, 'ok');
}

function bindEvents() {
  window.addEventListener('focus', refreshSharedLedger);
  window.addEventListener('paste', async (event) => {
    const files = Array.from(event.clipboardData?.items || [])
      .filter((item) => item.kind === 'file' && item.type.startsWith('image/'))
      .map((item) => item.getAsFile())
      .filter(Boolean);
    const images = files.length ? files : Array.from(event.clipboardData?.files || [])
      .filter((file) => file.type.startsWith('image/'));
    if (!images.length) return;
    event.preventDefault();
    const text = event.clipboardData.getData('text/plain');
    if (text && event.target === el.rawTextInput) {
      const input = el.rawTextInput;
      input.setRangeText(text, input.selectionStart, input.selectionEnd, 'end');
      syncAnalysisActions();
    }
    await enqueueImageFiles(images);
  });

  // Drag & drop screenshots
  ['dragenter', 'dragover'].forEach((evName) => {
    el.dropZone.addEventListener(evName, (e) => {
      e.preventDefault();
      el.dropZone.classList.add('drag-over');
    });
  });
  ['dragleave', 'drop'].forEach((evName) => {
    el.dropZone.addEventListener(evName, (e) => {
      e.preventDefault();
      el.dropZone.classList.remove('drag-over');
    });
  });
  el.dropZone.addEventListener('drop', async (e) => {
    const files = Array.from(e.dataTransfer?.files || []);
    await importDroppedFiles(files);
  });

  el.btnSelectFiles.addEventListener('click', () => el.fileInput.click());
  el.fileInput.addEventListener('change', async () => {
    const files = Array.from(el.fileInput.files || []);
    el.fileInput.value = '';
    await importDroppedFiles(files);
  });

  el.rawTextInput.addEventListener('input', syncAnalysisActions);
  for (const input of [el.textTargetChatInput, el.wechatReadSender]) {
    input.addEventListener('change', () => {
      void persistWechatFilters().catch((err) => showToast(formatErr(err), 'err'));
    });
  }

  const today = new Date();
  const localDay = new Date(today.getTime() - today.getTimezoneOffset() * 60_000)
    .toISOString().slice(0, 10);
  el.wechatReadStart.value = `${localDay} 00:00:00`;
  el.wechatReadEnd.min = el.wechatReadStart.value;
  el.wechatReadStart.addEventListener('input', () => {
    el.wechatReadEnd.min = el.wechatReadStart.value;
  });
  for (const button of [el.btnReadWechatChat, el.btnReadWechatSelection]) {
    button.addEventListener('click', async () => {
      if (state.busy) return;
      setBusy(true);
      try {
        await readWechatMessages(button === el.btnReadWechatSelection);
      } catch (err) {
        showToast(formatErr(err), 'err', 5000);
      } finally {
        setBusy(false);
      }
    });
  }

  el.btnCheckCodexStatus.addEventListener('click', () => refreshCodexStatus(false));

  el.btnLaunchCodexLogin.addEventListener('click', async () => {
    try {
      const msg = await invoke('wre_launch_codex_login', {
        codexBin: el.cfgCodexBin.value.trim() || 'codex',
      });
      showToast(msg, 'ok', 6000);
    } catch (err) {
      showToast(formatErr(err), 'err', 5000);
    }
  });

  el.btnReadClipboardImg.addEventListener('click', async () => {
    try {
      const inspected = await invoke('wre_read_clipboard_image');
      enqueueInspectedImage(inspected, false);
    } catch (err) {
      showToast(formatErr(err), 'warn');
    }
  });

  el.btnClearQueue.addEventListener('click', () => {
    state.imageQueue = [];
    renderImageQueue();
  });

  // Text mode
  el.btnReadClipboardText.addEventListener('click', async () => {
    try {
      const text = await invoke('wre_read_clipboard_text');
      el.rawTextInput.value = text;
      syncAnalysisActions();
      showToast('已读取剪贴板文本。', 'ok');
    } catch (err) {
      showToast(formatErr(err), 'warn');
    }
  });
  el.btnClearText.addEventListener('click', () => {
    el.rawTextInput.value = '';
    syncAnalysisActions();
  });
  el.btnExtractTextLocal.addEventListener('click', () => runAnalysis(false));
  el.btnAnalyzeWechatBatch.addEventListener('click', () => runAnalysis(true));

  el.btnToggleRawOutput.addEventListener('click', () => {
    const isHidden = el.extractRawPre.classList.toggle('hidden');
    el.btnToggleRawOutput.textContent = isHidden ? '查看原始返回' : '收起原始返回';
  });

  // Topbar actions
  el.btnToggleWatch.addEventListener('click', async () => {
    try {
      state.watchEnabled = await invoke('wre_set_clipboard_watch', { enabled: !state.watchEnabled });
      renderWatchState();
      showToast(
        state.watchEnabled
          ? '已开启自动接收剪贴板图片：在微信截图并复制即可自动收入队列。'
          : '已关闭自动接收剪贴板图片。',
        'info',
      );
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  });

  el.btnOpenTencentDoc.addEventListener('click', async () => {
    const url = state.settings?.tencentDocs?.docUrl?.trim()
      || state.settings?.tencentDocs?.targetOnlineUrl?.trim();
    if (!url) {
      showToast('请先在「模型与表格设置 → 腾讯文档填报」中填写您的腾讯文档链接。', 'warn');
      populateSettingsForm();
      el.settingsDialog.showModal();
      el.modalTabs[1].click();
      return;
    }
    try {
      await invoke('wre_open_external_url', { url });
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  });

  el.btnOpenCollector.addEventListener('click', openCollectorDialog);
  el.btnCloseCollector.addEventListener('click', () => el.collectorDialog.close());
  el.btnCancelCollector.addEventListener('click', () => el.collectorDialog.close());
  for (const tabBtn of el.collectorTabs) {
    tabBtn.addEventListener('click', () => {
      const tab = tabBtn.dataset.colTab;
      el.collectorTabs.forEach((b) => b.classList.toggle('active', b === tabBtn));
      el.collectorTabBasic.classList.toggle('hidden', tab !== 'basic');
      el.collectorTabAdvanced.classList.toggle('hidden', tab !== 'advanced');
    });
  }
  el.collectorForm.addEventListener('submit', async (e) => {
    e.preventDefault();
    try {
      await saveCollectorSetupFromForm();
      showToast('定时采集配置已保存。', 'ok');
    } catch (err) {
      showToast(formatErr(err), 'err', 5000);
    }
  });
  el.btnCollectorDryRun.addEventListener('click', () => runCollectorFromDialog(true));
  el.btnCollectorRunNow.addEventListener('click', () => runCollectorFromDialog(false));
  el.btnLoginOnlineFromCollector.addEventListener('click', () => {
    openOnlineSheetLoginWindow(el.colSheetUrl.value);
  });
  el.btnCopyCliCmd.addEventListener('click', async () => {
    const exe = lastCollectorSetup?.exePath || 'wechat-report-extractor.exe';
    const cfg = lastCollectorSetup?.path || 'collector.local.json';
    const cmd = `& "${exe}" run --config "${cfg}"`;
    try {
      await navigator.clipboard.writeText(cmd);
      showToast('已复制机器人采集命令到剪贴板。', 'ok');
    } catch {
      showToast('请手动从下方示例框中复制命令。', 'info');
    }
  });

  if (el.btnCheckUpdate && window.ToolboxUpdaterDialog) {
    window.ToolboxUpdaterDialog.create({
      trigger: el.btnCheckUpdate,
      appName: '微信报活提取器',
      check: () => invoke('check_updates'),
      download: async (version, onProgress) => {
        const unlisten = await tauriEvent?.listen('wre-update-progress', (ev) => onProgress(ev.payload));
        try {
          return await invoke('download_update', { version });
        } finally {
          unlisten?.();
        }
      },
      cancel: () => invoke('cancel_update'),
      install: ({ version, installerPath }) => invoke('install_update', { version, installerPath }),
    });
  }

  el.btnOpenSettings.addEventListener('click', () => {
    populateSettingsForm();
    el.settingsDialog.showModal();
  });

  // Ledger toolbar
  el.searchInput.addEventListener('input', () => {
    state.search = el.searchInput.value;
    renderLedger();
  });

  for (const btn of el.filterBtns) {
    btn.addEventListener('click', () => {
      state.filter = btn.dataset.filter;
      el.filterBtns.forEach((b) => b.classList.toggle('active', b === btn));
      renderLedger();
    });
  }

  if (el.sortModeSelect) {
    el.sortModeSelect.value = state.sortMode;
    el.sortModeSelect.addEventListener('change', () => {
      const next = el.sortModeSelect.value;
      state.sortMode = LEDGER_SORT_MODES.has(next) ? next : 'acquired_occurred';
      try {
        localStorage.setItem('wre-ledger-sort', state.sortMode);
      } catch { /* ignore */ }
      renderLedger();
    });
  }

  el.selectAllCheckbox.addEventListener('change', () => {
    const visible = getFilteredRecords();
    if (el.selectAllCheckbox.checked) {
      visible.forEach((r) => state.selectedIds.add(r.id));
    } else {
      visible.forEach((r) => state.selectedIds.delete(r.id));
    }
    renderLedger();
  });

  el.activeEndpointSelect.addEventListener('change', () => {
    if (state.settings) {
      state.settings.activeEndpoint = el.activeEndpointSelect.value;
      invoke('wre_save_settings', { settings: state.settings }).catch(() => {});
    }
    syncEndpointSelectors();
  });

  el.btnVerifyLocos.addEventListener('click', () => openVerifyLocoDialog());
  el.btnCloseVerifyLoco.addEventListener('click', () => el.verifyLocoDialog.close());
  el.btnCancelVerifyLoco.addEventListener('click', () => el.verifyLocoDialog.close());
  el.btnImportEndpointsFromVerify.addEventListener('click', () => {
    void importFromHisSimTools({ includeEndpoints: true, includeTargets: true, includeQqdocs: true });
  });
  el.btnManageEndpointsFromVerify.addEventListener('click', () => {
    el.verifyLocoDialog.close();
    populateSettingsForm();
    el.settingsDialog.showModal();
    el.modalTabs.find((b) => b.dataset.tab === 'endpoints')?.click();
  });
  el.btnCleanLocosOffline.addEventListener('click', async () => {
    const ids = getVerifyTargetIds();
    try {
      const res = await invoke('wre_clean_locos_local', { recordIds: ids });
      if (Array.isArray(res.records)) {
        state.records = res.records;
        renderLedger();
      }
      el.verifyLocoStatus.className = 'push-online-status ok';
      el.verifyLocoStatus.textContent = res.changed > 0
        ? `离线规范化完成：已标准化 ${res.changed} 条机车号格式。`
        : '所有目标记录的机车号格式均已规范，无需调整。';
    } catch (err) {
      el.verifyLocoStatus.className = 'push-online-status err';
      el.verifyLocoStatus.textContent = formatErr(err);
    }
  });
  el.btnRunVerifyBatch.addEventListener('click', async () => {
    const ids = getVerifyTargetIds();
    el.btnRunVerifyBatch.disabled = true;
    try {
      await runVerifyLocomotives({
        recordIds: ids,
        endpointName: el.verifyEndpointSelect.value || '__auto__',
        includeEvidence: el.verifyIncludeEvidence.checked,
        autoApply: el.verifyAutoApply.checked,
        statusTarget: el.verifyLocoStatus,
      });
    } finally {
      el.btnRunVerifyBatch.disabled = getVerifyTargetIds().length === 0;
    }
  });
  el.btnVerifyManualSearch.addEventListener('click', () => void runManualLocoSearch());
  el.verifyManualQuery.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      void runManualLocoSearch();
    }
  });

  el.locoLookupLink.addEventListener('click', async (event) => {
    event.preventDefault();
    try {
      await invoke('wre_open_external_url', { url: el.locoLookupLink.href });
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  });

  el.btnAddRow.addEventListener('click', async () => {
    try {
      state.records = await invoke('wre_add_empty_record');
      renderLedger();
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  });

  el.btnMarkSynced.addEventListener('click', async () => {
    state.records.forEach((r) => {
      if (state.selectedIds.has(r.id)) r.synced = true;
    });
    await invoke('wre_save_records', { records: state.records });
    renderLedger();
    showToast('已标记选中记录为「已填入」。', 'ok');
  });

  el.btnMarkUnsynced.addEventListener('click', async () => {
    state.records.forEach((r) => {
      if (state.selectedIds.has(r.id)) r.synced = false;
    });
    await invoke('wre_save_records', { records: state.records });
    renderLedger();
    showToast('已标记选中记录为「未填入」。', 'info');
  });

  el.btnDeleteSelected.addEventListener('click', async () => {
    const count = state.selectedIds.size;
    if (count === 0) return;
    state.records = state.records.filter((r) => !state.selectedIds.has(r.id));
    state.selectedIds.clear();
    await invoke('wre_save_records', { records: state.records });
    renderLedger();
    showToast(`已删除 ${count} 条记录。`, 'info');
  });

  el.btnPushOnlineSheet.addEventListener('click', openPushOnlineSheetDialog);
  el.btnClosePushOnline.addEventListener('click', () => el.pushOnlineDialog.close());
  el.btnCancelPushOnline.addEventListener('click', () => el.pushOnlineDialog.close());
  el.btnDryRunPushOnline.addEventListener('click', () => confirmPushOnlineSheet(true));
  el.btnConfirmPushOnline.addEventListener('click', () => confirmPushOnlineSheet(false));
  el.btnLoginOnlineFromPush.addEventListener('click', () => {
    openOnlineSheetLoginWindow(el.pushOnlineUrl.value);
  });
  el.btnManageTargetsFromPush.addEventListener('click', () => {
    el.pushOnlineDialog.close();
    populateSettingsForm();
    el.settingsDialog.showModal();
    el.modalTabs.find((b) => b.dataset.tab === 'tencent')?.click();
  });
  el.btnImportTargetsFromPush.addEventListener('click', () => {
    void importFromHisSimTools({ includeEndpoints: true, includeTargets: true, includeQqdocs: true });
  });
  el.btnSaveCurrentAsTarget.addEventListener('click', () => void saveCurrentPushAsTarget());
  el.pushOnlineTargetSelect.addEventListener('change', () => {
    const val = el.pushOnlineTargetSelect.value;
    if (val && val !== '__custom__') {
      const target = state.onlineTargets.find((t) => t.id === val);
      if (target) {
        el.pushOnlineUrl.value = target.url;
        el.pushOnlineSheetName.value = target.sheetName || '';
      }
    } else {
      el.pushOnlineUrl.focus();
    }
  });
  el.btnGoCollectorAuth.addEventListener('click', () => {
    el.pushOnlineDialog.close();
    openCollectorDialog();
  });

  el.btnCopyTencent.addEventListener('click', () => copyRecordsToTencent(null));

  el.btnPushApi.addEventListener('click', async () => {
    try {
      const res = await invoke('wre_push_to_tencent_docs_api', {
        recordIds: Array.from(state.selectedIds),
      });
      if (Array.isArray(res.records)) {
        state.records = res.records;
        renderLedger();
      }
      showToast(res.message || '已推送到在线表格接口。', 'ok');
    } catch (err) {
      showToast(formatErr(err), 'err', 5000);
    }
  });

  el.btnExportCsv.addEventListener('click', async () => {
    try {
      const savedPath = await invoke('wre_export_csv_file', {
        recordIds: Array.from(state.selectedIds),
      });
      if (savedPath) {
        showToast(`已导出 CSV：${savedPath}`, 'ok', 4500);
      }
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  });

  // Settings modal
  el.btnCloseSettings.addEventListener('click', () => el.settingsDialog.close());
  el.btnCancelSettings.addEventListener('click', () => el.settingsDialog.close());

  for (const tabBtn of el.modalTabs) {
    tabBtn.addEventListener('click', () => {
      const tab = tabBtn.dataset.tab;
      el.modalTabs.forEach((b) => b.classList.toggle('active', b === tabBtn));
      el.settingsTabAi.classList.toggle('hidden', tab !== 'ai');
      el.settingsTabTencent.classList.toggle('hidden', tab !== 'tencent');
      el.settingsTabEndpoints.classList.toggle('hidden', tab !== 'endpoints');
      el.settingsTabRules.classList.toggle('hidden', tab !== 'rules');
      el.settingsDialog.classList.toggle('is-endpoints-tab', tab === 'endpoints');
      if (tab === 'endpoints') renderEndpointsEditor();
    });
  }

  el.btnAddOnlineTarget.addEventListener('click', () => {
    state.draftOnlineTargets.push({ id: `tgt-${Date.now()}`, name: '', url: '', sheetName: '', endpoint: '' });
    renderOnlineTargetsEditor();
  });
  el.btnImportHisTargets.addEventListener('click', () => {
    void importFromHisSimTools({ includeEndpoints: true, includeTargets: true, includeQqdocs: true });
  });

  const addDraftEndpoint = () => {
    const created = makeDraftEndpoint({ name: '', label: '', url: '', user: '', password: '', preset: false });
    state.draftEndpoints.push(created);
    state.selectedEndpointUid = created._uid;
    state.endpointSearch = '';
    if (el.wreEpSearch) el.wreEpSearch.value = '';
    renderEndpointsEditor({ autoFocus: true });
  };
  el.btnAddEndpoint.addEventListener('click', addDraftEndpoint);
  el.wreEpNarrowAdd?.addEventListener('click', addDraftEndpoint);
  el.wreEpNarrowSelect?.addEventListener('change', () => {
    if (!el.wreEpNarrowSelect.value) return;
    state.selectedEndpointUid = el.wreEpNarrowSelect.value;
    renderEndpointsEditor({ autoFocus: true });
  });
  el.wreEpSearch?.addEventListener('input', () => {
    state.endpointSearch = el.wreEpSearch.value;
    renderEndpointsEditor();
  });
  el.wreEpSearch?.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') event.preventDefault();
  });
  el.wreEpSearchClear?.addEventListener('click', () => {
    state.endpointSearch = '';
    if (el.wreEpSearch) {
      el.wreEpSearch.value = '';
      el.wreEpSearch.focus();
    }
    renderEndpointsEditor();
  });

  for (const [inputEl, prop] of [
    [el.wreEpLabel, 'label'],
    [el.wreEpName, 'name'],
    [el.wreEpUrl, 'url'],
    [el.wreEpUser, 'user'],
    [el.wreEpPassword, 'password'],
  ]) {
    inputEl?.addEventListener('input', () => {
      const ep = getSelectedDraftEndpoint();
      if (!ep) return;
      if (prop === 'name' && ep.preset) return;
      ep[prop] = inputEl.value;
      updateSelectedEndpointChrome(ep);
    });
  }

  el.btnWreEpTest?.addEventListener('click', async () => {
    const ep = getSelectedDraftEndpoint();
    if (!ep) return;
    el.btnWreEpTest.disabled = true;
    state.endpointTestStatus.set(ep._uid, { kind: '', text: '正在测试平台登录与机车库接口…' });
    renderEndpointsEditor();
    try {
      const msg = await invoke('wre_test_endpoint', {
        endpoint: {
          name: (ep.name || '').trim() || 'ep',
          label: (ep.label || '').trim() || (ep.name || '').trim() || '节点',
          url: (ep.url || '').trim(),
          user: (ep.user || '').trim(),
          password: ep.password || '',
          preset: Boolean(ep.preset),
        },
      });
      state.endpointTestStatus.set(ep._uid, { kind: 'ok', text: msg });
    } catch (err) {
      state.endpointTestStatus.set(ep._uid, { kind: 'err', text: formatErr(err) });
    } finally {
      el.btnWreEpTest.disabled = false;
      renderEndpointsEditor();
    }
  });

  el.btnWreEpDelete?.addEventListener('click', () => {
    const ep = getSelectedDraftEndpoint();
    if (!ep || ep.preset) return;
    const idx = state.draftEndpoints.findIndex((item) => item._uid === ep._uid);
    if (idx < 0) return;
    state.draftEndpoints.splice(idx, 1);
    state.endpointTestStatus.delete(ep._uid);
    const next = state.draftEndpoints[Math.min(idx, state.draftEndpoints.length - 1)] || null;
    state.selectedEndpointUid = next?._uid || null;
    renderEndpointsEditor();
  });

  el.btnImportHisEndpoints.addEventListener('click', () => {
    void importFromHisSimTools({ includeEndpoints: true, includeTargets: true, includeQqdocs: true });
  });

  el.btnSaveQqOauthCfg.addEventListener('click', async () => {
    try {
      await saveQqOauthConfigFromForm();
      showToast('腾讯文档 OpenAPI 配置已保存。', 'ok');
    } catch (err) {
      showToast(formatErr(err), 'err', 5000);
    }
  });
  el.btnStartQqOauth.addEventListener('click', async () => {
    el.btnStartQqOauth.disabled = true;
    el.qqdocsOauthStatus.className = 'codex-status-box';
    el.qqdocsOauthStatusText.textContent = '正在打开浏览器并等待腾讯文档 OAuth 2.0 授权回调（最长 180 秒）…';
    try {
      await saveQqOauthConfigFromForm();
      const res = await invoke('wre_qqdocs_oauth_start');
      if (res?.authorized) {
        await refreshQqDocsOauthView();
        showToast('腾讯文档 OpenAPI 授权成功！', 'ok', 4800);
      } else {
        el.qqdocsOauthStatusText.textContent = res?.message || '请在浏览器完成授权并粘贴回调链接。';
      }
    } catch (err) {
      el.qqdocsOauthStatus.className = 'codex-status-box warn';
      el.qqdocsOauthStatusText.textContent = formatErr(err);
      showToast(formatErr(err), 'err', 5200);
    } finally {
      el.btnStartQqOauth.disabled = false;
    }
  });
  el.btnRefreshQqToken.addEventListener('click', async () => {
    el.btnRefreshQqToken.disabled = true;
    try {
      await invoke('wre_qqdocs_refresh_token');
      await refreshQqDocsOauthView();
      showToast('腾讯文档 Access Token 已刷新。', 'ok');
    } catch (err) {
      showToast(formatErr(err), 'err', 5000);
    } finally {
      el.btnRefreshQqToken.disabled = false;
    }
  });
  el.btnExchangeQqCode.addEventListener('click', async () => {
    const code = el.qqOauthManualCode.value.trim();
    if (!code) {
      showToast('请先粘贴授权码或回调 URL。', 'warn');
      return;
    }
    el.btnExchangeQqCode.disabled = true;
    try {
      await saveQqOauthConfigFromForm();
      await invoke('wre_qqdocs_exchange_code', { code });
      el.qqOauthManualCode.value = '';
      await refreshQqDocsOauthView();
      showToast('腾讯文档授权码换取成功！', 'ok');
    } catch (err) {
      showToast(formatErr(err), 'err', 5000);
    } finally {
      el.btnExchangeQqCode.disabled = false;
    }
  });

  el.cfgProviderApi.addEventListener('change', syncProviderFieldsVisibility);
  el.cfgProviderCodex.addEventListener('change', syncProviderFieldsVisibility);
  el.cfgProviderAgy.addEventListener('change', syncProviderFieldsVisibility);
  el.btnCheckAgyUsage.addEventListener('click', async () => {
    el.btnCheckAgyUsage.disabled = true;
    el.agyUsageResult.className = 'test-result';
    el.agyUsageResult.textContent = '正在检查 Gemini 额度…';
    try {
      el.agyUsageResult.textContent = await invoke('wre_check_agy_usage', { agyBin: el.cfgAgyBin.value.trim() });
      el.agyUsageResult.className = 'test-result ok';
    } catch (err) {
      el.agyUsageResult.textContent = formatErr(err);
      el.agyUsageResult.className = 'test-result err';
    } finally {
      el.btnCheckAgyUsage.disabled = false;
    }
  });

  for (const chip of el.presetChips) {
    chip.addEventListener('click', () => {
      const preset = AI_PRESETS[chip.dataset.preset];
      if (!preset) return;
      el.cfgAiBaseUrl.value = preset.baseUrl;
      el.cfgAiModel.value = preset.model;
      syncAiKeyOrigin();
      syncAiPreset();
      if (!el.cfgAiApiKey.value && chip.dataset.preset === 'deepseek') el.cfgAiApiKey.focus();
    });
  }
  el.cfgAiBaseUrl.addEventListener('change', syncAiKeyOrigin);
  el.cfgAiBaseUrl.addEventListener('input', syncAiPreset);
  el.cfgAiModel.addEventListener('input', syncAiPreset);

  el.btnTestAi.addEventListener('click', async () => {
    el.testAiResult.textContent = '正在测试连接...';
    el.testAiResult.className = 'test-result';
    try {
      const next = collectSettingsFromForm();
      await invoke('wre_save_settings', { settings: next });
      state.settings = next;
      const msg = await invoke('wre_test_ai_connection');
      el.testAiResult.textContent = msg;
      el.testAiResult.className = 'test-result ok';
    } catch (err) {
      el.testAiResult.textContent = formatErr(err);
      el.testAiResult.className = 'test-result err';
    }
  });

  el.settingsForm.addEventListener('submit', async (e) => {
    e.preventDefault();
    try {
      const next = collectSettingsFromForm();
      await invoke('wre_save_settings', { settings: next });
      state.settings = await invoke('wre_get_settings');
      syncEndpointSelectors();
      renderStatusBar();
      el.settingsDialog.close();
      showToast('设置已保存。', 'ok');
    } catch (err) {
      showToast(`保存设置失败：${formatErr(err)}`, 'err');
    }
  });

  // Preview dialog
  el.btnClosePreview.addEventListener('click', () => el.previewDialog.close());
  el.previewDialog.addEventListener('click', (e) => {
    if (e.target === el.previewDialog) el.previewDialog.close();
  });
  el.previewDialog.addEventListener('close', () => {
    el.previewImg.removeAttribute('src');
  });
}

async function bootstrap() {
  initThemeSync();
  bindEvents();
  try {
    const [records, settings, watching, wechatReadMode] = await Promise.all([
      invoke('wre_list_records'),
      invoke('wre_get_settings'),
      invoke('wre_get_clipboard_watch'),
      invoke('wre_get_wechat_read_mode'),
    ]);
    state.records = Array.isArray(records) ? records : [];
    state.settings = settings;
    state.watchEnabled = Boolean(watching);
    state.wechatReadMode = wechatReadMode;
    el.textTargetChatInput.value = settings?.rules?.targetChatName || '';
    el.wechatReadSender.value = settings?.rules?.targetSenderIds || '';

    renderWechatReadMode();
    syncEndpointSelectors();
    renderWatchState();
    renderImageQueue();
    renderLedger();
    initSheetSync({
      invoke,
      tauriCore,
      showToast,
      formatErr,
      openOnlineSheetLoginWindow,
      getSavedOnlineTargets,
    });

    if (tauriEvent?.listen) {
      await tauriEvent.listen('clipboard-image-captured', (ev) => {
        if (ev.payload) {
          enqueueInspectedImage(ev.payload, true);
        }
      });
    }
  } catch (err) {
    showToast(`初始化失败：${formatErr(err)}`, 'err', 6000);
  }
}

void bootstrap();
