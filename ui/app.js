const tauriCore = window.__TAURI__?.core;
const tauriEvent = window.__TAURI__?.event;

async function invoke(cmd, args = {}) {
  if (!tauriCore?.invoke) {
    throw new Error('未检测到 Tauri 运行环境。');
  }
  return tauriCore.invoke(cmd, args);
}

const AI_PRESETS = {
  openai: {
    baseUrl: 'https://api.openai.com/v1',
    model: 'gpt-4.1-mini',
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

const state = {
  appVersion: '0.1.0',
  records: [],
  settings: null,
  selectedIds: new Set(),
  filter: 'all',
  search: '',
  imageQueue: [],
  busy: false,
  watchEnabled: false,
  saveTimer: null,
  updaterDialog: null,
};

const el = {
  appVersion: document.getElementById('appVersion'),
  btnToggleWatch: document.getElementById('btnToggleWatch'),
  watchLabel: document.getElementById('watchLabel'),
  btnOpenTencentDoc: document.getElementById('btnOpenTencentDoc'),
  btnOpenSettings: document.getElementById('btnOpenSettings'),
  btnCheckUpdates: document.getElementById('btnCheckUpdates'),

  tabScreenshot: document.getElementById('tabScreenshot'),
  tabText: document.getElementById('tabText'),
  panelScreenshot: document.getElementById('panelScreenshot'),
  panelText: document.getElementById('panelText'),

  dropZone: document.getElementById('dropZone'),
  btnRefreshWindows: document.getElementById('btnRefreshWindows'),
  captureWindowSelect: document.getElementById('captureWindowSelect'),
  targetChatInput: document.getElementById('targetChatInput'),
  btnCaptureOnce: document.getElementById('btnCaptureOnce'),
  capturePages: document.getElementById('capturePages'),
  btnCaptureScroll: document.getElementById('btnCaptureScroll'),
  fileInput: document.getElementById('fileInput'),
  btnReadClipboardImg: document.getElementById('btnReadClipboardImg'),
  btnSelectFiles: document.getElementById('btnSelectFiles'),
  queueSummary: document.getElementById('queueSummary'),
  btnClearQueue: document.getElementById('btnClearQueue'),
  imageQueue: document.getElementById('imageQueue'),
  btnExtractImages: document.getElementById('btnExtractImages'),
  aiStatusHint: document.getElementById('aiStatusHint'),

  rawTextInput: document.getElementById('rawTextInput'),
  btnReadClipboardText: document.getElementById('btnReadClipboardText'),
  btnClearText: document.getElementById('btnClearText'),
  btnExtractTextLocal: document.getElementById('btnExtractTextLocal'),
  btnExtractTextAi: document.getElementById('btnExtractTextAi'),

  extractResultBox: document.getElementById('extractResultBox'),
  extractResultTitle: document.getElementById('extractResultTitle'),
  extractResultBody: document.getElementById('extractResultBody'),
  btnToggleRawOutput: document.getElementById('btnToggleRawOutput'),
  extractRawPre: document.getElementById('extractRawPre'),

  searchInput: document.getElementById('searchInput'),
  filterBtns: Array.from(document.querySelectorAll('.filter-btn')),
  btnAddRow: document.getElementById('btnAddRow'),
  btnMarkSynced: document.getElementById('btnMarkSynced'),
  btnMarkUnsynced: document.getElementById('btnMarkUnsynced'),
  btnDeleteSelected: document.getElementById('btnDeleteSelected'),
  btnCopyTencent: document.getElementById('btnCopyTencent'),
  btnPushApi: document.getElementById('btnPushApi'),
  btnExportCsv: document.getElementById('btnExportCsv'),

  selectAllCheckbox: document.getElementById('selectAllCheckbox'),
  ledgerBody: document.getElementById('ledgerBody'),
  emptyLedger: document.getElementById('emptyLedger'),
  statusCounts: document.getElementById('statusCounts'),
  statusSelection: document.getElementById('statusSelection'),
  statusModel: document.getElementById('statusModel'),

  settingsDialog: document.getElementById('settingsDialog'),
  settingsForm: document.getElementById('settingsForm'),
  btnCloseSettings: document.getElementById('btnCloseSettings'),
  btnCancelSettings: document.getElementById('btnCancelSettings'),
  modalTabs: Array.from(document.querySelectorAll('.modal-tab')),
  settingsTabAi: document.getElementById('settingsTabAi'),
  settingsTabTencent: document.getElementById('settingsTabTencent'),
  settingsTabRules: document.getElementById('settingsTabRules'),
  presetChips: Array.from(document.querySelectorAll('.preset-chip')),
  cfgProviderApi: document.getElementById('cfgProviderApi'),
  cfgProviderCodex: document.getElementById('cfgProviderCodex'),
  aiApiFields: document.getElementById('aiApiFields'),
  aiCodexFields: document.getElementById('aiCodexFields'),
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

async function enqueueImageDataUrl(name, dataUrl) {
  try {
    const inspected = await invoke('inspect_image', { name, dataUrl });
    if (state.imageQueue.some((item) => item.hash === inspected.hash)) {
      showToast(`截图「${name}」已在队列中，已自动去重。`, 'warn');
      return;
    }
    state.imageQueue.push(inspected);
    renderImageQueue();
  } catch (err) {
    showToast(formatErr(err), 'err');
  }
}

function enqueueInspectedImage(inspected, fromWatch = false) {
  if (state.imageQueue.some((item) => item.hash === inspected.hash)) {
    if (!fromWatch) {
      showToast(`该截图已在待识别队列中。`, 'warn');
    }
    return;
  }
  state.imageQueue.push(inspected);
  renderImageQueue();
  if (fromWatch) {
    showToast(
      `已自动捕获微信截图（${inspected.width}×${inspected.height}，将切 ${inspected.sliceCount} 片）`,
      'ok',
    );
  }
}

function renderImageQueue() {
  const totalSlices = state.imageQueue.reduce((acc, item) => acc + (item.sliceCount || 1), 0);
  el.queueSummary.textContent =
    state.imageQueue.length > 0
      ? `待识别队列（${state.imageQueue.length} 张 · 共 ${totalSlices} 片）`
      : '待识别队列（0 张）';
  el.btnClearQueue.disabled = state.imageQueue.length === 0 || state.busy;
  el.btnExtractImages.disabled = state.imageQueue.length === 0 || state.busy;

  el.imageQueue.innerHTML = '';
  if (state.imageQueue.length === 0) {
    const empty = document.createElement('div');
    empty.className = 'queue-empty';
    empty.textContent = '在微信群里截屏或长截图后点「复制」，再回到本窗口按 Ctrl+V 即可加入队列。';
    el.imageQueue.appendChild(empty);
    return;
  }

  for (let i = 0; i < state.imageQueue.length; i += 1) {
    const item = state.imageQueue[i];
    const row = document.createElement('div');
    row.className = 'queue-item';

    const img = document.createElement('img');
    img.className = 'queue-thumb';
    img.src = item.dataUrl;
    img.alt = item.name;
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

function getFilteredRecords() {
  const q = state.search.trim().toLowerCase();
  return state.records.filter((rec) => {
    if (state.filter === 'synced' && !rec.synced) return false;
    if (state.filter === 'unsynced' && rec.synced) return false;
    if (!q) return true;
    const hay = [
      rec.locomotiveNo,
      rec.deviceVersion,
      rec.trainNo,
      rec.occurredAt,
      rec.location,
      rec.problemDescription,
      rec.problemType,
      rec.vendorAnalysis,
      rec.owner,
      rec.handlingStatus,
    ]
      .join(' ')
      .toLowerCase();
    return hay.includes(q);
  });
}

function scheduleSaveRecords() {
  if (state.saveTimer) {
    window.clearTimeout(state.saveTimer);
  }
  state.saveTimer = window.setTimeout(async () => {
    try {
      await invoke('save_records', { records: state.records });
    } catch (err) {
      showToast(`自动保存失败：${formatErr(err)}`, 'err');
    }
  }, 300);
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

  if (state.settings?.ai?.provider === 'codex_cli') {
    const model = state.settings.ai.codexModel?.trim() || '订阅默认模型';
    el.statusModel.textContent = `当前模式：Codex CLI（${model}）`;
    el.aiStatusHint.textContent = `已启用本地 Codex CLI（复用 ChatGPT 订阅 · ${model}）`;
  } else if (state.settings?.ai?.model) {
    const hasKey = Boolean(state.settings.ai.apiKey?.trim());
    const isLocal = state.settings.ai.baseUrl?.includes('127.0.0.1') || state.settings.ai.baseUrl?.includes('localhost');
    el.statusModel.textContent = `当前模型：${state.settings.ai.model}${hasKey || isLocal ? '' : '（未填 Key）'}`;
    el.aiStatusHint.textContent =
      hasKey || isLocal
        ? `当前视觉模型：${state.settings.ai.model}`
        : '尚未填写 API Key，请点击右上角「模型与表格设置」完成配置，或切换为本地 Codex CLI 模式。';
  } else {
    el.statusModel.textContent = '当前模型：未配置';
    el.aiStatusHint.textContent = '请先在右上角「模型与表格设置」中配置视觉模型或切换为 Codex CLI。';
  }

  const webhookEnabled = Boolean(state.settings?.tencentDocs?.webhookEnabled);
  el.btnPushApi.classList.toggle('hidden', !webhookEnabled);
}

function createEditableCell(rec, field, { multiline = false, mono = false, placeholder = '' } = {}) {
  const td = document.createElement('td');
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
    badge.title = '点击切换是否已填入腾讯文档';
    badge.addEventListener('click', () => {
      rec.synced = !rec.synced;
      scheduleSaveRecords();
      renderLedger();
    });
    tdStatus.appendChild(badge);
    tr.appendChild(tdStatus);

    tr.appendChild(createEditableCell(rec, 'locomotiveNo', { mono: true, placeholder: '如 HXD3C-0123' }));
    tr.appendChild(createEditableCell(rec, 'deviceVersion', { mono: true, placeholder: '版本' }));
    tr.appendChild(createEditableCell(rec, 'trainNo', { mono: true, placeholder: '车次' }));
    tr.appendChild(
      createEditableCell(rec, 'occurredAt', { mono: true, placeholder: 'YYYY-MM-DD HH:MM:SS' }),
    );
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
      await invoke('save_records', { records: state.records });
      renderLedger();
    });

    ops.appendChild(copyBtn);
    ops.appendChild(delBtn);
    tdOps.appendChild(ops);
    tr.appendChild(tdOps);

    el.ledgerBody.appendChild(tr);
  }

  renderStatusBar();
}

function setBusy(busy, label = '') {
  state.busy = busy;
  el.btnExtractImages.disabled = busy || state.imageQueue.length === 0;
  el.btnClearQueue.disabled = busy || state.imageQueue.length === 0;
  el.btnExtractTextLocal.disabled = busy;
  el.btnExtractTextAi.disabled = busy;
  el.btnExtractImages.textContent = busy ? label || '正在 AI 识图提取...' : '开始 AI 识图提取';
}

function showExtractSummary(result) {
  el.extractResultBox.classList.remove('hidden');
  el.extractResultTitle.textContent = `${result.mode} · 提取 ${result.records.length} 条`;
  const parts = [];
  if (result.sliceCount > 0) {
    parts.push(`共处理 ${result.sliceCount} 张图像切片`);
  }
  if (result.warnings?.length) {
    parts.push(`告警：${result.warnings.join('；')}`);
  }
  el.extractResultBody.textContent =
    parts.length > 0 ? parts.join(' · ') : '已写入右侧故障台账，可直接校对并复制到腾讯文档。';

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

async function runImageExtraction() {
  if (state.imageQueue.length === 0 || state.busy) return;
  const totalSlices = state.imageQueue.reduce((acc, item) => acc + (item.sliceCount || 1), 0);
  setBusy(true, `AI 识图提取中（${totalSlices} 片）...`);
  try {
    const images = state.imageQueue.map((item) => ({
      name: item.name,
      dataUrl: item.dataUrl,
    }));
    const result = await invoke('extract_from_images', { images });
    showExtractSummary(result);
    if (result.records.length > 0) {
      state.records = await invoke('append_records', { newRecords: result.records });
      state.imageQueue = [];
      renderImageQueue();
      renderLedger();
      showToast(`成功提取 ${result.records.length} 条报活记录，已加入台账。`, 'ok');
    } else {
      showToast('未在截图中识别到有效的故障报活记录。', 'warn');
    }
  } catch (err) {
    showToast(formatErr(err), 'err', 5000);
  } finally {
    setBusy(false);
  }
}

async function runTextExtraction(useAi) {
  const text = el.rawTextInput.value.trim();
  if (!text) {
    showToast('请先粘贴微信聊天记录文本。', 'warn');
    return;
  }
  if (state.busy) return;
  setBusy(true, useAi ? 'AI 文本提取中...' : '离线规则提取中...');
  try {
    const result = await invoke('extract_from_text', { text, useAi });
    showExtractSummary(result);
    if (result.records.length > 0) {
      state.records = await invoke('append_records', { newRecords: result.records });
      renderLedger();
      showToast(`已提取 ${result.records.length} 条报活记录。`, 'ok');
    } else {
      showToast('未能从文本中识别出有效报活记录，可尝试调整格式或切换 AI 提取。', 'warn');
    }
  } catch (err) {
    showToast(formatErr(err), 'err', 5000);
  } finally {
    setBusy(false);
  }
}

async function copyRecordsToTencent(explicitIds = null) {
  const ids = explicitIds ?? Array.from(state.selectedIds);
  try {
    const res = await invoke('copy_for_tencent_docs', { recordIds: ids });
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
  el.aiApiFields.classList.toggle('hidden', isCodex);
  el.aiCodexFields.classList.toggle('hidden', !isCodex);
  if (isCodex) {
    void refreshCodexStatus(true);
  }
}

async function refreshCodexStatus(silent = false) {
  el.codexStatusBox.className = 'codex-status-box';
  el.codexStatusText.textContent = '正在检测本机 Codex CLI 与 ChatGPT 订阅登录状态...';
  try {
    const status = await invoke('check_codex_status', {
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

async function refreshCaptureWindows(silent = false) {
  try {
    const list = await invoke('list_capture_windows');
    const prevVal = el.captureWindowSelect.value;
    el.captureWindowSelect.innerHTML = '';
    const autoOpt = document.createElement('option');
    autoOpt.value = '';
    autoOpt.textContent = '自动识别微信窗口（推荐）';
    el.captureWindowSelect.appendChild(autoOpt);

    for (const w of list) {
      const opt = document.createElement('option');
      opt.value = String(w.id);
      opt.textContent = `${w.isWechat ? '[微信] ' : ''}${w.title} (${w.width}×${w.height})`;
      el.captureWindowSelect.appendChild(opt);
    }
    if (prevVal && list.some((w) => String(w.id) === prevVal)) {
      el.captureWindowSelect.value = prevVal;
    }
    if (!silent) {
      const wechatCount = list.filter((w) => w.isWechat).length;
      showToast(
        wechatCount > 0
          ? `已刷新窗口列表，检测到 ${wechatCount} 个微信窗口。`
          : `已刷新窗口列表（共 ${list.length} 个），暂未检测到微信窗口。`,
        wechatCount > 0 ? 'ok' : 'warn',
      );
    }
  } catch (err) {
    if (!silent) showToast(formatErr(err), 'err');
  }
}

function selectedCaptureWindowId() {
  const raw = el.captureWindowSelect.value.trim();
  return raw ? Number(raw) : null;
}

function populateSettingsForm() {
  const s = state.settings;
  if (!s) return;
  const isCodex = s.ai.provider === 'codex_cli';
  el.cfgProviderApi.checked = !isCodex;
  el.cfgProviderCodex.checked = isCodex;
  syncProviderFieldsVisibility();

  el.cfgAiBaseUrl.value = s.ai.baseUrl || '';
  el.cfgAiApiKey.value = s.ai.apiKey || '';
  el.cfgAiModel.value = s.ai.model || '';
  el.cfgCodexBin.value = s.ai.codexBin || 'codex';
  el.cfgCodexModel.value = s.ai.codexModel || '';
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

  el.cfgDefVer.value = s.rules.defaultDeviceVersion || '';
  el.cfgDefOwner.value = s.rules.defaultOwner || '';
  el.cfgDefStatus.value = s.rules.defaultHandlingStatus || '';
  el.cfgCustomLocoRegex.value = s.rules.customLocomotiveRegex || '';
  el.testAiResult.textContent = '';
  el.testAiResult.className = 'test-result';
}

function collectSettingsFromForm() {
  return {
    ai: {
      provider: el.cfgProviderCodex.checked ? 'codex_cli' : 'openai_api',
      baseUrl: el.cfgAiBaseUrl.value.trim(),
      apiKey: el.cfgAiApiKey.value.trim(),
      model: el.cfgAiModel.value.trim(),
      codexBin: el.cfgCodexBin.value.trim() || 'codex',
      codexModel: el.cfgCodexModel.value.trim(),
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
    },
    rules: {
      defaultDeviceVersion: el.cfgDefVer.value.trim(),
      defaultOwner: el.cfgDefOwner.value.trim(),
      defaultHandlingStatus: el.cfgDefStatus.value.trim(),
      customLocomotiveRegex: el.cfgCustomLocoRegex.value.trim(),
      targetChatName: el.targetChatInput.value.trim(),
    },
  };
}

function renderWatchState() {
  el.btnToggleWatch.classList.toggle('active', state.watchEnabled);
  el.watchLabel.textContent = state.watchEnabled ? '剪贴板自动抓图：开' : '剪贴板自动抓图：关';
}

function initUpdaterDialog() {
  if (!window.ToolboxUpdaterDialog) return;
  let progressUnlisten = null;
  state.updaterDialog = window.ToolboxUpdaterDialog.create({
    appName: '微信报活提取器',
    currentVersion: state.appVersion,
    check: () => invoke('check_updates'),
    download: async (version, onProgress) => {
      if (progressUnlisten) {
        progressUnlisten();
        progressUnlisten = null;
      }
      if (tauriEvent?.listen) {
        progressUnlisten = await tauriEvent.listen('wre-update-progress', (ev) => {
          onProgress(ev.payload);
        });
      }
      try {
        return await invoke('download_update', { version });
      } finally {
        if (progressUnlisten) {
          progressUnlisten();
          progressUnlisten = null;
        }
      }
    },
    cancel: () => invoke('cancel_update'),
    install: (version, installerPath) => invoke('install_update', { version, installerPath }),
    openRelease: (url) => invoke('open_external_url', { url }),
  });
}

function bindEvents() {
  // Dock tabs
  el.tabScreenshot.addEventListener('click', () => {
    el.tabScreenshot.classList.add('active');
    el.tabScreenshot.setAttribute('aria-selected', 'true');
    el.tabText.classList.remove('active');
    el.tabText.setAttribute('aria-selected', 'false');
    el.panelScreenshot.classList.remove('hidden');
    el.panelText.classList.add('hidden');
  });

  el.tabText.addEventListener('click', () => {
    el.tabText.classList.add('active');
    el.tabText.setAttribute('aria-selected', 'true');
    el.tabScreenshot.classList.remove('active');
    el.tabScreenshot.setAttribute('aria-selected', 'false');
    el.panelText.classList.remove('hidden');
    el.panelScreenshot.classList.add('hidden');
  });

  // Global Ctrl+V paste for screenshots
  window.addEventListener('paste', async (event) => {
    const items = event.clipboardData?.items;
    if (!items) return;
    let handledImage = false;
    for (const item of items) {
      if (item.type.startsWith('image/')) {
        const file = item.getAsFile();
        if (file) {
          handledImage = true;
          const stamp = new Date().toTimeString().slice(0, 8).replace(/:/g, '');
          const dataUrl = await fileToDataUrl(file);
          await enqueueImageDataUrl(`粘贴截图_${stamp}.png`, dataUrl);
        }
      }
    }
    if (handledImage) {
      event.preventDefault();
      el.tabScreenshot.click();
    }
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
    const files = Array.from(e.dataTransfer?.files || []).filter((f) => f.type.startsWith('image/'));
    for (const file of files) {
      const dataUrl = await fileToDataUrl(file);
      await enqueueImageDataUrl(file.name, dataUrl);
    }
  });

  el.btnSelectFiles.addEventListener('click', () => el.fileInput.click());
  el.fileInput.addEventListener('change', async () => {
    const files = Array.from(el.fileInput.files || []);
    for (const file of files) {
      const dataUrl = await fileToDataUrl(file);
      await enqueueImageDataUrl(file.name, dataUrl);
    }
    el.fileInput.value = '';
  });

  el.btnRefreshWindows.addEventListener('click', () => refreshCaptureWindows(false));

  el.targetChatInput.addEventListener('change', async () => {
    if (!state.settings) return;
    state.settings.rules.targetChatName = el.targetChatInput.value.trim();
    try {
      await invoke('save_settings', { settings: state.settings });
    } catch {
      // 静默忽略
    }
  });

  el.btnCaptureOnce.addEventListener('click', async () => {
    if (state.busy) return;
    el.btnCaptureOnce.disabled = true;
    try {
      const targetChat = el.targetChatInput.value.trim() || null;
      const item = await invoke('capture_window_once', {
        windowId: selectedCaptureWindowId(),
        targetChat,
      });
      enqueueInspectedImage(item, false);
      showToast(
        targetChat
          ? `已切换至「${targetChat}」并抓取画面（${item.width}×${item.height}）。`
          : `已抓取微信窗口画面（${item.width}×${item.height}）。`,
        'ok',
      );
    } catch (err) {
      showToast(formatErr(err), 'err', 4500);
    } finally {
      el.btnCaptureOnce.disabled = false;
    }
  });

  el.btnCaptureScroll.addEventListener('click', async () => {
    if (state.busy) return;
    const pages = Math.max(2, Math.min(15, Number(el.capturePages.value) || 3));
    const targetChat = el.targetChatInput.value.trim() || null;
    el.btnCaptureScroll.disabled = true;
    el.btnCaptureOnce.disabled = true;
    el.btnCaptureScroll.textContent = `连抓中(${pages}屏)...`;
    try {
      const items = await invoke('capture_window_scroll', {
        windowId: selectedCaptureWindowId(),
        targetChat,
        pages,
        scrollTicks: 5,
        delayMs: 550,
      });
      let added = 0;
      for (const item of items) {
        if (!state.imageQueue.some((q) => q.hash === item.hash)) {
          state.imageQueue.push(item);
          added += 1;
        }
      }
      renderImageQueue();
      showToast(
        targetChat
          ? `已切换至「${targetChat}」并滚屏连抓 ${added} 屏截图。`
          : `滚屏连抓完成，已加入 ${added} 屏微信截图到队列。`,
        'ok',
        4200,
      );
    } catch (err) {
      showToast(formatErr(err), 'err', 5000);
    } finally {
      el.btnCaptureScroll.disabled = false;
      el.btnCaptureOnce.disabled = false;
      el.btnCaptureScroll.textContent = '滚屏连抓';
    }
  });

  el.btnCheckCodexStatus.addEventListener('click', () => refreshCodexStatus(false));

  el.btnLaunchCodexLogin.addEventListener('click', async () => {
    try {
      const msg = await invoke('launch_codex_login', {
        codexBin: el.cfgCodexBin.value.trim() || 'codex',
      });
      showToast(msg, 'ok', 6000);
    } catch (err) {
      showToast(formatErr(err), 'err', 5000);
    }
  });

  el.btnReadClipboardImg.addEventListener('click', async () => {
    try {
      const inspected = await invoke('read_clipboard_image');
      enqueueInspectedImage(inspected, false);
    } catch (err) {
      showToast(formatErr(err), 'warn');
    }
  });

  el.btnClearQueue.addEventListener('click', () => {
    state.imageQueue = [];
    renderImageQueue();
  });

  el.btnExtractImages.addEventListener('click', runImageExtraction);

  // Text mode
  el.btnReadClipboardText.addEventListener('click', async () => {
    try {
      const text = await invoke('read_clipboard_text');
      el.rawTextInput.value = text;
      showToast('已读取剪贴板文本。', 'ok');
    } catch (err) {
      showToast(formatErr(err), 'warn');
    }
  });
  el.btnClearText.addEventListener('click', () => {
    el.rawTextInput.value = '';
  });
  el.btnExtractTextLocal.addEventListener('click', () => runTextExtraction(false));
  el.btnExtractTextAi.addEventListener('click', () => runTextExtraction(true));

  el.btnToggleRawOutput.addEventListener('click', () => {
    const isHidden = el.extractRawPre.classList.toggle('hidden');
    el.btnToggleRawOutput.textContent = isHidden ? '查看原始返回' : '收起原始返回';
  });

  // Topbar actions
  el.btnToggleWatch.addEventListener('click', async () => {
    try {
      state.watchEnabled = await invoke('set_clipboard_watch', { enabled: !state.watchEnabled });
      renderWatchState();
      showToast(
        state.watchEnabled
          ? '已开启剪贴板自动抓图：在微信截图并复制即可自动收入队列。'
          : '已关闭剪贴板自动抓图。',
        'info',
      );
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  });

  el.btnOpenTencentDoc.addEventListener('click', async () => {
    const url = state.settings?.tencentDocs?.docUrl?.trim();
    if (!url) {
      showToast('请先在「模型与表格设置 → 腾讯文档填报」中填写您的腾讯文档链接。', 'warn');
      populateSettingsForm();
      el.settingsDialog.showModal();
      el.modalTabs[1].click();
      return;
    }
    try {
      await invoke('open_external_url', { url });
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  });

  el.btnOpenSettings.addEventListener('click', () => {
    populateSettingsForm();
    el.settingsDialog.showModal();
  });

  el.btnCheckUpdates.addEventListener('click', () => {
    state.updaterDialog?.open(true);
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

  el.selectAllCheckbox.addEventListener('change', () => {
    const visible = getFilteredRecords();
    if (el.selectAllCheckbox.checked) {
      visible.forEach((r) => state.selectedIds.add(r.id));
    } else {
      visible.forEach((r) => state.selectedIds.delete(r.id));
    }
    renderLedger();
  });

  el.btnAddRow.addEventListener('click', async () => {
    try {
      const rec = await invoke('add_empty_record');
      state.records.unshift(rec);
      renderLedger();
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  });

  el.btnMarkSynced.addEventListener('click', async () => {
    state.records.forEach((r) => {
      if (state.selectedIds.has(r.id)) r.synced = true;
    });
    await invoke('save_records', { records: state.records });
    renderLedger();
    showToast('已标记选中记录为「已填入」。', 'ok');
  });

  el.btnMarkUnsynced.addEventListener('click', async () => {
    state.records.forEach((r) => {
      if (state.selectedIds.has(r.id)) r.synced = false;
    });
    await invoke('save_records', { records: state.records });
    renderLedger();
    showToast('已标记选中记录为「未填入」。', 'info');
  });

  el.btnDeleteSelected.addEventListener('click', async () => {
    const count = state.selectedIds.size;
    if (count === 0) return;
    state.records = state.records.filter((r) => !state.selectedIds.has(r.id));
    state.selectedIds.clear();
    await invoke('save_records', { records: state.records });
    renderLedger();
    showToast(`已删除 ${count} 条记录。`, 'info');
  });

  el.btnCopyTencent.addEventListener('click', () => copyRecordsToTencent(null));

  el.btnPushApi.addEventListener('click', async () => {
    try {
      const res = await invoke('push_to_tencent_docs_api', {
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
      const savedPath = await invoke('export_csv_file', {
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
      el.settingsTabRules.classList.toggle('hidden', tab !== 'rules');
    });
  }

  el.cfgProviderApi.addEventListener('change', syncProviderFieldsVisibility);
  el.cfgProviderCodex.addEventListener('change', syncProviderFieldsVisibility);

  for (const chip of el.presetChips) {
    chip.addEventListener('click', () => {
      const preset = AI_PRESETS[chip.dataset.preset];
      if (!preset) return;
      el.cfgAiBaseUrl.value = preset.baseUrl;
      el.cfgAiModel.value = preset.model;
    });
  }

  el.btnTestAi.addEventListener('click', async () => {
    el.testAiResult.textContent = '正在测试连接...';
    el.testAiResult.className = 'test-result';
    try {
      const next = collectSettingsFromForm();
      await invoke('save_settings', { settings: next });
      state.settings = next;
      const msg = await invoke('test_ai_connection');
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
      await invoke('save_settings', { settings: next });
      state.settings = next;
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
}

async function bootstrap() {
  bindEvents();
  try {
    const [info, records, settings, watching] = await Promise.all([
      invoke('get_app_info'),
      invoke('list_records'),
      invoke('get_settings'),
      invoke('get_clipboard_watch'),
    ]);
    state.appVersion = info.version || '0.1.0';
    el.appVersion.textContent = `v${state.appVersion}`;
    state.records = Array.isArray(records) ? records : [];
    state.settings = settings;
    state.watchEnabled = Boolean(watching);
    el.targetChatInput.value = settings?.rules?.targetChatName || '';

    initUpdaterDialog();
    renderWatchState();
    renderImageQueue();
    renderLedger();
    void refreshCaptureWindows(true);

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
